//! One producer, or several, feeding a set of writer threads.
//!
//! Each file belongs to one writer from its first chunk to its last. A writer
//! only ever waits for its queue, never for a particular file, a buffer or
//! another entry, so it cannot be part of a deadlock. Producers wait for free
//! buffers and for room in a queue, both of which writers provide.

use std::collections::HashMap;
use std::io::{self, Read};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use super::plan::Action;
use super::{EntryWriter, Sink, Ticket};
use crate::error::{Error, IoOp, Result};
use crate::job::MemoryReservation;
use crate::util::lock;

const BUFFER_SIZE: usize = 256 * 1024;
/// Every file waiting to be written holds a buffer however small it is, and
/// more of them than this were measured to gain nothing (docs/benchmarks.md).
const MAX_BUFFERS: u64 = 64;
const MAX_WRITERS: usize = 16;
/// Messages a writer may have waiting. Bounds the memory that empty files use.
const QUEUE_DEPTH: usize = 64;

/// Writer threads fed through recycled buffers. See [`Sink::pipelined`].
pub struct Pipeline<'s> {
    sink: &'s Sink,
    writers: Vec<Writer>,
    buffers: Arc<Buffers>,
    next_file: AtomicU64,
}

struct Writer {
    queue: SyncSender<Message>,
    waiting: Arc<AtomicUsize>,
}

enum Message {
    /// A file that fitted in one buffer, or has no data.
    Whole {
        ticket: Ticket,
        data: Option<Buffer>,
    },
    Begin {
        file: u64,
        ticket: Ticket,
    },
    Data {
        file: u64,
        data: Buffer,
    },
    Finish {
        file: u64,
    },
    /// Remove the file; `None` if it was merely left unfinished.
    Abort {
        file: u64,
        error: Option<Error>,
    },
}

impl Sink {
    /// Runs `produce` with writer threads that create, write and close files
    /// while the calling thread (or threads it starts) decodes.
    ///
    /// Use it for a stream that one decoder reads in order. Workers that each
    /// decode whole files use [`Sink::open`] instead. When testing, or with one
    /// thread, the pipeline writes on the producer's thread.
    pub fn pipelined<T>(&self, produce: impl FnOnce(&Pipeline<'_>) -> Result<T>) -> Result<T> {
        let count = if self.is_test() || self.threads <= 1 {
            0
        } else {
            self.threads.min(MAX_WRITERS)
        };
        let wanted = (self.memory.available() / 4 / BUFFER_SIZE as u64).clamp(2, MAX_BUFFERS);
        let reservation = (count > 0)
            .then(|| self.memory.try_reserve(wanted * BUFFER_SIZE as u64))
            .flatten();
        let limit = if reservation.is_some() {
            wanted as usize
        } else {
            2
        };
        let buffers = Arc::new(Buffers {
            limit,
            state: Mutex::default(),
            returned: Condvar::new(),
            _reservation: reservation,
        });

        std::thread::scope(|scope| {
            let writers = (0..count)
                .map(|_| {
                    let (queue, messages) = sync_channel(QUEUE_DEPTH);
                    let waiting = Arc::new(AtomicUsize::new(0));
                    let for_thread = waiting.clone();
                    scope.spawn(move || write_files(self, messages, &for_thread));
                    Writer { queue, waiting }
                })
                .collect();
            let pipeline = Pipeline {
                sink: self,
                writers,
                buffers,
                next_file: AtomicU64::new(0),
            };
            produce(&pipeline)
            // Dropping the pipeline closes the queues; the scope then waits
            // for the writers to drain them.
        })
    }
}

impl Pipeline<'_> {
    /// Starts an entry, like [`Sink::open`], with the file written by a writer
    /// thread. The same rules about order apply to each producing thread.
    pub fn open(&self, ticket: Ticket) -> Result<EntryWriter<'_>> {
        self.sink.wait_for_turn(&ticket)?;
        // Directories and links are quick, and are handled here.
        if self.writers.is_empty() || !matches!(ticket.item.action, Action::File(_)) {
            return Ok(EntryWriter::start(self.sink, ticket));
        }
        let index = ticket.item.index;
        let name = ticket.item.name.clone();
        let file = PipedFile {
            sink: self.sink,
            writers: &self.writers,
            buffers: &self.buffers,
            id: self.next_file.fetch_add(1, Ordering::Relaxed),
            writer: None,
            ticket: Some(ticket),
            buffer: None,
        };
        Ok(EntryWriter::piped(self.sink, index, name, file))
    }
}

/// The producer's side of one file.
pub(super) struct PipedFile<'p> {
    sink: &'p Sink,
    writers: &'p [Writer],
    buffers: &'p Arc<Buffers>,
    id: u64,
    /// Chosen when the first message is sent.
    writer: Option<usize>,
    /// Sent with the first message.
    ticket: Option<Ticket>,
    buffer: Option<Buffer>,
}

impl PipedFile<'_> {
    pub(super) fn write(&mut self, mut data: &[u8]) -> Result<()> {
        while !data.is_empty() {
            let buffer = self.buffer()?;
            let taken = data.len().min(BUFFER_SIZE - buffer.len);
            buffer.data[buffer.len..buffer.len + taken].copy_from_slice(&data[..taken]);
            buffer.len += taken;
            data = &data[taken..];
            self.send_if_full()?;
        }
        Ok(())
    }

    /// See [`EntryWriter::copy_from`](super::EntryWriter::copy_from).
    pub(super) fn copy_from(&mut self, reader: &mut dyn Read) -> Result<io::Result<u64>> {
        let sink = self.sink;
        let mut total = 0;
        loop {
            sink.check()?;
            let buffer = self.buffer()?;
            let read = match reader.read(&mut buffer.data[buffer.len..]) {
                Ok(0) => return Ok(Ok(total)),
                Ok(read) => read,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    // A cancelled read says so through the error.
                    sink.check()?;
                    return Ok(Err(e));
                }
            };
            sink.account(read as u64)?;
            buffer.len += read;
            total += read as u64;
            self.send_if_full()?;
        }
    }

    /// The buffer being filled, waiting for a free one if need be.
    fn buffer(&mut self) -> Result<&mut Buffer> {
        let buffer = match self.buffer.take() {
            Some(buffer) => buffer,
            None => match self.buffers.take(|| self.sink.is_stopped()) {
                Some(buffer) => buffer,
                None => {
                    self.sink.check()?;
                    return Err(Error::Cancelled);
                }
            },
        };
        Ok(self.buffer.insert(buffer))
    }

    fn send_if_full(&mut self) -> Result<()> {
        if self.buffer.as_ref().is_some_and(|b| b.len == BUFFER_SIZE) {
            self.send_buffer()?;
        }
        Ok(())
    }

    fn send_buffer(&mut self) -> Result<()> {
        let Some(data) = self.buffer.take() else {
            return Ok(());
        };
        if let Some(ticket) = self.ticket.take() {
            let file = self.id;
            self.send(Message::Begin { file, ticket })?;
        }
        let file = self.id;
        self.send(Message::Data { file, data })
    }

    fn send(&mut self, message: Message) -> Result<()> {
        let writers = self.writers;
        let chosen = *self.writer.get_or_insert_with(|| {
            // The least busy, starting the search somewhere else each time.
            let start = self.id as usize % writers.len();
            (0..writers.len())
                .map(|i| (start + i) % writers.len())
                .min_by_key(|&i| writers[i].waiting.load(Ordering::Relaxed))
                .unwrap_or(0)
        });
        let writer = &writers[chosen];
        writer.waiting.fetch_add(1, Ordering::Relaxed);
        // A writer only goes away by panicking, which the scope reports.
        writer.queue.send(message).map_err(|_| {
            let gone = io::Error::other("a writer thread stopped");
            Error::io(IoOp::Write, "the destination", gone)
        })
    }

    pub(super) fn finish(mut self) -> Result<()> {
        if let Some(ticket) = self.ticket.take() {
            let data = self.buffer.take();
            return self.send(Message::Whole { ticket, data });
        }
        if self.buffer.as_ref().is_some_and(|b| b.len > 0) {
            self.send_buffer()?;
        }
        let file = self.id;
        self.send(Message::Finish { file })
    }

    /// Tells the writer to remove the file. If it never heard of the file,
    /// returns the error (or a stand-in) for the caller to deal with.
    pub(super) fn abort(mut self, error: Option<Error>) -> Option<Error> {
        if self.ticket.is_some() {
            return Some(error.unwrap_or(Error::Cancelled));
        }
        let file = self.id;
        let _ = self.send(Message::Abort { file, error });
        None
    }
}

fn write_files(sink: &Sink, messages: Receiver<Message>, waiting: &AtomicUsize) {
    let mut open: HashMap<u64, EntryWriter<'_>> = HashMap::new();
    for message in messages {
        waiting.fetch_sub(1, Ordering::Relaxed);
        match message {
            Message::Whole { ticket, data } => {
                let mut writer = EntryWriter::start(sink, ticket);
                if let Some(data) = data
                    && writer.put(data.filled()).is_err()
                {
                    continue;
                }
                // The job's own error reaches the producer by other means.
                let _ = writer.finish();
            }
            Message::Begin { file, ticket } => {
                open.insert(file, EntryWriter::start(sink, ticket));
            }
            Message::Data { file, data } => {
                if let Some(writer) = open.get_mut(&file) {
                    let _ = writer.put(data.filled());
                }
            }
            Message::Finish { file } => {
                if let Some(writer) = open.remove(&file) {
                    let _ = writer.finish();
                }
            }
            Message::Abort { file, error } => {
                if let Some(writer) = open.remove(&file)
                    && let Some(error) = error
                {
                    writer.fail(error);
                }
                // Otherwise dropping the writer is all there is to do.
            }
        }
    }
    // Whatever is still open was never finished; dropping removes it.
}

/// A recycled block of [`BUFFER_SIZE`] bytes.
struct Buffer {
    data: Box<[u8]>,
    len: usize,
    home: Arc<Buffers>,
}

impl Buffer {
    fn filled(&self) -> &[u8] {
        &self.data[..self.len]
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        let data = std::mem::take(&mut self.data);
        lock(&self.home.state).free.push(data);
        self.home.returned.notify_one();
    }
}

struct Buffers {
    limit: usize,
    state: Mutex<BufferState>,
    returned: Condvar,
    _reservation: Option<MemoryReservation>,
}

#[derive(Default)]
struct BufferState {
    free: Vec<Box<[u8]>>,
    allocated: usize,
}

impl Buffers {
    /// Returns `None` if `give_up` became true while waiting.
    fn take(self: &Arc<Self>, give_up: impl Fn() -> bool) -> Option<Buffer> {
        let mut state = lock(&self.state);
        loop {
            let data = match state.free.pop() {
                Some(data) => Some(data),
                None if state.allocated < self.limit => {
                    state.allocated += 1;
                    Some(vec![0; BUFFER_SIZE].into_boxed_slice())
                }
                None => None,
            };
            if let Some(data) = data {
                return Some(Buffer {
                    data,
                    len: 0,
                    home: self.clone(),
                });
            }
            if give_up() {
                return None;
            }
            state = self
                .returned
                .wait_timeout(state, Duration::from_millis(50))
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
    }
}
