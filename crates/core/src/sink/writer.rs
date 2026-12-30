//! [`EntryWriter`]: where a backend puts one entry's data.

use std::cell::{Cell, RefCell};
use std::fs::Metadata;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::disk::{Decision, FileOut, Made};
use super::gate::Place;
use super::links::{Link, LinkKind};
use super::order::Turn;
use super::pipeline::PipedFile;
use super::plan::Action;
use super::written::{Note, Object, Standing};
use super::{
    Conflict, DirectoryEntry, Failure, Item, Output, Overwrite, Resolution, Sink, Spelled, Ticket,
};
use crate::error::{Error, IoOp, Result};
use crate::pool::Seat;
use crate::util::lock;

/// Size of the scratch buffer [`EntryWriter::copy_from`] reads into.
const COPY_BUFFER: usize = 256 * 1024;

thread_local! {
    static SCRATCH: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

impl Sink {
    /// The overwrite policy, applied to one entry. `place` is what the entry
    /// holds of the limit on files at once, which is given up to ask.
    pub(super) fn decider<'a, 'g>(
        &'a self,
        name: &'a str,
        size: Option<u64>,
        modified: Option<SystemTime>,
        place: Option<&'a Cell<Option<Place<'g>>>>,
    ) -> impl Fn(&Path, &Metadata, bool) -> Result<Decision> + 'a {
        // `keep` says that what is there must not be replaced.
        move |path, existing, keep| {
            Ok(match &self.options.overwrite {
                Overwrite::Skip => Decision::Skip,
                Overwrite::Rename => Decision::Rename,
                Overwrite::Ask(_) if keep => Decision::Fail,
                Overwrite::Fail => Decision::Fail,
                Overwrite::Replace => Decision::Replace,
                Overwrite::Ask(resolver) => {
                    // Others go on writing while a person thinks, and the entry
                    // goes without for the rest of its time.
                    if let Some(place) = place {
                        place.take();
                    }
                    // One question at a time.
                    let _asking = lock(&self.asking);
                    self.check()?;
                    // Another job may go ahead while this one waits.
                    let _waiting = self.seat.as_deref().map(Seat::asking);
                    let answer = resolver.resolve(&Conflict {
                        path,
                        existing_size: existing.len(),
                        existing_modified: existing.modified().ok(),
                        entry_path: name,
                        entry_size: size,
                        entry_modified: modified,
                    });
                    match answer {
                        Resolution::Skip => Decision::Skip,
                        Resolution::Replace => Decision::Replace,
                        Resolution::Rename => Decision::Rename,
                        Resolution::Cancel => {
                            self.cancel.cancel();
                            return Err(self.stop(Error::Cancelled));
                        }
                    }
                }
            })
        }
    }
}

/// Takes the data of one entry.
///
/// Write the data with [`copy_from`](Self::copy_from),
/// [`write_chunk`](Self::write_chunk) or [`std::io::Write`], then call
/// [`finish`](Self::finish), or [`fail`](Self::fail) if only this entry is bad.
/// Dropping it instead, as when a backend returns an error, removes the partial
/// file.
///
/// A problem with this entry alone (it exists, the disk refuses it) is recorded
/// and the writer then discards what it is given. The errors these methods
/// return are the ones that stop the whole job.
pub struct EntryWriter<'a> {
    sink: &'a Sink,
    index: u64,
    name: String,
    /// Bytes passed on to wherever the entry goes, counted once it is kept.
    written: u64,
    state: State<'a>,
}

enum State<'a> {
    /// Writing the file on this thread.
    Direct {
        out: FileOut,
        /// Held until the file is closed.
        place: Option<Place<'a>>,
        turn: Turn,
        modified: Option<SystemTime>,
        attributes: Option<u32>,
        spelled: Spelled,
    },
    /// Testing: the data is only counted.
    Count {
        turn: Turn,
        path: PathBuf,
        spelled: Spelled,
    },
    /// Writing to the one stream. Holding the turn keeps the order.
    Stream { _turn: Turn },
    /// Handing the data to a writer thread.
    Piped(PipedFile<'a>),
    /// There is nothing more to do for this entry.
    Discard,
    /// Finished.
    Done,
}

impl<'a> EntryWriter<'a> {
    /// Does whatever the entry needs before its data arrives. For a directory
    /// or a link that is everything.
    pub(super) fn start(sink: &'a Sink, ticket: Ticket, place: Option<Place<'a>>) -> Self {
        let Ticket { item, turn, .. } = ticket;
        let Item {
            index,
            name,
            action,
            size,
            modified,
            mode,
            attributes,
            spelled,
        } = item;
        let mut writer = Self {
            sink,
            index,
            name,
            written: 0,
            state: State::Discard,
        };
        if sink.drops_queued_work() {
            return writer;
        }
        let skip = matches!(sink.options.overwrite, Overwrite::Skip);
        match action {
            Action::File(path) => match &sink.output {
                Output::Test => {
                    writer.state = State::Count {
                        turn,
                        path,
                        spelled,
                    };
                }
                Output::Stream(_) => writer.state = State::Stream { _turn: turn },
                Output::Disk(disk) => {
                    let place = Cell::new(place);
                    let decide = sink.decider(&writer.name, size, modified, Some(&place));
                    match disk.create_file(&path, mode, skip, &decide) {
                        Ok(Made::Done(out)) => {
                            writer.state = State::Direct {
                                out,
                                place: place.take(),
                                turn,
                                modified,
                                attributes,
                                spelled,
                            };
                        }
                        Ok(Made::Skipped) => sink.skip(index, &writer.name),
                        Err(error) => sink.record_failure(index, &writer.name, error),
                    }
                }
            },
            Action::Directory(path) => {
                let made = match &sink.output {
                    Output::Stream(_) => None,
                    Output::Test => Some(Ok(false)),
                    Output::Disk(disk) => Some(
                        disk.ensure_directory(&path, skip)
                            .map(|made| matches!(made, Made::Skipped)),
                    ),
                };
                match made {
                    None => {}
                    Some(Ok(false)) => {
                        sink.count(|report| report.directories += 1);
                        sink.made(index, &writer.name, &path, false);
                        lock(&sink.deferred).directories.insert(
                            path,
                            DirectoryEntry {
                                index,
                                name: writer.name.clone(),
                                modified,
                                mode,
                                attributes,
                            },
                        );
                    }
                    Some(Ok(true)) => sink.skip(index, &writer.name),
                    Some(Err(error)) => sink.record_failure(index, &writer.name, error),
                }
            }
            Action::Symlink { at, target } => lock(&sink.deferred).links.push(Link {
                seq: turn.seq(),
                index,
                name: writer.name.clone(),
                at,
                modified,
                kind: LinkKind::Symbolic(target),
                spelled,
            }),
            Action::Hardlink { at, target } => lock(&sink.deferred).links.push(Link {
                seq: turn.seq(),
                index,
                name: writer.name.clone(),
                at,
                modified,
                kind: LinkKind::Hard(target),
                spelled,
            }),
        }
        // A file that wants data is not done yet.
        if !writer.wants_data() {
            sink.entry_done();
        }
        writer
    }

    pub(super) fn piped(sink: &'a Sink, index: u64, name: String, file: PipedFile<'a>) -> Self {
        Self {
            sink,
            index,
            name,
            written: 0,
            state: State::Piped(file),
        }
    }

    /// Whether data written now goes anywhere. When it does not, a backend that
    /// can skip the data cheaply should.
    pub fn wants_data(&self) -> bool {
        !matches!(self.state, State::Discard | State::Done)
    }

    /// Writes the next part of the entry's data.
    pub fn write_chunk(&mut self, data: &[u8]) -> Result<()> {
        self.sink.check()?;
        if !self.wants_data() {
            return Ok(());
        }
        self.sink.account(data.len() as u64)?;
        self.put(data)
    }

    /// Writes data that has already been counted against the limits.
    pub(super) fn put(&mut self, data: &[u8]) -> Result<()> {
        self.written += data.len() as u64;
        match &mut self.state {
            State::Direct { out, .. } => {
                if let Err(e) = out.write(data) {
                    return self.write_failed(e);
                }
            }
            State::Stream { .. } => {
                if let Output::Stream(output) = &self.sink.output
                    && let Err(e) = lock(output).write_all(data)
                {
                    // There is nowhere for anything else to go either.
                    let error = Error::io(IoOp::Write, "the output", e);
                    return Err(self.sink.stop(error));
                }
            }
            State::Piped(file) => file.write(data)?,
            State::Count { .. } | State::Discard | State::Done => {}
        }
        Ok(())
    }

    /// Records that the disk refused this entry, which removes the partial file.
    fn write_failed(&mut self, error: io::Error) -> Result<()> {
        let path = match &self.sink.output {
            Output::Disk(_) => Path::new(&self.name),
            _ => Path::new("the output"),
        };
        let error = Error::io(IoOp::Write, path, error);
        let full = matches!(error, Error::NoSpace);
        self.state = State::Discard;
        self.sink.entry_done();
        self.sink
            .record_failure(self.index, &self.name, error.clone());
        if full {
            // Nothing after this would fit either.
            return Err(self.sink.stop(error));
        }
        Ok(())
    }

    /// Writes everything `reader` returns, and says how much that was.
    ///
    /// In a pipeline this reads straight into the buffers handed to the writer
    /// threads. An error from `reader` is returned as is: turn it into an
    /// [`Error`] with [`Error::from_read`], then pass it to
    /// [`fail`](Self::fail) if it spoils only this entry, or return it from the
    /// backend if it spoils the rest too. The outer `Err` is the job's own.
    pub fn copy_from(&mut self, reader: &mut dyn Read) -> Result<io::Result<u64>> {
        if let State::Piped(file) = &mut self.state {
            return file.copy_from(reader);
        }
        SCRATCH.with_borrow_mut(|scratch| {
            scratch.resize(COPY_BUFFER, 0);
            let mut total = 0;
            loop {
                self.sink.check()?;
                let read = match reader.read(scratch) {
                    Ok(0) => return Ok(Ok(total)),
                    Ok(read) => read,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => {
                        // A cancelled read says so through the error.
                        self.sink.check()?;
                        return Ok(Err(e));
                    }
                };
                total += read as u64;
                self.write_chunk(&scratch[..read])?;
            }
        })
    }

    /// The entry is complete: applies its metadata and puts it in place.
    pub fn finish(mut self) -> Result<()> {
        match std::mem::replace(&mut self.state, State::Done) {
            State::Direct {
                out,
                // Given back at the end of this arm, the file closed.
                place: _place,
                turn,
                modified,
                attributes,
                spelled,
            } => {
                let disk = self.sink.disk();
                // Looked at while what is to be replaced is still there.
                let replacing = out
                    .replaces()
                    .then(|| self.sink.replacing(out.relative(), spelled))
                    .flatten();
                let mark = disk.and_then(|disk| disk.mark());
                let journal = disk.and_then(|disk| disk.journal());
                match out.commit(mark, modified, attributes, journal) {
                    Ok(done) => {
                        if !done.replaced
                            && let Some(disk) = disk
                        {
                            disk.record_file(done.renamed.as_deref().unwrap_or(&done.relative));
                        }
                        // Before anyone is told the file is there to be touched.
                        if let Some(new) = &done.journaled
                            && let Some(disk) = disk
                            && let Some(journal) = journal
                            && let Ok(planned) = disk.path(&done.relative)
                        {
                            journal.file(self.index, &planned, &new.path, new.crc, new.owned);
                        }
                        self.sink.count_file(self.written);
                        let at = done.renamed.as_deref().unwrap_or(&done.relative);
                        self.sink
                            .made(self.index, &self.name, at, done.renamed.is_some());
                        if let Some(replacing) = replacing {
                            self.sink.replaced(self.index, &self.name, replacing);
                        }
                        self.sink.record_written(Note {
                            index: self.index,
                            seq: turn.seq(),
                            key: spelled.key,
                            path: &done.relative,
                            renamed: done.renamed,
                            kept: Standing {
                                object: Object::File(self.written),
                                resumed: false,
                            },
                            name: spelled.name,
                        });
                    }
                    Err(e) => {
                        let error = Error::io(IoOp::Write, &self.name, e);
                        self.sink.record_failure(self.index, &self.name, error);
                    }
                }
                self.sink.entry_done();
            }
            State::Count {
                turn,
                path,
                spelled,
            } => {
                self.sink.count_file(self.written);
                self.sink.made(self.index, &self.name, &path, false);
                // For the hard links that name it.
                self.sink.record_written(Note {
                    index: self.index,
                    seq: turn.seq(),
                    key: spelled.key,
                    path: &path,
                    renamed: None,
                    kept: Standing {
                        object: Object::File(self.written),
                        resumed: false,
                    },
                    name: spelled.name,
                });
                self.sink.entry_done();
            }
            State::Stream { .. } => {
                self.sink.count_file(self.written);
                self.sink.entry_done();
            }
            State::Piped(file) => file.finish()?,
            State::Discard | State::Done => {}
        }
        self.sink.check()
    }

    /// The entry cannot be completed: removes what was written of it and
    /// records why.
    pub fn fail(mut self, error: Error) {
        match std::mem::replace(&mut self.state, State::Done) {
            State::Piped(file) => {
                if let Some(error) = file.abort(Some(error)) {
                    self.record_unless_stopped(error);
                    self.sink.entry_done();
                }
            }
            // Dropping the file removes it.
            State::Direct { .. } | State::Count { .. } | State::Stream { .. } => {
                self.record_unless_stopped(error);
                self.sink.entry_done();
            }
            State::Discard => self.record_unless_stopped(error),
            State::Done => {}
        }
    }

    /// A stopped job reports its own reason, not one per entry.
    fn record_unless_stopped(&self, error: Error) {
        if !self.sink.is_stopped() {
            self.sink.record_failure(self.index, &self.name, error);
        }
    }

    /// The writer was dropped with the entry unfinished.
    fn abandon(&mut self) {
        match std::mem::replace(&mut self.state, State::Done) {
            State::Piped(file) => {
                if file.abort(None).is_some() {
                    self.sink.abandon(self.index, &self.name);
                }
            }
            State::Direct { .. } | State::Count { .. } | State::Stream { .. } => {
                self.sink.abandon(self.index, &self.name);
            }
            State::Discard | State::Done => {}
        }
    }
}

impl Sink {
    /// Notes an unfinished entry. If the job fails, its error explains it;
    /// otherwise [`Sink::finish`] records it as a failure.
    pub(super) fn abandon(&self, index: u64, path: &str) {
        lock(&self.abandoned).push(Failure {
            index,
            path: path.to_owned(),
            error: Error::corrupt("the entry was not completed"),
        });
        self.entry_done();
    }
}

impl Drop for EntryWriter<'_> {
    fn drop(&mut self) {
        self.abandon();
    }
}

impl Write for EntryWriter<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.write_chunk(data)?;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
