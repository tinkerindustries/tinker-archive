//! [`EntryWriter`]: where a backend puts one entry's data.

use std::cell::RefCell;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::time::SystemTime;

use super::disk::{FileOut, Made};
use super::links::{Link, LinkKind};
use super::order::Turn;
use super::pipeline::PipedFile;
use super::{Action, DirectoryEntry, Item, Sink, Ticket};
use crate::error::{Error, Result};
use crate::util::lock;

/// Size of the scratch buffer [`EntryWriter::copy_from`] reads into.
const COPY_BUFFER: usize = 256 * 1024;

thread_local! {
    static SCRATCH: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Takes the data of one entry.
///
/// Write the data with [`copy_from`](Self::copy_from),
/// [`write_chunk`](Self::write_chunk) or [`std::io::Write`], then call
/// [`finish`](Self::finish) or [`fail`](Self::fail). Dropping it instead counts
/// as a failure. Either way no partial file is left behind.
///
/// A problem with this entry alone (it exists, the disk refuses it) is recorded
/// in the report and the writer then discards what it is given. The errors these
/// methods return are the ones that stop the whole job.
pub struct EntryWriter<'a> {
    sink: &'a Sink,
    index: u64,
    name: String,
    state: State<'a>,
    read_error: Option<Error>,
}

enum State<'a> {
    /// Writing the file on this thread.
    Direct {
        out: FileOut,
        turn: Turn,
        modified: Option<SystemTime>,
    },
    /// Testing: the data is only counted.
    Count { turn: Turn, path: PathBuf },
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
    pub(super) fn start(sink: &'a Sink, ticket: Ticket) -> Self {
        let Ticket { item, turn, .. } = ticket;
        let Item {
            index,
            name,
            action,
            modified,
            mode,
        } = item;
        let mut writer = Self {
            sink,
            index,
            name,
            state: State::Discard,
            read_error: None,
        };
        if sink.is_stopped() {
            return writer;
        }
        match action {
            Action::File(path) => match &sink.disk {
                None => writer.state = State::Count { turn, path },
                Some(disk) => match disk.create_file(&path, mode) {
                    Ok(Made::Done(out)) => {
                        writer.state = State::Direct {
                            out,
                            turn,
                            modified,
                        };
                        return writer;
                    }
                    Ok(Made::Skipped) => sink.count(|report| report.skipped += 1),
                    Err(error) => sink.record_failure(writer.index, &writer.name, error),
                },
            },
            Action::Directory(path) => {
                let made = sink
                    .disk
                    .as_ref()
                    .map_or(Ok(Made::Done(())), |disk| disk.ensure_directory(&path));
                match made {
                    Ok(Made::Done(())) => {
                        sink.count(|report| report.directories += 1);
                        lock(&sink.deferred).directories.insert(
                            path,
                            DirectoryEntry {
                                index,
                                name: writer.name.clone(),
                                modified,
                                mode,
                            },
                        );
                    }
                    Ok(Made::Skipped) => sink.count(|report| report.skipped += 1),
                    Err(error) => sink.record_failure(index, &writer.name, error),
                }
            }
            Action::Symlink { at, target } => lock(&sink.deferred).links.push(Link {
                seq: turn.seq(),
                index,
                name: writer.name.clone(),
                at,
                kind: LinkKind::Symbolic(target),
            }),
            Action::Hardlink { at, target } => lock(&sink.deferred).links.push(Link {
                seq: turn.seq(),
                index,
                name: writer.name.clone(),
                at,
                kind: LinkKind::Hard(target),
            }),
        }
        // A file in test mode is still waiting for its data.
        if !matches!(writer.state, State::Count { .. }) {
            sink.entry_done();
        }
        writer
    }

    pub(super) fn piped(sink: &'a Sink, index: u64, name: String, file: PipedFile<'a>) -> Self {
        Self {
            sink,
            index,
            name,
            state: State::Piped(file),
            read_error: None,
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
        match &mut self.state {
            State::Direct { out, .. } => {
                if let Err(e) = out.write(data) {
                    self.write_failed(e)?;
                }
            }
            State::Piped(file) => file.write(data)?,
            State::Count { .. } | State::Discard | State::Done => {}
        }
        Ok(())
    }

    /// Records that the disk refused this entry, which removes the partial file.
    fn write_failed(&mut self, error: io::Error) -> Result<()> {
        let full = error.kind() == io::ErrorKind::StorageFull;
        let error = Error::io(format!("writing {}", self.name), error);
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
    /// threads. An error from `reader` is returned as is (see
    /// [`Error::from_read`]): pass it to [`fail`](Self::fail) if it spoils only
    /// this entry, or return it from the backend if it spoils the rest too.
    pub fn copy_from(&mut self, reader: &mut dyn Read) -> Result<u64> {
        if let State::Piped(file) = &mut self.state {
            return file.copy_from(reader, &mut self.read_error);
        }
        SCRATCH.with_borrow_mut(|scratch| {
            scratch.resize(COPY_BUFFER, 0);
            let mut total = 0;
            loop {
                self.sink.check()?;
                let read = match reader.read(scratch) {
                    Ok(0) => return Ok(total),
                    Ok(read) => read,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => {
                        let error = Error::from_read(e);
                        self.read_error = Some(error.clone());
                        return Err(error);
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
                turn,
                modified,
            } => {
                let mark = self.sink.disk.as_ref().and_then(|disk| disk.mark());
                match out.commit(mark, modified) {
                    Ok((path, renamed)) => {
                        self.sink.count(|report| report.files += 1);
                        self.sink.record_written(&path, turn.seq(), renamed);
                    }
                    Err(e) => {
                        let context = format!("finishing {}", self.name);
                        self.sink
                            .record_failure(self.index, &self.name, Error::io(context, e));
                    }
                }
                self.sink.entry_done();
            }
            State::Count { turn, path } => {
                self.sink.count(|report| report.files += 1);
                self.sink.record_written(&path, turn.seq(), None);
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
        self.abandon(error);
    }

    fn abandon(&mut self, error: Error) {
        match std::mem::replace(&mut self.state, State::Done) {
            State::Piped(file) => {
                if let Some(error) = file.abort(error) {
                    if !self.sink.is_stopped() {
                        self.sink.record_failure(self.index, &self.name, error);
                    }
                    self.sink.entry_done();
                }
            }
            // Dropping the file removes it.
            State::Direct { .. } | State::Count { .. } => {
                // A stopped job reports its own reason, not one per entry.
                if !self.sink.is_stopped() {
                    self.sink.record_failure(self.index, &self.name, error);
                }
                self.sink.entry_done();
            }
            State::Discard => {
                if !self.sink.is_stopped() {
                    self.sink.record_failure(self.index, &self.name, error);
                }
            }
            State::Done => {}
        }
    }
}

impl Drop for EntryWriter<'_> {
    fn drop(&mut self) {
        if matches!(self.state, State::Done | State::Discard) {
            return;
        }
        let error = self
            .read_error
            .take()
            .unwrap_or_else(|| Error::corrupt("the entry was not completed"));
        self.abandon(error);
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
