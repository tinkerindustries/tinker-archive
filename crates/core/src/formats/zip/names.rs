//! How entry names are stored.
//!
//! A name is UTF-8 if the archive says so, or if it was written on Unix or macOS
//! and is valid UTF-8, and otherwise code page 437. One case depends on the
//! system extracting: a name from Unix or macOS that is not flagged and is not
//! valid UTF-8 is in whatever encoding its writer used. Where a file name may be
//! any bytes, as on Linux, the stored bytes are kept, as `unzip` does and as the
//! tar and RAR backends do. Windows and macOS take only Unicode (APFS refuses
//! anything else), so there it is read as code page 437 too.

use crate::entry::EntryPath;

/// The general purpose flag that says the name and comment are UTF-8.
pub(super) const UTF8_FLAG: u16 = 1 << 11;

/// The host systems, from the "version made by" field.
pub(super) const HOST_FAT: u8 = 0;
pub(super) const HOST_UNIX: u8 = 3;
pub(super) const HOST_HPFS: u8 = 6;
pub(super) const HOST_NTFS: u8 = 10;
pub(super) const HOST_VFAT: u8 = 14;
pub(super) const HOST_DARWIN: u8 = 19;

/// The upper half of code page 437. The lower half is ASCII.
const CP437: [char; 128] = [
    'Ç', 'ü', 'é', 'â', 'ä', 'à', 'å', 'ç', 'ê', 'ë', 'è', 'ï', 'î', 'ì', 'Ä', 'Å', //
    'É', 'æ', 'Æ', 'ô', 'ö', 'ò', 'û', 'ù', 'ÿ', 'Ö', 'Ü', '¢', '£', '¥', '₧', 'ƒ', //
    'á', 'í', 'ó', 'ú', 'ñ', 'Ñ', 'ª', 'º', '¿', '⌐', '¬', '½', '¼', '¡', '«', '»', //
    '░', '▒', '▓', '│', '┤', '╡', '╢', '╖', '╕', '╣', '║', '╗', '╝', '╜', '╛', '┐', //
    '└', '┴', '┬', '├', '─', '┼', '╞', '╟', '╚', '╔', '╩', '╦', '╠', '═', '╬', '╧', //
    '╨', '╤', '╥', '╙', '╘', '╒', '╓', '╫', '╪', '┘', '┌', '█', '▄', '▌', '▐', '▀', //
    'α', 'ß', 'Γ', 'π', 'Σ', 'σ', 'µ', 'τ', 'Φ', 'Θ', 'Ω', 'δ', '∞', 'φ', 'ε', '∩', //
    '≡', '±', '≥', '≤', '⌠', '⌡', '÷', '≈', '°', '∙', '·', '√', 'ⁿ', '²', '■', '\u{a0}',
];

pub(super) fn cp437(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&b| match b.checked_sub(0x80) {
            Some(high) => CP437[usize::from(high)],
            None => char::from(b),
        })
        .collect()
}

/// The password `text` as code page 437 bytes, if every character is in it.
pub(super) fn to_cp437(text: &str) -> Option<Vec<u8>> {
    text.chars()
        .map(|c| {
            if c.is_ascii() {
                Some(c as u8)
            } else {
                CP437.iter().position(|&x| x == c).map(|i| 0x80 + i as u8)
            }
        })
        .collect()
}

/// Whether a file name here may be bytes that are not Unicode.
const NAMES_ARE_BYTES: bool = !cfg!(any(windows, target_vendor = "apple"));

/// Decodes a stored name.
///
/// `unicode` is the Info-ZIP Unicode path field, already checked against `raw`.
/// Without it or the UTF-8 flag the name is code page 437, except that a name
/// written on Unix or macOS that is valid UTF-8 is taken as UTF-8, which is what
/// 7-Zip does and what the macOS Archive Utility needs: it writes UTF-8 and does
/// not set the flag. See the module for one that is not valid UTF-8.
///
/// On the systems whose separator is `\`, `\` becomes `/`.
pub(super) fn decode(raw: &[u8], flags: u16, host: u8, unicode: Option<&str>) -> EntryPath {
    decode_for(NAMES_ARE_BYTES, raw, flags, host, unicode)
}

/// [`decode`] for a system whose file names are, or are not, any bytes.
fn decode_for(
    names_are_bytes: bool,
    raw: &[u8],
    flags: u16,
    host: u8,
    unicode: Option<&str>,
) -> EntryPath {
    let backslashes = matches!(host, HOST_FAT | HOST_HPFS | HOST_NTFS | HOST_VFAT);
    let separators = |text: &str| {
        if backslashes {
            text.replace('\\', "/")
        } else {
            text.to_owned()
        }
    };
    if let Some(unicode) = unicode {
        return EntryPath::decoded(raw, separators(unicode));
    }
    if flags & UTF8_FLAG != 0 {
        return match std::str::from_utf8(raw) {
            Ok(text) => EntryPath::decoded(raw, separators(text)),
            // Says UTF-8 and is not: keep the bytes.
            Err(_) => EntryPath::from_bytes(raw),
        };
    }
    if matches!(host, HOST_UNIX | HOST_DARWIN) {
        match std::str::from_utf8(raw) {
            Ok(text) => return EntryPath::decoded(raw, separators(text)),
            Err(_) if names_are_bytes => return EntryPath::from_bytes(raw),
            Err(_) => {}
        }
    }
    EntryPath::decoded(raw, separators(&cp437(raw)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_maps_back() {
        let all: Vec<u8> = (0x20..=0xff).collect();
        assert_eq!(to_cp437(&cp437(&all)).unwrap(), all);
        assert_eq!(cp437(b"\x82\x9c\xe3"), "é£π");
        assert_eq!(to_cp437("€"), None);
    }

    #[test]
    fn the_flag_the_field_and_the_host_decide_the_encoding() {
        let raw = "é".as_bytes();
        assert_eq!(decode(raw, UTF8_FLAG, HOST_FAT, None).as_str(), "é");
        assert_eq!(decode(raw, 0, HOST_FAT, None).as_str(), "├⌐");
        assert_eq!(decode(raw, 0, HOST_UNIX, None).as_str(), "é");
        assert_eq!(decode(raw, 0, HOST_DARWIN, None).as_str(), "é");
        assert_eq!(decode(b"x", 0, HOST_FAT, Some("ü")).as_str(), "ü");
        assert!(!decode(b"\xff", UTF8_FLAG, HOST_UNIX, None).is_exact());
    }

    #[test]
    fn a_unix_name_that_is_not_utf8_depends_on_what_the_system_takes() {
        for host in [HOST_UNIX, HOST_DARWIN] {
            // Linux keeps the bytes.
            let kept = decode_for(true, b"caf\x82", 0, host, None);
            assert!(!kept.is_exact());
            assert_eq!(kept.raw(), b"caf\x82");
            // Windows and macOS read code page 437.
            let read = decode_for(false, b"caf\x82", 0, host, None);
            assert!(read.is_exact());
            assert_eq!(read.as_str(), "café");
        }
        // Valid UTF-8, and a name from DOS, do not depend on it.
        for names_are_bytes in [true, false] {
            let utf8 = decode_for(names_are_bytes, "é".as_bytes(), 0, HOST_UNIX, None);
            assert_eq!(utf8.as_str(), "é");
            let dos = decode_for(names_are_bytes, b"caf\x82", 0, HOST_FAT, None);
            assert_eq!(dos.as_str(), "café");
        }
    }

    #[test]
    fn each_system_gets_its_own_choice() {
        let name = decode(b"\x82", 0, HOST_UNIX, None);
        #[cfg(any(windows, target_vendor = "apple"))]
        assert_eq!(name.as_str(), "é");
        #[cfg(not(any(windows, target_vendor = "apple")))]
        assert_eq!(
            (name.is_exact(), &*name.output_bytes()),
            (false, &b"\x82"[..])
        );
    }

    #[test]
    fn backslashes_separate_only_where_the_writer_says_so() {
        assert_eq!(decode(br"a\b", 0, HOST_FAT, None).as_str(), "a/b");
        assert_eq!(decode(br"a\b", 0, HOST_NTFS, None).as_str(), "a/b");
        assert_eq!(decode(br"a\b", 0, HOST_UNIX, None).as_str(), r"a\b");
    }
}
