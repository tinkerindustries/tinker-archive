//! Extra fields. Every one is optional and untrusted: one that is too short or
//! cut off is passed over.

use std::time::SystemTime;

use libdeflater::crc32;

use super::time;

/// The values a record leaves to the ZIP64 field, marked by all ones in the
/// record itself.
pub(super) struct Sizes {
    pub(super) uncompressed: u64,
    pub(super) compressed: u64,
    pub(super) offset: u64,
    pub(super) disk: u32,
}

/// The fields of an extra block, as `(id, data)`.
fn fields(mut extra: &[u8]) -> impl Iterator<Item = (u16, &[u8])> {
    std::iter::from_fn(move || {
        let (header, rest) = extra.split_first_chunk::<4>()?;
        let id = u16::from_le_bytes([header[0], header[1]]);
        let length = usize::from(u16::from_le_bytes([header[2], header[3]]));
        let data = rest.get(..length)?;
        extra = &rest[length..];
        Some((id, data))
    })
}

/// Whether there is a ZIP64 field.
pub(super) fn has_zip64(extra: &[u8]) -> bool {
    find(extra, 0x0001).is_some()
}

fn find(extra: &[u8], wanted: u16) -> Option<&[u8]> {
    fields(extra).find(|&(id, _)| id == wanted).map(|(_, d)| d)
}

fn take<const N: usize>(data: &mut &[u8]) -> Option<[u8; N]> {
    let (head, rest) = data.split_first_chunk::<N>()?;
    *data = rest;
    Some(*head)
}

/// Fills in from the ZIP64 field whatever the record marks as too large for
/// itself. False if a marked value is missing.
pub(super) fn zip64(extra: &[u8], sizes: &mut Sizes) -> bool {
    let wide = u64::from(u32::MAX);
    let needed = sizes.uncompressed == wide
        || sizes.compressed == wide
        || sizes.offset == wide
        || sizes.disk == u32::from(u16::MAX);
    if !needed {
        return true;
    }
    let Some(mut data) = find(extra, 0x0001) else {
        // Exactly 65535 volumes is not a thing; the rest are sizes.
        return false;
    };
    // Only the marked values are there, in this order.
    for value in [
        &mut sizes.uncompressed,
        &mut sizes.compressed,
        &mut sizes.offset,
    ] {
        if *value == wide {
            let Some(bytes) = take(&mut data) else {
                return false;
            };
            *value = u64::from_le_bytes(bytes);
        }
    }
    if sizes.disk == u32::from(u16::MAX) {
        let Some(bytes) = take(&mut data) else {
            return false;
        };
        sizes.disk = u32::from_le_bytes(bytes);
    }
    true
}

/// The name in the Info-ZIP Unicode path field, if it belongs to `raw`: the
/// field holds a checksum of the name it replaces, so that a tool that renames
/// an entry and does not know the field makes it stale.
pub(super) fn unicode_path<'a>(extra: &'a [u8], raw: &[u8]) -> Option<&'a str> {
    let mut data = find(extra, 0x7075)?;
    let [version] = take(&mut data)?;
    let checksum = u32::from_le_bytes(take(&mut data)?);
    if version != 1 || checksum != crc32(raw) || data.is_empty() {
        return None;
    }
    std::str::from_utf8(data).ok()
}

/// The modification time in UTC, from whichever field has the finest one: NTFS,
/// then the extended timestamp, then the old Unix fields.
pub(super) fn modified(extra: &[u8]) -> Option<SystemTime> {
    ntfs(extra)
        .or_else(|| extended(extra))
        .or_else(|| old_unix(extra))
}

fn ntfs(extra: &[u8]) -> Option<SystemTime> {
    // Four reserved bytes, then attributes of the same shape as extra fields.
    let attributes = find(extra, 0x000a)?.get(4..)?;
    let mut times = find(attributes, 0x0001)?;
    time::filetime(u64::from_le_bytes(take(&mut times)?))
}

fn extended(extra: &[u8]) -> Option<SystemTime> {
    let mut data = find(extra, 0x5455)?;
    let [flags] = take(&mut data)?;
    if flags & 1 == 0 {
        return None;
    }
    time::unix(i32::from_le_bytes(take(&mut data)?).into())
}

/// The PKWARE (0x000d) and first Info-ZIP (0x5855) Unix fields: access time,
/// then modification time.
fn old_unix(extra: &[u8]) -> Option<SystemTime> {
    let mut data = find(extra, 0x000d).or_else(|| find(extra, 0x5855))?;
    let _accessed: [u8; 4] = take(&mut data)?;
    time::unix(i32::from_le_bytes(take(&mut data)?).into())
}

/// What the WinZip AES field says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Aes {
    /// 1 keeps the CRC, 2 leaves it zero.
    pub(super) version: u16,
    /// 1, 2 or 3 for 128, 192 or 256 bits.
    pub(super) strength: u8,
    /// The compression method under the encryption.
    pub(super) method: u16,
}

pub(super) fn aes(extra: &[u8]) -> Option<Aes> {
    let mut data = find(extra, 0x9901)?;
    let version = u16::from_le_bytes(take(&mut data)?);
    let vendor: [u8; 2] = take(&mut data)?;
    let [strength] = take(&mut data)?;
    let method = u16::from_le_bytes(take(&mut data)?);
    (matches!(version, 1 | 2) && vendor == *b"AE" && matches!(strength, 1..=3)).then_some(Aes {
        version,
        strength,
        method,
    })
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use super::*;

    fn field(id: u16, data: &[u8]) -> Vec<u8> {
        let mut out = id.to_le_bytes().to_vec();
        out.extend((data.len() as u16).to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    #[test]
    fn zip64_supplies_only_the_marked_values_in_order() {
        let extra = field(1, &[7u64.to_le_bytes(), 9u64.to_le_bytes()].concat());
        let mut sizes = Sizes {
            uncompressed: u64::from(u32::MAX),
            compressed: 5,
            offset: u64::from(u32::MAX),
            disk: 0,
        };
        assert!(zip64(&extra, &mut sizes));
        assert_eq!(
            (sizes.uncompressed, sizes.compressed, sizes.offset),
            (7, 5, 9)
        );
    }

    #[test]
    fn a_missing_or_short_zip64_field_is_noticed() {
        for extra in [vec![], field(1, &[0; 7]), field(1, &[])] {
            let mut sizes = Sizes {
                uncompressed: u64::from(u32::MAX),
                compressed: 0,
                offset: 0,
                disk: 0,
            };
            assert!(!zip64(&extra, &mut sizes), "{extra:?}");
        }
    }

    #[test]
    fn a_unicode_name_counts_only_for_the_name_it_was_made_for() {
        let mut data = vec![1];
        data.extend(crc32(b"old").to_le_bytes());
        data.extend("né".as_bytes());
        let extra = field(0x7075, &data);
        assert_eq!(unicode_path(&extra, b"old"), Some("né"));
        assert_eq!(unicode_path(&extra, b"new"), None);
    }

    #[test]
    fn the_finest_time_wins() {
        let seconds = |s| UNIX_EPOCH + Duration::from_secs(s);
        let extended = field(0x5455, &[[1].as_slice(), &100i32.to_le_bytes()].concat());
        assert_eq!(modified(&extended), Some(seconds(100)));
        let mut ntfs = vec![0; 4];
        let ticks = (11_644_473_600u64 + 200) * 10_000_000;
        ntfs.extend(field(1, &[ticks.to_le_bytes(); 3].concat()));
        let both = [extended, field(0x000a, &ntfs)].concat();
        assert_eq!(modified(&both), Some(seconds(200)));
        let unix = field(0x000d, &[1u32.to_le_bytes(), 2u32.to_le_bytes()].concat());
        assert_eq!(modified(&unix), Some(seconds(2)));
    }

    #[test]
    fn cut_off_fields_are_passed_over() {
        for extra in [
            &[1][..],
            &[1, 0, 9, 0, 1],
            &[0x55, 0x54, 1, 0, 1],
            &[0x0a, 0, 3, 0, 0, 0, 0],
            &[0x01, 0x99, 2, 0, 1, 0],
        ] {
            assert_eq!(modified(extra), None);
            assert_eq!(aes(extra), None);
        }
    }
}
