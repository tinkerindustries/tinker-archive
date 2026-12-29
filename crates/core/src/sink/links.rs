//! Links, which are made after every file has been written.
//!
//! Nothing is ever written through a link this job made, because by the time
//! there are any, the writing is over.
//!
//! A symbolic link is accepted only if it resolves to something inside the
//! destination when followed one component at a time, links included, and if
//! every `..` in it takes back a real directory. The second condition is what
//! keeps an accepted link inside for good: a directory is never turned into a
//! link here, but a missing name or a link could later be made to point
//! elsewhere, changing what a `..` after it means.

use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::disk::{Disk, Made};
use super::platform;
use super::{Overwrite, Sink};
use crate::error::{Error, Result, UnsafeReason};
use crate::safety::{self, Rules};

/// Most links followed while resolving one target.
const MAX_HOPS: u32 = 32;

/// A link waiting to be made.
pub(super) struct Link {
    pub(super) seq: u64,
    pub(super) index: u64,
    pub(super) name: String,
    /// Where the link goes, relative to the destination.
    pub(super) at: PathBuf,
    pub(super) kind: LinkKind,
}

pub(super) enum LinkKind {
    /// The target exactly as it goes on disk.
    Symbolic(OsString),
    /// The target relative to the destination.
    Hard(PathBuf),
}

/// Makes the links, hard links first, then checks the symbolic ones on disk.
pub(super) fn make(sink: &Sink, mut links: Vec<Link>) {
    links.sort_by_key(|link| link.seq);
    let (hard, symbolic): (Vec<_>, Vec<_>) = links
        .into_iter()
        .partition(|link| matches!(link.kind, LinkKind::Hard(_)));

    for link in hard.iter().chain(&symbolic) {
        if superseded(sink, link) {
            sink.count(|report| report.skipped += 1);
            continue;
        }
        match &link.kind {
            LinkKind::Hard(target) => hard_link(sink, link, target),
            LinkKind::Symbolic(_) => {}
        }
    }

    let Some(disk) = &sink.disk else {
        // Testing: the lexical checks made when the links were claimed are all
        // there is to do.
        let count = symbolic.len() as u64;
        sink.count(|report| report.symlinks += count);
        return;
    };
    let mut made: Vec<(PathBuf, &Link, &OsStr)> = Vec::new();
    for link in &symbolic {
        let LinkKind::Symbolic(target) = &link.kind else {
            continue;
        };
        if superseded(sink, link) {
            continue;
        }
        match symbolic_link(disk, &link.at, target) {
            Ok(Made::Done(at)) => {
                let renamed = at != link.at;
                sink.count(|report| {
                    report.symlinks += 1;
                    report.renamed += u64::from(renamed);
                });
                made.push((at, link, target));
            }
            Ok(Made::Skipped) => sink.count(|report| report.skipped += 1),
            Err(error) => sink.record_failure(link.index, &link.name, error),
        }
    }
    verify(sink, disk, made);
}

/// Whether a later file took this link's place, so that the link must not
/// replace it.
fn superseded(sink: &Sink, link: &Link) -> bool {
    sink.overwrite == Overwrite::Replace
        && sink
            .written(&link.at)
            .is_some_and(|(seq, _)| seq > link.seq)
}

fn hard_link(sink: &Sink, link: &Link, target: &Path) {
    let missing = || {
        let why = io::Error::new(
            io::ErrorKind::NotFound,
            "the hard link target was not extracted",
        );
        Error::io(format!("linking {}", link.name), why)
    };
    let result = (|| {
        // Under Skip, keeping what is there needs no target.
        if let Some(disk) = &sink.disk
            && sink.overwrite == Overwrite::Skip
            && fs::symlink_metadata(disk.path(&link.at)).is_ok()
        {
            return Ok(Made::Skipped);
        }
        // Only to a file this job produced, so that an archive cannot give a
        // new name to a file that was already in the destination.
        let (_, target) = sink.written(target).ok_or_else(missing)?;
        let Some(disk) = &sink.disk else {
            return Ok(Made::Done(link.at.clone()));
        };
        if !disk.is_plain_file(&target) {
            return Err(missing());
        }
        let target = disk.path(&target);
        disk.place_link(&link.at, |at| fs::hard_link(&target, at))
    })();
    match result {
        Ok(Made::Done(at)) => {
            let renamed = (at != link.at).then_some(at);
            sink.count(|report| report.hardlinks += 1);
            // A later hard link may name this one.
            sink.record_written(&link.at, link.seq, renamed);
        }
        Ok(Made::Skipped) => sink.count(|report| report.skipped += 1),
        Err(error) => sink.record_failure(link.index, &link.name, error),
    }
}

fn symbolic_link(disk: &Disk, at: &Path, target: &OsStr) -> Result<Made<PathBuf>> {
    // Windows has two kinds of link and has to be told which.
    let directory = cfg!(windows) && resolve(disk.root(), at, target).unwrap_or(false);
    disk.place_link(at, |path| platform::symlink(target, path, directory))
}

/// Removes every link that turns out not to stay inside, until those that
/// remain all do. Only now, with all of them in place, can that be known.
fn verify(sink: &Sink, disk: &Disk, mut made: Vec<(PathBuf, &Link, &OsStr)>) {
    loop {
        let mut removed = false;
        made.retain(|(at, link, target)| {
            let Err(reason) = resolve(disk.root(), at, target) else {
                return true;
            };
            removed = true;
            let path = disk.path(at);
            if let Err(e) = platform::remove_link(&path) {
                let context = format!("removing the unsafe link {}", at.display());
                sink.record_failure(link.index, &link.name, Error::io(context, e));
            }
            sink.count(|report| report.symlinks -= 1);
            sink.record_failure(link.index, &link.name, Error::Unsafe(reason));
            false
        });
        if !removed {
            break;
        }
    }
    if cfg!(windows) {
        correct_kinds(sink, disk, &made);
    }
}

/// A link to a link that did not exist yet was made as a file link. Now that
/// they all exist, remake those that lead to a directory.
fn correct_kinds(sink: &Sink, disk: &Disk, made: &[(PathBuf, &Link, &OsStr)]) {
    for (at, link, target) in made {
        let path = disk.path(at);
        let Ok(true) = resolve(disk.root(), at, target) else {
            continue;
        };
        // Following it fails, or finds no directory, if the kind is wrong.
        if fs::metadata(&path).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        let remade =
            platform::remove_link(&path).and_then(|()| platform::symlink(target, &path, true));
        if let Err(e) = remade {
            let context = format!("linking {}", at.display());
            sink.record_failure(link.index, &link.name, Error::io(context, e));
        }
    }
}

/// Follows the target of the link at `at` as the operating system would, and
/// says whether it ends at a directory. Fails if it can leave `root`.
fn resolve(root: &Path, at: &Path, target: &OsStr) -> Result<bool, UnsafeReason> {
    let mut stack = at.parent().map(Path::to_owned).unwrap_or_default();
    let mut hops = 0;
    follow(root, &mut stack, target, &mut hops)?;
    let end = if stack.as_os_str().is_empty() {
        root.to_owned()
    } else {
        root.join(stack)
    };
    Ok(fs::symlink_metadata(end).is_ok_and(|m| m.is_dir()))
}

/// `stack` is the directory the target is relative to, itself relative to
/// `root`, and is left at what the target names.
fn follow(
    root: &Path,
    stack: &mut PathBuf,
    target: &OsStr,
    hops: &mut u32,
) -> Result<(), UnsafeReason> {
    let rules = Rules::NATIVE;
    let mut components: VecDeque<&[u8]> = target
        .as_encoded_bytes()
        .split(|&b| rules.is_separator(b))
        .filter(|c| !c.is_empty() && *c != b".")
        .collect();
    let last_parent = components.iter().rposition(|c| *c == b"..");
    let mut position = 0;
    while let Some(component) = components.pop_front() {
        let before_parent = last_parent.is_some_and(|last| position < last);
        position += 1;
        if component == b".." {
            if !stack.pop() {
                return Err(UnsafeReason::LinkOutsideDestination);
            }
            continue;
        }
        safety::check_name(component, rules)?;
        // On Windows a name that is not valid Unicode would be looked up under
        // a different one.
        if cfg!(windows) && std::str::from_utf8(component).is_err() {
            return Err(UnsafeReason::InvalidCharacter);
        }
        stack.push(safety::os_name(component));
        let path = root.join(&*stack);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if platform::is_link(&metadata) => {
                if before_parent {
                    return Err(UnsafeReason::LinkOutsideDestination);
                }
                *hops += 1;
                if *hops > MAX_HOPS {
                    return Err(UnsafeReason::LinkLoop);
                }
                let next =
                    fs::read_link(&path).map_err(|_| UnsafeReason::LinkOutsideDestination)?;
                if next.has_root()
                    || matches!(
                        next.components().next(),
                        Some(std::path::Component::Prefix(_))
                    )
                {
                    return Err(UnsafeReason::AbsoluteLinkTarget);
                }
                stack.pop();
                follow(root, stack, next.as_os_str(), hops)?;
            }
            Ok(metadata) if before_parent && !metadata.is_dir() => {
                return Err(UnsafeReason::LinkOutsideDestination);
            }
            Ok(_) => {}
            Err(e) => {
                let absent = matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                );
                // A name that cannot be looked at cannot be vouched for.
                if before_parent || !absent {
                    return Err(UnsafeReason::LinkOutsideDestination);
                }
            }
        }
    }
    Ok(())
}
