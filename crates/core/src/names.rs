//! Names as a front end shows them, and the names the engine gives things.

use std::borrow::Cow;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::Path;

use crate::safety;

/// Highest number tried when looking for a free name.
pub(crate) const MAX_NUMBER: u32 = 10_000;

/// Suffixes that belong to the format and not to the name.
const SUFFIXES: [&str; 11] = [
    ".tar.gz", ".tgz", ".tar", ".gz", ".zip", ".7z", ".rar", ".zip.001", ".7z.001", ".r00", ".z01",
];

/// The file name of `archive` without its archive suffix, which is what a folder
/// for its contents is called.
///
/// Trailing dots and spaces are removed, an empty result is `archive`, and a
/// name Windows reserves gets `-extracted`.
pub fn archive_name(archive: &Path) -> OsString {
    let name = archive.file_name().unwrap_or_default().as_encoded_bytes();
    let mut stem = &name[..name.len() - suffix_length(name)];
    while let [rest @ .., b'.' | b' '] = stem {
        stem = rest;
    }
    let mut folder = if stem.is_empty() {
        b"archive".to_vec()
    } else {
        stem.to_vec()
    };
    if safety::is_reserved_device_name(&String::from_utf8_lossy(&folder)) {
        folder.extend_from_slice(b"-extracted");
    }
    safety::os_name(&folder)
}

fn suffix_length(name: &[u8]) -> usize {
    let ends_with = |suffix: &[u8]| {
        name.len() >= suffix.len() && name[name.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
    };
    if ends_with(b".rar")
        && let Some(part) = volume_number(&name[..name.len() - 4])
    {
        return part + 4;
    }
    let known = SUFFIXES
        .iter()
        .filter(|suffix| ends_with(suffix.as_bytes()))
        .map(|suffix| suffix.len())
        .max();
    // Otherwise the last extension. A leading dot does not start one.
    known.unwrap_or_else(|| match name.iter().rposition(|&b| b == b'.') {
        Some(dot) if dot > 0 => name.len() - dot,
        _ => 0,
    })
}

/// The length of a trailing `.partN`.
fn volume_number(name: &[u8]) -> Option<usize> {
    let digits = name.iter().rev().take_while(|b| b.is_ascii_digit()).count();
    let before = name.len().checked_sub(digits + 5)?;
    let marked = digits > 0 && name[before..before + 5].eq_ignore_ascii_case(b".part");
    marked.then_some(digits + 5)
}

/// `name` with ` (number)` added: before the last extension of a file
/// (`a (1).txt`), at the end of a folder's name (`v1.2 (1)`). 0 is the name
/// itself.
pub(crate) fn numbered(name: &OsStr, number: u32, is_directory: bool) -> OsString {
    if number == 0 {
        return name.to_owned();
    }
    let path = Path::new(name);
    let whole = || (name, None);
    let (stem, extension) = if is_directory {
        whole()
    } else {
        path.file_stem()
            .map_or_else(whole, |stem| (stem, path.extension()))
    };
    let mut numbered = stem.to_owned();
    numbered.push(format!(" ({number})"));
    if let Some(extension) = extension {
        numbered.push(".");
        numbered.push(extension);
    }
    numbered
}

/// The first of `name`, `name (1)`, `name (2)` and so on that nothing in
/// `folder` has. Files keep their extension last, as in `name (1).txt`.
///
/// Something else may take the name before it is used. The sink claims names
/// itself, so there is no need to call this before extracting.
pub fn next_free_name(folder: &Path, name: &OsStr, is_directory: bool) -> OsString {
    (0..=MAX_NUMBER)
        .map(|number| numbered(name, number, is_directory))
        .find(|candidate| fs::symlink_metadata(folder.join(candidate)).is_err())
        .unwrap_or_else(|| name.to_owned())
}

/// Whether a character is invisible and changes how what surrounds it is read:
/// control characters, line breaks and text direction controls.
fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{61c}'
                | '\u{200e}'
                | '\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}'
                | '\u{feff}'
        )
}

/// A name or path from an archive as it is safe to show: control characters,
/// line breaks and text direction controls become U+FFFD, so that a name cannot
/// be drawn as something else.
///
/// The text is borrowed if nothing was hidden in it, so `Cow::Owned` means the
/// name has hidden characters.
pub fn display_name(text: &str) -> Cow<'_, str> {
    if !text.chars().any(hidden) {
        return Cow::Borrowed(text);
    }
    Cow::Owned(
        text.chars()
            .map(|c| if hidden(c) { '\u{fffd}' } else { c })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_names_lose_their_suffix() {
        for (archive, name) in [
            ("x/linux-6.tar.gz", "linux-6"),
            ("A.TGZ", "A"),
            ("a.7z.001", "a"),
            ("a.part01.rar", "a"),
            ("a.part.rar", "a.part"),
            ("v1.2.zip", "v1.2"),
            ("dots. . .zip", "dots"),
            ("...zip", "archive"),
            ("con.tar.gz", "con-extracted"),
            (".hidden", ".hidden"),
        ] {
            assert_eq!(archive_name(Path::new(archive)), name, "{archive}");
        }
    }

    #[test]
    fn numbers_go_before_a_files_extension_and_after_a_folders_name() {
        for (name, is_directory, expected) in [
            ("a.txt", false, "a (2).txt"),
            ("a.tar.gz", false, "a.tar (2).gz"),
            ("noext", false, "noext (2)"),
            (".env", false, ".env (2)"),
            ("v1.2", true, "v1.2 (2)"),
        ] {
            assert_eq!(numbered(OsStr::new(name), 2, is_directory), expected);
        }
    }

    #[test]
    fn the_next_free_name_skips_whatever_is_there() {
        let folder = tempfile::tempdir().unwrap();
        let free = |name, dir| next_free_name(folder.path(), OsStr::new(name), dir);
        assert_eq!(free("a.txt", false), "a.txt");
        fs::write(folder.path().join("a.txt"), "").unwrap();
        fs::create_dir(folder.path().join("a (1).txt")).unwrap();
        assert_eq!(free("a.txt", false), "a (2).txt");
        assert_eq!(free("a.txt", true), "a.txt (1)");
    }

    #[test]
    fn hidden_characters_are_shown() {
        assert!(matches!(display_name("caf\u{e9} \\ x"), Cow::Borrowed(_)));
        assert_eq!(
            display_name("invoice\u{202e}fdp.exe\n\x1b\u{9b}\u{2066}"),
            "invoice\u{fffd}fdp.exe\u{fffd}\u{fffd}\u{fffd}\u{fffd}"
        );
    }
}
