//! Turns an entry into what the sink would do with it, from its name alone.

use std::ffi::OsString;
use std::path::PathBuf;

use crate::entry::{Entry, EntryKind};
use crate::error::{Error, UnsafeReason};
use crate::safety::{self, Rules};

/// Paths here are relative to the destination and already checked.
pub(super) enum Action {
    File(PathBuf),
    Directory(PathBuf),
    Symlink { at: PathBuf, target: OsString },
    Hardlink { at: PathBuf, target: PathBuf },
}

pub(crate) struct Planned {
    pub(super) action: Action,
    /// The components of the path to be created.
    pub(crate) components: Vec<OsString>,
    /// Their fold keys.
    pub(super) keys: Vec<String>,
    pub(crate) is_directory: bool,
}

pub(crate) enum Plan {
    Go(Planned),
    /// The destination itself, such as `./`.
    Root,
    /// Nothing is left after stripping.
    LeftOut,
    Refused(Error),
}

/// Why extraction on this platform would refuse the entry by its name or link
/// target.
pub(crate) fn refusal(entry: &Entry) -> Option<UnsafeReason> {
    match plan(entry, 0) {
        Plan::Refused(Error::Unsafe(reason) | Error::UnsafeLink { reason, .. }) => Some(reason),
        _ => None,
    }
}

/// Applies the path rules, and drops `strip` leading components.
pub(crate) fn plan(entry: &Entry, strip: usize) -> Plan {
    match try_plan(entry, strip) {
        Ok(plan) => plan,
        Err(error) => Plan::Refused(error),
    }
}

fn try_plan(entry: &Entry, strip: usize) -> Result<Plan, Error> {
    if let EntryKind::Other(what) = entry.kind {
        return Err(Error::UnsupportedEntry { what });
    }
    let rules = Rules::NATIVE;
    let path = entry.path.output_bytes();
    // Checked before stripping, so that stripping cannot make a name safe.
    let all = safety::split_path(&path, rules).map_err(Error::Unsafe)?;
    let is_directory = entry.kind == EntryKind::Directory;
    if all.is_empty() {
        return if is_directory {
            Ok(Plan::Root)
        } else {
            Err(Error::Unsafe(UnsafeReason::EmptyName))
        };
    }
    if all.len() <= strip {
        return Ok(Plan::LeftOut);
    }
    let components = &all[strip..];
    let join = |components: &[&[u8]]| -> PathBuf {
        components.iter().map(|c| safety::os_name(c)).collect()
    };
    let at = join(components);
    let action = match &entry.kind {
        EntryKind::File => Action::File(at),
        EntryKind::Directory => Action::Directory(at),
        EntryKind::Symlink(target) => {
            let bytes = target.output_bytes();
            safety::split_link_target(&bytes, components.len() - 1, rules).map_err(|reason| {
                Error::UnsafeLink {
                    reason,
                    target: target.as_str().to_owned(),
                }
            })?;
            Action::Symlink {
                at,
                target: safety::os_name(&bytes),
            }
        }
        EntryKind::Hardlink(target) => {
            let unsafe_link = |reason| Error::UnsafeLink {
                reason,
                target: target.as_str().to_owned(),
            };
            let bytes = target.output_bytes();
            let parts = safety::split_path(&bytes, rules).map_err(|reason| {
                unsafe_link(match reason {
                    UnsafeReason::AbsolutePath => UnsafeReason::AbsoluteLinkTarget,
                    UnsafeReason::ParentComponent => UnsafeReason::LinkOutsideDestination,
                    other => other,
                })
            })?;
            if parts.is_empty() {
                return Err(unsafe_link(UnsafeReason::EmptyName));
            }
            // As tar does, the target loses the same folders as the link. One
            // that has too few is then simply not found.
            Action::Hardlink {
                at,
                target: join(parts.get(strip..).unwrap_or_default()),
            }
        }
        EntryKind::Other(what) => return Err(Error::UnsupportedEntry { what }),
    };
    Ok(Plan::Go(Planned {
        action,
        components: components.iter().map(|c| safety::os_name(c)).collect(),
        keys: components.iter().map(|c| safety::fold_key(c)).collect(),
        is_directory,
    }))
}

/// A key equal for two names that are the same file on this platform's usual
/// file system: case does not count on Windows or macOS.
pub(crate) fn same_name_key(name: &std::ffi::OsStr) -> Vec<u8> {
    if cfg!(any(windows, target_os = "macos")) {
        safety::fold_key(name.as_encoded_bytes()).into_bytes()
    } else {
        name.as_encoded_bytes().to_vec()
    }
}
