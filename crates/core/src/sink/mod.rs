//! The extraction sink: the only route from archive data to the disk, and the
//! security boundary.
//!
//! A backend [`claim`](Sink::claim)s every entry in archive order, then
//! [`open`](Sink::open)s the ticket and writes into the [`EntryWriter`]. The
//! front end calls [`finish`](Sink::finish), which makes the links and applies
//! directory metadata. `docs/architecture.md` has the rules in full.

mod disk;
mod links;
mod order;
mod pipeline;
mod platform;
mod writer;

use std::collections::HashMap;
use std::ffi::OsString;
use std::hash::{BuildHasher, RandomState};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use crate::archive::Archive;
use crate::entry::{Entry, EntryKind};
use crate::error::{Error, Limit, Result, UnsafeReason};
use crate::job::{CancelToken, JobContext, MemoryBudget, Progress};
use crate::safety::{self, Rules};
use crate::util::lock;

use disk::Disk;
use links::Link;
use order::{Names, Order, Turn};
pub use pipeline::Pipeline;
pub use writer::EntryWriter;

/// Most failures kept with their details; the rest are only counted.
const MAX_FAILURES: usize = 10_000;

/// What to do when something is already at an entry's path.
///
/// It applies the same way to things that were there before and to two entries
/// of one archive, in archive order. A directory is never replaced or removed,
/// and an entry for a directory that already exists merges with it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Overwrite {
    /// Report the entry as failed and keep what is there.
    #[default]
    Fail,
    /// Keep what is there, without reporting an error.
    Skip,
    /// Replace it. A later entry of the archive wins over an earlier one.
    Replace,
    /// Keep it and write the entry as `name (2).ext`.
    Rename,
}

/// Bounds on what an extraction may produce, measured on actual output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Most bytes of output in total.
    pub max_total_bytes: Option<u64>,
    /// Most entries.
    pub max_entries: Option<u64>,
    /// Most output bytes per byte of archive.
    pub max_ratio: Option<u32>,
    /// The ratio is not checked until the output is larger than this, so that
    /// small and very repetitive archives are not refused.
    pub ratio_grace_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_total_bytes: Some(1 << 40),
            max_entries: Some(10_000_000),
            // Above anything deflate can reach (about 1032), so it cannot
            // refuse an honest ZIP or gzip file.
            max_ratio: Some(2000),
            ratio_grace_bytes: 1 << 30,
        }
    }
}

impl Limits {
    /// No bounds at all.
    pub fn unlimited() -> Self {
        Self {
            max_total_bytes: None,
            max_entries: None,
            max_ratio: None,
            ratio_grace_bytes: 0,
        }
    }
}

/// How a [`Sink`] behaves.
#[derive(Clone, Debug, Default)]
pub struct SinkOptions {
    /// What to do about existing files.
    pub overwrite: Overwrite,
    /// Bounds on the output.
    pub limits: Limits,
    /// Size of the archive in bytes, for the ratio limit. 0 if there is no
    /// archive, which makes every byte count as expansion.
    pub input_size: u64,
    /// The file whose download mark is copied to everything extracted.
    pub mark_from: Option<PathBuf>,
}

impl SinkOptions {
    /// Options with `input_size` and `mark_from` taken from the archive.
    pub fn for_archive(archive: &dyn Archive) -> Self {
        Self {
            input_size: archive.input_size(),
            mark_from: Some(archive.path().to_owned()),
            ..Self::default()
        }
    }
}

/// One entry that did not work.
#[derive(Clone, Debug)]
pub struct Failure {
    /// [`Entry::index`] of the entry.
    pub index: u64,
    /// Its path as the archive names it.
    pub path: String,
    /// What went wrong.
    pub error: Error,
}

/// What an extraction or test did.
#[derive(Clone, Debug, Default)]
pub struct Report {
    /// Files written, or verified when testing.
    pub files: u64,
    /// Directory entries handled.
    pub directories: u64,
    /// Symbolic links made.
    pub symlinks: u64,
    /// Hard links made.
    pub hardlinks: u64,
    /// Entries left alone because of [`Overwrite::Skip`], or because a later
    /// entry took their place.
    pub skipped: u64,
    /// Entries written under another name because of [`Overwrite::Rename`].
    pub renamed: u64,
    /// Bytes of file data produced.
    pub bytes: u64,
    /// Number of entries that failed.
    pub failed: u64,
    /// The first failures, with their details.
    pub failures: Vec<Failure>,
}

impl Report {
    /// Whether every entry worked. A job can still have failed as a whole.
    pub fn is_clean(&self) -> bool {
        self.failed == 0
    }
}

/// An entry that has passed the path checks and has its place in the order.
///
/// Dropping it without opening it releases that place.
pub struct Ticket {
    item: Item,
    turn: Turn,
    must_wait: bool,
}

struct Item {
    index: u64,
    name: String,
    action: Action,
    modified: Option<SystemTime>,
    mode: Option<u32>,
}

/// Paths here are relative to the destination and already checked.
enum Action {
    File(PathBuf),
    Directory(PathBuf),
    Symlink { at: PathBuf, target: OsString },
    Hardlink { at: PathBuf, target: PathBuf },
}

#[derive(Default)]
struct Deferred {
    links: Vec<Link>,
    directories: HashMap<PathBuf, DirectoryEntry>,
}

struct DirectoryEntry {
    index: u64,
    name: String,
    modified: Option<SystemTime>,
    mode: Option<u32>,
}

/// Which paths this job has produced, for hard links and superseded links.
/// Hashes only, so that memory does not grow with path lengths.
#[derive(Default)]
struct Written {
    hasher: RandomState,
    by_path: HashMap<u64, u64>,
    renamed: HashMap<PathBuf, PathBuf>,
}

/// Writes entries under a destination directory, or only checks them.
pub struct Sink {
    /// `None` when testing.
    disk: Option<Disk>,
    overwrite: Overwrite,
    limits: Limits,
    input_size: u64,
    threads: usize,
    memory: MemoryBudget,
    cancel: CancelToken,
    progress: Arc<Progress>,
    order: Arc<Order>,
    names: Mutex<Names>,
    stopped: AtomicBool,
    stop_reason: Mutex<Option<Error>>,
    entries: AtomicU64,
    bytes: AtomicU64,
    report: Mutex<Report>,
    deferred: Mutex<Deferred>,
    written: Mutex<Written>,
}

impl Sink {
    /// A sink that writes under `destination`, creating it if needed.
    pub fn extract(destination: &Path, options: SinkOptions, job: &JobContext) -> Result<Self> {
        let disk = Disk::new(destination, options.overwrite, options.mark_from.as_deref())?;
        Ok(Self::new(Some(disk), options, job))
    }

    /// A sink that writes nothing. It applies the same path checks and limits.
    pub fn test(options: SinkOptions, job: &JobContext) -> Self {
        Self::new(None, options, job)
    }

    fn new(disk: Option<Disk>, options: SinkOptions, job: &JobContext) -> Self {
        Self {
            disk,
            overwrite: options.overwrite,
            limits: options.limits,
            input_size: options.input_size,
            threads: job.threads(),
            memory: job.memory().clone(),
            cancel: job.cancel_token().clone(),
            progress: job.progress().clone(),
            order: Arc::default(),
            names: Mutex::default(),
            stopped: AtomicBool::new(false),
            stop_reason: Mutex::default(),
            entries: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            report: Mutex::default(),
            deferred: Mutex::default(),
            written: Mutex::default(),
        }
    }

    /// Whether nothing will be written.
    pub fn is_test(&self) -> bool {
        self.disk.is_none()
    }

    /// The error that stops the whole job, if there is one: cancellation, a
    /// limit, or a full disk. Every later call returns it.
    pub fn check(&self) -> Result<()> {
        if self.cancel.is_cancelled() {
            self.stop(Error::Cancelled);
        }
        if !self.stopped.load(Ordering::Acquire) {
            return Ok(());
        }
        Err(lock(&self.stop_reason).clone().unwrap_or(Error::Cancelled))
    }

    /// Stops the job. The first reason is kept.
    fn stop(&self, reason: Error) -> Error {
        let mut stop_reason = lock(&self.stop_reason);
        let kept = stop_reason.get_or_insert(reason).clone();
        self.stopped.store(true, Ordering::Release);
        kept
    }

    fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire) || self.cancel.is_cancelled()
    }

    /// Checks an entry and reserves its place. Call it in archive order, for
    /// every entry that is to be extracted.
    ///
    /// Returns `None` if there is nothing to do: the entry was refused (and is
    /// recorded in the report) or names the destination itself. A backend
    /// reading a stream then skips the entry's data. An error means the whole
    /// job has to stop.
    pub fn claim(&self, entry: &Entry) -> Result<Option<Ticket>> {
        self.check()?;
        let entries = self.entries.fetch_add(1, Ordering::Relaxed) + 1;
        if self.limits.max_entries.is_some_and(|max| entries > max) {
            return Err(self.stop(Error::LimitExceeded(Limit::Entries)));
        }
        let (action, keys, is_directory) = match plan(entry) {
            Ok(Some(planned)) => planned,
            Ok(None) => {
                self.entry_done();
                return Ok(None);
            }
            Err(error) => {
                self.record_failure(entry.index, entry.path.as_str(), error);
                self.entry_done();
                return Ok(None);
            }
        };
        // Both under one lock, so that the two orders agree.
        let mut names = lock(&self.names);
        let must_wait = names.claim(&keys, is_directory);
        let turn = self.order.issue();
        drop(names);
        Ok(Some(Ticket {
            item: Item {
                index: entry.index,
                name: entry.path.as_str().to_owned(),
                action,
                modified: entry.modified,
                mode: entry.unix_mode,
            },
            turn,
            must_wait,
        }))
    }

    /// Starts an entry on the calling thread. What is written to the returned
    /// writer goes straight to the file.
    ///
    /// Threads must open tickets in the order they were claimed, and finish one
    /// entry before opening the next: see [`crate::schedule::run_ordered`]. An
    /// error means the whole job has to stop; a problem with just this entry
    /// gives a writer that discards.
    pub fn open(&self, ticket: Ticket) -> Result<EntryWriter<'_>> {
        self.wait_for_turn(&ticket)?;
        Ok(EntryWriter::start(self, ticket))
    }

    fn wait_for_turn(&self, ticket: &Ticket) -> Result<()> {
        self.check()?;
        if ticket.must_wait && !ticket.turn.wait_for_earlier(|| self.is_stopped()) {
            self.check()?;
        }
        Ok(())
    }

    /// Counts output before it is written, and enforces the limits.
    fn account(&self, bytes: u64) -> Result<()> {
        let total = self
            .bytes
            .fetch_add(bytes, Ordering::Relaxed)
            .saturating_add(bytes);
        let limits = &self.limits;
        if limits.max_total_bytes.is_some_and(|max| total > max) {
            return Err(self.stop(Error::LimitExceeded(Limit::TotalBytes)));
        }
        if let Some(ratio) = limits.max_ratio
            && total > limits.ratio_grace_bytes
            && total > self.input_size.max(1).saturating_mul(u64::from(ratio))
        {
            return Err(self.stop(Error::LimitExceeded(Limit::CompressionRatio)));
        }
        self.progress
            .output_done
            .fetch_add(bytes, Ordering::Relaxed);
        Ok(())
    }

    fn record_failure(&self, index: u64, path: &str, error: Error) {
        let mut report = lock(&self.report);
        report.failed += 1;
        if report.failures.len() < MAX_FAILURES {
            report.failures.push(Failure {
                index,
                path: path.to_owned(),
                error,
            });
        }
    }

    fn count(&self, add: impl FnOnce(&mut Report)) {
        add(&mut lock(&self.report));
    }

    fn entry_done(&self) {
        self.progress.entries_done.fetch_add(1, Ordering::Relaxed);
    }

    fn record_written(&self, path: &Path, seq: u64, renamed: Option<PathBuf>) {
        if renamed.is_some() {
            self.count(|report| report.renamed += 1);
        }
        let mut written = lock(&self.written);
        let hash = written.hasher.hash_one(path);
        written.by_path.insert(hash, seq);
        match renamed {
            Some(renamed) => written.renamed.insert(path.to_owned(), renamed),
            None => written.renamed.remove(path),
        };
    }

    /// Where the job put `path`, if it produced it, and by which turn.
    fn written(&self, path: &Path) -> Option<(u64, PathBuf)> {
        let written = lock(&self.written);
        let seq = *written.by_path.get(&written.hasher.hash_one(path))?;
        let at = written
            .renamed
            .get(path)
            .map_or_else(|| path.to_owned(), Clone::clone);
        Some((seq, at))
    }

    /// Makes the links, applies directory metadata and returns what happened.
    ///
    /// Call it after the backend returns, whether or not it succeeded. If the
    /// job was stopped, no links are made.
    pub fn finish(self) -> Report {
        if self.check().is_ok() {
            let deferred = std::mem::take(&mut *lock(&self.deferred));
            links::make(&self, deferred.links);
            self.finish_directories(deferred.directories);
        }
        let mut report = std::mem::take(&mut *lock(&self.report));
        report.bytes = self.bytes.load(Ordering::Relaxed);
        report.failures.sort_by_key(|failure| failure.index);
        report
    }

    /// Times and modes go on last: writing into a directory changes its time,
    /// and its mode may forbid writing.
    fn finish_directories(&self, mut entries: HashMap<PathBuf, DirectoryEntry>) {
        let Some(disk) = &self.disk else {
            return;
        };
        let created: std::collections::HashSet<PathBuf> =
            disk.take_created_directories().into_iter().collect();
        let mut paths: Vec<&PathBuf> = created.iter().chain(entries.keys()).collect();
        // Deepest first.
        paths.sort_by_key(|path| (std::cmp::Reverse(path.components().count()), *path));
        paths.dedup();
        let paths: Vec<PathBuf> = paths.into_iter().cloned().collect();

        for relative in paths {
            let path = disk.path(&relative);
            let is_new = created.contains(&relative);
            let entry = entries.remove(&relative);
            let result = (|| {
                if is_new && let Some(mark) = disk.mark() {
                    mark.apply(&path)?;
                }
                let Some(entry) = &entry else {
                    return Ok(());
                };
                if let Some(modified) = entry.modified
                    && let Ok(directory) = platform::open_directory(&path)
                {
                    // Best effort, as for files.
                    let _ = directory.set_times(std::fs::FileTimes::new().set_modified(modified));
                }
                // Only for directories this job made: the mode of one that was
                // already there is the user's.
                if is_new && let Some(mode) = entry.mode {
                    platform::set_directory_mode(&path, mode)?;
                }
                std::io::Result::Ok(())
            })();
            if let Err(e) = result {
                let (index, name) = entry.map_or_else(
                    || (u64::MAX, relative.display().to_string()),
                    |entry| (entry.index, entry.name),
                );
                let context = format!("setting metadata of {}", relative.display());
                self.record_failure(index, &name, Error::io(context, e));
            }
        }
    }
}

/// An action, the fold key of each component, and whether it is a directory.
type Planned = (Action, Vec<String>, bool);

/// Applies the path rules. `Ok(None)` is an entry for the destination itself.
fn plan(entry: &Entry) -> Result<Option<Planned>> {
    if let EntryKind::Other(what) = &entry.kind {
        return Err(Error::unsupported(*what));
    }
    let rules = Rules::NATIVE;
    let path = entry.path.output_bytes();
    let components = safety::split_path(&path, rules).map_err(Error::Unsafe)?;
    let is_directory = entry.kind == EntryKind::Directory;
    if components.is_empty() {
        return if is_directory {
            Ok(None)
        } else {
            Err(Error::Unsafe(UnsafeReason::EmptyName))
        };
    }
    let join = |components: &[&[u8]]| -> PathBuf {
        components.iter().map(|c| safety::os_name(c)).collect()
    };
    let at = join(&components);
    let keys = components.iter().map(|c| safety::fold_key(c)).collect();
    let action = match &entry.kind {
        EntryKind::File => Action::File(at),
        EntryKind::Directory => Action::Directory(at),
        EntryKind::Symlink(target) => {
            let target = target.output_bytes();
            safety::split_link_target(&target, components.len() - 1, rules)
                .map_err(Error::Unsafe)?;
            Action::Symlink {
                at,
                target: safety::os_name(&target),
            }
        }
        EntryKind::Hardlink(target) => {
            let target = target.output_bytes();
            let target = safety::split_path(&target, rules).map_err(|reason| {
                Error::Unsafe(match reason {
                    UnsafeReason::AbsolutePath => UnsafeReason::AbsoluteLinkTarget,
                    UnsafeReason::ParentComponent => UnsafeReason::LinkOutsideDestination,
                    other => other,
                })
            })?;
            if target.is_empty() {
                return Err(Error::Unsafe(UnsafeReason::EmptyName));
            }
            Action::Hardlink {
                at,
                target: join(&target),
            }
        }
        EntryKind::Other(what) => return Err(Error::unsupported(*what)),
    };
    Ok(Some((action, keys, is_directory)))
}
