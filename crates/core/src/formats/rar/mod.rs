//! RAR 4, 5 and 7.
//!
//! Decoding is done by the official UnRAR source, which has its own licence and
//! is behind the `rar` feature. Only `adapter` knows about it, so replacing it
//! means rewriting that one file. Without the feature RAR archives are still
//! recognised, and are unsupported. See `docs/rar.md`.

#[cfg(feature = "rar")]
mod adapter;
#[cfg(feature = "rar")]
mod backend;

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

#[cfg(not(feature = "rar"))]
use crate::archive::{Archive, Backend};
#[cfg(not(feature = "rar"))]
use crate::detect::Format;
use crate::error::{Error, IoOp, Result};
#[cfg(not(feature = "rar"))]
use crate::job::JobContext;

const RAR4: &[u8] = b"Rar!\x1a\x07\x00";
const RAR5: &[u8] = b"Rar!\x1a\x07\x01\x00";

/// How far into a self-extracting archive the RAR data may start. UnRAR looks
/// no further.
const MAX_SFX: u64 = 4 * 1024 * 1024;

pub(crate) struct RarBackend;

#[cfg(not(feature = "rar"))]
impl Backend for RarBackend {
    fn open(&self, _path: &Path, _format: Format, _job: &JobContext) -> Result<Box<dyn Archive>> {
        Err(Error::UnsupportedFormat { format: "rar" })
    }
}

/// Whether the first bytes of a file are those of RAR 4 or RAR 5 and later.
pub(crate) fn probe(head: &[u8]) -> bool {
    head.starts_with(RAR4) || head.starts_with(RAR5)
}

/// Looks for a self-extracting RAR: a program with an archive after it.
pub(crate) fn probe_unmarked(path: &Path, file: &mut File) -> Result<bool> {
    find_after_program(file).map_err(|e| Error::io(IoOp::Read, path, e))
}

fn find_after_program(file: &mut File) -> io::Result<bool> {
    file.seek(SeekFrom::Start(0))?;
    let mut data = Vec::new();
    file.take(4).read_to_end(&mut data)?;
    // Only programs: the signature also turns up in ordinary files that talk
    // about RAR.
    let program = data.starts_with(b"MZ")
        || matches!(
            data.as_slice(),
            b"\x7fELF" | [0xfe, 0xed, 0xfa, 0xce | 0xcf] | [0xce | 0xcf, 0xfa, 0xed, 0xfe]
        );
    if !program {
        return Ok(false);
    }
    file.take(MAX_SFX).read_to_end(&mut data)?;
    Ok(data
        .windows(RAR4.len() - 1)
        .enumerate()
        .filter(|(_, window)| *window == &RAR4[..6])
        .any(|(at, _)| starts_archive(&data[at..])))
}

/// Whether a signature is followed by a main header that makes sense, so that
/// the signature's bytes alone, as a RAR program holds them, do not count.
fn starts_archive(data: &[u8]) -> bool {
    if data.starts_with(RAR4) {
        // CRC (2 bytes), then the type of the main header.
        return data.get(RAR4.len() + 2) == Some(&0x73);
    }
    let Some(rest) = data.strip_prefix(RAR5) else {
        return false;
    };
    // CRC-32, then the size of the header as a variable-length integer, which
    // the CRC covers together with the header.
    let Some((crc, header)) = rest.split_first_chunk::<4>() else {
        return false;
    };
    let mut size = 0usize;
    let mut digits = 0;
    for (i, &byte) in header.iter().take(3).enumerate() {
        size |= usize::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            digits = i + 1;
            break;
        }
    }
    if digits == 0 || size == 0 {
        return false;
    }
    header.get(..digits + size).is_some_and(|covered| {
        let mut check = flate2::Crc::new();
        check.update(covered);
        check.sum() == u32::from_le_bytes(*crc)
    })
}
