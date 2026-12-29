//! Walks the members of a tar stream.

use std::io::{self, BufRead, BufReader, Read};

use super::Input;
use super::header::{BLOCK, EXTENSION_EXTENDED, Header, Pax};
use crate::entry::{Entry, EntryKind, EntryPath};
use crate::error::{Error, Limit, Result};
use crate::input::InputReader;

/// Largest long name, or set of pax records, accepted.
const MAX_METADATA: u64 = 1024 * 1024;

/// A tar byte stream that can skip.
pub(super) trait TarInput: Read {
    fn skip(&mut self, bytes: u64) -> Result<()>;

    /// Reads whatever follows the end of the tar, so that a compressed stream
    /// is checked all the way to its end.
    fn verify_end(&mut self) -> Result<()> {
        Ok(())
    }
}

impl TarInput for Input {
    fn skip(&mut self, bytes: u64) -> Result<()> {
        match self {
            Self::Plain(input) => seek_forward(input, bytes),
            Self::Gzip(input) => read_past(input, bytes),
        }
    }

    fn verify_end(&mut self) -> Result<()> {
        if let Self::Gzip(input) = self {
            io::copy(input, &mut io::sink()).map_err(Error::from_read)?;
        }
        Ok(())
    }
}

impl Read for Input {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(input) => input.read(buffer),
            Self::Gzip(input) => input.read(buffer),
        }
    }
}

fn seek_forward(input: &mut BufReader<InputReader>, bytes: u64) -> Result<()> {
    let buffered = input.buffer().len() as u64;
    if bytes <= buffered {
        input.consume(bytes as usize);
        return Ok(());
    }
    // Read the last byte, so that skipping past the end is noticed.
    let offset = i64::try_from(bytes - 1).map_err(|_| truncated())?;
    input.seek_relative(offset).map_err(Error::from_read)?;
    input.read_exact(&mut [0]).map_err(Error::from_read)
}

fn read_past(input: &mut impl Read, bytes: u64) -> Result<()> {
    let skipped = io::copy(&mut input.take(bytes), &mut io::sink()).map_err(Error::from_read)?;
    if skipped == bytes {
        Ok(())
    } else {
        Err(truncated())
    }
}

fn truncated() -> Error {
    Error::corrupt("the tar ends in the middle of an entry")
}

pub(super) struct TarReader<R> {
    input: R,
    /// Data of the current member not yet read.
    remaining: u64,
    /// Padding after it.
    padding: u64,
    index: u64,
    /// From global extended headers; applies to every later member.
    global: Pax,
    ended: bool,
}

impl<R: TarInput> TarReader<R> {
    pub(super) fn new(input: R) -> Self {
        Self {
            input,
            remaining: 0,
            padding: 0,
            index: 0,
            global: Pax::default(),
            ended: false,
        }
    }

    /// The data of the entry just returned. Reading past a truncated archive is
    /// an error, not an early end.
    pub(super) fn data(&mut self) -> Data<'_, R> {
        Data(self)
    }

    pub(super) fn verify_end(&mut self) -> Result<()> {
        self.input.verify_end()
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
                Err(e) => return Err(Error::from_read(e)),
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
            self.input.skip(bytes)?;
        }
        Ok(())
    }

    /// Reads the data of a long name or extended header.
    fn metadata(&mut self, size: u64) -> Result<Vec<u8>> {
        if size > MAX_METADATA {
            return Err(Error::LimitExceeded(Limit::Metadata));
        }
        self.set_data(size);
        let mut data = Vec::new();
        self.data()
            .read_to_end(&mut data)
            .map_err(Error::from_read)?;
        self.skip_data()?;
        Ok(data)
    }

    pub(super) fn next_entry(&mut self) -> Result<Option<Entry>> {
        if self.ended {
            return Ok(None);
        }
        self.skip_data()?;
        // What the headers before the real one say about it.
        let mut local = self.global.clone();
        let mut long_name = None;
        let mut long_link = None;
        let mut described = false;
        let (block, size) = loop {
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
                    self.set_data(size);
                    self.skip_data()?;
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
            _ if local.sparse => EntryKind::Other("sparse files are not supported"),
            b'S' => EntryKind::Other("sparse files are not supported"),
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
                EntryKind::Other("character devices are not supported")
            }
            b'4' => {
                size = 0;
                EntryKind::Other("block devices are not supported")
            }
            b'5' => {
                size = 0;
                EntryKind::Directory
            }
            b'6' => {
                size = 0;
                EntryKind::Other("named pipes are not supported")
            }
            // A directory with its listing, from incremental dumps.
            b'D' => EntryKind::Directory,
            b'M' => EntryKind::Other("multi-volume tar is not supported"),
            // Old archives mark directories only with a trailing slash.
            b'0' | 0 if name.ends_with(b"/") => EntryKind::Directory,
            // POSIX: treat unknown types as regular files.
            _ => EntryKind::File,
        };
        self.set_data(size);

        let is_file = kind == EntryKind::File;
        let mut entry = Entry::new(self.index, EntryPath::from_bytes(name), kind);
        self.index += 1;
        entry.size = is_file.then_some(size);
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
pub(super) struct Data<'a, R>(&'a mut TarReader<R>);

impl<R: TarInput> Read for Data<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let reader = &mut *self.0;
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
