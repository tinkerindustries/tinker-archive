//! Decoding blocks: passwords, checksums, and sharing the threads and the
//! memory between blocks and the inside of a block.
//!
//! A block is decoded once, from its start to the last file wanted of it, by
//! one thread. Different blocks are decoded side by side. Threads that are left
//! over go into the blocks' LZMA2 streams.
//!
//! What is decoded only to get past it counts towards the sink's limits like
//! what is written: [`Sink::discard`] is told before it is decoded.

use std::collections::{HashMap, HashSet};
use std::io::{self, Cursor, Read};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use super::aes::KeyCache;
use super::coders::{Decode, Stream, blames_data, decode_error, read_full};
use super::lzma2::Parallel;
use super::model::{Block, Method, Model, lzma2_dictionary};
use super::source::Source;
use crate::entry::{Entry, EntryKind};
use crate::error::{Damage, Error, Limit, Result};
use crate::job::JobContext;
use crate::password::{Password, Rejection, Trial};
use crate::schedule::run_ordered;
use crate::sink::{EntryWriter, Pipeline, Sink, Ticket};
use crate::util::lock;

/// Enough of a block to tell a wrong password by.
const PEEK: u64 = 256 * 1024;
/// Entries with no data that one thread takes at a time.
const RUN: usize = 256;
const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;
/// Listing decodes no further into a block, for the sake of a link's target,
/// than this many times the archive's size, or [`GIB`] if that is more.
const LIST_RATIO: u64 = 1000;

/// What reading the contents of an archive takes.
pub(super) struct Reading<'a> {
    pub(super) source: &'a Arc<Source>,
    pub(super) job: &'a JobContext,
    pub(super) model: &'a Model,
    pub(super) keys: &'a KeyCache,
    /// Passwords that a checksum has agreed with.
    pub(super) proven: &'a Mutex<Vec<Password>>,
}

/// A block being decoded.
struct Opened {
    stream: Stream,
    /// The password, until a checksum agrees with it.
    unproven: Option<Password>,
    /// Bytes read from the stream.
    position: u64,
    /// Where the walk through the block's files has got to.
    at: usize,
    offset: u64,
    /// The sink has been told of everything skipped before here.
    counted: u64,
}

impl Opened {
    fn new(stream: Stream, unproven: Option<Password>) -> Self {
        Self {
            stream,
            unproven,
            position: 0,
            at: 0,
            offset: 0,
            counted: 0,
        }
    }
}

/// The extraction that reading link targets is part of.
pub(super) struct Counting<'a> {
    pub(super) sink: &'a Sink,
    /// The entries chosen.
    pub(super) selected: &'a HashSet<usize>,
}

/// The targets read, and how far into each block the sink was told of.
#[derive(Default)]
pub(super) struct Links {
    pub(super) targets: HashMap<usize, Vec<u8>>,
    pub(super) counted: HashMap<usize, u64>,
}

/// How copying one file went.
enum Copied {
    Done,
    /// The file is bad; the block goes on.
    BadFile(Error),
    /// Nothing more comes out of the block.
    BadBlock(Error),
}

/// Whether an error is the job's end rather than one block's.
fn ends_job(error: &Error) -> bool {
    matches!(
        error,
        Error::Cancelled | Error::Io { .. } | Error::LimitExceeded(_) | Error::NoSpace
    )
}

impl Reading<'_> {
    fn decode<'b>(
        &'b self,
        block: &'b Block,
        password: Option<&'b Password>,
        parallel: Option<Parallel>,
    ) -> Result<Stream> {
        Decode {
            source: self.source,
            job: self.job,
            block,
            keys: self.keys,
            password,
            parallel,
        }
        .open()
    }

    fn is_proven(&self, password: &Password) -> bool {
        lock(self.proven).contains(password)
    }

    fn prove(&self, password: &Password) {
        let mut proven = lock(self.proven);
        if !proven.contains(password) {
            proven.push(password.clone());
        }
    }

    /// Starts on a block, asking for its password if it has one. `first` is the
    /// entry the question is about.
    fn open(&self, index: usize, first: usize, parallel: Option<Parallel>) -> Result<Opened> {
        let block = &self.model.blocks[index];
        // No password helps with a method there is no decoder for.
        if !block.encrypted || block.unsupported.is_some() {
            return Ok(Opened::new(self.decode(block, None, parallel)?, None));
        }
        let name = &self.model.files[first].name;
        let (stream, unproven) = self
            .job
            .unlock(self.source.path(), Some(name), |password| {
                match self.try_password(block, password, parallel) {
                    Ok(found) => Ok(Trial::Opened(found)),
                    Err(error) if blames_data(&error) => Ok(Trial::Rejected(Rejection::MaybeWrong)),
                    Err(error) => Err(error),
                }
            })?;
        Ok(Opened::new(stream, unproven))
    }

    /// Decodes the start of an encrypted block, and checks the checksums of the
    /// files that lie in it. Returns the stream from its start again, and the
    /// password if nothing could confirm it.
    fn try_password(
        &self,
        block: &Block,
        password: &Password,
        parallel: Option<Parallel>,
    ) -> Result<(Stream, Option<Password>)> {
        let mut stream = self.decode(block, Some(password), parallel)?;
        let size = block.coders[block.root].size.min(PEEK);
        let mut start = vec![0; size as usize];
        if read_full(&mut stream, &mut start).map_err(decode_error)? != start.len() {
            return Err(Error::corrupt("the block ends too early"));
        }

        let mut confirmed = false;
        let mut offset = 0_u64;
        for &file in &block.files {
            let file = &self.model.files[file];
            let Some(data) = start
                .get(offset as usize..)
                .and_then(|rest| rest.get(..usize::try_from(file.size).ok()?))
            else {
                break;
            };
            offset += file.size;
            if !file.has_crc || data.is_empty() {
                continue;
            }
            if u64::from(crc32fast::hash(data)) != file.crc {
                // After one that agreed, this is damage, and is found again.
                if confirmed {
                    break;
                }
                return Err(Error::Corrupt(Damage::Checksum));
            }
            confirmed = true;
        }

        let known = self.is_proven(password);
        if !confirmed && !known && !block.notices_wrong_key() {
            // Noise would pass so far. Decode the whole first file, one
            // decoder at a time, then start over.
            let Some(first) = block.files.first().map(|&file| &self.model.files[file]) else {
                return Ok((stream, Some(password.clone())));
            };
            if first.has_crc {
                drop(stream);
                let mut check = self.decode(block, Some(password), None)?;
                let crc = self.hash(&mut check, first.size)?;
                if u64::from(crc) != first.crc {
                    return Err(Error::Corrupt(Damage::Checksum));
                }
                drop(check);
                self.prove(password);
                return Ok((self.decode(block, Some(password), parallel)?, None));
            }
        }
        if confirmed {
            self.prove(password);
        }
        let unproven = (!confirmed && !known).then(|| password.clone());
        Ok((Box::new(Cursor::new(start).chain(stream)), unproven))
    }

    /// The checksum of the next `size` bytes.
    fn hash(&self, stream: &mut Stream, size: u64) -> Result<u32> {
        let mut hasher = crc32fast::Hasher::new();
        let mut left = size;
        let mut buffer = vec![0; 64 * 1024];
        while left > 0 {
            self.job.check_cancelled()?;
            let wanted = buffer
                .len()
                .min(usize::try_from(left).unwrap_or(usize::MAX));
            let n = stream.read(&mut buffer[..wanted]).map_err(decode_error)?;
            if n == 0 {
                return Err(Error::corrupt("the block ends too early"));
            }
            hasher.update(&buffer[..n]);
            left -= n as u64;
        }
        Ok(hasher.finalize())
    }

    /// Reads past the files before `file`, and returns its size.
    fn advance(
        &self,
        opened: &mut Opened,
        block: &Block,
        file: usize,
        sink: Option<&Sink>,
    ) -> Result<u64> {
        while let Some(&next) = block.files.get(opened.at)
            && next != file
        {
            opened.offset += self.model.files[next].size;
            opened.at += 1;
        }
        let mut left = opened.offset - opened.position;
        let uncounted = opened
            .offset
            .saturating_sub(opened.position.max(opened.counted));
        if let Some(sink) = sink
            && uncounted > 0
        {
            sink.discard(uncounted)?;
        }
        let mut buffer = vec![0; 64 * 1024];
        while left > 0 {
            self.job.check_cancelled()?;
            let wanted = buffer
                .len()
                .min(usize::try_from(left).unwrap_or(usize::MAX));
            let n = opened
                .stream
                .read(&mut buffer[..wanted])
                .map_err(decode_error)?;
            if n == 0 {
                return Err(Error::corrupt("the block ends too early"));
            }
            opened.position += n as u64;
            left -= n as u64;
        }
        Ok(self.model.files[file].size)
    }

    /// A data error in a block whose password nothing has confirmed may as well
    /// be the password.
    fn blame(opened: &Opened, error: Error) -> Error {
        if opened.unproven.is_some() && blames_data(&error) {
            Error::WrongPassword { certain: false }
        } else {
            error
        }
    }

    fn copy(
        &self,
        opened: &mut Opened,
        block: &Block,
        file: usize,
        output: &mut EntryWriter<'_>,
        sink: &Sink,
    ) -> Result<Copied> {
        let bad_block = |opened: &Opened, error: Error| {
            if ends_job(&error) {
                Err(error)
            } else {
                Ok(Copied::BadBlock(Self::blame(opened, error)))
            }
        };
        let size = match self.advance(opened, block, file, Some(sink)) {
            Ok(size) => size,
            Err(error) => return bad_block(opened, error),
        };
        let mut data = Hashed {
            inner: (&mut opened.stream).take(size),
            hasher: crc32fast::Hasher::new(),
            count: 0,
        };
        let result = output.copy_from(&mut data);
        let (count, crc) = (data.count, data.hasher.finalize());
        opened.position += count;
        match result? {
            Err(error) => bad_block(opened, decode_error(error)),
            Ok(_) if count < size => bad_block(opened, Error::corrupt("the block ends too early")),
            Ok(_) => {
                let file = &self.model.files[file];
                if file.has_crc && u64::from(crc) != file.crc {
                    let error = Self::blame(opened, Error::Corrupt(Damage::Checksum));
                    return Ok(Copied::BadFile(error));
                }
                if file.has_crc
                    && size > 0
                    && let Some(password) = opened.unproven.take()
                {
                    self.prove(&password);
                }
                Ok(Copied::Done)
            }
        }
    }

    /// The targets of symbolic links, which are stored as the links' data. A
    /// link that cannot be read is left out. Part of an extraction, what is
    /// decoded counts towards its limits and a password is asked for if one is
    /// needed. Listing does neither, so it only goes so far.
    pub(super) fn links(&self, links: &[usize], counting: Option<Counting<'_>>) -> Result<Links> {
        let mut found = Links::default();
        let mut rest = links;
        while let Some((&first, _)) = rest.split_first() {
            let Some(index) = self.model.block_of[first] else {
                rest = &rest[1..];
                continue;
            };
            let count = rest
                .iter()
                .take_while(|&&file| self.model.block_of[file] == Some(index))
                .count();
            let (these, after) = rest.split_at(count);
            rest = after;

            let block = &self.model.blocks[index];
            let memory = match block.memory() {
                Ok(memory) if block.unsupported.is_none() => memory,
                _ => continue,
            };
            if memory > self.job.memory().total() {
                continue;
            }

            // How far the block is read, and what of that is not written.
            let last = these.last().copied().unwrap_or(first);
            let mut end = 0_u64;
            let mut unwritten = 0_u64;
            for &file in &block.files {
                let size = self.model.files[file].size;
                end = end.saturating_add(size);
                let written = counting.as_ref().is_some_and(|counting| {
                    counting.selected.contains(&file) && links.binary_search(&file).is_err()
                });
                if !written {
                    unwritten = unwritten.saturating_add(size);
                }
                if file == last {
                    break;
                }
            }
            match &counting {
                Some(counting) => {
                    counting.sink.discard(unwritten)?;
                    found.counted.insert(index, end);
                }
                None if end > self.source.total().saturating_mul(LIST_RATIO).max(GIB) => continue,
                None => {}
            }

            let _memory = self.job.memory().reserve(memory, self.job.cancel_token())?;
            let opened = if block.encrypted && counting.is_none() {
                let proven = lock(self.proven).clone();
                proven
                    .iter()
                    .find_map(|password| self.try_password(block, password, None).ok())
                    .map(|(stream, unproven)| Opened::new(stream, unproven))
                    .ok_or(Error::PasswordRequired)
            } else {
                self.open(index, first, None)
            };
            let mut opened = match opened {
                Ok(opened) => opened,
                Err(error) if ends_job(&error) => return Err(error),
                Err(_) => continue,
            };
            for &file in these {
                match self.link(&mut opened, block, file) {
                    Ok(Some(target)) => {
                        found.targets.insert(file, target);
                    }
                    Ok(None) => {}
                    Err(error) if ends_job(&error) => return Err(error),
                    Err(_) => break,
                }
            }
        }
        Ok(found)
    }

    fn link(&self, opened: &mut Opened, block: &Block, file: usize) -> Result<Option<Vec<u8>>> {
        let size = self.advance(opened, block, file, None)?;
        let mut target = Vec::new();
        (&mut opened.stream)
            .take(size)
            .read_to_end(&mut target)
            .map_err(decode_error)?;
        opened.position += target.len() as u64;
        let file = &self.model.files[file];
        let intact = target.len() as u64 == size
            && (!file.has_crc || u64::from(crc32fast::hash(&target)) == file.crc);
        Ok(intact.then_some(target))
    }
}

/// Counts and checksums what passes through.
struct Hashed<R> {
    inner: R,
    hasher: crc32fast::Hasher,
    count: u64,
}

impl<R: Read> Read for Hashed<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.hasher.update(&buf[..n]);
        self.count += n as u64;
        Ok(n)
    }
}

/// A claimed entry.
struct Claimed {
    file: usize,
    ticket: Ticket,
    /// Whether its data has to be decoded.
    data: bool,
}

/// A block opened before its turn, and its number.
type Early = (usize, Result<Opened>);

/// What one thread takes at a time: the entries of one block, in order.
struct Group {
    block: Option<usize>,
    entries: Vec<Claimed>,
}

/// Where entries are started.
#[derive(Clone, Copy)]
enum Output<'a, 'p> {
    Sink(&'a Sink),
    Pipeline(&'a Pipeline<'p>),
}

impl<'a> Output<'a, '_> {
    fn open(self, ticket: Ticket) -> Result<EntryWriter<'a>> {
        match self {
            Self::Sink(sink) => sink.open(ticket),
            Self::Pipeline(pipeline) => pipeline.open(ticket),
        }
    }
}

/// What a part of `unit` bytes holds while it is decoded: its output, a
/// dictionary and its packed data, taken to have shrunk as the whole stream
/// did, with an eighth to spare. The decoder keeps to its allowance by what
/// parts really cost, so a wrong guess costs speed and not memory.
fn part_memory(unit: u64, dictionary: u64, packed: u64, unpacked: u64) -> u64 {
    let share = u128::from(unit) * u128::from(packed) / u128::from(unpacked.max(1));
    let share = u64::try_from(share).unwrap_or(u64::MAX).min(unit);
    let part = unit
        .saturating_add(dictionary.min(unit))
        .saturating_add(share);
    part.saturating_add(part / 8)
}

/// The most files a block may have for the thread that reads it to decode its
/// first LZMA2 unit.
const READS_FIRST: usize = 1000;

/// A block with files to decode.
struct Wanted {
    index: usize,
    /// Bytes to decode: up to the end of the last file wanted.
    size: u64,
    /// The most memory decoding it on one thread takes.
    memory: u64,
    /// How far apart its LZMA2 stream is likely to be cut, or 0 if it has
    /// none.
    unit: u64,
    /// What one such part is likely to hold in memory while it is decoded.
    part: u64,
}

/// How the threads and memory are shared out.
struct Plan {
    /// Threads that each take a block.
    workers: usize,
    /// Whether files are written by other threads than decode them.
    pipelined: bool,
    /// Threads and memory for the inside of the blocks that get any.
    inside: HashMap<usize, Parallel>,
    /// Memory to reserve for all of it.
    memory: u64,
}

impl Reading<'_> {
    /// Extracts the entries of `selected`, which are those chosen, in archive
    /// order.
    pub(super) fn extract(
        &self,
        selected: Vec<Entry>,
        sink: &Sink,
        counted: &HashMap<usize, u64>,
    ) -> Result<()> {
        let progress = self.job.progress();
        progress.start(self.source.total());
        progress
            .entries_total
            .store(selected.len() as u64, Ordering::Relaxed);
        let output = selected
            .iter()
            .filter(|entry| entry.kind == EntryKind::File && !sink.skips(entry))
            .fold(0_u64, |sum, entry| {
                sum.saturating_add(entry.size.unwrap_or(0))
            });
        progress.output_total.store(output, Ordering::Relaxed);

        // Everything that could refuse the job is asked before anything is
        // written.
        let plan = self.plan(&selected)?;
        let _memory = self
            .job
            .memory()
            .reserve(plan.memory, self.job.cancel_token())?;

        // A large block starts decoding now: claiming the entries of one with
        // many files takes a good part of the time it takes to decode it.
        let early = Mutex::new(self.open_early(&selected, &plan.inside));

        // All entries are claimed first. The sink only waits during a claim
        // when it moves its output into a folder half way, which it does not do
        // for an archive that lists cheaply.
        let mut groups: Vec<Group> = Vec::new();
        for entry in &selected {
            let file = entry.index as usize;
            let Some(ticket) = sink.claim(entry)? else {
                continue;
            };
            let data = entry.kind == EntryKind::File && self.model.block_of[file].is_some();
            let block = self.model.block_of[file].filter(|_| data);
            let fits = groups
                .last()
                .is_some_and(|group| match (group.block, block) {
                    (Some(current), Some(new)) => current == new,
                    (None, _) => group.entries.len() < RUN,
                    (Some(_), None) => true,
                });
            if !fits {
                groups.push(Group {
                    block: None,
                    entries: Vec::new(),
                });
            }
            if let Some(group) = groups.last_mut() {
                group.block = group.block.or(block);
                group.entries.push(Claimed { file, ticket, data });
            }
        }

        if plan.pipelined {
            sink.pipelined(|pipeline| {
                run_ordered(plan.workers, groups, |group| {
                    self.group(
                        group,
                        Output::Pipeline(pipeline),
                        sink,
                        &plan.inside,
                        &early,
                        counted,
                    )
                })
            })
        } else {
            run_ordered(plan.workers, groups, |group| {
                let output = Output::Sink(sink);
                self.group(group, output, sink, &plan.inside, &early, counted)
            })
        }
    }

    /// Opens the first block wanted that several threads decode, if there is
    /// one. An encrypted one waits its turn, so that no password is asked for
    /// before it is known that something will be written.
    fn open_early(&self, selected: &[Entry], inside: &HashMap<usize, Parallel>) -> Option<Early> {
        let (index, file) = selected
            .iter()
            .filter(|entry| entry.kind == EntryKind::File)
            .find_map(|entry| {
                let file = entry.index as usize;
                let index = self.model.block_of[file]?;
                (inside.contains_key(&index) && !self.model.blocks[index].encrypted)
                    .then_some((index, file))
            })?;
        let opened = self.open(index, file, inside.get(&index).copied());
        Some((index, opened))
    }

    /// The blocks that hold the data of `selected`, which is in archive order.
    fn wanted(&self, selected: &[Entry]) -> Result<Vec<Wanted>> {
        // The last file wanted of each block. A block's files are together.
        let mut last: Vec<(usize, usize)> = Vec::new();
        for entry in selected {
            let file = entry.index as usize;
            if entry.kind != EntryKind::File {
                continue;
            }
            let Some(index) = self.model.block_of[file] else {
                continue;
            };
            match last.last_mut() {
                Some(block) if block.0 == index => block.1 = file,
                _ => last.push((index, file)),
            }
        }
        let mut wanted = Vec::with_capacity(last.len());
        for (index, last) in last {
            let block = &self.model.blocks[index];
            let memory = match block.memory() {
                Ok(memory) if block.unsupported.is_none() => memory,
                // It is refused when its turn comes, and takes nothing.
                _ => continue,
            };
            let (mut unit, mut part) = (0, 0);
            for coder in &block.coders {
                if coder.method == Method::Lzma2 {
                    let dictionary = u64::from(lzma2_dictionary(coder)?);
                    // What 7-Zip puts between two places a stream can be cut.
                    unit = unit.max((4 * dictionary).clamp(MIB, 256 * MIB));
                    part = part.max(part_memory(unit, dictionary, block.packed(), coder.size));
                }
            }
            let mut size = 0_u64;
            for &file in &block.files {
                size = size.saturating_add(self.model.files[file].size);
                if file == last {
                    break;
                }
            }
            wanted.push(Wanted {
                index,
                size,
                memory,
                unit,
                part,
            });
        }
        Ok(wanted)
    }

    /// Every block gets a thread, as far as they go. A block with much of the
    /// data also gets threads for its LZMA2 stream, in proportion, and that
    /// many fewer blocks are decoded at once: the two never add up to more
    /// threads than the job has.
    fn plan(&self, selected: &[Entry]) -> Result<Plan> {
        let total = self.job.memory().total();
        let model = self.model.memory();
        let wanted = self.wanted(selected)?;
        let largest = wanted.iter().map(|block| block.memory).max().unwrap_or(0);
        let needed = model.saturating_add(largest);
        if needed > total {
            return Err(Error::LimitExceeded(Limit::Memory { needed, max: total }));
        }
        let room = total - model;
        let threads = self.job.threads().max(1);
        let fit = |memory: u64| {
            usize::try_from(memory / largest.max(1))
                .unwrap_or(usize::MAX)
                .max(1)
        };
        let most = threads.min(wanted.len()).min(fit(room)).max(1);

        let bytes = wanted
            .iter()
            .fold(0_u64, |sum, block| sum.saturating_add(block.size))
            .max(1);
        let shares: Vec<(&Wanted, usize)> = wanted
            .iter()
            .filter(|block| block.unit > 0 && block.size >= 2 * MIB)
            // A block no larger than what 7-Zip puts between two cuts is one
            // part, and threads inside it would have nothing to do. Alone, it
            // is tried all the same: another writer may cut more often.
            .filter(|block| block.size > block.unit || wanted.len() == 1)
            .filter_map(|block| {
                let share = threads as u128 * u128::from(block.size) / u128::from(bytes);
                // No more threads than the stream is likely to have parts.
                let parts = block.size.div_ceil(block.unit).saturating_add(1);
                let share = usize::try_from(share.min(u128::from(parts))).unwrap_or(threads);
                (share >= 2).then_some((block, share))
            })
            .collect();
        let sharing: usize = shares.iter().map(|&(_, share)| share).sum();
        let spare = (room / 4 * 3).saturating_sub(largest.saturating_mul(most as u64));
        let mut inside = HashMap::new();
        let mut extra = 0;
        let mut allowances = 0_u64;
        for (block, share) in shares {
            let fair = spare / sharing as u64 * share as u64;
            let allowance = fair.min((share as u64 + 1) * 3 * block.unit);
            let parts = usize::try_from(allowance / block.part.max(1)).unwrap_or(usize::MAX);
            let share = share.min(parts);
            if share < 2 {
                continue;
            }
            extra += share - 1;
            allowances += allowance;
            let parallel = Parallel {
                threads: share,
                memory: allowance,
                stop_at: block.size,
                // With many files to claim, the threads get on with the first
                // unit in the meantime.
                reads_first: self.model.blocks[block.index].files.len() <= READS_FIRST,
            };
            inside.insert(block.index, parallel);
        }

        let mut workers = most.min(threads.saturating_sub(extra)).max(1);
        // Decoding and writing overlap when one block feeds many files, or when
        // there are threads with no block to decode.
        let solid = wanted
            .iter()
            .any(|block| self.model.blocks[block.index].files.len() > 1);
        let pipelined = solid || workers < threads;
        if pipelined {
            workers = workers.min(fit(room / 4 * 3));
        }
        Ok(Plan {
            workers,
            pipelined,
            inside,
            memory: model + largest * workers as u64 + allowances,
        })
    }

    fn group(
        &self,
        group: Group,
        output: Output<'_, '_>,
        sink: &Sink,
        inside: &HashMap<usize, Parallel>,
        early: &Mutex<Option<Early>>,
        counted: &HashMap<usize, u64>,
    ) -> Result<()> {
        let block = group.block.map(|index| &self.model.blocks[index]);
        let mut opened = None;
        if let Some(index) = group.block
            && let Some(first) = group.entries.iter().find(|entry| entry.data)
        {
            let ready = lock(early).take_if(|(ready, _)| *ready == index);
            let result = match ready {
                Some((_, result)) => result,
                None => self.open(index, first.file, inside.get(&index).copied()),
            };
            opened = Some(match result {
                Err(error) if ends_job(&error) => return Err(error),
                other => other,
            });
            if let Some(Ok(opened)) = &mut opened {
                opened.counted = counted.get(&index).copied().unwrap_or(0);
            }
        }

        for Claimed { file, ticket, data } in group.entries {
            sink.check()?;
            if !data {
                output.open(ticket)?.finish()?;
                continue;
            }
            let (Some(block), Some(state)) = (block, opened.as_mut()) else {
                sink.reject(ticket, Error::corrupt("the entry is in no block"));
                continue;
            };
            let reading = match state {
                Ok(reading) => reading,
                Err(error) => {
                    sink.reject(ticket, error.clone());
                    continue;
                }
            };
            let mut writer = output.open(ticket)?;
            // Skipping costs nothing until a later file is wanted.
            if !writer.wants_data() {
                writer.finish()?;
                continue;
            }
            match self.copy(reading, block, file, &mut writer, sink)? {
                Copied::Done => writer.finish()?,
                Copied::BadFile(error) => writer.fail(error),
                Copied::BadBlock(error) => {
                    writer.fail(error.clone());
                    *state = Err(error);
                }
            }
        }
        Ok(())
    }
}
