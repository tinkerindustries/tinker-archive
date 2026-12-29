//! Turns an entry into what the sink would do with it, from its name alone.

use std::ffi::OsString;
use std::path::PathBuf;

use super::SinkOptions;
use crate::entry::{Entry, EntryKind, EntryPath};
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
    /// Outside the folder that paths are relative to, or nothing is left of it
    /// after stripping.
    LeftOut,
    Refused(Error),
}

/// Why extraction on this platform would refuse the entry by its name or link
/// target.
pub(crate) fn refusal(entry: &Entry) -> Option<UnsafeReason> {
    match try_plan(entry, 0, None) {
        Err(Error::Unsafe(reason) | Error::UnsafeLink { reason, .. }) => Some(reason),
        _ => None,
    }
}

/// Applies the path rules, makes the path relative to
/// [`SinkOptions::relative_to`] and drops
/// [`SinkOptions::strip_components`] leading components.
pub(crate) fn plan_entry(entry: &Entry, options: &SinkOptions) -> Plan {
    let base = options.relative_to.as_ref();
    match try_plan(entry, options.strip_components, base) {
        Ok(plan) => plan,
        Err(error) => Plan::Refused(error),
    }
}

/// What follows the components of `base` in `components`, or `None` if they do
/// not start with them.
fn below<'a, 'b>(components: &'b [&'a [u8]], base: &[&[u8]]) -> Option<&'b [&'a [u8]]> {
    let (start, rest) = components.split_at_checked(base.len())?;
    start.iter().zip(base).all(|(a, b)| a == b).then_some(rest)
}

fn try_plan(entry: &Entry, strip: usize, base: Option<&EntryPath>) -> Result<Plan, Error> {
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
    let base = base.map(EntryPath::output_bytes);
    let base = match &base {
        // Nothing is below a folder that no entry could be in.
        Some(base) => match safety::split_path(base, rules) {
            Ok(base) => base,
            Err(_) => return Ok(Plan::LeftOut),
        },
        None => Vec::new(),
    };
    let Some(below_base) = below(&all, &base) else {
        return Ok(Plan::LeftOut);
    };
    // The folder itself is where the rest go.
    if below_base.is_empty() {
        return Ok(if is_directory {
            Plan::Root
        } else {
            Plan::LeftOut
        });
    }
    if below_base.len() <= strip {
        return Ok(Plan::LeftOut);
    }
    let components = &below_base[strip..];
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
            // that has too few, or is elsewhere, is then simply not found.
            let target = below(&parts, &base).and_then(|parts| parts.get(strip..));
            Action::Hardlink {
                at,
                target: join(target.unwrap_or_default()),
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
