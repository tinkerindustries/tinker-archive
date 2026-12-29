//! The compression methods, each as a reader over the compressed data.

use std::borrow::Cow;
use std::io::{self, BufRead, Read};

use libdeflater::crc32;
use lzma_rust2::{Lzma2Reader, LzmaReader};

use crate::error::{Error, Limit, Result};
use crate::job::{JobContext, MemoryReservation};

pub(super) const AES: u16 = 99;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Method {
    Stored,
    Deflate,
    Deflate64,
    Bzip2,
    Lzma,
    Zstd,
    Xz,
}

impl Method {
    pub(super) fn from_code(code: u16) -> Option<Self> {
        Some(match code {
            0 => Self::Stored,
            8 => Self::Deflate,
            9 => Self::Deflate64,
            12 => Self::Bzip2,
            14 => Self::Lzma,
            // 20 is what zstd was first given, before the number was changed.
            20 | 93 => Self::Zstd,
            95 => Self::Xz,
            _ => return None,
        })
    }
}

/// The name of a method, supported or not.
pub(super) fn method_name(code: u16) -> Cow<'static, str> {
    Cow::Borrowed(match code {
        0 => "store",
        1 => "shrink",
        2..=5 => "reduce",
        6 => "implode",
        8 => "deflate",
        9 => "deflate64",
        10 => "pkware-implode",
        12 => "bzip2",
        14 => "lzma",
        20 | 93 => "zstd",
        94 => "mp3",
        95 => "xz",
        96 => "jpeg",
        97 => "wavpack",
        98 => "ppmd",
        AES => "aes",
        _ => return Cow::Owned(format!("method {code}")),
    })
}

/// Buffers below this need no reservation.
const UNCOUNTED: u64 = 4 << 20;

/// The memory a decoder may take from the job's budget.
pub(super) struct Memory<'a> {
    pub(super) job: &'a JobContext,
    /// What the archive holds of the budget for as long as it is open.
    pub(super) held: u64,
}

impl Memory<'_> {
    /// Waits for `bytes` of the budget. Fails if the budget can never give it.
    pub(super) fn reserve(&self, bytes: u64) -> Result<Option<MemoryReservation>> {
        if bytes <= UNCOUNTED {
            return Ok(None);
        }
        let budget = self.job.memory();
        let needed = bytes.saturating_add(self.held);
        if needed > budget.total() {
            return Err(Error::LimitExceeded(Limit::Memory {
                needed,
                max: budget.total(),
            }));
        }
        budget.reserve(bytes, self.job.cancel_token()).map(Some)
    }
}

/// A decompressor and the memory it holds.
pub(super) struct Decoder<'a> {
    reader: Box<dyn Read + 'a>,
    _memory: Option<MemoryReservation>,
}

impl Read for Decoder<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.reader.read(buffer)
    }
}

/// Why a decoder could not be started.
pub(super) enum Failure {
    /// The archive asks for more memory than the budget has, or the job was
    /// cancelled while waiting.
    Job(Error),
    /// The start of the data could not be read or understood.
    Data(io::Error),
    /// A variant of the method that is not supported.
    Unsupported(&'static str),
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::Data(error)
    }
}

fn invalid(detail: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, detail)
}

/// The dictionary that is enough for `size` bytes of output: nothing can refer
/// further back than what has been produced.
fn dictionary(stated: u32, size: u64) -> u32 {
    let needed = u32::try_from(size.max(4096)).unwrap_or(u32::MAX);
    // Room for the decoders to round up.
    stated.min(needed).min(u32::MAX - 15)
}

/// Starts decompressing `input`, which yields `size` bytes if the archive is
/// telling the truth.
pub(super) fn open<'a>(
    method: Method,
    mut input: Box<dyn BufRead + 'a>,
    size: u64,
    memory: &Memory<'_>,
) -> Result<Decoder<'a>, Failure> {
    let plain = |reader| Decoder {
        reader,
        _memory: None,
    };
    Ok(match method {
        Method::Stored => plain(Box::new(input)),
        Method::Deflate => plain(Box::new(flate2::bufread::DeflateDecoder::new(input))),
        Method::Deflate64 => plain(Box::new(deflate64::Deflate64Decoder::with_buffer(input))),
        Method::Bzip2 => plain(Box::new(bzip2::bufread::BzDecoder::new(input))),
        Method::Lzma => {
            // The version of the SDK that wrote it, then the size of the
            // properties.
            let mut header = [0; 9];
            input.read_exact(&mut header)?;
            if u16::from_le_bytes([header[2], header[3]]) != 5 {
                return Err(invalid("the LZMA properties have the wrong size").into());
            }
            let properties = header[4];
            let stated = u32::from_le_bytes([header[5], header[6], header[7], header[8]]);
            let dictionary = dictionary(stated, size);
            let kib = lzma_rust2::lzma_get_memory_usage_by_props(dictionary, properties)
                .map_err(|_| invalid("the LZMA properties are not valid"))?;
            let memory = memory
                .reserve(u64::from(kib) * 1024)
                .map_err(Failure::Job)?;
            let reader = LzmaReader::new_with_props(input, size, properties, dictionary, None)?;
            Decoder {
                reader: Box::new(reader),
                _memory: memory,
            }
        }
        Method::Zstd => {
            let window = zstd_window(input.fill_buf()?);
            // Room for what an ordinary frame uses, in case there are more.
            // The frame can claim anything up to the largest number there is.
            let Some(log) = window
                .max(1 << 23)
                .checked_next_power_of_two()
                .map(u64::trailing_zeros)
                .filter(|&log| log <= 31)
            else {
                return Err(invalid("the zstd window is larger than the format allows").into());
            };
            let memory = memory.reserve(1 << log).map_err(Failure::Job)?;
            let mut reader = zstd::stream::read::Decoder::with_buffer(input)?;
            reader.window_log_max(log)?;
            Decoder {
                reader: Box::new(reader),
                _memory: memory,
            }
        }
        Method::Xz => {
            let reader = Xz::new(input, size)?;
            let memory = memory
                .reserve(u64::from(reader.dictionary))
                .map_err(Failure::Job)?;
            Decoder {
                reader: Box::new(reader),
                _memory: memory,
            }
        }
    })
}

/// The window the first zstd frame asks for, or 0 if it cannot be told.
fn zstd_window(start: &[u8]) -> u64 {
    let Some((&[0x28, 0xb5, 0x2f, 0xfd, descriptor], rest)) = start.split_first_chunk::<5>() else {
        return 0;
    };
    if descriptor & 0x20 == 0 {
        // A window descriptor follows.
        return rest.first().map_or(0, |&byte| {
            let base = 1u64 << (10 + u32::from(byte >> 3));
            base + base / 8 * u64::from(byte & 7)
        });
    }
    // A single segment: the window is the content, whose size follows the
    // dictionary number.
    let skip = [0, 1, 2, 4][usize::from(descriptor & 3)];
    let width = [1, 2, 4, 8][usize::from(descriptor >> 6)];
    let Some(bytes) = rest.get(skip..skip + width) else {
        return 0;
    };
    let mut size = [0; 8];
    size[..width].copy_from_slice(bytes);
    u64::from_le_bytes(size) + if width == 2 { 256 } else { 0 }
}

/// The xz container, as far as ZIP needs it: blocks of LZMA2 with no other
/// filter. The checks and the index are passed over, since the entry has its own
/// CRC.
///
/// This is here, not the decoder library's reader, so that the dictionary a
/// block asks for is checked before it is allocated.
struct Xz<R: Read> {
    state: XzState<R>,
    check_length: usize,
    /// The largest dictionary reserved for.
    dictionary: u32,
    size: u64,
}

enum XzState<R: Read> {
    Block(Box<Lzma2Reader<Counted<R>>>),
    Done,
}

struct Counted<R> {
    inner: R,
    count: u64,
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buffer)?;
        self.count += read as u64;
        Ok(read)
    }
}

/// An integer of seven bits per byte, the high bit saying that more follow.
fn xz_number(bytes: &mut &[u8]) -> io::Result<u64> {
    let mut value = 0;
    for i in 0..9 {
        let (&byte, rest) = bytes
            .split_first()
            .ok_or_else(|| invalid("an xz header ends too early"))?;
        *bytes = rest;
        value |= u64::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err(invalid("an xz number is too long"))
}

/// The dictionary of the next block, or `None` at the index.
fn xz_block_header(input: &mut impl Read) -> io::Result<Option<Result<u32, &'static str>>> {
    let mut first = [0];
    input.read_exact(&mut first)?;
    if first[0] == 0 {
        return Ok(None);
    }
    let mut header = vec![0; (usize::from(first[0]) + 1) * 4];
    header[0] = first[0];
    input.read_exact(&mut header[1..])?;
    let (body, stored) = header
        .split_last_chunk::<4>()
        .ok_or_else(|| invalid("an xz block header is too short"))?;
    if crc32(body) != u32::from_le_bytes(*stored) {
        return Err(invalid("an xz block header has the wrong checksum"));
    }
    let flags = body[1];
    let mut rest = &body[2..];
    if flags & 0x3c != 0 {
        return Err(invalid("an xz block has unknown flags"));
    }
    for present in [flags & 0x40, flags & 0x80] {
        if present != 0 {
            xz_number(&mut rest)?;
        }
    }
    let filter = xz_number(&mut rest)?;
    let length = xz_number(&mut rest)?;
    if flags & 0x03 != 0 || filter != 0x21 || length != 1 {
        return Ok(Some(Err("xz filters")));
    }
    let code = *rest
        .first()
        .ok_or_else(|| invalid("an xz header ends too early"))?;
    Ok(Some(match code {
        0..40 => Ok((2 | u32::from(code & 1)) << (code / 2 + 11)),
        40 => Ok(u32::MAX),
        _ => return Err(invalid("an xz dictionary size is not valid")),
    }))
}

impl<R: Read> Xz<R> {
    fn new(mut input: R, size: u64) -> Result<Self, Failure> {
        let mut header = [0; 12];
        input.read_exact(&mut header)?;
        let flags = [header[6], header[7]];
        let checksum = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
        if header[..6] != [0xfd, b'7', b'z', b'X', b'Z', 0]
            || flags[0] != 0
            || flags[1] > 0x0f
            || crc32(&flags) != checksum
        {
            return Err(invalid("this is not an xz stream").into());
        }
        let check_length = match flags[1] {
            0 => 0,
            kind => 4 << ((kind - 1) / 3),
        };
        let mut xz = Self {
            state: XzState::Done,
            check_length,
            dictionary: 0,
            size,
        };
        match xz_block_header(&mut input)? {
            None => {}
            Some(Err(filters)) => return Err(Failure::Unsupported(filters)),
            Some(Ok(stated)) => {
                xz.dictionary = dictionary(stated, size);
                xz.state = xz.block(input, xz.dictionary);
            }
        }
        Ok(xz)
    }

    fn block(&self, input: R, dictionary: u32) -> XzState<R> {
        let input = Counted {
            inner: input,
            count: 0,
        };
        XzState::Block(Box::new(Lzma2Reader::new(input, dictionary, None)))
    }

    /// Passes over what follows a block's data, and starts the next.
    fn next_block(&mut self, block: Lzma2Reader<Counted<R>>) -> io::Result<()> {
        let Counted { mut inner, count } = block.into_inner();
        let padding = (4 - count % 4) % 4;
        let mut skipped = [0; 3 + 64];
        inner.read_exact(&mut skipped[..padding as usize + self.check_length])?;
        match xz_block_header(&mut inner)? {
            None => Ok(()),
            Some(Err(_)) => Err(invalid("a later xz block uses other filters")),
            Some(Ok(stated)) => {
                let wanted = dictionary(stated, self.size);
                if wanted > self.dictionary.max(UNCOUNTED as u32) {
                    return Err(invalid("a later xz block wants a larger dictionary"));
                }
                self.state = self.block(inner, wanted);
                Ok(())
            }
        }
    }
}

impl<R: Read> Read for Xz<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        while let XzState::Block(block) = &mut self.state {
            let read = block.read(buffer)?;
            if read > 0 {
                return Ok(read);
            }
            let XzState::Block(block) = std::mem::replace(&mut self.state, XzState::Done) else {
                break;
            };
            self.next_block(*block)?;
        }
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_zstd_window_is_read_from_the_frame() {
        let frame = |rest: &[u8]| [&[0x28, 0xb5, 0x2f, 0xfd][..], rest].concat();
        // A window descriptor: 2^(10 + 10) and three eighths.
        assert_eq!(zstd_window(&frame(&[0, 10 << 3 | 3])), 1_441_792);
        // A single segment of 5 bytes.
        assert_eq!(zstd_window(&frame(&[0x20, 5])), 5);
        assert_eq!(zstd_window(&frame(&[0x60, 0, 1])), 512);
        assert_eq!(zstd_window(b"junk"), 0);
        assert_eq!(zstd_window(&frame(&[0x20])), 0);
    }

    #[test]
    fn a_window_of_any_size_is_refused_not_overflowed() {
        // A single segment whose eight-byte size is all ones.
        let frame = [&[0x28, 0xb5, 0x2f, 0xfd, 0xe0][..], &[0xff; 8]].concat();
        let job = JobContext::new();
        let memory = Memory { job: &job, held: 0 };
        let opened = open(Method::Zstd, Box::new(&frame[..]), 1, &memory);
        assert!(matches!(opened, Err(Failure::Data(_))));
    }

    #[test]
    fn a_dictionary_is_never_larger_than_the_output() {
        assert_eq!(dictionary(1 << 30, 100), 4096);
        assert_eq!(dictionary(1 << 16, 1 << 20), 1 << 16);
        assert_eq!(dictionary(u32::MAX, u64::MAX), u32::MAX - 15);
    }

    #[test]
    fn a_budget_is_never_waited_for_in_vain() {
        let job = JobContext::new().with_memory_budget(10 << 20);
        let memory = Memory {
            job: &job,
            held: 4 << 20,
        };
        assert!(memory.reserve(1 << 20).unwrap().is_none());
        assert!(memory.reserve(6 << 20).unwrap().is_some());
        let error = memory.reserve(7 << 20).unwrap_err();
        assert!(matches!(
            error,
            Error::LimitExceeded(Limit::Memory { needed, .. }) if needed == 11 << 20
        ));
    }
}
