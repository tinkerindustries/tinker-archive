//! Walks the members of a tar stream.
//!
//! The tar of macOS puts what a file system keeps beside a file, such as its
//! extended attributes, in an AppleDouble file of its own: `._name`, just
//! before `name`. To tell one from a file that merely has such a name, it is
//! read and the header after it is looked at, before it is given.

use std::io::{self, BufRead, BufReader, Read};
use std::path::PathBuf;

use super::header::{BLOCK, EXTENSION_EXTENDED, Header, Pax};
use crate::entry::{Entry, EntryKind, EntryPath};
use crate::error::{Error, Limit, Result};
use crate::formats::gzip::GzipStream;
use crate::input::InputReader;

/// Largest long name, set of pax records or label accepted.
const MAX_METADATA: u64 = 1024 * 1024;
/// Far more than the few headers that can describe one entry.
const MAX_HEADERS_PER_ENTRY: u32 = 1000;
/// The largest AppleDouble file read whole to see what follows it. A larger one
/// is taken for a companion only of the entry before it.
const MAX_APPLE_DOUBLE: u64 = 4 << 20;
/// How an AppleDouble file starts: its magic number and version 2.
const APPLE_DOUBLE: [u8; 8] = [0x00, 0x05, 0x16, 0x07, 0x00, 0x02, 0x00, 0x00];
/// The shortest an AppleDouble file can be: its header.
const APPLE_DOUBLE_HEADER: u64 = 26;

/// How much is read past the end of a tar to check the compressed stream.
/// Tars are padded to a block or record, far less than this.
const MAX_AFTER_END: u64 = 1_000_000_000;

/// What was found after the end of a tar.
#[derive(Default)]
pub(super) struct AfterEnd {
    /// Bytes that had to be decoded to get there.
    pub(super) decoded: u64,
    /// Whether there was data that does not belong.
    pub(super) trailing_data: bool,
}

/// Where the bytes of a tar come from.
pub(super) enum Input {
    /// A file, which can seek past what is not wanted.
    File(BufReader<InputReader>),
    Stream(BufReader<InputReader>),
    Gzip(Box<GzipStream<BufReader<InputReader>>>),
}

impl Input {
    fn skip(&mut self, bytes: u64) -> io::Result<()> {
        match self {
            Self::File(input) => seek_forward(input, bytes),
            Self::Stream(input) => read_past(input, bytes),
            Self::Gzip(input) => read_past(input, bytes),
        }
    }

    /// Reads what follows the end of the tar, so that a compressed stream is
    /// checked all the way to its end.
    fn verify_end(&mut self) -> io::Result<AfterEnd> {
        let Self::Gzip(input) = self else {
            return Ok(AfterEnd::default());
        };
        let decoded = io::copy(&mut input.take(MAX_AFTER_END), &mut io::sink())?;
        Ok(AfterEnd {
            decoded,
            trailing_data: input.trailing_data() || decoded == MAX_AFTER_END,
        })
    }
}

impl Read for Input {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::File(input) | Self::Stream(input) => input.read(buffer),
            Self::Gzip(input) => input.read(buffer),
        }
    }
}

fn seek_forward(input: &mut BufReader<InputReader>, bytes: u64) -> io::Result<()> {
    let buffered = input.buffer().len() as u64;
    if bytes <= buffered {
        input.consume(bytes as usize);
        return Ok(());
    }
    // Read the last byte, so that skipping past the end is noticed.
    let offset = i64::try_from(bytes - 1).map_err(|_| truncated())?;
    input.seek_relative(offset)?;
    input.read_exact(&mut [0])
}

fn read_past(input: &mut impl Read, bytes: u64) -> io::Result<()> {
    let skipped = io::copy(&mut input.take(bytes), &mut io::sink())?;
    if skipped == bytes {
        Ok(())
    } else {
        Err(truncated().into())
    }
}

fn truncated() -> Error {
    Error::Truncated
}

pub(super) struct TarReader {
    input: Input,
    /// What to call the input in an error.
    name: PathBuf,
    /// Data of the current member not yet read.
    remaining: u64,
    /// Padding after it.
    padding: u64,
    index: u64,
    /// Bytes of extended headers and labels read, not yet taken.
    overhead: u64,
    /// From global extended headers; applies to every later member.
    global: Pax,
    ended: bool,
    /// What has already been read of the data of the entry just returned.
    held: Option<Held>,
    /// What the header after that entry said, if it has been read.
    ahead: Option<Result<Option<Entry>>>,
    /// The name of the entry before, as [`name_of`] gives it.
    previous: Option<Vec<u8>>,
}

/// The start of an entry's data, read to see what it is.
struct Held {
    data: io::Cursor<Vec<u8>>,
    rest: Rest,
}

/// Where the data after the held part comes from.
enum Rest {
    /// The input, as usual.
    Input,
    /// Nowhere: the whole entry is held.
    Nothing,
    /// Reading failed there.
    Broken(Option<io::Error>),
}

/// The components of a path, without those that change nothing.
fn parts(path: &[u8]) -> impl Iterator<Item = &[u8]> {
    path.split(|&b| b == b'/')
        .filter(|part| !part.is_empty() && *part != b".")
}

/// A path as two entries for one file both have it.
fn name_of(path: &[u8]) -> Vec<u8> {
    parts(path).collect::<Vec<_>>().join(&b'/')
}

/// The name of the file that `path`, a `._name`, would be the companion of.
fn companion_of(path: &[u8]) -> Option<Vec<u8>> {
    let mut parts: Vec<&[u8]> = parts(path).collect();
    let name = parts
        .pop()?
        .strip_prefix(b"._")
        .filter(|name| !name.is_empty())?;
    // `._.` is the companion of the folder it is in.
    if name != b"." {
        parts.push(name);
    }
    Some(parts.join(&b'/'))
}

impl TarReader {
    pub(super) fn new(input: Input, name: PathBuf) -> Self {
        Self {
            input,
            name,
            remaining: 0,
            padding: 0,
            index: 0,
            overhead: 0,
            global: Pax::default(),
            ended: false,
            held: None,
            ahead: None,
            previous: None,
        }
    }

    /// The data of the entry just returned. Reading past a truncated archive is
    /// an error, not an early end.
    pub(super) fn data(&mut self) -> Data<'_> {
        Data(self)
    }

    /// How much of the current entry's data has not been read.
    pub(super) fn unread(&self) -> u64 {
        let Some(held) = &self.held else {
            return self.remaining;
        };
        let length = held.data.get_ref().len() as u64;
        let waiting = length.saturating_sub(held.data.position());
        match held.rest {
            Rest::Input => waiting.saturating_add(self.remaining),
            // What `remaining` counts is another entry's.
            Rest::Nothing | Rest::Broken(_) => waiting,
        }
    }

    /// The bytes read since the last call that were no entry's data.
    pub(super) fn take_overhead(&mut self) -> u64 {
        std::mem::take(&mut self.overhead)
    }

    /// The error that reading [`data`](Self::data) ran into.
    pub(super) fn read_error(&self, error: io::Error) -> Error {
        Error::from_read(error, &self.name)
    }

    /// Checks what follows the last entry.
    pub(super) fn verify_end(&mut self) -> Result<AfterEnd> {
        self.input.verify_end().map_err(|e| self.read_error(e))
    }

    /// The next block, or `None` if the stream ends cleanly before it.
    fn block(&mut self) -> Result<Option<[u8; BLOCK]>> {
        let mut block = [0; BLOCK];
        let mut filled = 0;
        while filled < BLOCK {
            match self.input.read(&mut block[filled..]) {
                Ok(0) if filled == 0 => return Ok(None),
                Ok(0) => return Err(truncated()),
                Ok(read) => filled += read,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(self.read_error(e)),
            }
        }
        Ok(Some(block))
    }

    fn set_data(&mut self, size: u64) {
        self.remaining = size;
        self.padding = (BLOCK as u64 - size % BLOCK as u64) % BLOCK as u64;
    }

    fn skip_data(&mut self) -> Result<()> {
        let bytes = self
            .remaining
            .checked_add(self.padding)
            .ok_or_else(truncated)?;
        self.remaining = 0;
        self.padding = 0;
        if bytes > 0 {
            self.input.skip(bytes).map_err(|e| self.read_error(e))?;
        }
        Ok(())
    }

    /// Reads the data of a long name or extended header.
    fn metadata(&mut self, size: u64) -> Result<Vec<u8>> {
        if size > MAX_METADATA {
            return Err(Error::LimitExceeded(Limit::Metadata { max: MAX_METADATA }));
        }
        self.overhead = self.overhead.saturating_add(size);
        self.set_data(size);
        let mut data = Vec::new();
        self.data()
            .read_to_end(&mut data)
            .map_err(|e| self.read_error(e))?;
        self.skip_data()?;
        Ok(data)
    }

    /// The next entry. Reading [`data`](Self::data) then gives its data.
    pub(super) fn next_entry(&mut self) -> Result<Option<Entry>> {
        if let Some(Held {
            rest: Rest::Broken(error),
            ..
        }) = self.held.take()
        {
            return Err(error.map_or_else(truncated, |error| self.read_error(error)));
        }
        let next = match self.ahead.take() {
            Some(next) => next,
            None => self.header(),
        }?;
        let Some(mut entry) = next else {
            return Ok(None);
        };
        entry.macos_metadata = self.is_apple_double(&entry);
        self.previous = Some(name_of(entry.path.raw()));
        Ok(Some(entry))
    }

    /// Whether the entry just read is an AppleDouble file beside what it
    /// describes: the entry before it, or the one after. What had to be read to
    /// see is kept, so that the entry's data is still all there.
    fn is_apple_double(&mut self, entry: &Entry) -> bool {
        let size = match entry.size {
            Some(size) if entry.kind == EntryKind::File && size >= APPLE_DOUBLE_HEADER => size,
            _ => return false,
        };
        let Some(companion) = companion_of(entry.path.raw()) else {
            return false;
        };
        let mut data = Vec::new();
        let start = APPLE_DOUBLE.len() as u64;
        let mut failed = self.data().take(start).read_to_end(&mut data).err();
        let mut rest = Rest::Input;
        let mut found = false;
        if failed.is_none() && data == APPLE_DOUBLE {
            found = self.previous.as_ref() == Some(&companion);
            if !found && size <= MAX_APPLE_DOUBLE {
                failed = self.data().read_to_end(&mut data).err();
                if failed.is_none() {
                    let next = self.header();
                    found =
                        matches!(&next, Ok(Some(next)) if name_of(next.path.raw()) == companion);
                    self.ahead = Some(next);
                    rest = Rest::Nothing;
                }
            }
        }
        if let Some(error) = failed {
            rest = Rest::Broken(Some(error));
        }
        self.held = Some(Held {
            data: io::Cursor::new(data),
            rest,
        });
        found
    }

    /// Reads the headers of the next member.
    fn header(&mut self) -> Result<Option<Entry>> {
        if self.ended {
            return Ok(None);
        }
        self.skip_data()?;
        // What the headers before the real one say about it.
        let mut local = self.global.clone();
        let mut long_name = None;
        let mut long_link = None;
        let mut described = false;
        let mut headers = 0;
        let (block, size) = loop {
            headers += 1;
            if headers > MAX_HEADERS_PER_ENTRY {
                return Err(Error::corrupt("too many extended headers in a row"));
            }
            let Some(block) = self.block()? else {
                if described {
                    return Err(truncated());
                }
                self.ended = true;
                return Ok(None);
            };
            // The end marker is two zero blocks; like GNU tar, stop at one.
            if block.iter().all(|&b| b == 0) {
                self.ended = true;
                return Ok(None);
            }
            let header = Header(&block);
            if !header.checksum_matches() {
                return Err(Error::corrupt("a tar header has a bad checksum"));
            }
            let size = header
                .size()
                .ok_or_else(|| Error::corrupt("a tar header has a bad size"))?;
            let bad_pax = || Error::corrupt("a pax header is malformed");
            match header.type_flag() {
                b'x' | b'X' => {
                    let data = self.metadata(size)?;
                    local.read(&data).ok_or_else(bad_pax)?;
                }
                b'g' => {
                    let data = self.metadata(size)?;
                    self.global.read(&data).ok_or_else(bad_pax)?;
                    local.read(&data).ok_or_else(bad_pax)?;
                    continue;
                }
                b'L' => long_name = Some(until_nul(self.metadata(size)?)),
                b'K' => long_link = Some(until_nul(self.metadata(size)?)),
                // A volume label.
                b'V' => {
                    self.metadata(size)?;
                    continue;
                }
                _ => break (block, size),
            }
            described = true;
        };

        let header = Header(&block);
        let flag = header.type_flag();
        if flag == b'S' && header.sparse_extends() {
            // The rest of the sparse map comes before the data.
            loop {
                let Some(extension) = self.block()? else {
                    return Err(truncated());
                };
                if extension[EXTENSION_EXTENDED] == 0 {
                    break;
                }
            }
        }

        let name = local
            .sparse_name
            .or(local.path)
            .or(long_name)
            .unwrap_or_else(|| header.name());
        let link = local
            .link_path
            .or(long_link)
            .unwrap_or_else(|| header.link_name().to_vec());
        let mut size = local.size.unwrap_or(size);
        let kind = match flag {
            _ if local.sparse => EntryKind::Other("sparse files"),
            b'S' => EntryKind::Other("sparse files"),
            b'1' => {
                // Only pax may store data with a hard link; the size in a plain
                // header is that of the target.
                size = local.size.unwrap_or(0);
                EntryKind::Hardlink(EntryPath::from_bytes(link))
            }
            b'2' => {
                size = 0;
                EntryKind::Symlink(EntryPath::from_bytes(link))
            }
            b'3' => {
                size = 0;
                EntryKind::Other("character devices")
            }
            b'4' => {
                size = 0;
                EntryKind::Other("block devices")
            }
            b'5' => {
                size = 0;
                EntryKind::Directory
            }
            b'6' => {
                size = 0;
                EntryKind::Other("named pipes")
            }
            // A directory with its listing, from incremental dumps.
            b'D' => EntryKind::Directory,
            b'M' => EntryKind::Other("multi-volume members"),
            // Old archives mark directories only with a trailing slash.
            b'0' | 0 if name.ends_with(b"/") => EntryKind::Directory,
            // POSIX: treat unknown types as regular files.
            _ => EntryKind::File,
        };
        self.set_data(size);

        let is_file = kind == EntryKind::File;
        let mut entry = Entry::new(self.index, EntryPath::from_bytes(name), kind);
        self.index += 1;
        // Also for a kind that cannot be created, whose data is still read.
        entry.size = (is_file || size > 0).then_some(size);
        entry.modified = local.modified.or_else(|| header.modified());
        entry.unix_mode = header.mode();
        Ok(Some(entry))
    }
}

fn until_nul(mut data: Vec<u8>) -> Vec<u8> {
    if let Some(end) = data.iter().position(|&b| b == 0) {
        data.truncate(end);
    }
    data
}

/// Reads exactly the current member's data.
pub(super) struct Data<'a>(&'a mut TarReader);

impl Read for Data<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let reader = &mut *self.0;
        if let Some(held) = &mut reader.held {
            let read = held.data.read(buffer)?;
            if read > 0 || buffer.is_empty() {
                return Ok(read);
            }
            match &mut held.rest {
                Rest::Input => {}
                Rest::Nothing => return Ok(0),
                Rest::Broken(error) => {
                    return Err(error.take().unwrap_or_else(|| truncated().into()));
                }
            }
        }
        let wanted = buffer
            .len()
            .min(usize::try_from(reader.remaining).unwrap_or(usize::MAX));
        if wanted == 0 {
            return Ok(0);
        }
        let read = reader.input.read(&mut buffer[..wanted])?;
        if read == 0 {
            return Err(truncated().into());
        }
        reader.remaining -= read as u64;
        Ok(read)
    }
}
