//! How entry names are stored.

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

/// Decodes a stored name.
///
/// `unicode` is the Info-ZIP Unicode path field, already checked against `raw`.
/// Without it or the UTF-8 flag the name is code page 437, except that a name
/// written on Unix or macOS that is valid UTF-8 is taken as UTF-8, which is what
/// 7-Zip does and what the macOS Archive Utility needs: it writes UTF-8 and does
/// not set the flag.
///
/// On the systems whose separator is `\`, `\` becomes `/`.
pub(super) fn decode(raw: &[u8], flags: u16, host: u8, unicode: Option<&str>) -> EntryPath {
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
    if matches!(host, HOST_UNIX | HOST_DARWIN)
        && let Ok(text) = std::str::from_utf8(raw)
    {
        return EntryPath::decoded(raw, separators(text));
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
        assert_eq!(decode(b"\x82", 0, HOST_UNIX, None).as_str(), "é");
        assert_eq!(decode(b"x", 0, HOST_FAT, Some("ü")).as_str(), "ü");
        assert!(!decode(b"\xff", UTF8_FLAG, HOST_UNIX, None).is_exact());
    }

    #[test]
    fn backslashes_separate_only_where_the_writer_says_so() {
        assert_eq!(decode(br"a\b", 0, HOST_FAT, None).as_str(), "a/b");
        assert_eq!(decode(br"a\b", 0, HOST_NTFS, None).as_str(), "a/b");
        assert_eq!(decode(br"a\b", 0, HOST_UNIX, None).as_str(), r"a\b");
    }
}
