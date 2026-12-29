//! The structures of the format: the end of central directory record and its
//! ZIP64 form, the central directory and the local header.

use std::io;

use super::volumes::{Source, Volumes};
use crate::error::{Error, Result};

const LOCAL: [u8; 4] = *b"PK\x03\x04";
const CENTRAL: [u8; 4] = *b"PK\x01\x02";
const END: [u8; 4] = *b"PK\x05\x06";
const END_64: [u8; 4] = *b"PK\x06\x06";
const LOCATOR_64: [u8; 4] = *b"PK\x06\x07";
/// An optional record that may follow the last central directory record.
const SIGNATURE: [u8; 4] = *b"PK\x05\x05";

pub(super) const LOCAL_LENGTH: usize = 30;
const CENTRAL_LENGTH: usize = 46;
const END_LENGTH: usize = 22;
const END_64_LENGTH: usize = 56;
const LOCATOR_LENGTH: usize = 20;
/// The longest archive comment.
const MAX_COMMENT: usize = 65_535;
/// How much data after the archive is put up with, beyond the room a comment
/// takes: a code signature, say.
const MAX_TRAILING: usize = 64 * 1024;

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    let mut value = [0; 2];
    value.copy_from_slice(&bytes[at..at + 2]);
    u16::from_le_bytes(value)
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    let mut value = [0; 4];
    value.copy_from_slice(&bytes[at..at + 4]);
    u32::from_le_bytes(value)
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    let mut value = [0; 8];
    value.copy_from_slice(&bytes[at..at + 8]);
    u64::from_le_bytes(value)
}

/// Where the central directory is, according to the end of the archive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct End {
    /// Where the central directory starts, counting all volumes as one.
    pub(super) directory: u64,
    pub(super) directory_size: u64,
    /// How many records it says it has, and how many of the low bits of the
    /// true number that keeps.
    pub(super) entries: u64,
    pub(super) entries_mask: u64,
    /// Bytes in front of the archive that its offsets do not count.
    pub(super) prefix: u64,
    /// Whether offsets count from the start of the part each one names.
    pub(super) spanned: bool,
    /// Whether there is data after the end.
    pub(super) trailing: bool,
    /// Whether there is a ZIP64 end record.
    pub(super) zip64: bool,
}

#[derive(Debug)]
pub(super) enum Found {
    End(End),
    /// The end record is in the last of this many parts, which are needed to
    /// make sense of it.
    Spanned {
        disks: u32,
    },
}

/// Finds the end of central directory record.
///
/// A comment may hold anything, including what looks like a whole other archive.
/// Of the records whose comment ends exactly where the file does, the first one
/// that leads to a central directory is the real one, since the others are in its
/// comment; 7-Zip chooses the same way. Failing that, there is data after the
/// archive, and the last record that works is taken. An empty directory is only
/// believed if no record leads to a full one.
pub(super) fn find_end(source: &mut Source, volumes: &Volumes) -> io::Result<Option<Found>> {
    let total = volumes.total();
    let window = total.min((END_LENGTH + MAX_COMMENT + MAX_TRAILING) as u64);
    let base = total - window;
    let mut tail = vec![0; window as usize];
    source.read_at(base, &mut tail)?;

    let mut exact = Vec::new();
    let mut trailing = Vec::new();
    for at in 0..tail.len().saturating_sub(END_LENGTH - 1) {
        if tail[at..at + 4] != END {
            continue;
        }
        let end = at + END_LENGTH + usize::from(u16_at(&tail, at + 20));
        match end.cmp(&tail.len()) {
            std::cmp::Ordering::Equal => exact.push(at),
            std::cmp::Ordering::Less => trailing.push(at),
            std::cmp::Ordering::Greater => {}
        }
    }
    trailing.reverse();

    for (candidates, has_trailing) in [(exact, false), (trailing, true)] {
        let mut empty = None;
        for at in candidates {
            let record = &tail[at..at + END_LENGTH];
            match resolve(source, volumes, base + at as u64, record)? {
                Some(Found::End(mut end)) => {
                    end.trailing = has_trailing;
                    if end.directory_size > 0 {
                        return Ok(Some(Found::End(end)));
                    }
                    empty.get_or_insert(Found::End(end));
                }
                Some(spanned) => return Ok(Some(spanned)),
                None => {}
            }
        }
        if empty.is_some() {
            return Ok(empty);
        }
    }
    Ok(None)
}

/// Checks one candidate record at `position`, and says where it leads.
fn resolve(
    source: &mut Source,
    volumes: &Volumes,
    position: u64,
    record: &[u8],
) -> io::Result<Option<Found>> {
    let mut disk = u32::from(u16_at(record, 4));
    let mut directory_disk = u32::from(u16_at(record, 6));
    let mut entries = u64::from(u16_at(record, 10));
    let mut entries_mask = u64::from(u16::MAX);
    let mut directory_size = u64::from(u32_at(record, 12));
    let mut offset = u64::from(u32_at(record, 16));
    let mut directory_end = position;
    let mut zip64 = false;

    let saturated = disk == u32::from(u16::MAX)
        || entries == u64::from(u16::MAX)
        || directory_size == u64::from(u32::MAX)
        || offset == u64::from(u32::MAX);
    if let Some(locator_at) = position.checked_sub(LOCATOR_LENGTH as u64) {
        let mut locator = [0; LOCATOR_LENGTH];
        source.read_at(locator_at, &mut locator)?;
        if locator[..4] == LOCATOR_64 {
            let disks = u32_at(&locator, 16);
            if disks > 1 && volumes.count() == 1 {
                return Ok(Some(Found::Spanned { disks }));
            }
            // Just before the locator, unless the record has extensions; else
            // where the locator says, which does not count any data in front.
            let adjacent = locator_at.checked_sub(END_64_LENGTH as u64);
            let stated = volumes
                .start_of(u32_at(&locator, 4))
                .and_then(|start| start.checked_add(u64_at(&locator, 8)));
            let mut found = false;
            for at in [adjacent, stated].into_iter().flatten() {
                if at
                    .checked_add(END_64_LENGTH as u64)
                    .is_none_or(|end| end > locator_at)
                {
                    continue;
                }
                let mut wide = [0; END_64_LENGTH];
                source.read_at(at, &mut wide)?;
                if wide[..4] != END_64 {
                    continue;
                }
                disk = u32_at(&wide, 16);
                directory_disk = u32_at(&wide, 20);
                entries = u64_at(&wide, 32);
                entries_mask = u64::MAX;
                directory_size = u64_at(&wide, 40);
                offset = u64_at(&wide, 48);
                directory_end = at;
                zip64 = true;
                found = true;
                break;
            }
            if !found && saturated {
                return Ok(None);
            }
        }
    }

    if disk > 0 && volumes.count() == 1 {
        return Ok(disk.checked_add(1).map(|disks| Found::Spanned { disks }));
    }

    // Where the directory could start, and what that says about the offsets.
    let places = if disk > 0 {
        let start = volumes
            .start_of(directory_disk)
            .and_then(|start| start.checked_add(offset));
        [start.map(|start| (start, 0)), None]
    } else {
        [
            // Where it ends tells how much is in front of the archive.
            directory_end
                .checked_sub(directory_size)
                .and_then(|start| Some((start, start.checked_sub(offset)?))),
            Some((offset, 0)),
        ]
    };
    for (directory, prefix) in places.into_iter().flatten() {
        if directory
            .checked_add(directory_size)
            .is_none_or(|end| end > directory_end)
        {
            continue;
        }
        let plausible = if directory_size == 0 {
            entries == 0
        } else if directory_size < CENTRAL_LENGTH as u64 {
            false
        } else {
            let mut signature = [0; 4];
            source.read_at(directory, &mut signature)?;
            signature == CENTRAL
        };
        if plausible {
            return Ok(Some(Found::End(End {
                directory,
                directory_size,
                entries,
                entries_mask,
                prefix,
                spanned: disk > 0,
                trailing: false,
                zip64,
            })));
        }
    }
    Ok(None)
}

/// One record of the central directory, as it is.
#[derive(Debug)]
pub(super) struct Record<'a> {
    pub(super) made_by: u16,
    pub(super) flags: u16,
    pub(super) method: u16,
    pub(super) time: u16,
    pub(super) date: u16,
    pub(super) crc: u32,
    pub(super) compressed: u32,
    pub(super) uncompressed: u32,
    pub(super) disk: u16,
    pub(super) external: u32,
    pub(super) offset: u32,
    pub(super) name: &'a [u8],
    pub(super) extra: &'a [u8],
}

impl<'a> Record<'a> {
    /// The record at `at` in the directory and where the next one starts.
    pub(super) fn parse(directory: &'a [u8], at: usize) -> Option<(Self, usize)> {
        let fixed = directory.get(at..at.checked_add(CENTRAL_LENGTH)?)?;
        if fixed[..4] != CENTRAL {
            return None;
        }
        let name = at + CENTRAL_LENGTH;
        let extra = name + usize::from(u16_at(fixed, 28));
        let comment = extra + usize::from(u16_at(fixed, 30));
        let next = comment + usize::from(u16_at(fixed, 32));
        if next > directory.len() {
            return None;
        }
        let record = Self {
            made_by: u16_at(fixed, 4),
            flags: u16_at(fixed, 8),
            method: u16_at(fixed, 10),
            time: u16_at(fixed, 12),
            date: u16_at(fixed, 14),
            crc: u32_at(fixed, 16),
            compressed: u32_at(fixed, 20),
            uncompressed: u32_at(fixed, 24),
            disk: u16_at(fixed, 34),
            external: u32_at(fixed, 38),
            offset: u32_at(fixed, 42),
            name: &directory[name..extra],
            extra: &directory[extra..comment],
        };
        Some((record, next))
    }
}

/// Where each record of the directory starts. The end record's count has to
/// agree, as far as it goes.
pub(super) fn index(directory: &[u8], end: &End) -> Result<Vec<usize>> {
    let mut records = Vec::new();
    let mut at = 0;
    while at < directory.len() {
        if directory[at..].starts_with(&SIGNATURE) {
            break;
        }
        let Some((_, next)) = Record::parse(directory, at) else {
            return Err(Error::corrupt("the central directory is broken"));
        };
        records.push(at);
        at = next;
    }
    if (records.len() as u64) & end.entries_mask != end.entries & end.entries_mask {
        return Err(Error::corrupt(
            "the central directory does not have the number of entries it says",
        ));
    }
    Ok(records)
}

/// How long the local header is, from its first 30 bytes: the data follows it.
/// `None` if this is not a local header.
///
/// Nothing else in it is used. Where it disagrees with the central directory,
/// about the name, the method, the sizes or anything else, the directory wins.
pub(super) fn local_header_length(fixed: &[u8; LOCAL_LENGTH]) -> Option<u64> {
    (fixed[..4] == LOCAL)
        .then(|| LOCAL_LENGTH as u64 + u64::from(u16_at(fixed, 26)) + u64::from(u16_at(fixed, 28)))
}
