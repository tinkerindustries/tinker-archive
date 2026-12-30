//! Turning a block's coder graph into a stream of its bytes.
//!
//! Each decoder comes from a crate; this chooses them, joins them and bounds
//! what each may produce. The memory they take is reserved by the caller, from
//! [`Block::memory`].

use std::io::{self, BufReader, Cursor, Read, Seek, SeekFrom};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};

use lzma_rust2::filter::bcj::BcjReader;
use lzma_rust2::filter::bcj2::Bcj2Reader;
use lzma_rust2::filter::delta::DeltaReader;
use lzma_rust2::{Lzma2Reader, LzmaReader};

use super::aes::{Decrypt, KeyCache};
use super::lzma2::{Parallel, ParallelLzma2};
use super::model::{
    Arch, Block, Coder, Input, Method, Pack, lzma_properties, lzma2_dictionary, ppmd_properties,
    used_dictionary, zstd_window,
};
use super::source::Source;
use crate::error::{Error, Result};
use crate::job::JobContext;
use crate::password::Password;
use crate::util::lock;

/// Bytes being decoded.
pub(super) type Stream = Box<dyn Read + Send>;

const PACK_BUFFER: usize = 64 * 1024;
/// What zstdmt puts before each frame of a stream it wrote in parallel: a
/// frame that zstd and LZ4 decoders skip, saying how long the next one is.
const SKIPPABLE: [u8; 4] = 0x184D_2A50_u32.to_le_bytes();

/// What decoding a block takes.
pub(super) struct Decode<'a> {
    pub(super) source: &'a Arc<Source>,
    pub(super) job: &'a JobContext,
    pub(super) block: &'a Block,
    pub(super) keys: &'a KeyCache,
    pub(super) password: Option<&'a Password>,
    /// Threads and memory to spend inside the block.
    pub(super) parallel: Option<Parallel>,
}

impl Decode<'_> {
    /// The block's output from its start. Read it through [`decode_error`].
    pub(super) fn open(&self) -> Result<Stream> {
        if let Some(method) = &self.block.unsupported {
            return Err(Error::UnsupportedMethod {
                method: method.clone(),
            });
        }
        let stream = catch_unwind(AssertUnwindSafe(|| self.coder(self.block.root)))
            .map_err(|_| decoder_failed())??;
        Ok(Box::new(Guard {
            inner: stream,
            broken: false,
        }))
    }

    /// The output of one coder, no longer than it is declared to be.
    fn coder(&self, index: usize) -> Result<Stream> {
        let coder = &self.block.coders[index];
        let mut inputs = Vec::with_capacity(coder.inputs.len());
        for input in &coder.inputs {
            inputs.push(match *input {
                Input::Pack(pack) => self.pack(self.block.packs[pack])?,
                Input::Coder(from) => self.coder(from)?,
            });
        }
        let stream = if coder.method == Method::Bcj2 {
            Box::new(Bcj2Reader::try_new(inputs, coder.size).map_err(invalid)?)
        } else {
            let input = inputs.pop().ok_or_else(decoder_failed)?;
            self.decoder(index, coder, input)?
        };
        Ok(Box::new(stream.take(coder.size)))
    }

    fn pack(&self, pack: Pack) -> Result<Stream> {
        let mut reader = self.source.reader(self.job);
        reader
            .seek(SeekFrom::Start(pack.offset))
            .map_err(decode_error)?;
        Ok(Box::new(BufReader::with_capacity(
            PACK_BUFFER,
            reader.take(pack.size),
        )))
    }

    fn decoder(&self, index: usize, coder: &Coder, input: Stream) -> Result<Stream> {
        let start = || {
            coder
                .properties
                .first_chunk()
                .map_or(0, |bytes| u32::from_le_bytes(*bytes) as usize)
        };
        Ok(match coder.method {
            Method::Copy => input,
            Method::Lzma => {
                let (byte, dictionary) = lzma_properties(coder)?;
                let used = used_dictionary(dictionary, coder.size);
                let mut reader = LzmaReader::new_with_props(input, coder.size, byte, used, None)
                    .map_err(invalid)?;
                reader.set_relaxed_end_condition(false);
                Box::new(reader)
            }
            Method::Lzma2 => {
                let dictionary = used_dictionary(lzma2_dictionary(coder)?, coder.size);
                match self.parallel_for(index) {
                    Some(parallel) => Box::new(ParallelLzma2::new(
                        input,
                        dictionary,
                        parallel,
                        self.job.memory().clone(),
                        self.job.cancel_token().clone(),
                    )),
                    None => Box::new(Lzma2Reader::new(input, dictionary, None)),
                }
            }
            Method::Ppmd => {
                let (order, memory) = ppmd_properties(coder)?;
                Box::new(ppmd_rust::Ppmd7Decoder::new(input, order, memory).map_err(invalid)?)
            }
            Method::Bzip2 => Box::new(bzip2::read::MultiBzDecoder::new(input)),
            Method::Deflate => {
                Box::new(flate2::bufread::DeflateDecoder::new(BufReader::new(input)))
            }
            Method::Deflate64 => Box::new(deflate64::Deflate64Decoder::new(input)),
            Method::Zstd => {
                let mut decoder = zstd::stream::read::Decoder::new(input).map_err(invalid)?;
                decoder
                    .window_log_max(zstd_window(coder.size).ilog2())
                    .map_err(invalid)?;
                Box::new(decoder)
            }
            Method::Lz4 => framed(input, 4, |frame| {
                Box::new(lz4_flex::frame::FrameDecoder::new(frame))
            })?,
            Method::Brotli => framed(input, 8, |frame| {
                Box::new(brotli_decompressor::Decompressor::new(frame, 4096))
            })?,
            Method::Delta => {
                let distance = coder.properties.first().map_or(1, |&b| usize::from(b) + 1);
                Box::new(DeltaReader::new(input, distance))
            }
            Method::Bcj(arch) => match arch {
                Arch::X86 => Box::new(BcjReader::new_x86(input, start())),
                Arch::Arm => Box::new(BcjReader::new_arm(input, start())),
                Arch::ArmThumb => Box::new(BcjReader::new_arm_thumb(input, start())),
                Arch::Arm64 => Box::new(BcjReader::new_arm64(input, start())),
                Arch::PowerPc => Box::new(BcjReader::new_ppc(input, start())),
                Arch::Sparc => Box::new(BcjReader::new_sparc(input, start())),
                Arch::Ia64 => Box::new(BcjReader::new_ia64(input, start())),
                Arch::RiscV => Box::new(BcjReader::new_riscv(input, start())),
            },
            Method::Aes => {
                let password = self.password.ok_or(Error::PasswordRequired)?;
                let key = self.keys.key(&coder.properties, password, self.job)?;
                Box::new(Decrypt::new(input, &key))
            }
            Method::Bcj2 => return Err(decoder_failed()),
        })
    }

    /// Only the largest LZMA2 stream of a block is worth several threads.
    fn parallel_for(&self, index: usize) -> Option<Parallel> {
        let largest = (0..self.block.coders.len())
            .filter(|&i| self.block.coders[i].method == Method::Lzma2)
            .max_by_key(|&i| self.block.coders[i].size);
        self.parallel.filter(|_| largest == Some(index))
    }
}

/// An input that the decoders of successive frames take turns reading.
#[derive(Clone)]
struct Shared(Arc<Mutex<Stream>>);

impl Read for Shared {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        lock(&self.0).read(buf)
    }
}

type Frame = io::Take<Shared>;

/// Decodes a stream that is either plain, or cut into frames by zstdmt. A
/// skippable frame of `header` bytes, starting with the length of what
/// follows, comes before each.
fn framed(mut input: Stream, header: u32, decoder: fn(Frame) -> Stream) -> Result<Stream> {
    let mut magic = [0; 4];
    let got = read_full(&mut input, &mut magic).map_err(decode_error)?;
    let parallel = got == 4 && magic == SKIPPABLE;
    let input: Stream = Box::new(Cursor::new(magic).take(got as u64).chain(input));
    let input = Shared(Arc::new(Mutex::new(input)));
    Ok(if parallel {
        Box::new(Frames {
            input,
            header,
            decoder,
            current: None,
        })
    } else {
        decoder(input.take(u64::MAX))
    })
}

struct Frames {
    input: Shared,
    header: u32,
    decoder: fn(Frame) -> Stream,
    current: Option<Stream>,
}

impl Read for Frames {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            if let Some(current) = &mut self.current {
                let n = current.read(buf)?;
                if n > 0 {
                    return Ok(n);
                }
                self.current = None;
            }
            // Magic, the header's length, then the header.
            let mut head = [0; 8];
            match read_full(&mut self.input, &mut head)? {
                0 => return Ok(0),
                8 => {}
                _ => return Err(bad_frame()),
            }
            let [a, b, c, d, e, f, g, h] = head;
            if [a, b, c, d] != SKIPPABLE || u32::from_le_bytes([e, f, g, h]) != self.header {
                return Err(bad_frame());
            }
            let mut size = [0; 4];
            self.input.read_exact(&mut size)?;
            let rest = u64::from(self.header - 4);
            io::copy(&mut (&mut self.input).take(rest), &mut io::sink())?;
            let length = u64::from(u32::from_le_bytes(size));
            self.current = Some((self.decoder)(self.input.clone().take(length)));
        }
    }
}

fn bad_frame() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "a frame header is not valid")
}

/// Reads until `buf` is full or the input ends.
pub(super) fn read_full(input: &mut dyn Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match input.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

/// Turns a panic in a decoder into an error: damaged data must not end the
/// program, whichever crate is reading it.
struct Guard {
    inner: Stream,
    broken: bool,
}

impl Read for Guard {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !self.broken {
            match catch_unwind(AssertUnwindSafe(|| self.inner.read(buf))) {
                Ok(result) => return result,
                Err(_) => self.broken = true,
            }
        }
        Err(decoder_failed().into())
    }
}

fn decoder_failed() -> Error {
    Error::corrupt("the decoder cannot read this data")
}

fn invalid(error: impl std::fmt::Display) -> Error {
    Error::corrupt(format!("the decoder cannot start: {error}"))
}

/// The engine's error for one met while decoding. Reading the archive fails
/// with an error of the engine's; anything else is the data's fault.
pub(super) fn decode_error(error: io::Error) -> Error {
    if let Some(inner) = error.get_ref().and_then(|e| e.downcast_ref::<Error>()) {
        return inner.clone();
    }
    match error.kind() {
        io::ErrorKind::UnexpectedEof => Error::corrupt("the compressed data ends too early"),
        _ => Error::corrupt(format!("the compressed data is not valid: {error}")),
    }
}

/// Whether an error says something about the data, rather than about reading
/// it or the limits of the job.
pub(super) fn blames_data(error: &Error) -> bool {
    matches!(error, Error::Corrupt(_) | Error::Truncated)
}
