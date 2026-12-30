//! The extraction sink: the only route from archive data to the disk, and the
//! security boundary.
//!
//! A backend [`claim`](Sink::claim)s every selected entry in archive order, then
//! [`open`](Sink::open)s the ticket and writes into the [`EntryWriter`].
//! [`finish`](Sink::finish) makes the links, applies directory metadata and
//! returns what happened. `docs/architecture.md` has the rules in full.

mod disk;
mod gate;
mod identity;
mod journal;
mod links;
mod options;
mod order;
mod pipeline;
mod plan;
mod platform;
mod writer;
mod written;

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::hash::{BuildHasher, RandomState};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use crate::archive::{Archive, Outcome};
use crate::entry::{Entry, EntryKind};
use crate::error::{Error, IoOp, Limit, Result};
use crate::job::{CancelToken, JobContext, MemoryBudget, Progress};
use crate::placement::{Noted, TopItems};
use crate::pool::Seat;
use crate::util::lock;

use disk::{Disk, Nest};
use gate::Gate;
use journal::Writing;
use links::Link;
use options::MAX_FAILURES;
use order::{Names, Order, Turn};
use plan::Action;
use written::{Name, Note, Object, Replaced, Standing, Written};

#[cfg(test)]
pub(crate) use disk::FAIL_MOVES;
pub use journal::{Discarded, Journal, Kept, KeptReason};
pub(crate) use journal::{LateFolder, Placed, Source};
pub use options::{
    Conflict, ConflictResolver, EntryEvent, EntryStatus, Failure, Limits, Merged, Observer,
    Overwrite, Report, Resolution, SinkOptions, TopLevel,
};
pub use pipeline::Pipeline;
pub(crate) use plan::{Plan, plan_entry, refusal, same_name_key};
pub(crate) use platform::{free_space, is_link, remove_existing};
pub use writer::EntryWriter;

/// An entry that has passed the path checks and has its place in the order.
///
/// Dropping it without opening it releases that place.
pub struct Ticket {
    item: Item,
    turn: Turn,
    must_wait: bool,
}

impl Ticket {
    /// A file, and by what the archive says a small one.
    fn is_small_file(&self) -> bool {
        matches!(self.item.action, Action::File(_))
            && self.item.size.is_some_and(|size| size <= gate::SMALL_FILE)
    }
}

struct Item {
    index: u64,
    name: String,
    action: Action,
    size: Option<u64>,
    modified: Option<SystemTime>,
    mode: Option<u32>,
    attributes: Option<u32>,
    spelled: Spelled,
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
    attributes: Option<u32>,
}

/// An entry's path as the sink remembers paths.
#[derive(Clone, Copy)]
struct Spelled {
    /// The hash of the path as it is spelled.
    key: u64,
    name: Name,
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
    /// For the hashes that stand for paths.
    hasher: RandomState,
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
    tops: Mutex<TopItems>,
    /// The folder to move into if a second top-level name turns up.
    late_folder: Mutex<Option<LateFolder>>,
    /// Marks the journal as being written to.
    writing: Option<Writing>,
    /// The job's place in a pool, given up while it asks a question.
    seat: Option<Arc<Seat>>,
    restart: AtomicBool,
    /// Writers dropped unfinished. Failures of their own only if the job as a
    /// whole does not explain them.
    abandoned: Mutex<Vec<Failure>>,
    /// Held while asking about a conflict.
    asking: Mutex<()>,
    /// Limits the small files written at once by [`Sink::open`], where that
    /// helps.
    gate: Option<Gate>,
}

impl Sink {
    /// A sink that writes under `destination`, which is created when there is
    /// something to put in it.
    pub fn extract(destination: &Path, options: SinkOptions, job: &JobContext) -> Result<Self> {
        let disk = Disk::new(
            destination,
            options.mark_from.as_deref(),
            &options.protected,
            options.journal.clone(),
        )?;
        let writing = options.journal.as_ref().map(Journal::writing);
        let mut sink = Self::new(Output::Disk(Box::new(disk)), options, job);
        sink.writing = writing;
        Ok(sink)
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
            hasher: RandomState::new(),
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
            writing: None,
            seat: job.seat().cloned(),
            restart: AtomicBool::new(false),
            abandoned: Mutex::default(),
            asking: Mutex::default(),
            gate: gate::AT_ONCE.map(Gate::new),
        }
    }

    /// Start in the destination, and move into `folder` inside it if a second
    /// top-level name appears. Only for a backend that claims, writes and
    /// finishes one entry at a time.
    pub(crate) fn place_late(&self, folder: LateFolder) {
        *lock(&self.late_folder) = Some(folder);
        if let Some(disk) = self.disk() {
            disk.record_files();
        }
    }

    /// The destination is to be a new folder `folder` inside the one given.
    pub(crate) fn use_new_folder(&self, folder: &OsStr) {
        if let Some(disk) = self.disk() {
            disk.use_new_folder(folder);
        }
    }

    /// The one item at the top is to take the next free name from `name`.
    pub(crate) fn pend_top(&self, name: &OsStr) {
        if let Some(disk) = self.disk() {
            disk.pend_top(name);
        }
    }

    /// Notes which archive is being read, for the journal.
    pub(crate) fn reading(&mut self, archive: &dyn Archive) {
        if let Some(writing) = &self.writing {
            writing.journal().reading(Source::of(archive));
        }
    }

    /// Carries on where an earlier run with this journal left off.
    pub(crate) fn resume(&self, placed: &Placed) {
        if let Some(disk) = self.disk() {
            disk.resume(placed);
        }
        if let Some(late) = &placed.late {
            self.place_late(late.clone());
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

    /// Whether this entry is left out as macOS metadata.
    pub(crate) fn leaves_out(&self, entry: &Entry) -> bool {
        !self.is_test() && self.options.leaves_out(entry)
    }

    /// Whether the options leave nothing of this entry to write. A backend need
    /// not count its bytes as output to come.
    pub(crate) fn skips(&self, entry: &Entry) -> bool {
        self.leaves_out(entry) || self.options.outside(entry)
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
        let (action, keys, is_directory) = match plan_entry(entry, &self.options) {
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
        let exact = match &action {
            Action::File(path)
            | Action::Directory(path)
            | Action::Symlink { at: path, .. }
            | Action::Hardlink { at: path, .. } => self.hasher.hash_one(path),
        };
        // Only an entry the journal knows of can turn out to have been finished.
        let finished_before = match (&action, self.options.journal.as_deref()) {
            (Action::File(path), Some(journal)) if journal.knows(entry.index) => Some(path),
            _ => None,
        };
        let mut claimed = None;
        if let Some(path) = finished_before {
            // Later entries of the name are to know of this one either way.
            let claim = lock(&self.names).claim(&keys, is_directory, exact);
            let spelled = Spelled {
                name: claim.name,
                key: exact,
            };
            let name = entry.path.as_str();
            if let Some(size) =
                self.finished_earlier(entry.index, name, path, spelled, Object::File)?
            {
                self.count_file(size);
                self.progress.output_done.fetch_add(size, Ordering::Relaxed);
                self.entry_done();
                return Ok(None);
            }
            claimed = Some(claim);
        }
        self.check_declared(entry)?;
        // Both under one lock, so that the two orders agree.
        let mut names = lock(&self.names);
        let claim = claimed.unwrap_or_else(|| names.claim(&keys, is_directory, exact));
        // A stream has one destination, so everything is written in turn.
        let must_wait = claim.must_wait || matches!(self.output, Output::Stream(_));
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
                attributes: entry.dos_attributes,
                spelled: Spelled {
                    name: claim.name,
                    key: exact,
                },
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
        let mut tops = lock(&self.tops);
        let noted = tops.note(components, is_directory);
        if noted == Noted::Other {
            return Ok(());
        }
        let mut late = lock(&self.late_folder);
        let (Some(wanted), Some(first)) = (late.as_ref(), tops.first()) else {
            return Ok(());
        };
        let name = first.name.clone();
        if noted == Noted::First {
            // Only a destination of the job's own has anything to settle now.
            if let (Some(always), Some(disk)) = (wanted.new, self.disk()) {
                if tops.lands_directly(&wanted.folder, always) {
                    disk.pend_top(&name);
                } else {
                    disk.use_new_folder(&wanted.folder);
                    *late = None;
                }
            }
            return Ok(());
        }
        let Some(wanted) = late.take() else {
            return Ok(());
        };
        let same = same_name_key(&name) == same_name_key(&wanted.folder);
        drop(late);
        drop(tops);
        self.move_into(&name, &wanted, same)
    }

    fn move_into(&self, top: &OsStr, wanted: &LateFolder, same: bool) -> Result<()> {
        // Every earlier entry must be written and closed.
        let turn = self.order.issue();
        if !turn.wait_for_earlier(|| self.is_stopped()) {
            self.check()?;
        }
        let Some(disk) = self.disk() else {
            return Ok(());
        };
        let moved = if wanted.new.is_some() {
            disk.nest_new(&wanted.folder, &self.cancel)
        } else {
            disk.nest(top, &wanted.folder, same, &self.cancel)
        };
        match moved {
            Nest::Done => Ok(()),
            Nest::Restart => {
                self.restart.store(true, Ordering::Relaxed);
                Err(self.stop(Error::Cancelled))
            }
            Nest::Failed(error) => Err(self.stop(error)),
        }
    }

    /// Whether an earlier run with this journal made what the entry asks for at
    /// `path` and it is still as it was. If so, returns its size, and counts it
    /// as made, all but its kind.
    fn finished_earlier(
        &self,
        index: u64,
        name: &str,
        path: &Path,
        spelled: Spelled,
        object: impl FnOnce(u64) -> Object,
    ) -> Result<Option<u64>> {
        let (Some(disk), Some(journal)) = (self.disk(), self.options.journal.as_deref()) else {
            return Ok(None);
        };
        if !journal.knows(index) {
            return Ok(None);
        }
        let planned = disk.path(path)?;
        let Some((actual, size)) = journal.finished(index, &planned) else {
            return Ok(None);
        };
        let renamed = (actual != planned)
            .then(|| actual.file_name().map(|name| path.with_file_name(name)))
            .flatten();
        let standing = Standing {
            object: object(size),
            resumed: true,
        };
        self.note_written(Note {
            index,
            seq: self.order.issue().seq(),
            key: spelled.key,
            path,
            renamed: renamed.clone(),
            kept: standing,
            name: spelled.name,
        });
        self.count(|report| report.resumed += 1);
        self.made(index, name, renamed.as_deref().unwrap_or(path), false);
        Ok(Some(size))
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
        // After the turn, so that no holder of a place waits for one without.
        let place = match (&self.gate, &self.output) {
            (Some(gate), Output::Disk(_)) if ticket.is_small_file() => {
                let place = gate.enter(|| self.is_stopped());
                if place.is_none() {
                    self.check()?;
                }
                place
            }
            _ => None,
        };
        Ok(EntryWriter::start(self, ticket, place))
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
        let at = self.disk().map(|disk| disk.at(output));
        let written = at.as_deref();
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

    fn record_written(&self, note: Note<'_>) {
        if note.renamed.is_some() {
            self.count(|report| report.renamed += 1);
        }
        self.note_written(note);
    }

    fn note_written(&self, note: Note<'_>) {
        if let Some(renamed) = &note.renamed {
            // A renamed item that is alone at the top is what the user opens.
            let mut tops = lock(&self.tops);
            if !tops.several() && note.path.components().count() == 1 {
                tops.rename_first(renamed.as_os_str().to_owned());
            }
        }
        lock(&self.written).note(note);
    }

    /// Where the job put `path`, if it produced it, and by which turn.
    fn written(&self, path: &Path) -> Option<(u64, PathBuf)> {
        lock(&self.written).get(self.hasher.hash_one(path), path)
    }

    /// What the job made that an entry about to be written to `path` will
    /// replace. Call it while that is still there.
    fn replacing(&self, path: &Path, spelled: Spelled) -> Option<Replaced> {
        let disk = self.disk()?;
        let on_disk = |path: &Path| disk.path(path).ok();
        lock(&self.written).replacing(spelled.key, path, spelled.name, on_disk)
    }

    /// Takes back the count of what the entry has replaced, and says so if the
    /// two were spelled differently: they were two files to the archive.
    fn replaced(&self, index: u64, path: &str, replaced: Replaced) {
        let Replaced { kept, merged } = replaced;
        self.count(|report| {
            match kept.object {
                Object::File(size) => {
                    report.files = report.files.saturating_sub(1);
                    report.bytes = report.bytes.saturating_sub(size);
                }
                Object::Hardlink => report.hardlinks = report.hardlinks.saturating_sub(1),
                Object::Symlink => report.symlinks = report.symlinks.saturating_sub(1),
            }
            if kept.resumed {
                report.resumed = report.resumed.saturating_sub(1);
            }
        });
        if let Some(earlier) = merged {
            self.merged(index, path, earlier.as_deref());
        }
    }

    /// Two names of the archive that differ have one place on this disk.
    fn merged(&self, index: u64, path: &str, earlier: Option<&Path>) {
        self.count(|report| report.merged += 1);
        if let Some(observer) = &self.options.observer {
            observer.merged(&Merged {
                index,
                path,
                earlier,
            });
        }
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
        if let Some(writing) = &self.writing
            && let Some(mut placed) = self.disk().and_then(Disk::placed)
        {
            placed.late = lock(&self.late_folder).clone();
            writing.journal().remember(placed);
        }
        let mut report = std::mem::take(&mut *lock(&self.report));
        report.failures.sort_by_key(|failure| failure.index);
        report.destination = self.disk().map(Disk::destination);
        report.top_level = lock(&self.tops).single().map(|top| {
            let mut top: TopLevel = top.clone();
            if let Some(disk) = self.disk() {
                top.name = disk.at(Path::new(&top.name)).into_owned().into_os_string();
            }
            top
        });
        Outcome { report, error }
    }

    /// Times and modes go on last: writing into a directory changes its time,
    /// and its mode may forbid writing.
    fn finish_directories(&self, mut entries: HashMap<PathBuf, DirectoryEntry>) {
        let Some(disk) = self.disk() else {
            return;
        };
        let mut created: HashSet<PathBuf> = disk.take_created_directories().into_iter().collect();
        // Those an earlier run made and did not get round to finishing.
        if let (Some(journal), Some(placed)) = (disk.journal(), disk.placed())
            && let Ok(root) = std::fs::canonicalize(&placed.destination)
        {
            let earlier = journal.folders_below(&root);
            created.extend(earlier.iter().map(|path| disk.as_entries_name_it(path)));
        }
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
                entry.as_ref().and_then(|e| e.attributes),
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
        return Err(Error::LimitExceeded(Limit::TotalBytes { max, output }));
    }
    // Reading some part twice must not earn a larger allowance.
    let read = input_size.map_or(read, |size| read.min(size)).max(1);
    if let Some(max) = limits.max_ratio
        && output > limits.ratio_grace_bytes
        && output > read.saturating_mul(max)
    {
        return Err(Error::LimitExceeded(Limit::Ratio {
            max,
            output,
            input: read,
        }));
    }
    Ok(())
}
