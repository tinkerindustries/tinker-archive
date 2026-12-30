//! One LZMA2 stream decoded by several threads.
//!
//! A chunk that resets the dictionary needs nothing from before it, so the
//! stream is cut at those chunks into units that decode on their own. 7-Zip
//! makes them when it compresses with several threads. The allowance it starts
//! with goes by the dictionary. Where parts turn out larger, as other packers
//! make them, more is taken from the budget if it is free.
//!
//! It gives what decoding in order would give, damage included: what cannot be
//! cut up is read in order, and a unit that fails gives what it had before it
//! did.
//!
//! `lzma-rust2` has a parallel reader, but it holds as much of the stream as
//! the archive makes it, so it is not used. Here every unit is paid for out of
//! a fixed allowance before it is handed out, and a stream that does not fit
//! is decoded in order by one thread.
//!
//! A unit handed to another thread needs a buffer for its output as well as a
//! dictionary. The first one is wanted at once, so the reading thread can
//! decode it as it reads, which needs no such buffer.

use std::collections::{BTreeMap, VecDeque};
use std::io::{self, Cursor, Read};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use lzma_rust2::{Lzma2Reader, lzma2_get_memory_usage};

use super::coders::{Stream, read_full};
use super::model::used_dictionary;
use crate::error::Error;
use crate::job::{CancelToken, MemoryBudget, MemoryReservation};
use crate::util::lock;

/// Units smaller than this are joined, so that handing them out is worth it.
const UNIT_MIN: u64 = 1024 * 1024;

const STEP: usize = 64 * 1024;

/// No more is asked of the budget for units with more output than this.
const LARGEST_PART: u64 = 256 << 20;

/// The pieces that packed data is kept in. None is copied to make room, and
/// each is freed as soon as it has been decoded.
const PIECE: usize = 1 << 20;
/// The most one chunk takes of a piece: its header and 64 KiB of data.
const CHUNK_MOST: usize = (64 << 10) + 6;

const END: u8 = 0;
const COPY_AND_RESET: u8 = 1;
const COPY: u8 = 2;
const LZMA: u8 = 0x80;
const LZMA_NEW_PROPERTIES: u8 = 0xC0;
const LZMA_RESET: u8 = 0xE0;

/// What may be spent on a stream.
#[derive(Clone, Copy, Debug)]
pub(super) struct Parallel {
    /// Threads that decode.
    pub(super) threads: usize,
    /// Bytes for units, on top of what decoding in order takes.
    pub(super) memory: u64,
    /// Nothing past this much output is decoded before it is asked for.
    pub(super) stop_at: u64,
    /// Whether the reading thread decodes the first unit. It saves that unit's
    /// buffer, but its decoding then waits for the first read.
    pub(super) reads_first: bool,
}

/// Chunks of the stream, in pieces.
#[derive(Default)]
struct Packed {
    pieces: VecDeque<Vec<u8>>,
    /// How much of the front piece has been read.
    read: usize,
}

impl Packed {
    /// The piece to add a chunk to.
    fn piece(&mut self) -> &mut Vec<u8> {
        let full = self
            .pieces
            .back()
            .is_none_or(|piece| piece.capacity() - piece.len() < CHUNK_MOST);
        if full {
            self.pieces.push_back(Vec::with_capacity(PIECE));
        }
        let last = self.pieces.len() - 1;
        &mut self.pieces[last]
    }

    fn len(&self) -> u64 {
        self.pieces.iter().map(|piece| piece.len() as u64).sum()
    }

    fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }
}

impl Read for Packed {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while let Some(piece) = self.pieces.front() {
            let n = (&piece[self.read..]).read(buf)?;
            if n > 0 || buf.is_empty() {
                self.read += n;
                return Ok(n);
            }
            self.pieces.pop_front();
            self.read = 0;
        }
        Ok(0)
    }
}

struct Unit {
    /// Chunks, without the end marker.
    packed: Packed,
    size: u64,
}

impl Unit {
    fn cost(&self, dictionary: u32) -> u64 {
        let used = used_dictionary(dictionary, self.size);
        self.packed
            .len()
            .saturating_add(self.size)
            .saturating_add(u64::from(lzma2_get_memory_usage(used)) * 1024)
    }

    /// A reader of what the unit decodes to.
    fn reader(mut self, dictionary: u32) -> Exact {
        self.packed.piece().push(END);
        let used = used_dictionary(dictionary, self.size);
        Exact {
            reader: Lzma2Reader::new(self.packed, used, None),
            left: self.size,
        }
    }
}

/// The output of a unit, which has to be of the size its chunks say.
struct Exact {
    reader: Lzma2Reader<Packed>,
    left: u64,
}

impl Read for Exact {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let wrong = || bad("an LZMA2 chunk is not the size it says");
        if self.left == 0 {
            // Nothing more may come once it is all out.
            return match self.reader.read(&mut [0])? {
                0 => Ok(0),
                _ => Err(wrong()),
            };
        }
        // A read that fails gives nothing, so ask for little at a time.
        let most = usize::try_from(self.left)
            .unwrap_or(STEP)
            .min(STEP)
            .min(buf.len());
        match self.reader.read(&mut buf[..most])? {
            0 if most > 0 => Err(wrong()),
            n => {
                self.left -= n as u64;
                Ok(n)
            }
        }
    }
}

/// The first unit, when the reading thread decodes it.
struct First {
    output: Box<Exact>,
    cost: u64,
}

struct Task {
    number: u64,
    unit: Unit,
}

/// What came out of a unit, and why it is not all of it.
struct Output {
    bytes: Vec<u8>,
    error: Option<io::Error>,
}

impl Output {
    fn failed(error: io::Error) -> Self {
        Self {
            bytes: Vec::new(),
            error: Some(error),
        }
    }
}

struct Done {
    number: u64,
    output: Output,
}

struct Pool {
    tasks: Option<Sender<Task>>,
    queue: Arc<Mutex<Receiver<Task>>>,
    results: Receiver<Done>,
    sender: Sender<Done>,
    workers: Vec<JoinHandle<()>>,
    abandoned: Arc<AtomicBool>,
}

impl Pool {
    fn new() -> Self {
        let (tasks, queue) = channel();
        let (sender, results) = channel();
        Self {
            tasks: Some(tasks),
            queue: Arc::new(Mutex::new(queue)),
            results,
            sender,
            workers: Vec::new(),
            abandoned: Arc::default(),
        }
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.abandoned.store(true, Ordering::Relaxed);
        self.tasks = None;
        for worker in self.workers.drain(..) {
            // A worker's panic has already become a result.
            let _ = worker.join();
        }
    }
}

/// Bytes for units: what was planned, and what has been added to it since.
struct Allowance {
    bytes: u64,
    budget: MemoryBudget,
    added: Vec<MemoryReservation>,
}

impl Allowance {
    /// Raises it to `wanted` if the budget has that to spare, without waiting
    /// and leaving a quarter of the budget to the rest of the job.
    fn grow(&mut self, wanted: u64) -> bool {
        let Some(short) = wanted.checked_sub(self.bytes) else {
            return true;
        };
        let spare = self
            .budget
            .available()
            .saturating_sub(self.budget.total() / 4);
        // In steps, so that it is not asked for a chunk at a time.
        let step = short.max(self.bytes / 2).min(spare);
        if step < short {
            return false;
        }
        let Some(more) = self.budget.try_reserve(step) else {
            return false;
        };
        self.added.push(more);
        self.bytes += step;
        true
    }
}

/// What the stream is read with once it cannot be, or need not be, cut up.
type InOrder = Lzma2Reader<io::Chain<Packed, Stream>>;

pub(super) struct ParallelLzma2 {
    input: Option<Stream>,
    dictionary: u32,
    parallel: Parallel,
    allowance: Allowance,
    cancel: CancelToken,
    pool: Pool,
    first: Option<First>,
    /// A unit read but not yet paid for.
    waiting: Option<Unit>,
    /// The control byte of the chunk after the last unit.
    control: Option<u8>,
    ended: bool,
    /// Chunks to be decoded in order, followed by the rest of the input, once
    /// the units before them are out.
    rest: Option<Packed>,
    in_order: Option<Box<InOrder>>,
    finished: BTreeMap<u64, Output>,
    handed_out: u64,
    taken: u64,
    /// What the units out and the one being read cost.
    spent: u64,
    /// The cost of each unit out, oldest first.
    costs: std::collections::VecDeque<u64>,
    /// Output in the units handed out.
    planned: u64,
    current: Cursor<Vec<u8>>,
    /// What comes after the end of the current unit, if not the next.
    error: Option<io::Error>,
    failed: bool,
}

impl ParallelLzma2 {
    pub(super) fn new(
        input: Stream,
        dictionary: u32,
        parallel: Parallel,
        budget: MemoryBudget,
        cancel: CancelToken,
    ) -> Self {
        let mut reader = Self {
            input: Some(input),
            dictionary,
            parallel,
            allowance: Allowance {
                bytes: parallel.memory,
                budget,
                added: Vec::new(),
            },
            cancel,
            pool: Pool::new(),
            first: None,
            waiting: None,
            control: None,
            ended: false,
            rest: None,
            in_order: None,
            finished: BTreeMap::new(),
            handed_out: 0,
            taken: 0,
            spent: 0,
            costs: std::collections::VecDeque::new(),
            planned: 0,
            current: Cursor::default(),
            error: None,
            failed: false,
        };
        // Units are handed out straight away, so that decoding overlaps with
        // whatever the caller does before its first read.
        reader.error = reader.fill().err();
        reader
    }

    /// Reads chunks up to the next place the stream can be cut. Reading in
    /// order takes over from a unit that is too large for the allowance, holds
    /// all that is wanted, or does not make sense.
    fn next_unit(&mut self) -> io::Result<Option<Unit>> {
        let Some(input) = self.input.as_mut() else {
            return Ok(None);
        };
        let mut unit = Unit {
            packed: Packed::default(),
            size: 0,
        };
        loop {
            self.cancel.check()?;
            let control = match self.control.take() {
                Some(control) => control,
                None => match read_byte(input)? {
                    Some(control) => control,
                    // The stream ends early, which reading in order will say.
                    None => break,
                },
            };
            if control == END {
                self.ended = true;
                return Ok((!unit.packed.is_empty()).then_some(unit));
            }
            let resets = control == COPY_AND_RESET || control >= LZMA_RESET;
            if resets && unit.size >= UNIT_MIN {
                self.control = Some(control);
                return Ok(Some(unit));
            }
            let piece = unit.packed.piece();
            piece.push(control);
            let Some((size, packed)) = read_header(input, control, piece)? else {
                break;
            };
            if input.by_ref().take(packed).read_to_end(piece)? as u64 != packed {
                break;
            }
            unit.size += size;

            // Two units have to fit for there to be anything to gain, and a
            // first unit with all that is wanted is read no further.
            if self.handed_out == 0 && unit.size >= self.parallel.stop_at {
                break;
            }
            let two = unit.cost(self.dictionary).saturating_mul(2);
            if two > self.allowance.bytes
                && !(unit.size <= LARGEST_PART && self.allowance.grow(two))
            {
                break;
            }
        }
        self.rest = Some(unit.packed);
        Ok(None)
    }

    /// Hands out units while there are threads and allowance for them.
    fn fill(&mut self) -> io::Result<()> {
        let most = self.parallel.threads as u64 + 2;
        while self.rest.is_none() {
            let out = self.handed_out - self.taken;
            // Units that hold memory and have not been read to their end.
            let held = out > 0 || self.first.is_some();
            if out >= most || (out > 0 && self.planned >= self.parallel.stop_at) {
                break;
            }
            let unit = match self.waiting.take() {
                Some(unit) => unit,
                None => {
                    if self.ended {
                        break;
                    }
                    match self.next_unit()? {
                        Some(unit) => unit,
                        None => break,
                    }
                }
            };
            // A stream that is all one unit is simply read in order.
            if self.handed_out == 0 && self.ended {
                let mut packed = unit.packed;
                packed.piece().push(END);
                self.rest = Some(packed);
                break;
            }
            if self.handed_out == 0 && self.parallel.reads_first {
                self.keep_first(unit);
                continue;
            }
            let cost = unit.cost(self.dictionary);
            let wanted = self.spent.saturating_add(cost);
            let idle = out < self.parallel.threads as u64;
            if held && wanted > self.allowance.bytes && !(idle && self.allowance.grow(wanted)) {
                self.waiting = Some(unit);
                break;
            }
            self.dispatch(unit, cost)?;
        }
        Ok(())
    }

    /// Takes the first unit for the reading thread. It counts as handed out
    /// and as taken.
    fn keep_first(&mut self, unit: Unit) {
        // Its output goes straight to the caller.
        let cost = unit.cost(self.dictionary).saturating_sub(unit.size);
        self.spent += cost;
        self.planned = self.planned.saturating_add(unit.size);
        self.handed_out += 1;
        self.taken += 1;
        self.first = Some(First {
            output: Box::new(unit.reader(self.dictionary)),
            cost,
        });
    }

    fn dispatch(&mut self, unit: Unit, cost: u64) -> io::Result<()> {
        let out = (self.handed_out - self.taken) as usize;
        // The reading thread is one of the threads while it decodes.
        let most = self.parallel.threads - usize::from(self.first.is_some());
        if self.pool.workers.len() <= out && self.pool.workers.len() < most.max(1) {
            let queue = Arc::clone(&self.pool.queue);
            let results = self.pool.sender.clone();
            let abandoned = Arc::clone(&self.pool.abandoned);
            let cancel = self.cancel.clone();
            let dictionary = self.dictionary;
            let worker = thread::Builder::new()
                .name("lzma2".into())
                .spawn(move || work(&queue, &results, &abandoned, &cancel, dictionary));
            match worker {
                Ok(worker) => self.pool.workers.push(worker),
                Err(error) if self.pool.workers.is_empty() => return Err(error),
                Err(_) => {}
            }
        }
        self.spent += cost;
        self.costs.push_back(cost);
        self.planned = self.planned.saturating_add(unit.size);
        let number = self.handed_out;
        self.handed_out += 1;
        let sent = self
            .pool
            .tasks
            .as_ref()
            .is_some_and(|tasks| tasks.send(Task { number, unit }).is_ok());
        if sent { Ok(()) } else { Err(stopped()) }
    }

    /// Waits for the next unit in order.
    fn take_next(&mut self) -> io::Result<Output> {
        loop {
            if let Some(output) = self.finished.remove(&self.taken) {
                self.taken += 1;
                return Ok(output);
            }
            // The pool keeps a sender, so only a result ends the wait.
            let done = self.pool.results.recv().map_err(|_| stopped())?;
            self.finished.insert(done.number, done.output);
        }
    }

    fn read_some(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if let Some(reader) = &mut self.in_order {
                return reader.read(buf);
            }
            if let Some(first) = &mut self.first {
                let n = catch_unwind(AssertUnwindSafe(|| first.output.read(buf)))
                    .unwrap_or_else(|_| Err(bad("the LZMA2 decoder failed")))?;
                if n > 0 || buf.is_empty() {
                    return Ok(n);
                }
                self.spent -= first.cost.min(self.spent);
                self.first = None;
            }
            let n = self.current.read(buf)?;
            if n > 0 {
                return Ok(n);
            }
            if let Some(error) = self.error.take() {
                return Err(error);
            }
            // The unit read before this one has been used up.
            if self.current.position() > 0 {
                self.current = Cursor::default();
                self.spent -= self.costs.pop_front().unwrap_or(0).min(self.spent);
            }
            self.fill()?;
            if self.handed_out > self.taken {
                let output = self.take_next()?;
                self.current = Cursor::new(output.bytes);
                self.error = output.error;
                continue;
            }
            match (self.rest.take(), self.input.take()) {
                (Some(rest), Some(input)) => {
                    let input = rest.chain(input);
                    self.in_order = Some(Box::new(Lzma2Reader::new(input, self.dictionary, None)));
                }
                _ => return Ok(0),
            }
        }
    }
}

impl Read for ParallelLzma2 {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.failed {
            return Err(bad("the LZMA2 stream could not be read"));
        }
        let result = self.read_some(buf);
        self.failed = result.is_err();
        result
    }
}

fn work(
    queue: &Mutex<Receiver<Task>>,
    results: &Sender<Done>,
    abandoned: &AtomicBool,
    cancel: &CancelToken,
    dictionary: u32,
) {
    loop {
        let task = lock(queue).recv();
        let Ok(Task { number, unit }) = task else {
            return;
        };
        if abandoned.load(Ordering::Relaxed) {
            return;
        }
        let output = if cancel.is_cancelled() {
            Output::failed(Error::Cancelled.into())
        } else {
            catch_unwind(AssertUnwindSafe(|| decode(unit, dictionary)))
                .unwrap_or_else(|_| Output::failed(bad("the LZMA2 decoder failed")))
        };
        if results.send(Done { number, output }).is_err() {
            return;
        }
    }
}

fn decode(unit: Unit, dictionary: u32) -> Output {
    let size = usize::try_from(unit.size).unwrap_or(usize::MAX);
    let mut bytes = Vec::new();
    if bytes.try_reserve_exact(size).is_err() {
        return Output::failed(io::ErrorKind::OutOfMemory.into());
    }
    bytes.resize(size, 0);
    let mut output = unit.reader(dictionary);
    let mut filled = 0;
    let error = loop {
        match output.read(&mut bytes[filled..]) {
            // Given only once it is full and nothing more comes.
            Ok(0) => break None,
            Ok(n) => filled += n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => break Some(error),
        }
    };
    bytes.truncate(filled);
    Output { bytes, error }
}

/// The next byte, or `None` at the end.
fn read_byte(input: &mut Stream) -> io::Result<Option<u8>> {
    let mut byte = [0];
    Ok((read_full(input, &mut byte)? == 1).then_some(byte[0]))
}

/// Reads and keeps the rest of a chunk's header. Returns how much the chunk
/// produces and how many bytes of it are left, or `None` if there is no header.
fn read_header(
    input: &mut Stream,
    control: u8,
    kept: &mut Vec<u8>,
) -> io::Result<Option<(u64, u64)>> {
    let length = match control {
        COPY_AND_RESET | COPY => 2,
        LZMA_NEW_PROPERTIES.. => 5,
        LZMA.. => 4,
        _ => return Ok(None),
    };
    let mut header = [0; 5];
    let got = read_full(input, &mut header[..length])?;
    kept.extend_from_slice(&header[..got]);
    if got < length {
        return Ok(None);
    }
    let [a, b, c, d, _] = header;
    let first = u64::from(u16::from_be_bytes([a, b]));
    Ok(Some(if control < LZMA {
        (first + 1, first + 1)
    } else {
        let size = (u64::from(control & 0x1F) << 16) + first + 1;
        (size, u64::from(u16::from_be_bytes([c, d])) + 1)
    }))
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

fn stopped() -> io::Error {
    io::Error::other(Error::corrupt("the LZMA2 threads stopped"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stream of stored chunks that can be cut every `unit` bytes.
    fn stored(units: usize, unit: usize) -> (Vec<u8>, Vec<u8>) {
        let data: Vec<u8> = (0..units * unit).map(|i| (i / 7 % 251) as u8).collect();
        let mut stream = Vec::new();
        for part in data.chunks(unit) {
            for (i, chunk) in part.chunks(STEP).enumerate() {
                stream.push(if i == 0 { COPY_AND_RESET } else { COPY });
                stream.extend_from_slice(&((chunk.len() - 1) as u16).to_be_bytes());
                stream.extend_from_slice(chunk);
            }
        }
        stream.push(END);
        (stream, data)
    }

    /// Reads it with an allowance far smaller than two of its units, and says
    /// how many units were handed out.
    fn units_handed_out(budget: u64, reads_first: bool) -> u64 {
        let (stream, data) = stored(6, 2 << 20);
        let parallel = Parallel {
            threads: 4,
            memory: 1 << 20,
            stop_at: u64::MAX,
            reads_first,
        };
        let budget = MemoryBudget::new(budget);
        let mut reader = ParallelLzma2::new(
            Box::new(Cursor::new(stream)),
            1 << 16,
            parallel,
            budget.clone(),
            CancelToken::new(),
        );
        let mut read = Vec::new();
        reader.read_to_end(&mut read).unwrap();
        assert_eq!(read, data);
        let handed_out = reader.handed_out;
        drop(reader);
        assert_eq!(
            budget.available(),
            budget.total(),
            "all of it is given back"
        );
        handed_out
    }

    #[test]
    fn parts_larger_than_planned_for_are_side_by_side_if_the_budget_allows() {
        for reads_first in [false, true] {
            assert_eq!(units_handed_out(1 << 30, reads_first), 6);
            // Not even two of them fit, so it is read in order.
            assert_eq!(units_handed_out(4 << 20, reads_first), 0);
        }
    }
}
