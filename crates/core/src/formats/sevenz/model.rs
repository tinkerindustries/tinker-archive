//! What the header says, checked and put in the form extraction needs.
//!
//! `sevenz-rust2` parses the header. Nothing else of it is used: the decoders
//! are chosen and chained in [`coders`](super::coders). What it hands over is
//! still the archive's word, so it is all checked again here.

use std::io;
use std::mem::size_of;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use lzma_rust2::{DICT_SIZE_MIN, lzma_get_memory_usage_by_props, lzma2_get_memory_usage};
use sevenz_rust2 as sevenz;

use super::source::{Source, SourceReader};
use crate::error::{Damage, Error, Limit, Result};
use crate::job::JobContext;

/// The library's parsed entry. Its `windows_attributes` are kept as stored,
/// for when the sink can restore them.
pub(super) use sevenz::ArchiveEntry as File;

/// A header may take this much memory even under a smaller budget, so that the
/// budget is judged against what decoding needs, which can be said exactly.
const HEADER_FLOOR: u64 = 16 * 1024 * 1024;
/// As in 7-Zip.
const MAX_CODERS: usize = 64;

const KIB: u64 = 1024;
const MIB: u64 = 1024 * 1024;

/// A processor whose branch instructions a filter rewrote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Arch {
    X86,
    Arm,
    ArmThumb,
    Arm64,
    PowerPc,
    Sparc,
    Ia64,
    RiscV,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Method {
    Copy,
    Delta,
    Lzma,
    Lzma2,
    Ppmd,
    Bzip2,
    Deflate,
    Deflate64,
    Zstd,
    Lz4,
    Brotli,
    Bcj(Arch),
    Bcj2,
    Aes,
}

impl Method {
    fn from_id(id: &[u8]) -> std::result::Result<Self, String> {
        Ok(match id {
            [0x00] => Self::Copy,
            [0x03] => Self::Delta,
            [0x21] => Self::Lzma2,
            [0x0A] => Self::Bcj(Arch::Arm64),
            [0x0B] => Self::Bcj(Arch::RiscV),
            [0x03, 0x01, 0x01] => Self::Lzma,
            [0x03, 0x03, 0x01, 0x03] => Self::Bcj(Arch::X86),
            [0x03, 0x03, 0x01, 0x1B] => Self::Bcj2,
            [0x03, 0x03, 0x02, 0x05] => Self::Bcj(Arch::PowerPc),
            [0x03, 0x03, 0x04, 0x01] => Self::Bcj(Arch::Ia64),
            [0x03, 0x03, 0x05, 0x01] => Self::Bcj(Arch::Arm),
            [0x03, 0x03, 0x07, 0x01] => Self::Bcj(Arch::ArmThumb),
            [0x03, 0x03, 0x08, 0x05] => Self::Bcj(Arch::Sparc),
            [0x03, 0x04, 0x01] => Self::Ppmd,
            [0x04, 0x01, 0x08] => Self::Deflate,
            [0x04, 0x01, 0x09] => Self::Deflate64,
            [0x04, 0x02, 0x02] => Self::Bzip2,
            [0x04, 0xF7, 0x11, 0x01] => Self::Zstd,
            [0x04, 0xF7, 0x11, 0x02] => Self::Brotli,
            [0x04, 0xF7, 0x11, 0x04] => Self::Lz4,
            [0x06, 0xF1, 0x07, 0x01] => Self::Aes,
            _ => return Err(unknown_name(id)),
        })
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::Delta => "delta",
            Self::Lzma => "lzma",
            Self::Lzma2 => "lzma2",
            Self::Ppmd => "ppmd",
            Self::Bzip2 => "bzip2",
            Self::Deflate => "deflate",
            Self::Deflate64 => "deflate64",
            Self::Zstd => "zstd",
            Self::Lz4 => "lz4",
            Self::Brotli => "brotli",
            Self::Bcj(Arch::X86) => "bcj",
            Self::Bcj(Arch::Arm) => "arm",
            Self::Bcj(Arch::ArmThumb) => "armt",
            Self::Bcj(Arch::Arm64) => "arm64",
            Self::Bcj(Arch::PowerPc) => "ppc",
            Self::Bcj(Arch::Sparc) => "sparc",
            Self::Bcj(Arch::Ia64) => "ia64",
            Self::Bcj(Arch::RiscV) => "riscv",
            Self::Bcj2 => "bcj2",
            Self::Aes => "aes256",
        }
    }

    /// Whether data decrypted with the wrong key is noticed early. Filters and
    /// copying accept anything, and so does PPMd.
    pub(super) fn notices_noise(self) -> bool {
        matches!(
            self,
            Self::Lzma
                | Self::Lzma2
                | Self::Bzip2
                | Self::Deflate
                | Self::Deflate64
                | Self::Zstd
                | Self::Lz4
                | Self::Brotli
        )
    }
}

/// What to call a method there is no decoder for.
fn unknown_name(id: &[u8]) -> String {
    match id {
        [0x02, 0x03, 0x02] => "swap2".into(),
        [0x02, 0x03, 0x04] => "swap4".into(),
        [0x04, 0x03, 0x01] => "rar1".into(),
        [0x04, 0x03, 0x02] => "rar2".into(),
        [0x04, 0x03, 0x03] => "rar3".into(),
        [0x04, 0x03, 0x05] => "rar5".into(),
        [0x04, 0xF7, 0x11, 0x05] => "lzs".into(),
        [0x04, 0xF7, 0x11, 0x06] => "lizard".into(),
        _ => {
            let digits: String = id.iter().map(|byte| format!("{byte:02x}")).collect();
            format!("0x{digits}")
        }
    }
}

/// Where a coder's input comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Input {
    /// One of the block's packed streams.
    Pack(usize),
    /// The output of another coder of the block.
    Coder(usize),
}

#[derive(Debug)]
pub(super) struct Coder {
    pub(super) method: Method,
    pub(super) properties: Vec<u8>,
    /// Bytes it says it produces.
    pub(super) size: u64,
    pub(super) inputs: Vec<Input>,
}

/// A run of bytes of the archive, relative to the signature.
#[derive(Clone, Copy, Debug)]
pub(super) struct Pack {
    pub(super) offset: u64,
    pub(super) size: u64,
}

/// What a block, 7z's unit of compression, is made of.
#[derive(Debug)]
pub(super) struct Block {
    pub(super) coders: Vec<Coder>,
    /// The coder whose output is the block's.
    pub(super) root: usize,
    pub(super) packs: Vec<Pack>,
    /// The entries with data, in the order their data comes.
    pub(super) files: Vec<usize>,
    pub(super) encrypted: bool,
    pub(super) method: String,
    /// Why nothing in the block can be decoded.
    pub(super) unsupported: Option<String>,
}

impl Block {
    /// Bytes of packed data.
    pub(super) fn packed(&self) -> u64 {
        self.packs
            .iter()
            .fold(0, |sum, pack| sum.saturating_add(pack.size))
    }

    /// Whether a wrong password shows up without checking a whole file.
    pub(super) fn notices_wrong_key(&self) -> bool {
        let real: Vec<Method> = self
            .coders
            .iter()
            .map(|coder| coder.method)
            .filter(|&method| method != Method::Aes)
            .collect();
        !real.contains(&Method::Ppmd) && real.iter().any(|method| method.notices_noise())
    }

    /// The most memory decoding the block on one thread takes. An error means
    /// the block's properties make no sense.
    pub(super) fn memory(&self) -> Result<u64> {
        let mut total = 0_u64;
        for coder in &self.coders {
            let bytes = match coder.method {
                Method::Lzma => {
                    let (byte, dictionary) = lzma_properties(coder)?;
                    let used = used_dictionary(dictionary, coder.size);
                    let kib = lzma_get_memory_usage_by_props(used, byte)
                        .map_err(|_| Error::corrupt("the LZMA properties are not valid"))?;
                    u64::from(kib) * KIB
                }
                Method::Lzma2 => {
                    let used = used_dictionary(lzma2_dictionary(coder)?, coder.size);
                    u64::from(lzma2_get_memory_usage(used)) * KIB
                }
                Method::Ppmd => u64::from(ppmd_properties(coder)?.1) + MIB,
                Method::Bzip2 => 4 * MIB,
                Method::Deflate | Method::Deflate64 => 256 * KIB,
                Method::Zstd => zstd_window(coder.size) + MIB,
                Method::Lz4 => 17 * MIB,
                Method::Brotli => 17 * MIB,
                Method::Bcj2 => 2 * MIB,
                Method::Aes | Method::Copy | Method::Delta | Method::Bcj(_) => 128 * KIB,
            };
            total = total.saturating_add(bytes);
        }
        Ok(total)
    }
}

/// The window allowed to a zstd stream of this much output. Its frames do not
/// say in the header, and more than 128 MiB is not used without being asked for.
pub(super) fn zstd_window(size: u64) -> u64 {
    size.clamp(8 * MIB, 128 * MIB).next_power_of_two()
}

/// The part of a dictionary that `size` bytes of output can use.
pub(super) fn used_dictionary(dictionary: u32, size: u64) -> u32 {
    let size = u32::try_from(size).unwrap_or(u32::MAX);
    dictionary.min(size).max(DICT_SIZE_MIN)
}

pub(super) fn lzma_properties(coder: &Coder) -> Result<(u8, u32)> {
    let [byte, a, b, c, d, ..] = *coder.properties.as_slice() else {
        return Err(Error::corrupt("the LZMA properties are too short"));
    };
    Ok((byte, u32::from_le_bytes([a, b, c, d])))
}

pub(super) fn lzma2_dictionary(coder: &Coder) -> Result<u32> {
    match coder.properties.first() {
        Some(&bits @ 0..40) => Ok((2 | u32::from(bits & 1)) << (bits / 2 + 11)),
        Some(40) => Ok(u32::MAX),
        _ => Err(Error::corrupt("the LZMA2 properties are not valid")),
    }
}

/// The order and the model size.
pub(super) fn ppmd_properties(coder: &Coder) -> Result<(u32, u32)> {
    let [order, a, b, c, d, ..] = *coder.properties.as_slice() else {
        return Err(Error::corrupt("the PPMd properties are too short"));
    };
    let memory = u32::from_le_bytes([a, b, c, d]);
    let order = u32::from(order);
    if !(ppmd_rust::PPMD7_MIN_ORDER..=ppmd_rust::PPMD7_MAX_ORDER).contains(&order)
        || !(ppmd_rust::PPMD7_MIN_MEM_SIZE..=ppmd_rust::PPMD7_MAX_MEM_SIZE).contains(&memory)
    {
        return Err(Error::corrupt("the PPMd properties are out of range"));
    }
    Ok((order, memory))
}

/// The header, checked.
#[derive(Debug)]
pub(super) struct Model {
    pub(super) files: Vec<File>,
    /// Which block holds each entry's data.
    pub(super) block_of: Vec<Option<usize>>,
    pub(super) blocks: Vec<Block>,
}

impl Model {
    /// Roughly what the model keeps in memory.
    pub(super) fn memory(&self) -> u64 {
        let names: usize = self.files.iter().map(|file| file.name.capacity()).sum();
        let coders: usize = self.blocks.iter().map(|block| block.coders.len()).sum();
        let bytes = self.files.len() * (size_of::<File>() + size_of::<Option<usize>>() * 2)
            + names
            + self.blocks.len() * size_of::<Block>()
            + coders * (size_of::<Coder>() + 64);
        bytes as u64
    }

    fn new(archive: sevenz::Archive, source: &Source) -> Result<Self> {
        let block_of = archive.stream_map.file_block_index.clone();
        let count = archive.files.len();
        if !archive.blocks.is_empty() && block_of.len() != count {
            return Err(Error::corrupt("the header's maps do not agree"));
        }
        let block_of = if block_of.len() == count {
            block_of
        } else {
            vec![None; count]
        };

        let mut blocks = Vec::new();
        blocks
            .try_reserve_exact(archive.blocks.len())
            .map_err(|_| Error::corrupt("the header declares too many blocks"))?;
        for (index, block) in archive.blocks.iter().enumerate() {
            blocks.push(Block::new(&archive, index, block, source)?);
        }
        for (index, file) in archive.files.iter().enumerate() {
            if !file.has_stream {
                continue;
            }
            let block = block_of[index]
                .and_then(|block| blocks.get_mut(block))
                .ok_or_else(|| Error::corrupt("an entry with data is in no block"))?;
            block.files.push(index);
        }
        for block in &blocks {
            let size = block.files.iter().try_fold(0_u64, |sum, &file| {
                sum.checked_add(archive.files[file].size)
            });
            if size.is_none_or(|size| size > block.coders[block.root].size) {
                return Err(Error::corrupt("the files of a block are larger than it"));
            }
        }
        Ok(Self {
            files: archive.files,
            block_of,
            blocks,
        })
    }
}

impl Block {
    fn new(
        archive: &sevenz::Archive,
        index: usize,
        block: &sevenz::Block,
        source: &Source,
    ) -> Result<Self> {
        let bad = |what: &str| Error::corrupt(format!("a block {what}"));
        if block.coders.is_empty() || block.coders.len() > MAX_CODERS {
            return Err(bad("has no coders, or too many"));
        }

        // The packed streams of this block follow one another.
        let map = &archive.stream_map;
        let first = *map
            .block_first_pack_stream_index()
            .get(index)
            .ok_or_else(|| bad("has no packed streams"))?;
        let mut packs = Vec::new();
        for i in 0..block.packed_streams().len() {
            let at = first.checked_add(i).ok_or_else(|| bad("is out of range"))?;
            let (Some(&start), Some(&size)) = (
                map.pack_stream_offsets().get(at),
                archive.pack_sizes().get(at),
            ) else {
                return Err(bad("names a packed stream that is not there"));
            };
            let offset = (super::source::START_HEADER as u64)
                .checked_add(archive.pack_pos())
                .and_then(|at| at.checked_add(start))
                .ok_or_else(|| bad("starts out of range"))?;
            if offset
                .checked_add(size)
                .is_none_or(|end| end > source.len())
            {
                return Err(source.cut_short());
            }
            packs.push(Pack { offset, size });
        }

        // Every coder has one output, numbered as the coder is. Inputs are
        // numbered across the block.
        let mut coders = Vec::with_capacity(block.coders.len());
        let mut unsupported = None;
        let mut input = 0_u64;
        for (number, coder) in block.coders.iter().enumerate() {
            let method = match Method::from_id(coder.encoder_method_id()) {
                Ok(method) => method,
                Err(name) => {
                    unsupported.get_or_insert(name);
                    Method::Copy
                }
            };
            let wanted = if method == Method::Bcj2 { 4 } else { 1 };
            let count = coder.num_in_streams();
            if unsupported.is_none() && count != wanted {
                return Err(bad("has a coder with the wrong number of inputs"));
            }
            let mut inputs = Vec::new();
            for _ in 0..count.min(MAX_CODERS as u64) {
                let packed = block.packed_streams().iter().position(|&i| i == input);
                let bound = block.bind_pairs().find(|&(to, _)| to == input);
                inputs.push(match (packed, bound) {
                    (Some(pack), None) => Input::Pack(pack),
                    (None, Some((_, from))) => match usize::try_from(from) {
                        Ok(from) if from < block.coders.len() => Input::Coder(from),
                        _ => return Err(bad("connects a coder that is not there")),
                    },
                    _ => return Err(bad("leaves an input unconnected")),
                });
                input += 1;
            }
            coders.push(Coder {
                method,
                properties: coder.properties().to_vec(),
                size: block.get_unpack_size_at_index(number),
                inputs,
            });
        }

        // The coder no other reads from gives the block's output.
        let mut read = vec![false; coders.len()];
        for coder in &coders {
            for input in &coder.inputs {
                if let Input::Coder(from) = *input
                    && std::mem::replace(&mut read[from], true)
                {
                    return Err(bad("reads one coder twice"));
                }
            }
        }
        let mut roots = (0..coders.len()).filter(|&i| !read[i]);
        let (Some(root), None) = (roots.next(), roots.next()) else {
            return Err(bad("does not have one output"));
        };
        // Each coder is read at most once and the root not at all, so walking
        // from the root cannot go round in circles. What it reads is named in
        // the order the data passes through it.
        let mut names = Vec::new();
        let mut stack = vec![(root, false)];
        while let Some((at, ready)) = stack.pop() {
            if ready {
                let name = coders[at].method.name();
                if !names.contains(&name) {
                    names.push(name);
                }
                continue;
            }
            stack.push((at, true));
            for input in coders[at].inputs.iter().rev() {
                if let Input::Coder(from) = *input {
                    stack.push((from, false));
                }
            }
        }
        let encrypted = coders.iter().any(|coder| coder.method == Method::Aes);
        let method = match &unsupported {
            Some(name) => name.clone(),
            None => names.join("+"),
        };
        Ok(Self {
            coders,
            root,
            packs,
            files: Vec::new(),
            encrypted,
            method,
            unsupported,
        })
    }
}

/// Why the header could not be read.
pub(super) enum HeaderError {
    /// It is encrypted and there was no password.
    Encrypted,
    Other(Error),
}

/// Reads and checks the header.
pub(super) fn read(
    source: &Arc<Source>,
    job: &JobContext,
    password: &sevenz::Password,
) -> std::result::Result<Model, HeaderError> {
    let budget = job.memory().total();
    let limit = usize::try_from(budget.max(HEADER_FLOOR) / KIB).unwrap_or(usize::MAX);
    let mut reader = source.reader(job);
    // The library is careful with hostile headers. Should it panic all the
    // same, that is damage and not a crash.
    let archive = catch_unwind(AssertUnwindSafe(|| {
        sevenz::Archive::read_with_memory_limit::<SourceReader>(&mut reader, password, limit)
    }))
    .map_err(|_| HeaderError::Other(Error::corrupt("the header cannot be read")))?;
    let archive = archive.map_err(|error| match error {
        sevenz::Error::PasswordRequired if password.is_empty() => HeaderError::Encrypted,
        error => HeaderError::Other(library_error(error, budget)),
    })?;
    catch_unwind(AssertUnwindSafe(|| Model::new(archive, source)))
        .map_err(|_| HeaderError::Other(Error::corrupt("the header cannot be read")))?
        .map_err(HeaderError::Other)
}

/// The engine's error for one of the library's.
fn library_error(error: sevenz::Error, budget: u64) -> Error {
    use sevenz::Error as Library;

    match error {
        Library::ChecksumVerificationFailed | Library::NextHeaderCrcMismatch => {
            Error::Corrupt(Damage::Checksum)
        }
        Library::Io(e, _) | Library::MaybeBadPassword(e) | Library::FileOpen(e, _) => io_error(e),
        Library::MaxMemLimited { actaul_kb, .. } => {
            let needed = (actaul_kb as u64).saturating_mul(KIB);
            Error::LimitExceeded(Limit::Memory {
                needed,
                max: budget,
            })
        }
        Library::PasswordRequired => Error::PasswordRequired,
        Library::UnsupportedCompressionMethod(method) => Error::UnsupportedMethod { method },
        Library::Unsupported(what) => Error::UnsupportedMethod {
            method: what.into_owned(),
        },
        Library::UnsupportedVersion { major, minor } => Error::UnsupportedMethod {
            method: format!("7z version {major}.{minor}"),
        },
        Library::EntryLimitExceeded { max, .. } => {
            Error::LimitExceeded(Limit::Entries { max: max as u64 })
        }
        Library::Other(what) => Error::corrupt(what.into_owned()),
        other => Error::corrupt(format!("{other:?}")),
    }
}

/// An I/O error met while parsing: ours, or the header being wrong.
fn io_error(error: io::Error) -> Error {
    if let Some(inner) = error.get_ref().and_then(|e| e.downcast_ref::<Error>()) {
        return inner.clone();
    }
    match error.kind() {
        io::ErrorKind::UnexpectedEof => Error::corrupt("the header ends too early"),
        _ => Error::corrupt(format!("the header is not valid: {error}")),
    }
}
