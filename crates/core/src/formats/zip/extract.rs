//! Decoding entries, several at a time.
//!
//! Entries are claimed in archive order, lazily, and handed to the workers in
//! runs: many small files to one worker, so that they share a read, and a large
//! file to a worker of its own.
//!
//! An entry that fits is decoded in one step, with libdeflate, and checked
//! before any of it is written. A larger one is streamed, and checked before it
//! is finished.

use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use libdeflater::{Crc, DecompressionError, Decompressor, crc32};
use zeroize::Zeroizing;

use super::crypto::{self, AES_MAC, AES_VERIFIER, AesReader, ZIPCRYPTO_HEADER, ZipCrypto};
use super::decode::{self, Failure, Memory, Method};
use super::volumes::Source;
use super::wrapped::WRAP;
use super::{ZipArchive, extra, records};
use crate::archive::Selection;
use crate::cp437;
use crate::entry::{Entry, EntryKind, EntryPath};
use crate::error::{Damage, Error, Result};
use crate::job::{JobContext, MemoryReservation};
use crate::password::{Password, Rejection, Trial};
use crate::schedule;
use crate::sink::{EntryWriter, Sink, Ticket};
use crate::util::lock;

/// Data up to this size, packed and unpacked, is decoded whole in buffers that a
/// worker keeps.
const SMALL: u64 = 1 << 20;
/// Larger deflate data is decoded whole, which is faster for one core, while what
/// all workers hold for that stays within this much, packed and unpacked, and the
/// memory budget has room. Otherwise it is streamed.
const WHOLE_AT_ONCE: u64 = 192 << 20;
/// The most entries decoded whole at once, small ones aside. With many medium
/// entries on many threads, more of them was slower (docs/benchmarks.md).
const WHOLE_ENTRIES: u32 = 4;
/// How much is read ahead for a run of small entries.
const READ_AHEAD: u64 = 1 << 20;
/// Read buffer of a streamed entry.
const INPUT_BUFFER: u64 = 128 << 10;
/// Output buffer of a streamed entry.
const COPY_BUFFER: usize = 256 << 10;
/// Most entries and bytes of one run.
const RUN_ENTRIES: usize = 32;
const RUN_BYTES: u64 = 1 << 20;
/// An entry encrypted with the old cipher and no larger than this is decoded to
/// check a password before it is believed.
const VERIFY: u64 = 16 << 20;
/// The longest link target read.
const MAX_TARGET: u64 = 32 * 1024;

/// What the entries being decoded whole, other than small ones, hold.
#[derive(Clone, Copy, Default)]
struct Held {
    bytes: u64,
    entries: u32,
}

/// A share of [`WHOLE_AT_ONCE`] and of the memory budget, for one entry.
struct Whole<'a> {
    held: &'a Mutex<Held>,
    bytes: u64,
    reserved: Option<MemoryReservation>,
}

impl<'a> Whole<'a> {
    /// A place for one more entry of `bytes`, if there is one. Dropping it gives
    /// it back.
    fn take(held: &'a Mutex<Held>, bytes: u64) -> Option<Self> {
        let mut now = lock(held);
        let total = now.bytes.checked_add(bytes)?;
        let at_once = crate::util::test_setting("TKA_WHOLE_CAP");
        let at_once = at_once.map_or(WHOLE_AT_ONCE, |mib| mib.saturating_mul(1 << 20));
        let most = crate::util::test_setting("TKA_WHOLE_COUNT");
        let most = most.map_or(WHOLE_ENTRIES, |n| n.min(u64::from(u32::MAX)) as u32);
        if total > at_once || now.entries >= most {
            return None;
        }
        now.bytes = total;
        now.entries += 1;
        Some(Self {
            held,
            bytes,
            reserved: None,
        })
    }
}

impl Drop for Whole<'_> {
    fn drop(&mut self) {
        let mut held = lock(self.held);
        held.bytes -= self.bytes;
        held.entries -= 1;
    }
}

/// How far one entry's error reaches.
enum Stop {
    Entry(Error),
    Job(Error),
}

/// Why the archive's own file could not be read.
fn archive_error(archive: &ZipArchive, error: io::Error) -> Error {
    match archive.paths.first() {
        Some(path) => Error::from_read(error, path),
        None => Error::Truncated,
    }
}

fn read_error(archive: &ZipArchive, error: io::Error) -> Stop {
    Stop::Job(archive_error(archive, error))
}

fn damaged(detail: &str) -> Stop {
    Stop::Entry(Error::corrupt(detail))
}

/// Where a worker reads and decodes.
pub(super) struct Worker {
    source: Source,
    inflate: Decompressor,
    /// Bytes of the archive from `window_start`.
    window: Vec<u8>,
    window_start: u64,
    packed: Vec<u8>,
    unpacked: Vec<u8>,
    copy: Vec<u8>,
}

impl Worker {
    pub(super) fn new(archive: &ZipArchive, job: &JobContext) -> Self {
        Self {
            source: Source::new(archive.volumes.clone(), job),
            inflate: Decompressor::new(),
            window: Vec::new(),
            window_start: 0,
            packed: Vec::new(),
            unpacked: Vec::new(),
            copy: Vec::new(),
        }
    }
}

/// `length` bytes at `offset`, at most a little over [`SMALL`], from the window,
/// which is refilled with as much as is wanted up to `until`.
fn window<'a>(
    source: &mut Source,
    window: &'a mut Vec<u8>,
    start: &mut u64,
    offset: u64,
    length: usize,
    until: u64,
) -> io::Result<&'a [u8]> {
    let held = offset
        .checked_sub(*start)
        .and_then(|at| usize::try_from(at).ok())
        .filter(|&at| {
            at.checked_add(length)
                .is_some_and(|end| end <= window.len())
        });
    let at = match held {
        Some(at) => at,
        None => {
            let ahead = until.saturating_sub(offset).min(READ_AHEAD) as usize;
            window.clear();
            window.resize(length.max(ahead), 0);
            *start = offset;
            if let Err(e) = source.read_at(offset, window) {
                window.clear();
                return Err(e);
            }
            0
        }
    };
    Ok(&window[at..at + length])
}

enum Cipher {
    None,
    ZipCrypto {
        state: ZipCrypto,
        /// The keys straight from the password, which identify it.
        keys: ZipCrypto,
    },
    Aes(Box<AesReader>),
}

/// An entry's data, ready to be decoded.
struct Data {
    method: Method,
    /// Where the compressed data starts, after any encryption header.
    start: u64,
    length: u64,
    size: u64,
    crc: Option<u32>,
    cipher: Cipher,
    /// Whether the true size may be `size` and a multiple of 4 GiB.
    wraps: bool,
    /// Reading ahead up to here is worthwhile.
    until: u64,
}

/// Where decoded data goes.
trait Output {
    /// False once there is no point in decoding further.
    fn wanted(&self) -> bool {
        true
    }
    fn put(&mut self, data: &[u8]) -> Result<()>;
}

impl Output for EntryWriter<'_> {
    fn wanted(&self) -> bool {
        self.wants_data()
    }

    fn put(&mut self, data: &[u8]) -> Result<()> {
        self.write_chunk(data)
    }
}

impl Output for Vec<u8> {
    fn put(&mut self, data: &[u8]) -> Result<()> {
        self.extend_from_slice(data);
        Ok(())
    }
}

/// For checking a password.
struct Nowhere;

impl Output for Nowhere {
    fn put(&mut self, _: &[u8]) -> Result<()> {
        Ok(())
    }
}

/// What the workers of one job share.
struct Context<'a> {
    archive: &'a ZipArchive,
    job: &'a JobContext,
    /// Passwords of the old cipher that have decoded an entry, as keys.
    proven: Mutex<Vec<ZipCrypto>>,
    /// Bytes held by entries larger than [`SMALL`] that are being decoded whole.
    whole: Mutex<Held>,
}

impl<'a> Context<'a> {
    fn new(archive: &'a ZipArchive, job: &'a JobContext) -> Self {
        Self {
            archive,
            job,
            proven: Mutex::default(),
            whole: Mutex::default(),
        }
    }

    /// Finds the data of an entry and, if it is encrypted, the password for it.
    fn prepare(&self, worker: &mut Worker, index: usize, name: &str) -> Result<Data, Stop> {
        let archive = self.archive;
        let member = &archive.members[index];
        let record = archive.record(index).map_err(Stop::Entry)?;
        if let Some(fault) = member.fault {
            return Err(damaged(fault));
        }
        // PKWARE's strong encryption, and an encrypted directory.
        if record.flags & (1 << 6 | 1 << 13) != 0 {
            return Err(Stop::Entry(Error::UnsupportedMethod {
                method: "pkware-strong-encryption".into(),
            }));
        }
        let encrypted = record.flags & 1 != 0;
        let aes = match record.method {
            decode::AES => match extra::aes(record.extra) {
                Some(aes) if encrypted => Some(aes),
                _ => return Err(damaged("an AES entry does not say how it is encrypted")),
            },
            _ => None,
        };
        let code = aes.map_or(record.method, |aes| aes.method);
        let method = Method::from_code(code).ok_or_else(|| {
            Stop::Entry(Error::UnsupportedMethod {
                method: decode::method_name(code).into_owned(),
            })
        })?;

        let until = member.limit;
        let header = window(
            &mut worker.source,
            &mut worker.window,
            &mut worker.window_start,
            member.offset,
            records::LOCAL_LENGTH.min(until.saturating_sub(member.offset) as usize),
            until,
        )
        .map_err(|e| read_error(archive, e))?;
        let header_length = header
            .try_into()
            .ok()
            .and_then(records::local_header_length);
        let Some(header_length) = header_length else {
            // Either there is none, or another entry starts inside it.
            return Err(damaged(
                "there is no local header, or entries overlap, as in a zip bomb",
            ));
        };
        let start = member
            .offset
            .checked_add(header_length)
            .filter(|start| {
                start
                    .checked_add(member.compressed)
                    .is_some_and(|end| end <= until)
            })
            .ok_or_else(|| damaged("the entry's data overlaps the next, as in a zip bomb"))?;

        let mut data = Data {
            method,
            start,
            length: member.compressed,
            size: member.uncompressed,
            crc: (aes.is_none_or(|aes| aes.version == 1)).then_some(record.crc),
            cipher: Cipher::None,
            wraps: member.wraps,
            until,
        };
        if encrypted {
            match aes {
                Some(aes) => self.unlock_aes(worker, &mut data, aes, name)?,
                None => {
                    // The last header byte repeats the CRC, or the time if the
                    // CRC was not known when the header was written.
                    let check = if record.flags & (1 << 3) != 0 {
                        (record.time >> 8) as u8
                    } else {
                        (record.crc >> 24) as u8
                    };
                    self.unlock_zipcrypto(worker, &mut data, check, name)?;
                }
            }
        }
        // Encrypted, a stored entry's length was not known until now.
        if data.wraps && method == Method::Stored && is_wrapped_size(data.length, data.size) {
            data.size = data.length;
        }
        if method == Method::Stored && data.length != data.size {
            return Err(damaged("a stored entry has two different sizes"));
        }
        Ok(data)
    }

    fn read_header(&self, worker: &mut Worker, data: &Data, header: &mut [u8]) -> Result<(), Stop> {
        worker
            .source
            .read_at(data.start, header)
            .map_err(|e| read_error(self.archive, e))
    }

    fn unlock_aes(
        &self,
        worker: &mut Worker,
        data: &mut Data,
        aes: extra::Aes,
        name: &str,
    ) -> Result<(), Stop> {
        let salt_length = crypto::aes_salt_length(aes.strength);
        data.length = data
            .length
            .checked_sub(crypto::aes_overhead(aes.strength))
            .ok_or_else(|| damaged("an encrypted entry is too short"))?;
        let mut header = vec![0; salt_length + AES_VERIFIER];
        self.read_header(worker, data, &mut header)?;
        let (salt, verifier) = header.split_at(salt_length);
        let verifier = [verifier[0], verifier[1]];
        data.start += header.len() as u64;
        let cipher = self.unlock(name, |password| {
            for bytes in encodings(password) {
                if let Some(reader) = AesReader::open(&bytes, salt, &verifier, aes.strength) {
                    return Ok(Trial::Opened(reader));
                }
            }
            Ok(Trial::Rejected(Rejection::Wrong))
        })?;
        data.cipher = Cipher::Aes(Box::new(cipher));
        Ok(())
    }

    fn unlock_zipcrypto(
        &self,
        worker: &mut Worker,
        data: &mut Data,
        check: u8,
        name: &str,
    ) -> Result<(), Stop> {
        data.length = data
            .length
            .checked_sub(ZIPCRYPTO_HEADER as u64)
            .ok_or_else(|| damaged("an encrypted entry is too short"))?;
        let mut header = [0; ZIPCRYPTO_HEADER];
        self.read_header(worker, data, &mut header)?;
        data.start += ZIPCRYPTO_HEADER as u64;
        let cipher = self.unlock(name, |password| {
            let mut rejection = Rejection::Wrong;
            for bytes in encodings(password) {
                let Some(state) = ZipCrypto::open(&bytes, &header, check) else {
                    continue;
                };
                let keys = ZipCrypto::new(&bytes);
                // The header lets one wrong password in 256 through, so decode
                // the entry before believing one that has not decoded any.
                if data.size <= VERIFY
                    && data.length <= VERIFY
                    && !lock(&self.proven).contains(&keys)
                {
                    let trial = Data {
                        cipher: Cipher::ZipCrypto {
                            state: state.clone(),
                            keys: keys.clone(),
                        },
                        ..*data
                    };
                    match self.decode(worker, trial, &mut Nowhere) {
                        Ok(()) => {}
                        Err(Stop::Entry(_)) => {
                            rejection = Rejection::MaybeWrong;
                            continue;
                        }
                        Err(Stop::Job(e)) => return Err(e),
                    }
                }
                return Ok(Trial::Opened(Cipher::ZipCrypto { state, keys }));
            }
            Ok(Trial::Rejected(rejection))
        })?;
        data.cipher = cipher;
        Ok(())
    }

    fn unlock<T>(
        &self,
        name: &str,
        try_password: impl FnMut(&Password) -> Result<Trial<T>>,
    ) -> Result<T, Stop> {
        let Some(path) = self.archive.paths.first() else {
            return Err(Stop::Entry(Error::PasswordRequired));
        };
        self.job
            .unlock(path, Some(name), try_password)
            .map_err(|error| match error {
                Error::PasswordRequired | Error::WrongPassword { .. } => Stop::Entry(error),
                other => Stop::Job(other),
            })
    }

    /// Decodes an entry into `output`, and checks it: the authentication code,
    /// the size and the CRC.
    fn decode(&self, worker: &mut Worker, data: Data, output: &mut dyn Output) -> Result<(), Stop> {
        let keys = match &data.cipher {
            Cipher::ZipCrypto { keys, .. } => Some(keys.clone()),
            _ => None,
        };
        let done = match self.whole_memory(&data) {
            Some(_memory) => self.decode_whole(worker, data, output),
            None => self.decode_stream(worker, data, output),
        };
        let Some(keys) = keys else {
            return done;
        };
        let mut proven = lock(&self.proven);
        match done {
            Ok(()) => {
                if !proven.contains(&keys) {
                    proven.push(keys);
                }
                Ok(())
            }
            // The old cipher cannot tell a wrong password from damage, unless
            // the password is known to be the right one.
            Err(Stop::Entry(Error::Corrupt(_))) if !proven.contains(&keys) => {
                Err(Stop::Entry(Error::WrongPassword { certain: false }))
            }
            other => other,
        }
    }

    /// Whether to decode in one step, and the budget it takes to.
    fn whole_memory(&self, data: &Data) -> Option<Option<Whole<'_>>> {
        if !matches!(data.method, Method::Stored | Method::Deflate) {
            return None;
        }
        // If it turns out longer it is read again, which only plain data can be.
        if data.wraps && !matches!(data.cipher, Cipher::None) {
            return None;
        }
        if data.length <= SMALL && data.size <= SMALL {
            return Some(None);
        }
        // Deflate cannot expand more than about 1032 times, so a larger size is
        // a lie, and not one to allocate for.
        if data.method != Method::Deflate || data.size > data.length.saturating_mul(1032) + 1024 {
            return None;
        }
        // Never wait: streaming needs next to nothing.
        let wanted = data.length.saturating_add(data.size);
        let memory = self.job.memory();
        if wanted.saturating_add(self.archive.held) > memory.total() / 2 {
            return None;
        }
        let mut share = Whole::take(&self.whole, wanted)?;
        share.reserved = Some(memory.try_reserve(wanted)?);
        Some(Some(share))
    }

    fn decode_whole(
        &self,
        worker: &mut Worker,
        data: Data,
        output: &mut dyn Output,
    ) -> Result<(), Stop> {
        let archive = self.archive;
        let small = data.length <= SMALL && data.size <= SMALL;
        // Together no more than `WHOLE_AT_ONCE`.
        let (length, size) = (data.length as usize, data.size as usize);
        let again = data.wraps.then_some(Data {
            cipher: Cipher::None,
            ..data
        });
        let Worker {
            source,
            inflate,
            window: held,
            window_start,
            packed,
            unpacked,
            ..
        } = worker;
        // Buffers for a large entry are freed with it.
        let (mut large_packed, mut large_unpacked) = (Vec::new(), Vec::new());
        let (packed, unpacked) = if small {
            (packed, unpacked)
        } else {
            (&mut large_packed, &mut large_unpacked)
        };

        let input: &[u8] = if small && matches!(data.cipher, Cipher::None) {
            window(source, held, window_start, data.start, length, data.until)
                .map_err(|e| read_error(archive, e))?
        } else {
            packed.clear();
            packed.resize(length, 0);
            source
                .read_at(data.start, packed)
                .map_err(|e| read_error(archive, e))?;
            match data.cipher {
                Cipher::None => {}
                Cipher::ZipCrypto { mut state, .. } => state.decrypt(packed),
                Cipher::Aes(mut reader) => {
                    reader.decrypt(packed);
                    let mut code = [0; AES_MAC];
                    source
                        .read_at(data.start + data.length, &mut code)
                        .map_err(|e| read_error(archive, e))?;
                    // Before anything is made of the data.
                    if !reader.authentic(&code) {
                        return Err(Stop::Entry(Error::Corrupt(Damage::Checksum)));
                    }
                }
            }
            packed
        };

        let decoded: &[u8] = if data.method == Method::Stored {
            input
        } else {
            if unpacked.len() < size {
                unpacked.resize(size, 0);
            }
            match inflate.deflate_decompress(input, &mut unpacked[..size]) {
                Ok(produced) if produced == size => &unpacked[..size],
                Ok(_) => return Err(damaged("an entry has less data than it says")),
                Err(DecompressionError::InsufficientSpace) => {
                    return match again {
                        Some(again) => self.decode_stream(worker, again, output),
                        None => Err(damaged("an entry has more data than it says")),
                    };
                }
                Err(DecompressionError::BadData) => {
                    return Err(damaged("the compressed data is not valid"));
                }
            }
        };
        if data.crc.is_some_and(|crc| crc != crc32(decoded)) {
            return Err(Stop::Entry(Error::Corrupt(Damage::Checksum)));
        }
        output.put(decoded).map_err(Stop::Job)
    }

    fn decode_stream(
        &self,
        worker: &mut Worker,
        data: Data,
        output: &mut dyn Output,
    ) -> Result<(), Stop> {
        let archive = self.archive;
        let Worker { source, copy, .. } = worker;
        copy.resize(COPY_BUFFER, 0);
        let mut region = Region {
            source,
            at: data.start,
            left: data.length,
            cipher: data.cipher,
            failed: None,
        };
        let mut crc = Crc::new();
        let mut produced = 0;

        let decoding = (|| {
            let buffer = data.length.clamp(1, INPUT_BUFFER) as usize;
            let input = Box::new(BufReader::with_capacity(buffer, &mut region));
            let memory = Memory {
                job: self.job,
                held: archive.held,
            };
            let mut decoder = match decode::open(data.method, input, data.size, &memory) {
                Ok(decoder) => decoder,
                Err(Failure::Job(e)) => return Err(Stop::Job(e)),
                Err(Failure::Unsupported(method)) => {
                    return Err(Stop::Entry(Error::UnsupportedMethod {
                        method: method.into(),
                    }));
                }
                Err(Failure::Data(e)) => return Err(decoder_error(e)),
            };
            while output.wanted() {
                self.job.check_cancelled().map_err(Stop::Job)?;
                let read = match decoder.read(copy) {
                    Ok(0) => return Ok(true),
                    Ok(read) => read,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(decoder_error(e)),
                };
                produced += read as u64;
                if produced > data.size && !data.wraps {
                    return Err(damaged("an entry has more data than it says"));
                }
                crc.update(&copy[..read]);
                output.put(&copy[..read]).map_err(Stop::Job)?;
            }
            Ok(false)
        })();

        // A failure to read the archive explains whatever the decoder made of
        // it.
        if let Some(e) = region.failed.take() {
            return Err(read_error(archive, e));
        }
        // False if the sink stopped taking the data.
        if !decoding? {
            return Ok(());
        }
        if matches!(region.cipher, Cipher::Aes(_)) {
            // The code covers all the data, also what the decoder did not need.
            while region.read(copy).map_err(|e| read_error(archive, e))? > 0 {
                self.job.check_cancelled().map_err(Stop::Job)?;
            }
        }
        if let Cipher::Aes(reader) = region.cipher {
            let mut code = [0; AES_MAC];
            region
                .source
                .read_at(data.start + data.length, &mut code)
                .map_err(|e| read_error(archive, e))?;
            if !reader.authentic(&code) {
                return Err(Stop::Entry(Error::Corrupt(Damage::Checksum)));
            }
        }
        if produced < data.size {
            return Err(damaged("an entry has less data than it says"));
        }
        if produced != data.size && !(data.wraps && is_wrapped_size(produced, data.size)) {
            return Err(damaged("an entry has more data than it says"));
        }
        if data.crc.is_some_and(|expected| expected != crc.sum()) {
            return Err(Stop::Entry(Error::Corrupt(Damage::Checksum)));
        }
        Ok(())
    }

    /// Reads a link's target, which is its data.
    fn link_target(
        &self,
        worker: &mut Worker,
        index: usize,
        entry: &Entry,
    ) -> Result<EntryPath, Stop> {
        let size = self.archive.members[index].uncompressed;
        if size > MAX_TARGET {
            return Err(Stop::Entry(Error::UnsupportedEntry {
                what: "links with such a long target",
            }));
        }
        let data = self.prepare(worker, index, entry.path.as_str())?;
        let mut target = Vec::new();
        self.decode(worker, data, &mut target)?;
        Ok(EntryPath::from_bytes(target))
    }
}

/// Whether `real` is what `stored` is left of: longer by a multiple of 4 GiB.
fn is_wrapped_size(real: u64, stored: u64) -> bool {
    real >= stored && (real - stored).is_multiple_of(WRAP)
}

/// The password as the tools that write ZIPs encode it: UTF-8, or the old code
/// page.
fn encodings(password: &Password) -> impl Iterator<Item = Zeroizing<Vec<u8>>> {
    let text = password.expose();
    let utf8 = Zeroizing::new(text.as_bytes().to_vec());
    let old = (!text.is_ascii())
        .then(|| cp437::encode(text))
        .flatten()
        .map(Zeroizing::new);
    std::iter::once(utf8).chain(old)
}

fn decoder_error(error: io::Error) -> Stop {
    if let Some(inner) = error.get_ref().and_then(|e| e.downcast_ref::<Error>()) {
        return Stop::Job(inner.clone());
    }
    match error.kind() {
        io::ErrorKind::UnexpectedEof => damaged("the compressed data ends too early"),
        io::ErrorKind::OutOfMemory => damaged("the data needs more memory than there is"),
        _ => Stop::Entry(Error::corrupt(error.to_string())),
    }
}

/// The compressed data of one entry, decrypted as it is read.
struct Region<'a> {
    source: &'a mut Source,
    at: u64,
    left: u64,
    cipher: Cipher,
    /// An error from the archive's file, kept apart from the decoder's.
    failed: Option<io::Error>,
}

impl Read for Region<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let wanted = buffer
            .len()
            .min(usize::try_from(self.left).unwrap_or(usize::MAX));
        if wanted == 0 {
            return Ok(0);
        }
        let read = self
            .source
            .seek(SeekFrom::Start(self.at))
            .and_then(|_| self.source.read(&mut buffer[..wanted]))
            .and_then(|read| match read {
                0 => Err(io::Error::from(io::ErrorKind::UnexpectedEof)),
                read => Ok(read),
            });
        let read = match read {
            Ok(read) => read,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => return Err(e),
            Err(e) => {
                self.failed = Some(e);
                return Err(io::Error::other("the archive could not be read"));
            }
        };
        match &mut self.cipher {
            Cipher::None => {}
            Cipher::ZipCrypto { state, .. } => state.decrypt(&mut buffer[..read]),
            Cipher::Aes(reader) => reader.decrypt(&mut buffer[..read]),
        }
        self.at += read as u64;
        self.left -= read as u64;
        Ok(read)
    }
}

/// The target of a link that is not encrypted, for listing.
pub(super) fn link_target(
    archive: &ZipArchive,
    job: &JobContext,
    worker: &mut Worker,
    index: usize,
    entry: &Entry,
) -> Result<EntryPath> {
    Context::new(archive, job)
        .link_target(worker, index, entry)
        .map_err(|(Stop::Entry(e) | Stop::Job(e))| e)
}

struct Item {
    index: usize,
    entry: Entry,
    ticket: Ticket,
}

/// A run of entries for one worker, and what ended the archive after them.
#[derive(Default)]
struct Run {
    items: Vec<Item>,
    error: Option<Error>,
}

/// Claims entries in archive order as the workers ask for them.
struct Claimer<'a> {
    context: &'a Context<'a>,
    selection: &'a Selection,
    sink: &'a Sink,
    next: usize,
    /// Claimed, and waiting for a run of its own.
    held: Option<Item>,
    worker: Worker,
    done: bool,
}

impl Claimer<'_> {
    fn item(&mut self) -> Result<Option<Item>> {
        let archive = self.context.archive;
        while self.next < archive.members.len() {
            self.sink.check()?;
            let index = self.next;
            self.next += 1;
            if self.selection.is_done_at(index as u64) {
                break;
            }
            let mut entry = archive.entry(index)?;
            if !self.selection.contains(&entry) {
                // Skipped without decoding, but still an entry.
                self.sink.pass_over()?;
                continue;
            }
            let mut unreadable = None;
            if matches!(entry.kind, EntryKind::Symlink(_)) && !self.sink.skips(&entry) {
                match self.context.link_target(&mut self.worker, index, &entry) {
                    Ok(target) => entry.kind = EntryKind::Symlink(target),
                    Err(Stop::Entry(e)) => unreadable = Some(e),
                    Err(Stop::Job(e)) => return Err(e),
                }
            }
            let Some(ticket) = self.sink.claim(&entry)? else {
                continue;
            };
            match unreadable {
                Some(error) => self.sink.reject(ticket, error),
                None => {
                    return Ok(Some(Item {
                        index,
                        entry,
                        ticket,
                    }));
                }
            }
        }
        Ok(None)
    }

    fn run(&mut self, most: usize) -> Option<Run> {
        let mut run = Run::default();
        let mut bytes = 0;
        while run.items.len() < most && bytes < RUN_BYTES {
            let item = match self.held.take() {
                Some(item) => item,
                None if self.done => break,
                None => match self.item() {
                    Ok(Some(item)) => item,
                    Ok(None) => {
                        self.done = true;
                        break;
                    }
                    Err(error) => {
                        self.done = true;
                        run.error = Some(error);
                        break;
                    }
                },
            };
            let size = self.context.archive.members[item.index].compressed;
            if size > SMALL && !run.items.is_empty() {
                self.held = Some(item);
                break;
            }
            bytes += size.min(RUN_BYTES);
            run.items.push(item);
        }
        (!run.items.is_empty() || run.error.is_some()).then_some(run)
    }
}

impl Context<'_> {
    fn write(&self, worker: &mut Worker, sink: &Sink, item: Item) -> Result<()> {
        if item.entry.kind != EntryKind::File {
            return sink.open(item.ticket)?.finish();
        }
        sink.check()?;
        // Before the destination is touched, so that what is there stays when
        // the entry cannot be decoded at all.
        let data = match self.prepare(worker, item.index, item.entry.path.as_str()) {
            Ok(data) => data,
            Err(Stop::Entry(e)) => {
                sink.reject(item.ticket, e);
                return Ok(());
            }
            Err(Stop::Job(e)) => return Err(e),
        };
        let mut output = sink.open(item.ticket)?;
        if !output.wants_data() {
            return output.finish();
        }
        match self.decode(worker, data, &mut output) {
            Ok(()) => output.finish(),
            Err(Stop::Entry(e)) => {
                output.fail(e);
                sink.check()
            }
            Err(Stop::Job(e)) => Err(e),
        }
    }
}

/// Sets the totals a progress bar measures against.
fn count(archive: &ZipArchive, job: &JobContext, selection: &Selection, sink: &Sink) -> Result<()> {
    let mut entries = 0u64;
    let mut bytes = 0u64;
    let mut unknown = false;
    for index in 0..archive.members.len() {
        job.check_cancelled()?;
        let entry = archive.entry(index)?;
        if selection.contains(&entry) {
            entries += 1;
            if !sink.skips(&entry) {
                unknown |= entry.kind == EntryKind::File && entry.size.is_none();
                bytes = bytes.saturating_add(entry.size.unwrap_or(0));
            }
        }
    }
    let progress = job.progress();
    progress.entries_total.store(entries, Ordering::Relaxed);
    let total = if unknown { 0 } else { bytes };
    progress.output_total.store(total, Ordering::Relaxed);
    Ok(())
}

pub(super) fn run(
    archive: &ZipArchive,
    job: &JobContext,
    selection: &Selection,
    sink: &Sink,
) -> Result<()> {
    job.progress().start(archive.volumes.total());
    count(archive, job, selection, sink)?;
    let context = Context::new(archive, job);
    // A question about one file must not hold up others.
    let most = if sink.asks() { 1 } else { RUN_ENTRIES };
    let limit = crate::util::test_setting("TKA_ZIP_WORKERS");
    let limit = limit.map_or(usize::MAX, |n| n.max(1) as usize);
    let threads = job.threads().min(archive.members.len()).min(limit).max(1);
    let mut claimer = Claimer {
        context: &context,
        selection,
        sink,
        next: 0,
        held: None,
        worker: Worker::new(archive, job),
        done: false,
    };
    let workers = Mutex::new(Vec::new());
    schedule::run_ordered(
        threads,
        std::iter::from_fn(move || claimer.run(most)),
        |run: Run| {
            let spare = lock(&workers).pop();
            let mut worker = spare.unwrap_or_else(|| Worker::new(archive, job));
            for item in run.items {
                context.write(&mut worker, sink, item)?;
            }
            lock(&workers).push(worker);
            run.error.map_or(Ok(()), Err)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_of_whole_decoding_are_limited_and_given_back() {
        let held = Mutex::default();
        let all = Whole::take(&held, WHOLE_AT_ONCE).expect("room for one");
        assert!(Whole::take(&held, 1).is_none(), "the bytes are used up");
        drop(all);

        let few: Vec<_> = (0..WHOLE_ENTRIES)
            .map(|_| Whole::take(&held, 1).expect("room"))
            .collect();
        assert!(Whole::take(&held, 1).is_none(), "the places are used up");
        drop(few);

        assert!(Whole::take(&held, WHOLE_AT_ONCE + 1).is_none());
        assert!(Whole::take(&held, u64::MAX).is_none());
        let held = lock(&held);
        assert_eq!((held.bytes, held.entries), (0, 0));
    }
}
