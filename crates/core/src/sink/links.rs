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
use std::time::SystemTime;

use super::disk::{Disk, Linked, Made};
use super::platform;
use super::written::{Note, Object, Standing};
use super::{Output, Overwrite, Sink, Spelled};
use crate::error::{Error, IoOp, Result, UnsafeReason};
use crate::safety::{self, Rules};
use crate::util::lock;

/// Most links followed while resolving one target.
const MAX_HOPS: u32 = 32;

/// A link waiting to be made.
pub(super) struct Link {
    pub(super) seq: u64,
    pub(super) index: u64,
    pub(super) name: String,
    /// Where the link goes, relative to the destination.
    pub(super) at: PathBuf,
    pub(super) modified: Option<SystemTime>,
    pub(super) kind: LinkKind,
    pub(super) spelled: Spelled,
}

pub(super) enum LinkKind {
    /// The target exactly as it goes on disk.
    Symbolic(OsString),
    /// The target relative to the destination.
    Hard(PathBuf),
}

/// Makes the links, hard links first, then checks the symbolic ones on disk.
pub(super) fn make(sink: &Sink, mut links: Vec<Link>) {
    // Links mean nothing in a stream of file contents.
    if matches!(sink.output, Output::Stream(_)) {
        return;
    }
    links.sort_by_key(|link| link.seq);
    let (hard, symbolic): (Vec<_>, Vec<_>) = links
        .into_iter()
        .partition(|link| matches!(link.kind, LinkKind::Hard(_)));

    for link in &hard {
        if superseded(sink, link) {
            sink.skip(link.index, &link.name);
        } else if finished_earlier(sink, link, Object::Hardlink) {
            sink.count(|report| report.hardlinks += 1);
        } else if let LinkKind::Hard(target) = &link.kind {
            hard_link(sink, link, target);
        }
    }

    let mut made: Vec<(Linked, &Link, &OsStr)> = Vec::new();
    for link in &symbolic {
        let LinkKind::Symbolic(target) = &link.kind else {
            continue;
        };
        if superseded(sink, link) {
            sink.skip(link.index, &link.name);
            continue;
        }
        if finished_earlier(sink, link, Object::Symlink) {
            sink.count(|report| report.symlinks += 1);
            continue;
        }
        let Some(disk) = sink.disk() else {
            // Testing: the lexical checks made when the link was claimed are
            // all there is to do.
            sink.count(|report| report.symlinks += 1);
            sink.made(link.index, &link.name, &link.at, false);
            continue;
        };
        let replacing = sink.replacing(&link.at, link.spelled);
        match symbolic_link(sink, disk, link, target) {
            Ok(Made::Done(linked)) => {
                sink.count(|report| report.symlinks += 1);
                if linked.replaced
                    && let Some(replacing) = replacing
                {
                    sink.replaced(link.index, &link.name, replacing);
                }
                let renamed = (linked.at != link.at).then(|| linked.at.clone());
                // Renamed ones are counted once they are known to stay.
                sink.note_written(note(link, renamed, Object::Symlink));
                // At once, so that a later link that takes its place, under
                // another spelling of the name, is known to replace the job's.
                record(disk, link, &linked);
                made.push((linked, link, target));
            }
            Ok(Made::Skipped) => sink.skip(link.index, &link.name),
            Err(error) => sink.record_failure(link.index, &link.name, error),
        }
    }
    if let Some(disk) = sink.disk() {
        verify(sink, disk, made);
    }
}

/// Whether a later file took this link's place, so that the link must not
/// replace it.
fn superseded(sink: &Sink, link: &Link) -> bool {
    if !matches!(sink.options.overwrite, Overwrite::Replace) {
        return false;
    }
    if sink
        .written(&link.at)
        .is_some_and(|(seq, _)| seq > link.seq)
    {
        return true;
    }
    // The later file may have the name spelled differently.
    let Some(disk) = sink.disk() else {
        return false;
    };
    let on_disk = |path: &Path| disk.path(path).ok();
    let later = lock(&sink.written).superseding(link.seq, &link.at, link.spelled.name, on_disk);
    let Some((index, path)) = later else {
        return false;
    };
    let names: Vec<_> = path.iter().map(|name| name.to_string_lossy()).collect();
    sink.merged(index, &names.join("/"), Some(&link.at));
    true
}

/// What the sink remembers of a link that was made.
fn note(link: &Link, renamed: Option<PathBuf>, object: Object) -> Note<'_> {
    Note {
        index: link.index,
        seq: link.seq,
        key: link.spelled.key,
        path: &link.at,
        renamed,
        kept: Standing {
            object,
            resumed: false,
        },
        name: link.spelled.name,
    }
}

/// Whether an earlier run with this journal made the link and it is still there.
/// A failure to find out is left for making the link to run into.
fn finished_earlier(sink: &Sink, link: &Link, object: Object) -> bool {
    sink.finished_earlier(link.index, &link.name, &link.at, link.spelled, |_| object)
        .is_ok_and(|found| found.is_some())
}

fn hard_link(sink: &Sink, link: &Link, target: &Path) {
    let missing = || {
        let why = io::Error::new(
            io::ErrorKind::NotFound,
            "the hard link target was not extracted",
        );
        Error::io(IoOp::Create, &link.at, why)
    };
    let skip = matches!(sink.options.overwrite, Overwrite::Skip);
    let mut replacing = None;
    let result = (|| {
        // Under Skip, keeping what is there needs no target.
        if let Some(disk) = sink.disk()
            && skip
            && !disk.is_pending(&link.at)
            && fs::symlink_metadata(disk.path(&link.at)?).is_ok()
        {
            return Ok(Made::Skipped);
        }
        // Only to a file this job produced, so that an archive cannot give a
        // new name to a file that was already in the destination.
        let (_, target) = sink.written(target).ok_or_else(missing)?;
        let Some(disk) = sink.disk() else {
            return Ok(Made::Done(Linked {
                at: link.at.clone(),
                owned: true,
                replaced: false,
            }));
        };
        if !disk.is_plain_file(&target) {
            return Err(missing());
        }
        let target = disk.path(&target)?;
        let decide = sink.decider(&link.name, None, None, None);
        replacing = sink.replacing(&link.at, link.spelled);
        let made = disk.place_link(&link.at, skip, &decide, |at| fs::hard_link(&target, at))?;
        if let Made::Done(linked) = &made
            && let Some(journal) = disk.journal()
        {
            let (planned, at) = (disk.path(&link.at)?, disk.path(&linked.at)?);
            journal.hard_link(link.index, &planned, &at, &target, linked.owned);
        }
        Ok(made)
    })();
    match result {
        Ok(Made::Done(Linked { at, replaced, .. })) => {
            let renamed = (at != link.at).then(|| at.clone());
            sink.count(|report| report.hardlinks += 1);
            sink.made(link.index, &link.name, &at, renamed.is_some());
            if replaced && let Some(replacing) = replacing {
                sink.replaced(link.index, &link.name, replacing);
            }
            // A later hard link may name this one.
            sink.record_written(note(link, renamed, Object::Hardlink));
        }
        Ok(Made::Skipped) => sink.skip(link.index, &link.name),
        Err(error) => sink.record_failure(link.index, &link.name, error),
    }
}

fn symbolic_link(sink: &Sink, disk: &Disk, link: &Link, target: &OsStr) -> Result<Made<Linked>> {
    let skip = matches!(sink.options.overwrite, Overwrite::Skip);
    let parent = link.at.parent().unwrap_or(Path::new(""));
    if let Made::Skipped = disk.ensure_directory(parent, skip)? {
        return Ok(Made::Skipped);
    }
    // When the item at the top has another name, a target that leaves it and
    // names it again would reach whatever has the name it did not get.
    if disk.at(&link.at) != link.at {
        let inside = link.at.components().count().saturating_sub(2);
        let climbs = link.at.components().count() > 1
            && safety::split_link_target(target.as_encoded_bytes(), inside, Rules::NATIVE).is_err();
        if climbs {
            return Err(Error::UnsafeLink {
                reason: UnsafeReason::LinkOutsideDestination,
                target: target.to_string_lossy().into_owned(),
            });
        }
    }
    // Windows has two kinds of link and has to be told which.
    let directory =
        cfg!(windows) && resolve(&disk.root()?, &disk.at(&link.at), target).unwrap_or(false);
    let decide = sink.decider(&link.name, None, None, None);
    disk.place_link(&link.at, skip, &decide, |path| {
        platform::symlink(target, path, directory)
    })
}

/// Notes a symbolic link in the journal, if there is one.
fn record(disk: &Disk, link: &Link, linked: &Linked) {
    if let Some(journal) = disk.journal()
        && let (Ok(planned), Ok(actual)) = (disk.path(&link.at), disk.path(&linked.at))
    {
        journal.link(link.index, &planned, &actual, linked.owned);
    }
}

/// Removes every link that turns out not to stay inside, until those that
/// remain all do. Only now, with all of them in place, can that be known.
fn verify(sink: &Sink, disk: &Disk, mut made: Vec<(Linked, &Link, &OsStr)>) {
    if made.is_empty() {
        return;
    }
    // Links have been made, so the destination exists.
    let Ok(root) = disk.root() else {
        return;
    };
    loop {
        let mut removed = false;
        made.retain(|(linked, link, target)| {
            let at = disk.at(&linked.at);
            let Err(reason) = resolve(&root, &at, target) else {
                return true;
            };
            removed = true;
            if let Err(e) = platform::remove_link(&root.join(&at)) {
                let error = Error::io(IoOp::Remove, disk.shown(&linked.at), e);
                sink.record_failure(link.index, &link.name, error);
            } else if let Some(journal) = disk.journal()
                && let Ok(path) = disk.path(&linked.at)
            {
                journal.removed(&path);
            }
            sink.count(|report| report.symlinks -= 1);
            let error = Error::UnsafeLink {
                reason,
                target: target.to_string_lossy().into_owned(),
            };
            sink.record_failure(link.index, &link.name, error);
            false
        });
        if !removed {
            break;
        }
    }
    if cfg!(windows) {
        correct_kinds(sink, disk, &root, &made);
    }
    for (linked, link, _) in &made {
        let at = &linked.at;
        disk.finish_link(at, link.modified);
        // Again, with the time it now has.
        record(disk, link, linked);
        sink.made(link.index, &link.name, at, *at != link.at);
        if *at != link.at {
            sink.count(|report| report.renamed += 1);
        }
    }
}

/// A link to a link that did not exist yet was made as a file link. Now that
/// they all exist, remake those that lead to a directory.
fn correct_kinds(sink: &Sink, disk: &Disk, root: &Path, made: &[(Linked, &Link, &OsStr)]) {
    for (linked, link, target) in made {
        let at = disk.at(&linked.at);
        let path = root.join(&at);
        let Ok(true) = resolve(root, &at, target) else {
            continue;
        };
        // Following it fails, or finds no directory, if the kind is wrong.
        if fs::metadata(&path).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        let remade =
            platform::remove_link(&path).and_then(|()| platform::symlink(target, &path, true));
        if let Err(e) = remade {
            let error = Error::io(IoOp::Create, disk.shown(&linked.at), e);
            sink.record_failure(link.index, &link.name, error);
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
