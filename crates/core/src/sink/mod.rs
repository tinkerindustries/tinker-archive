//! The extraction sink: the only route from archive data to the disk, and the
//! security boundary.
//!
//! A backend [`claim`](Sink::claim)s every selected entry in archive order, then
//! [`open`](Sink::open)s the ticket and writes into the [`EntryWriter`].
//! [`finish`](Sink::finish) makes the links, applies directory metadata and
//! returns what happened. `docs/architecture.md` has the rules in full.

mod disk;
mod links;
mod options;
mod order;
mod pipeline;
mod plan;
mod platform;
mod writer;

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::hash::{BuildHasher, RandomState};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use crate::archive::Outcome;
use crate::entry::{Entry, EntryKind};
use crate::error::{Error, IoOp, Limit, Result};
use crate::job::{CancelToken, JobContext, MemoryBudget, Progress};
use crate::util::lock;

use disk::{Disk, Nest};
use links::Link;
use options::MAX_FAILURES;
use order::{Names, Order, Turn};
use plan::Action;

#[cfg(test)]
pub(crate) use disk::FAIL_MOVES;
pub use options::{
    Conflict, ConflictResolver, EntryEvent, EntryStatus, Failure, Limits, Observer, Overwrite,
    Report, Resolution, SinkOptions, TopLevel,
};
pub use pipeline::Pipeline;
pub(crate) use plan::{Plan, plan, refusal, same_name_key};
pub(crate) use platform::free_space;
pub use writer::EntryWriter;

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
    size: Option<u64>,
    modified: Option<SystemTime>,
    mode: Option<u32>,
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

/// The names at the top of what is extracted.
#[derive(Default)]
struct Tops {
    first: Option<Top>,
    several: bool,
}

struct Top {
    key: Vec<u8>,
    name: OsString,
    is_directory: bool,
}

/// Where the data goes.
enum Output {
    Disk(Box<Disk>),
    /// Nowhere: the entries are only checked.
    Test,
    /// All files, one after another, to one writer.
    Stream(Mutex<Box<dyn Write + Send>>),
}

/// Takes the entries of one archive.
pub struct Sink {
    output: Output,
    options: SinkOptions,
    threads: usize,
    memory: MemoryBudget,
    cancel: CancelToken,
    progress: Arc<Progress>,
    order: Arc<Order>,
    names: Mutex<Names>,
    stopped: AtomicBool,
    stop_reason: Mutex<Option<Error>>,
    entries: AtomicU64,
    /// The sizes the claimed entries say they have.
    declared: AtomicU64,
    /// Bytes decoded and written nowhere.
    discarded: AtomicU64,
    bytes: AtomicU64,
    report: Mutex<Report>,
    deferred: Mutex<Deferred>,
    written: Mutex<Written>,
    tops: Mutex<Tops>,
    /// The folder to move into if a second top-level name turns up.
    late_folder: Mutex<Option<OsString>>,
    restart: AtomicBool,
    /// Writers dropped unfinished. Failures of their own only if the job as a
    /// whole does not explain them.
    abandoned: Mutex<Vec<Failure>>,
    /// Held while asking about a conflict.
    asking: Mutex<()>,
}

impl Sink {
    /// A sink that writes under `destination`, which is created when there is
    /// something to put in it.
    pub fn extract(destination: &Path, options: SinkOptions, job: &JobContext) -> Result<Self> {
        let disk = Disk::new(
            destination,
            options.mark_from.as_deref(),
            &options.protected,
        )?;
        Ok(Self::new(Output::Disk(Box::new(disk)), options, job))
    }

    /// A sink that writes nothing. The entries' data is decoded and counted
    /// against the limits; unsafe names are counted, not failed.
    pub fn test(options: SinkOptions, job: &JobContext) -> Self {
        Self::new(Output::Test, options, job)
    }

    /// A sink that writes the contents of the files to `output`, in archive
    /// order with nothing in between, and ignores folders and links.
    pub fn stream(output: Box<dyn Write + Send>, options: SinkOptions, job: &JobContext) -> Self {
        Self::new(Output::Stream(Mutex::new(output)), options, job)
    }

    fn new(output: Output, options: SinkOptions, job: &JobContext) -> Self {
        Self {
            output,
            options,
            threads: job.threads(),
            memory: job.memory().clone(),
            cancel: job.cancel_token().clone(),
            progress: job.progress().clone(),
            order: Arc::default(),
            names: Mutex::default(),
            stopped: AtomicBool::new(false),
            stop_reason: Mutex::default(),
            entries: AtomicU64::new(0),
            declared: AtomicU64::new(0),
            discarded: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            report: Mutex::default(),
            deferred: Mutex::default(),
            written: Mutex::default(),
            tops: Mutex::default(),
            late_folder: Mutex::default(),
            restart: AtomicBool::new(false),
            abandoned: Mutex::default(),
            asking: Mutex::default(),
        }
    }

    /// Start in the destination, and move into `folder` inside it if a second
    /// top-level name appears. Only for a backend that claims, writes and
    /// finishes one entry at a time.
    pub(crate) fn place_late(&self, folder: OsString) {
        *lock(&self.late_folder) = Some(folder);
        if let Some(disk) = self.disk() {
            disk.record_files();
        }
    }

    /// The move into the folder failed, and what had been written was removed:
    /// extract again, straight into the folder.
    pub(crate) fn restart_requested(&self) -> bool {
        self.restart.load(Ordering::Relaxed)
    }

    /// Whether a file in the way is put to the user. A backend that hands
    /// several entries to one worker should then hand them out one at a time,
    /// so that a question holds up only its own entry.
    pub(crate) fn asks(&self) -> bool {
        matches!(self.options.overwrite, Overwrite::Ask(_))
    }

    /// Whether this entry is left out as macOS metadata. A backend need not
    /// count its bytes as output to come.
    pub(crate) fn leaves_out(&self, entry: &Entry) -> bool {
        !self.is_test() && self.options.leaves_out(entry)
    }

    /// Whether nothing will be written.
    pub fn is_test(&self) -> bool {
        matches!(self.output, Output::Test)
    }

    fn disk(&self) -> Option<&Disk> {
        match &self.output {
            Output::Disk(disk) => Some(disk),
            _ => None,
        }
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

    /// Whether entries already handed to writer threads are to be left out.
    /// They were decoded before anything went wrong, so a limit does not take
    /// them back; cancelling and a full disk do.
    fn drops_queued_work(&self) -> bool {
        self.cancel.is_cancelled()
            || self.stopped.load(Ordering::Acquire)
                && matches!(
                    *lock(&self.stop_reason),
                    Some(Error::Cancelled | Error::NoSpace)
                )
    }

    /// Checks an entry and reserves its place. Call it in archive order, for
    /// every entry that is to be extracted.
    ///
    /// Returns `None` if there is nothing to do: the entry was refused (and is
    /// recorded), left out, or names the destination itself. A backend reading a
    /// stream then skips the entry's data. An error means the whole job has to
    /// stop.
    pub fn claim(&self, entry: &Entry) -> Result<Option<Ticket>> {
        self.pass_over()?;
        if self.leaves_out(entry) {
            if entry.kind != EntryKind::Directory {
                self.count(|report| report.metadata_skipped += 1);
            }
            self.entry_done();
            return Ok(None);
        }
        let (action, keys, is_directory) = match plan(entry, self.options.strip_components) {
            Plan::Go(planned) => {
                if matches!(self.output, Output::Disk(_)) {
                    self.note_top(&planned.components, planned.is_directory)?;
                }
                (planned.action, planned.keys, planned.is_directory)
            }
            Plan::Root => {
                self.entry_done();
                return Ok(None);
            }
            Plan::LeftOut => {
                self.count(|report| report.left_out += 1);
                self.entry_done();
                return Ok(None);
            }
            Plan::Refused(error) => {
                let unsafe_name = matches!(error, Error::Unsafe(_) | Error::UnsafeLink { .. });
                // Writing nothing under that name, testing and streaming still
                // decode the data.
                if unsafe_name && !matches!(self.output, Output::Disk(_)) {
                    self.count(|report| report.unsafe_entries += 1);
                    if entry.kind == EntryKind::File {
                        (Action::File(PathBuf::new()), Vec::new(), false)
                    } else {
                        self.entry_done();
                        return Ok(None);
                    }
                } else {
                    self.record_failure(entry.index, entry.path.as_str(), error);
                    self.entry_done();
                    return Ok(None);
                }
            }
        };
        self.check_declared(entry)?;
        // Both under one lock, so that the two orders agree.
        let mut names = lock(&self.names);
        // A stream has one destination, so everything is written in turn.
        let must_wait =
            names.claim(&keys, is_directory) || matches!(self.output, Output::Stream(_));
        let turn = self.order.issue();
        drop(names);
        Ok(Some(Ticket {
            item: Item {
                index: entry.index,
                name: entry.path.as_str().to_owned(),
                action,
                size: entry.size,
                modified: entry.modified,
                mode: entry.unix_mode,
            },
            turn,
            must_wait,
        }))
    }

    /// Stops before writing what the entry itself says is over a limit. The
    /// limits are enforced on real output as well, in [`account`](Self::account).
    fn check_declared(&self, entry: &Entry) -> Result<()> {
        let size = match entry.size {
            Some(size) if entry.kind == EntryKind::File => size,
            _ => return Ok(()),
        };
        let total = self
            .declared
            .fetch_add(size, Ordering::Relaxed)
            .saturating_add(size);
        // The ratio needs the size of the input to compare with.
        check_size(
            &self.options.limits,
            total,
            u64::MAX,
            self.options.input_size,
        )
        .map_err(|error| self.stop(error))
    }

    /// Counts an entry that is not claimed, because the selection leaves it
    /// out, so that the entry limit sees every entry of the archive.
    pub fn pass_over(&self) -> Result<()> {
        self.check()?;
        let count = self.entries.fetch_add(1, Ordering::Relaxed) + 1;
        match self.options.limits.max_entries {
            Some(max) if count > max => {
                Err(self.stop(Error::LimitExceeded(Limit::Entries { max })))
            }
            _ => Ok(()),
        }
    }

    /// Counts data that is decoded only to get past it: an entry of a solid
    /// block or compressed stream that is not selected or not written. The size
    /// and ratio limits cover it like any other output.
    ///
    /// Call it before decoding, when the size is known.
    pub fn discard(&self, bytes: u64) -> Result<()> {
        self.check()?;
        let before = self
            .discarded
            .fetch_add(bytes, Ordering::Relaxed)
            .saturating_add(self.bytes.load(Ordering::Relaxed));
        let limits = &self.options.limits;
        match self.options.input_size {
            Some(size) => check_size(limits, before.saturating_add(bytes), size, Some(size)),
            // Of a stream only what has been decoded can be compared.
            None => {
                let read = self.progress.input_done.load(Ordering::Relaxed);
                check_size(limits, before, read, None)
            }
        }
        .map_err(|error| self.stop(error))
    }

    /// Keeps track of the top-level names, moving into the archive's own folder
    /// when a second one appears.
    fn note_top(&self, components: &[OsString], is_directory: bool) -> Result<()> {
        let Some(name) = components.first() else {
            return Ok(());
        };
        let key = same_name_key(name);
        let is_directory = is_directory || components.len() > 1;
        let mut tops = lock(&self.tops);
        match &mut tops.first {
            None => {
                tops.first = Some(Top {
                    key,
                    name: name.clone(),
                    is_directory,
                });
                return Ok(());
            }
            Some(first) if first.key == key => {
                first.is_directory |= is_directory;
                return Ok(());
            }
            Some(_) => {}
        }
        tops.several = true;
        let Some(folder) = lock(&self.late_folder).take() else {
            return Ok(());
        };
        let Some(first) = &tops.first else {
            return Ok(());
        };
        let top = first.name.clone();
        let same = first.key == same_name_key(&folder);
        drop(tops);
        self.move_into(&top, &folder, same)
    }

    fn move_into(&self, top: &std::ffi::OsStr, folder: &std::ffi::OsStr, same: bool) -> Result<()> {
        // Every earlier entry must be written and closed.
        let turn = self.order.issue();
        if !turn.wait_for_earlier(|| self.is_stopped()) {
            self.check()?;
        }
        let Some(disk) = self.disk() else {
            return Ok(());
        };
        match disk.nest(top, folder, same, &self.cancel) {
            Nest::Done => Ok(()),
            Nest::Restart => {
                self.restart.store(true, Ordering::Relaxed);
                Err(self.stop(Error::Cancelled))
            }
            Nest::Failed(error) => Err(self.stop(error)),
        }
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

    /// Fails a claimed entry that cannot be decoded at all, because of its
    /// method or for want of a password, without touching the destination.
    pub fn reject(&self, ticket: Ticket, error: Error) {
        // A stopped job reports its own reason, not one per entry.
        if !self.is_stopped() {
            self.record_failure(ticket.item.index, &ticket.item.name, error);
        }
        self.entry_done();
    }

    /// Whether creating the entry's file would stop to ask somebody about what
    /// is there. A backend that holds something other jobs need while it
    /// decodes opens such an entry with [`open`](Self::open), which asks on the
    /// calling thread before returning, not with [`Pipeline::open`], whose
    /// writer thread would ask while the backend is decoding.
    #[cfg_attr(not(feature = "rar"), allow(dead_code))]
    pub(crate) fn asks_about(&self, ticket: &Ticket) -> Result<bool> {
        if !matches!(self.options.overwrite, Overwrite::Ask(_)) {
            return Ok(false);
        }
        // What is there is settled once earlier entries are done.
        self.wait_for_turn(ticket)?;
        Ok(match (self.disk(), &ticket.item.action) {
            (Some(disk), Action::File(path)) => disk.is_taken(path),
            _ => false,
        })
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
            .saturating_add(bytes)
            .saturating_add(self.discarded.load(Ordering::Relaxed));
        let read = self.progress.input_done.load(Ordering::Relaxed);
        check_size(&self.options.limits, total, read, self.options.input_size)
            .map_err(|error| self.stop(error))?;
        self.progress
            .output_done
            .fetch_add(bytes, Ordering::Relaxed);
        Ok(())
    }

    fn record_failure(&self, index: u64, path: &str, error: Error) {
        // Cancelling ends the job. It is not this entry that failed.
        if matches!(error, Error::Cancelled) {
            return;
        }
        self.notify(index, path, EntryStatus::Failed(&error));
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

    fn skip(&self, index: u64, path: &str) {
        self.count(|report| report.skipped += 1);
        self.notify(index, path, EntryStatus::Skipped);
    }

    /// Reports an entry that was made at `output`, renamed or not.
    fn made(&self, index: u64, path: &str, output: &Path, renamed: bool) {
        let Some(observer) = &self.options.observer else {
            return;
        };
        if !renamed && !observer.wants_all() {
            return;
        }
        // Relative to the destination, which a late move changes.
        let written = self.disk().is_some().then_some(output);
        let status = match written {
            Some(output) if renamed => EntryStatus::Renamed { output },
            _ => EntryStatus::Done { output: written },
        };
        self.notify(index, path, status);
    }

    fn notify(&self, index: u64, path: &str, status: EntryStatus<'_>) {
        if let Some(observer) = &self.options.observer {
            observer.entry(&EntryEvent {
                index,
                path,
                status,
            });
        }
    }

    fn count(&self, add: impl FnOnce(&mut Report)) {
        add(&mut lock(&self.report));
    }

    /// Counts a file that was kept, or that passed a test.
    fn count_file(&self, bytes: u64) {
        self.count(|report| {
            report.files += 1;
            report.bytes = report.bytes.saturating_add(bytes);
        });
    }

    fn entry_done(&self) {
        self.progress.entries_done.fetch_add(1, Ordering::Relaxed);
    }

    fn record_written(&self, path: &Path, seq: u64, renamed: Option<PathBuf>) {
        if let Some(renamed) = &renamed {
            self.count(|report| report.renamed += 1);
            // A renamed item that is alone at the top is what the user opens.
            let mut tops = lock(&self.tops);
            if !tops.several
                && path.components().count() == 1
                && let Some(top) = &mut tops.first
            {
                top.name = renamed.as_os_str().to_owned();
            }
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

    /// Makes the links, applies directory metadata and returns what happened,
    /// given how the backend's extraction ended.
    ///
    /// Links are not made if the job was cancelled or stopped by a limit.
    pub fn finish(self, extraction: Result<()>) -> Outcome {
        let error = extraction.and_then(|()| self.check()).err();
        if self.check().is_ok() {
            let deferred = std::mem::take(&mut *lock(&self.deferred));
            links::make(&self, deferred.links);
            self.finish_directories(deferred.directories);
        }
        if error.is_none() {
            let abandoned = std::mem::take(&mut *lock(&self.abandoned));
            for failure in abandoned {
                self.record_failure(failure.index, &failure.path, failure.error);
            }
        }
        if let Output::Stream(output) = &self.output
            && error.is_none()
            && let Err(e) = lock(output).flush()
        {
            self.stop(Error::io(IoOp::Write, "the output", e));
        }
        let error = error.or_else(|| self.check().err());
        let mut report = std::mem::take(&mut *lock(&self.report));
        report.failures.sort_by_key(|failure| failure.index);
        report.destination = self.disk().map(Disk::destination);
        let tops = lock(&self.tops);
        report.top_level = tops
            .first
            .as_ref()
            .filter(|_| !tops.several)
            .map(|top| TopLevel {
                name: top.name.clone(),
                is_directory: top.is_directory,
            });
        Outcome { report, error }
    }

    /// Times and modes go on last: writing into a directory changes its time,
    /// and its mode may forbid writing.
    fn finish_directories(&self, mut entries: HashMap<PathBuf, DirectoryEntry>) {
        let Some(disk) = self.disk() else {
            return;
        };
        let created: HashSet<PathBuf> = disk.take_created_directories().into_iter().collect();
        let mut paths: Vec<PathBuf> = created.iter().chain(entries.keys()).cloned().collect();
        // Deepest first. The destination itself, the empty path, is last.
        paths.sort_by(|a, b| {
            let depth = |p: &PathBuf| p.components().count();
            depth(b).cmp(&depth(a)).then_with(|| a.cmp(b))
        });
        paths.dedup();

        for relative in paths {
            let is_new = created.contains(&relative);
            let entry = entries.remove(&relative);
            let result = disk.finish_directory(
                &relative,
                is_new,
                entry.as_ref().and_then(|e| e.modified),
                entry.as_ref().and_then(|e| e.mode),
            );
            if let Err(error) = result {
                let (index, name) = entry.map_or_else(
                    || (u64::MAX, relative.display().to_string()),
                    |entry| (entry.index, entry.name),
                );
                self.record_failure(index, &name, error);
            }
        }
    }
}

/// The size and ratio limits, for `output` bytes made from `read` bytes of an
/// input of `input_size`.
pub(crate) fn check_size(
    limits: &Limits,
    output: u64,
    read: u64,
    input_size: Option<u64>,
) -> Result<()> {
    if let Some(max) = limits.max_total_bytes
        && output > max
    {
        return Err(Error::LimitExceeded(Limit::TotalBytes { max }));
    }
    // Reading some part twice must not earn a larger allowance.
    let read = input_size.map_or(read, |size| read.min(size)).max(1);
    if let Some(max) = limits.max_ratio
        && output > limits.ratio_grace_bytes
        && output > read.saturating_mul(max)
    {
        return Err(Error::LimitExceeded(Limit::Ratio { max }));
    }
    Ok(())
}
