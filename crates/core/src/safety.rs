//! Path rules. Pure functions: nothing here touches the disk.
//!
//! The rules are a parameter so that the Windows ones are tested everywhere.

use std::ffi::OsString;

use unicode_normalization::UnicodeNormalization;

use crate::error::UnsafeReason;

/// Longest entry path or link target accepted, in bytes.
pub(crate) const MAX_PATH_BYTES: usize = 32 * 1024;
/// Most components accepted in an entry path.
pub(crate) const MAX_DEPTH: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rules {
    Unix,
    Windows,
}

impl Rules {
    pub(crate) const NATIVE: Rules = if cfg!(windows) {
        Rules::Windows
    } else {
        Rules::Unix
    };

    pub(crate) fn is_separator(self, byte: u8) -> bool {
        byte == b'/' || (self == Rules::Windows && byte == b'\\')
    }
}

/// Splits an entry path into the components to create under the destination.
/// An empty result means the path names the destination itself.
pub(crate) fn split_path(path: &[u8], rules: Rules) -> Result<Vec<&[u8]>, UnsafeReason> {
    check_whole(path)?;
    if rules == Rules::Windows && names_drive_or_device(path) {
        return Err(UnsafeReason::DriveOrDevice);
    }
    if path.first().is_some_and(|&b| rules.is_separator(b)) {
        return Err(UnsafeReason::AbsolutePath);
    }
    let mut components = Vec::new();
    for component in path.split(|&b| rules.is_separator(b)) {
        match component {
            b"" | b"." => {}
            b".." => return Err(UnsafeReason::ParentComponent),
            name => {
                check_name(name, rules)?;
                components.push(name);
            }
        }
        if components.len() > MAX_DEPTH {
            return Err(UnsafeReason::TooLong);
        }
    }
    Ok(components)
}

/// Whether a Windows path starts with a drive (`C:`) or in the device namespace
/// (`\\?\`, `\\.\`).
fn names_drive_or_device(path: &[u8]) -> bool {
    let separator = |byte| Rules::Windows.is_separator(byte);
    match *path {
        [letter, b':', ..] => letter.is_ascii_alphabetic(),
        [a, b, b'?' | b'.', c, ..] => separator(a) && separator(b) && separator(c),
        _ => false,
    }
}

fn check_whole(path: &[u8]) -> Result<(), UnsafeReason> {
    if path.len() > MAX_PATH_BYTES {
        return Err(UnsafeReason::TooLong);
    }
    if path.contains(&0) {
        return Err(UnsafeReason::InvalidCharacter);
    }
    Ok(())
}

/// Checks one component, which is not empty, `.` or `..`.
pub(crate) fn check_name(name: &[u8], rules: Rules) -> Result<(), UnsafeReason> {
    if rules == Rules::Unix {
        return Ok(());
    }
    if name.contains(&b':') {
        return Err(UnsafeReason::ColonInName);
    }
    if name
        .iter()
        .any(|&b| b < 0x20 || matches!(b, b'<' | b'>' | b'"' | b'|' | b'?' | b'*'))
    {
        return Err(UnsafeReason::InvalidCharacter);
    }
    if matches!(name.last(), Some(b'.' | b' ')) {
        return Err(UnsafeReason::TrailingDotOrSpace);
    }
    if is_reserved_device_name(&String::from_utf8_lossy(name)) {
        return Err(UnsafeReason::ReservedName);
    }
    Ok(())
}

/// Whether Windows treats `name` as a device: `NUL`, `nul.txt`, `COM1 .log`.
pub(crate) fn is_reserved_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default();
    let stem = stem.trim_end_matches(' ').to_ascii_uppercase();
    match stem.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$" => true,
        _ => stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|port| {
                let mut chars = port.chars();
                matches!(chars.next(), Some('0'..='9' | '¹' | '²' | '³')) && chars.next().is_none()
            }),
    }
}

/// Splits a symbolic link target into components, `..` included.
///
/// `parents` is how many directories lie between the destination and the link.
/// This rejects what is wrong on its face; the sink also resolves the link on
/// disk after creating it, because a component may itself be a link.
pub(crate) fn split_link_target(
    target: &[u8],
    parents: usize,
    rules: Rules,
) -> Result<Vec<&[u8]>, UnsafeReason> {
    check_whole(target)?;
    let Some(&first) = target.first() else {
        return Err(UnsafeReason::EmptyName);
    };
    if rules.is_separator(first) || (rules == Rules::Windows && target.get(1) == Some(&b':')) {
        return Err(UnsafeReason::AbsoluteLinkTarget);
    }
    let mut depth = parents;
    let mut components = Vec::new();
    for component in target.split(|&b| rules.is_separator(b)) {
        match component {
            b"" | b"." => continue,
            b".." => {
                depth = depth
                    .checked_sub(1)
                    .ok_or(UnsafeReason::LinkOutsideDestination)?;
            }
            name => {
                check_name(name, rules)?;
                depth += 1;
            }
        }
        components.push(component);
    }
    Ok(components)
}

/// A component as the operating system takes it.
pub(crate) fn os_name(component: &[u8]) -> OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        OsString::from_vec(component.to_vec())
    }
    #[cfg(not(unix))]
    {
        OsString::from(String::from_utf8_lossy(component).into_owned())
    }
}

/// A key under which names that some file system might treat as equal collide.
///
/// It errs towards collisions. That is safe: the file system decides whether two
/// names really are the same, and the key only decides that they are not written
/// at the same time.
pub(crate) fn fold_key(component: &[u8]) -> String {
    String::from_utf8_lossy(component)
        .nfd()
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::Rules::{Unix, Windows};
    use super::*;
    use crate::error::UnsafeReason as Unsafe;

    fn split(path: &str, rules: Rules) -> Result<Vec<&str>, Unsafe> {
        split_path(path.as_bytes(), rules).map(|parts| {
            parts
                .into_iter()
                .map(|p| std::str::from_utf8(p).unwrap())
                .collect()
        })
    }

    #[test]
    fn ordinary_paths_lose_empty_and_dot_components() {
        for rules in [Unix, Windows] {
            assert_eq!(split("./a//b/./c/", rules).unwrap(), ["a", "b", "c"]);
            assert_eq!(split(".", rules).unwrap(), Vec::<&str>::new());
            assert_eq!(split("...a/.b", rules).unwrap(), ["...a", ".b"]);
        }
    }

    #[test]
    fn paths_that_leave_the_destination_are_rejected() {
        for rules in [Unix, Windows] {
            assert_eq!(split("/etc/passwd", rules), Err(Unsafe::AbsolutePath));
            assert_eq!(split("//server/share/x", rules), Err(Unsafe::AbsolutePath));
            assert_eq!(split("..", rules), Err(Unsafe::ParentComponent));
            assert_eq!(split("a/../../b", rules), Err(Unsafe::ParentComponent));
            assert_eq!(split("a\0b", rules), Err(Unsafe::InvalidCharacter));
        }
        for device in [
            r"\\?\C:\x",
            r"\\.\PhysicalDrive0",
            "//?/C:/x",
            "C:/windows",
            "c:evil",
        ] {
            assert_eq!(
                split(device, Windows),
                Err(Unsafe::DriveOrDevice),
                "{device}"
            );
        }
        assert_eq!(split(r"\windows", Windows), Err(Unsafe::AbsolutePath));
        assert_eq!(
            split(r"\\server\share\x", Windows),
            Err(Unsafe::AbsolutePath)
        );
        assert_eq!(split(r"a\..\..\b", Windows), Err(Unsafe::ParentComponent));
        assert_eq!(split("d/C:/x", Windows), Err(Unsafe::ColonInName));
        // A backslash and a colon are ordinary characters on Unix.
        assert_eq!(split(r"a\..\b:c", Unix).unwrap(), [r"a\..\b:c"]);
    }

    #[test]
    fn windows_names_that_mean_something_else_are_rejected() {
        assert_eq!(split("file.txt:stream", Windows), Err(Unsafe::ColonInName));
        for name in [
            "CON",
            "nul",
            "Aux.c",
            "PRN.tar.gz",
            "com1",
            "COM0",
            "lpt9.log",
            "COM¹",
            "nul .txt",
            "CONIN$",
            "conout$",
        ] {
            assert_eq!(split(name, Windows), Err(Unsafe::ReservedName), "{name}");
            assert_eq!(
                split(&format!("d/{name}/f"), Windows),
                Err(Unsafe::ReservedName),
                "{name}"
            );
            assert!(split(name, Unix).is_ok(), "{name}");
        }
        for name in [
            "console",
            "com10",
            "lpt",
            "nullable",
            "auxiliary.c",
            "a.con",
        ] {
            assert!(split(name, Windows).is_ok(), "{name}");
        }
        for name in ["a.", "a ", "a/b./c", ". ", "..."] {
            assert_eq!(
                split(name, Windows),
                Err(Unsafe::TrailingDotOrSpace),
                "{name}"
            );
        }
        for name in ["a<b", "a>b", "a\"b", "a|b", "a?b", "a*b", "a\nb"] {
            assert_eq!(
                split(name, Windows),
                Err(Unsafe::InvalidCharacter),
                "{name:?}"
            );
        }
    }

    #[test]
    fn very_long_and_very_deep_paths_are_rejected() {
        let deep = "a/".repeat(MAX_DEPTH + 1);
        assert_eq!(split(&deep, Unix), Err(Unsafe::TooLong));
        let long = "a".repeat(MAX_PATH_BYTES + 1);
        assert_eq!(split(&long, Unix), Err(Unsafe::TooLong));
    }

    #[test]
    fn link_targets_must_stay_inside() {
        let check = |target: &str, parents, rules| {
            split_link_target(target.as_bytes(), parents, rules).map(|c| c.len())
        };
        for rules in [Unix, Windows] {
            assert_eq!(check("b", 0, rules), Ok(1));
            assert_eq!(check("../b", 1, rules), Ok(2));
            assert_eq!(check("./a/../b", 0, rules), Ok(3));
            assert_eq!(check("..", 0, rules), Err(Unsafe::LinkOutsideDestination));
            assert_eq!(
                check("a/../../x", 0, rules),
                Err(Unsafe::LinkOutsideDestination)
            );
            assert_eq!(check("/etc", 3, rules), Err(Unsafe::AbsoluteLinkTarget));
            assert_eq!(check("", 0, rules), Err(Unsafe::EmptyName));
        }
        assert_eq!(check("C:\\x", 3, Windows), Err(Unsafe::AbsoluteLinkTarget));
        assert_eq!(check("C:x", 3, Windows), Err(Unsafe::AbsoluteLinkTarget));
        assert_eq!(
            check(r"\\host\share", 3, Windows),
            Err(Unsafe::AbsoluteLinkTarget)
        );
        assert_eq!(
            check(r"..\..\x", 1, Windows),
            Err(Unsafe::LinkOutsideDestination)
        );
        assert_eq!(
            check("x/.. /..", 0, Windows),
            Err(Unsafe::TrailingDotOrSpace)
        );
    }

    #[test]
    fn names_that_could_be_one_file_share_a_key() {
        for (a, b) in [
            ("README", "readme"),
            ("\u{e9}", "e\u{301}"),
            ("\u{c9}", "\u{e9}"),
            ("STRASSE", "straße"),
            ("\u{212a}", "k"),
            ("\u{3a3}", "\u{3c2}"),
        ] {
            assert_eq!(fold_key(a.as_bytes()), fold_key(b.as_bytes()), "{a} {b}");
        }
        assert_ne!(fold_key(b"a"), fold_key(b"b"));
    }
}
