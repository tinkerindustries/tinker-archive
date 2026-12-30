//! `text/uri-list` (RFC 2483), which is how programs on Linux give each other files. What is read comes from another
//! program.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode, percent_encode};

/// What stays as it is in a path: RFC 3986's unreserved characters, and the slash.
const ESCAPED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'/');

pub fn write(files: &[PathBuf]) -> Vec<u8> {
    let mut list = String::new();
    for file in files {
        list.push_str("file://");
        list.extend(percent_encode(file.as_os_str().as_bytes(), ESCAPED));
        list.push_str("\r\n");
    }
    list.into_bytes()
}

/// The files of a list. What is not a file on this machine, which is called `host`, is left out.
pub fn read(list: &[u8], host: &[u8]) -> Vec<PathBuf> {
    list.split(|&byte| byte == b'\n')
        .filter_map(|line| file(line.trim_ascii(), host))
        .collect()
}

fn file(uri: &[u8], host: &[u8]) -> Option<PathBuf> {
    let (scheme, rest) = uri.split_at_checked(5)?;
    if !scheme.eq_ignore_ascii_case(b"file:") {
        return None;
    }
    let path = match rest.strip_prefix(b"//") {
        Some(rest) => {
            let (named, path) = rest.split_at(rest.iter().position(|&byte| byte == b'/')?);
            let here = named.is_empty()
                || named.eq_ignore_ascii_case(b"localhost")
                || named.eq_ignore_ascii_case(host);
            here.then_some(path)?
        }
        None => rest,
    };
    let path: Vec<u8> = percent_decode(path).collect();
    // The system cannot open a name with a zero byte in it.
    let usable = path.starts_with(b"/") && !path.contains(&0);
    usable.then(|| Path::new(OsStr::from_bytes(&path)).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_text(list: &str) -> Vec<PathBuf> {
        read(list.as_bytes(), b"desk")
    }

    #[test]
    fn what_is_written_is_read_back() {
        let mut files: Vec<PathBuf> = [
            "/tmp/a b.zip",
            "/tmp/Ferðamynd – 旅行.zip",
            "/tmp/100%25 #1?&;'\"\\.zip",
            "/tmp/line\r\nbreak",
            "/tmp/-._~+",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        files.push(Path::new("/tmp").join(OsStr::from_bytes(b"not utf-8 \xff\xfe")));
        let list = write(&files);
        assert!(list.iter().all(u8::is_ascii));
        assert_eq!(read(&list, b"desk"), files);
    }

    #[test]
    fn a_written_list_is_what_other_programs_expect() {
        let files = [PathBuf::from("/a b/ð"), PathBuf::from("/c")];
        assert_eq!(write(&files), b"file:///a%20b/%C3%B0\r\nfile:///c\r\n");
        assert_eq!(write(&[]), b"");
    }

    #[test]
    fn every_way_to_name_a_file_here_is_read() {
        let list = "# a comment\r\nfile:///a\r\nfile://localhost/b\nFILE:///c\r\nfile:/d\r\nfile://DESK/e\r\n\r\n/f";
        let files: Vec<_> = ["/a", "/b", "/c", "/d", "/e"]
            .iter()
            .map(PathBuf::from)
            .collect();
        assert_eq!(read_text(list), files);
    }

    #[test]
    fn what_is_not_a_file_here_is_left_out() {
        for uri in [
            "",
            "file",
            "file:",
            "file://",
            "file://server",
            "file://server/share/a",
            "file:relative",
            "https://example.com/a.zip",
            "file:///a%00b",
            "\u{0}",
        ] {
            assert!(read_text(uri).is_empty(), "{uri:?}");
        }
        assert_eq!(
            read_text("file:///half%2"),
            [PathBuf::from("/half%2")],
            "a stray percent is kept"
        );
    }
}
