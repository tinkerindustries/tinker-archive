//! Fields of a tar header block and of pax records. Pure parsing.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(crate) const BLOCK: usize = 512;

const NAME: std::ops::Range<usize> = 0..100;
const MODE: std::ops::Range<usize> = 100..108;
const SIZE: std::ops::Range<usize> = 124..136;
const MTIME: std::ops::Range<usize> = 136..148;
const CHECKSUM: std::ops::Range<usize> = 148..156;
const TYPE: usize = 156;
const LINK: std::ops::Range<usize> = 157..257;
const MAGIC: std::ops::Range<usize> = 257..265;
const PREFIX: std::ops::Range<usize> = 345..500;
/// In a GNU sparse header: whether extension blocks follow it.
const SPARSE_EXTENDED: usize = 482;
/// In a sparse extension block: whether another one follows.
pub(super) const EXTENSION_EXTENDED: usize = 504;

pub(super) struct Header<'a>(pub(super) &'a [u8; BLOCK]);

impl Header<'_> {
    /// A field up to its first NUL.
    fn text(&self, field: std::ops::Range<usize>) -> &[u8] {
        let field = &self.0[field];
        let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
        &field[..end]
    }

    pub(super) fn checksum_matches(&self) -> bool {
        let Some(stored) = number(&self.0[CHECKSUM]) else {
            return false;
        };
        // Some old implementations summed the bytes as signed.
        let (mut unsigned, mut signed) = (0i64, 0i64);
        for (i, &byte) in self.0.iter().enumerate() {
            let byte = if CHECKSUM.contains(&i) { b' ' } else { byte };
            unsigned += i64::from(byte);
            signed += i64::from(byte as i8);
        }
        stored == unsigned || stored == signed
    }

    /// The name, with the POSIX prefix field where the format has one.
    pub(super) fn name(&self) -> Vec<u8> {
        let name = self.text(NAME);
        // GNU tar uses these bytes for other things.
        let prefix = if &self.0[MAGIC][..6] == b"ustar\0" {
            self.text(PREFIX)
        } else {
            b""
        };
        if prefix.is_empty() {
            name.to_vec()
        } else {
            [prefix, b"/", name].concat()
        }
    }

    pub(super) fn link_name(&self) -> &[u8] {
        self.text(LINK)
    }

    pub(super) fn type_flag(&self) -> u8 {
        self.0[TYPE]
    }

    pub(super) fn size(&self) -> Option<u64> {
        number(&self.0[SIZE]).and_then(|size| u64::try_from(size).ok())
    }

    pub(super) fn mode(&self) -> Option<u32> {
        number(&self.0[MODE]).map(|mode| (mode & 0o7777) as u32)
    }

    pub(super) fn modified(&self) -> Option<SystemTime> {
        time(number(&self.0[MTIME])?, 0)
    }

    pub(super) fn sparse_extends(&self) -> bool {
        self.0[SPARSE_EXTENDED] != 0
    }
}

/// An octal field, or GNU's base-256 form for values too large for that.
pub(super) fn number(field: &[u8]) -> Option<i64> {
    let (&first, rest) = field.split_first()?;
    if first & 0x80 != 0 {
        // 0x80 marks a positive value; 0xff starts a negative one.
        let mut value = i128::from(if first == 0xff {
            -1
        } else {
            (first & 0x7f) as i8
        });
        for &byte in rest {
            value = value.checked_mul(256)? + i128::from(byte);
        }
        return i64::try_from(value).ok();
    }
    let digits = field
        .iter()
        .skip_while(|&&b| b == b' ')
        .take_while(|&&b| b != 0 && b != b' ');
    let mut value = 0i64;
    for &digit in digits {
        if !(b'0'..=b'7').contains(&digit) {
            return None;
        }
        value = value.checked_mul(8)?.checked_add(i64::from(digit - b'0'))?;
    }
    Some(value)
}

fn time(seconds: i64, nanoseconds: u32) -> Option<SystemTime> {
    let whole = Duration::from_secs(seconds.unsigned_abs());
    let base = if seconds < 0 {
        UNIX_EPOCH.checked_sub(whole)?
    } else {
        UNIX_EPOCH.checked_add(whole)?
    };
    base.checked_add(Duration::from_nanos(u64::from(nanoseconds)))
}

/// The pax records that matter here. Others are ignored, so that a stream of
/// headers cannot make this grow.
#[derive(Clone, Default)]
pub(super) struct Pax {
    pub(super) path: Option<Vec<u8>>,
    pub(super) link_path: Option<Vec<u8>>,
    pub(super) size: Option<u64>,
    pub(super) modified: Option<SystemTime>,
    /// GNU's sparse records were seen.
    pub(super) sparse: bool,
    pub(super) sparse_name: Option<Vec<u8>>,
}

impl Pax {
    /// Adds the records of one extended header. `None` if it is malformed.
    pub(super) fn read(&mut self, mut data: &[u8]) -> Option<()> {
        // Each record is "length key=value\n", the length counting all of it.
        while !data.is_empty() {
            let space = data.iter().position(|&b| b == b' ')?;
            let length: usize = std::str::from_utf8(&data[..space]).ok()?.parse().ok()?;
            let record = data.get(space + 1..length)?;
            let record = record.strip_suffix(b"\n")?;
            let equals = record.iter().position(|&b| b == b'=')?;
            self.set(&record[..equals], &record[equals + 1..])?;
            data = &data[length..];
        }
        Some(())
    }

    fn set(&mut self, key: &[u8], value: &[u8]) -> Option<()> {
        // An empty value withdraws an earlier one.
        let present = (!value.is_empty()).then_some(value);
        match key {
            b"path" => self.path = present.map(<[u8]>::to_vec),
            b"linkpath" => self.link_path = present.map(<[u8]>::to_vec),
            b"size" => {
                self.size = match present {
                    Some(v) => Some(std::str::from_utf8(v).ok()?.parse().ok()?),
                    None => None,
                };
            }
            b"mtime" => self.modified = present.and_then(decimal_time),
            b"GNU.sparse.name" => self.sparse_name = present.map(<[u8]>::to_vec),
            _ if key.starts_with(b"GNU.sparse.") => self.sparse = true,
            _ => {}
        }
        Some(())
    }
}

/// `seconds[.fraction]`, possibly negative.
fn decimal_time(value: &[u8]) -> Option<SystemTime> {
    let value = std::str::from_utf8(value).ok()?;
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    let mut seconds: i64 = whole.parse().ok()?;
    let mut nanoseconds = 0u32;
    let mut scale = 100_000_000;
    for digit in fraction.chars().take(9) {
        nanoseconds += digit.to_digit(10)? * scale;
        scale /= 10;
    }
    // -1.25 is a quarter second before -1, so it is -2 plus three quarters.
    if whole.starts_with('-') && nanoseconds > 0 {
        seconds = seconds.checked_sub(1)?;
        nanoseconds = 1_000_000_000 - nanoseconds;
    }
    time(seconds, nanoseconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_in_octal_and_base_256() {
        assert_eq!(number(b"0000644\0"), Some(0o644));
        assert_eq!(number(b"   12 \0 "), Some(0o12));
        assert_eq!(number(b"\0\0\0\0"), Some(0));
        assert_eq!(number(b"12x"), None);
        assert_eq!(
            number(b"\x80\0\0\0\0\0\x02\0\0\0\0\0"),
            Some(0x0200_0000_0000)
        );
        assert_eq!(number(&[0xff; 12]), Some(-1));
        assert_eq!(number(&[0xbf; 12]), None);
    }

    #[test]
    fn pax_records() {
        let mut pax = Pax::default();
        pax.read(b"16 path=a/b c=d\n11 size=42\n20 mtime=1700000000\n")
            .unwrap();
        assert_eq!(pax.path.as_deref(), Some(&b"a/b c=d"[..]));
        assert_eq!(pax.size, Some(42));
        assert!(pax.modified.is_some());
        pax.read(b"8 path=\n").unwrap();
        assert_eq!(pax.path, None);
        assert!(!pax.sparse);
        pax.read(b"22 GNU.sparse.major=1\n").unwrap();
        assert!(pax.sparse);
        for bad in [
            &b"99 path=a\n"[..],
            b"1 path=a\n",
            b"0 path=a\n",
            b"x path=a\n",
            b"10 pathaaa\n",
            b"10 size=-1\n",
        ] {
            assert!(Pax::default().read(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn times_before_1970_and_with_fractions() {
        let quarter = Duration::from_millis(250);
        assert_eq!(
            decimal_time(b"10.25"),
            Some(UNIX_EPOCH + Duration::from_secs(10) + quarter)
        );
        assert_eq!(
            decimal_time(b"-1.25"),
            Some(UNIX_EPOCH - Duration::from_secs(1) - quarter)
        );
        assert_eq!(decimal_time(b"-0.25"), Some(UNIX_EPOCH - quarter));
    }
}
