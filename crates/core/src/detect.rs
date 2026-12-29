//! Format detection. Content decides; the extension only breaks ties.

use std::fs::{self, File};
use std::io::{self, BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::Path;

use crate::error::{Error, IoOp, Result};
use crate::formats::{gzip, rar, sevenz, tar, zip};

/// An archive format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Format {
    /// ZIP and its relatives (jar, apk, docx, ...).
    Zip,
    /// 7z.
    SevenZ,
    /// RAR 4, 5 and 7.
    Rar,
    /// An uncompressed tar.
    Tar,
    /// One gzip-compressed file.
    Gzip,
    /// A gzip-compressed tar, treated as one archive.
    TarGz,
}

impl Format {
    /// A short lower-case name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::SevenZ => "7z",
            Self::Rar => "rar",
            Self::Tar => "tar",
            Self::Gzip => "gzip",
            Self::TarGz => "tar.gz",
        }
    }
}

/// What a file that is not an archive looks like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Guess {
    /// HTML, often a download that needed a login.
    WebPage,
    /// A PDF document.
    Pdf,
    /// Nothing at all.
    Empty,
    /// The stand-in Git LFS leaves for a file that was not fetched.
    GitLfs,
    /// An executable.
    Program,
    /// Plain text.
    Text,
}

/// Works out what the file at `path` is.
///
/// Errors are [`Error::NotFound`], [`Error::IsDirectory`],
/// [`Error::NotAnArchive`], [`Error::UnsupportedFormat`] and [`Error::Io`].
pub fn detect(path: &Path) -> Result<Format> {
    let io_error = |e: io::Error| match e.kind() {
        io::ErrorKind::NotFound => Error::NotFound,
        _ => Error::io(IoOp::Read, path, e),
    };
    // Before opening, which for a pipe would wait and for a folder may fail
    // with an unhelpful error.
    let metadata = fs::metadata(path).map_err(io_error)?;
    if metadata.is_dir() {
        return Err(Error::IsDirectory);
    }
    if !metadata.is_file() {
        return Err(io_error(io::Error::new(
            io::ErrorKind::Unsupported,
            "not a regular file",
        )));
    }
    let mut file = File::open(path).map_err(io_error)?;
    let head = read_block(&mut file).map_err(io_error)?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();

    if let Some(format) = marked(&head) {
        return Ok(format);
    }
    if gzip::probe(&head) {
        file.seek(SeekFrom::Start(0)).map_err(io_error)?;
        let named_tar = name.ends_with(".tar.gz") || name.ends_with(".tgz");
        return Ok(inside_gzip(file, named_tar));
    }
    if tar::probe(&head) {
        return Ok(Format::Tar);
    }
    // Archives with something else in front, such as self-extracting ones.
    if zip::probe_unmarked(path, &mut file)? {
        return Ok(Format::Zip);
    }
    if sevenz::probe_unmarked(path, &mut file)? {
        return Ok(Format::SevenZ);
    }
    if rar::probe_unmarked(path, &mut file)? {
        return Ok(Format::Rar);
    }
    if let Some(format) = unsupported(&head) {
        return Err(Error::UnsupportedFormat { format });
    }
    if let Some(format) = unsupported_inside(&mut file, metadata.len()).map_err(io_error)? {
        return Err(Error::UnsupportedFormat { format });
    }
    let zeros = !head.is_empty() && head.iter().all(|&b| b == 0);
    let guess = Guess::of(&head);
    // A damaged tar gets a better error from the tar reader than from here, and
    // an empty tar is nothing but zeros.
    if name.ends_with(".tar") && (zeros || (guess.is_none() && !head.is_empty())) {
        return Ok(Format::Tar);
    }
    Err(Error::NotAnArchive { looks_like: guess })
}

/// Works out what a stream is, returning a reader that still gives all of it.
pub(crate) fn detect_stream(
    mut reader: Box<dyn Read + Send>,
) -> Result<(Format, Box<dyn Read + Send>)> {
    let io_error = |e| Error::from_read(e, Path::new("-"));
    let head = read_block(&mut reader).map_err(io_error)?;
    if let Some(format) = marked(&head) {
        return Err(Error::NeedsSeek { format });
    }
    let mut rest = Cursor::new(head.clone()).chain(reader);
    if gzip::probe(&head) {
        let mut recorder = Recorder::new(&mut rest);
        let format = inside_gzip(&mut recorder, false);
        let (seen, _) = recorder.into_parts();
        return Ok((format, Box::new(Cursor::new(seen).chain(rest))));
    }
    let zeros = head.len() == tar::BLOCK && head.iter().all(|&b| b == 0);
    if tar::probe(&head) || zeros {
        return Ok((Format::Tar, Box::new(rest)));
    }
    match unsupported(&head) {
        Some(format) => Err(Error::UnsupportedFormat { format }),
        None => Err(Error::NotAnArchive {
            looks_like: Guess::of(&head),
        }),
    }
}

/// Formats recognised by their first bytes and needing no further look.
fn marked(head: &[u8]) -> Option<Format> {
    if zip::probe(head) {
        Some(Format::Zip)
    } else if sevenz::probe(head) {
        Some(Format::SevenZ)
    } else if rar::probe(head) {
        Some(Format::Rar)
    } else {
        None
    }
}

/// Known formats that cannot be read.
fn unsupported(head: &[u8]) -> Option<&'static str> {
    match head {
        [0xfd, b'7', b'z', b'X', b'Z', 0, ..] => Some("xz"),
        [0x28, 0xb5, 0x2f, 0xfd, ..] => Some("zstd"),
        [b'B', b'Z', b'h', b'1'..=b'9', ..] => Some("bzip2"),
        [b'M', b'S', b'C', b'F', 0, 0, 0, 0, ..] => Some("CAB"),
        _ => None,
    }
}

/// The same, for formats whose mark is not at the start.
fn unsupported_inside(file: &mut File, length: u64) -> io::Result<Option<&'static str>> {
    for (at, magic, format) in [
        (Some(0x8001), &b"CD001"[..], "ISO"),
        (length.checked_sub(512), b"koly", "DMG"),
    ] {
        let Some(at) = at else {
            continue;
        };
        if at + magic.len() as u64 > length {
            continue;
        }
        let mut found = vec![0; magic.len()];
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(&mut found)?;
        if found == magic {
            return Ok(Some(format));
        }
    }
    Ok(None)
}

impl Guess {
    fn of(head: &[u8]) -> Option<Self> {
        if head.is_empty() {
            return Some(Self::Empty);
        }
        if head.starts_with(b"%PDF-") {
            return Some(Self::Pdf);
        }
        if head.starts_with(b"version https://git-lfs.github.com/") {
            return Some(Self::GitLfs);
        }
        let programs: [&[u8]; 5] = [
            b"MZ",
            b"\x7fELF",
            b"\xcf\xfa\xed\xfe",
            b"\xce\xfa\xed\xfe",
            b"\xca\xfe\xba\xbe",
        ];
        if programs.iter().any(|magic| head.starts_with(magic)) {
            return Some(Self::Program);
        }
        let text = head.strip_prefix(b"\xef\xbb\xbf").unwrap_or(head);
        let start = text.trim_ascii_start();
        let begins = |mark: &[u8]| {
            start.len() >= mark.len() && start[..mark.len()].eq_ignore_ascii_case(mark)
        };
        if begins(b"<!doctype html") || begins(b"<html") || begins(b"<head") {
            return Some(Self::WebPage);
        }
        let readable = text
            .iter()
            .all(|&b| !b.is_ascii_control() || matches!(b, b'\t' | b'\n' | b'\r' | 0x0c));
        // The block may end part way through a character.
        let utf8 = match std::str::from_utf8(text) {
            Ok(_) => true,
            Err(e) => e.error_len().is_none(),
        };
        (readable && utf8).then_some(Self::Text)
    }
}

fn read_block(reader: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut block = Vec::with_capacity(tar::BLOCK);
    reader.take(tar::BLOCK as u64).read_to_end(&mut block)?;
    Ok(block)
}

/// Keeps what has been read, so that it can be read again.
pub(crate) struct Recorder<R> {
    inner: R,
    seen: Vec<u8>,
}

impl<R> Recorder<R> {
    pub(crate) fn new(inner: R) -> Self {
        Self {
            inner,
            seen: Vec::new(),
        }
    }

    /// What was read, and the reader to go on with.
    pub(crate) fn into_parts(self) -> (Vec<u8>, R) {
        (self.seen, self.inner)
    }
}

impl<R: Read> Read for Recorder<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buffer)?;
        self.seen.extend_from_slice(&buffer[..read]);
        Ok(read)
    }
}

/// Decompresses one block to see whether a tar is inside. `named_tar` says the
/// file name promises one.
fn inside_gzip(input: impl Read, named_tar: bool) -> Format {
    let mut stream = gzip::GzipStream::new(BufReader::new(input));
    match read_block(&mut stream) {
        Ok(block) if tar::probe(&block) => Format::TarGz,
        Ok(block) if named_tar && block.len() == tar::BLOCK && block.iter().all(|&b| b == 0) => {
            Format::TarGz
        }
        Ok(_) => Format::Gzip,
        // Damaged: whichever the name says will report it.
        Err(_) if named_tar => Format::TarGz,
        Err(_) => Format::Gzip,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guesses_come_from_the_first_bytes() {
        for (head, guess) in [
            (&b""[..], Some(Guess::Empty)),
            (b"\xef\xbb\xbf\n <!DOCTYPE HTML>", Some(Guess::WebPage)),
            (b"<html lang=en>", Some(Guess::WebPage)),
            (b"%PDF-1.7", Some(Guess::Pdf)),
            (
                b"version https://git-lfs.github.com/spec/v1\n",
                Some(Guess::GitLfs),
            ),
            (b"MZ\x90\0", Some(Guess::Program)),
            (b"hello\nworld\n", Some(Guess::Text)),
            (b"caf\xc3", Some(Guess::Text)),
            (b"\x01\x02\x03", None),
            (b"a\xffb", None),
        ] {
            assert_eq!(Guess::of(head), guess, "{head:?}");
        }
    }

    #[test]
    fn a_stream_keeps_every_byte() {
        let mut data = b"\x1f\x8b".to_vec();
        data.extend((0..5000).map(|i| (i % 251) as u8));
        let (format, mut reader) = detect_stream(Box::new(Cursor::new(data.clone()))).unwrap();
        assert_eq!(format, Format::Gzip);
        let mut read = Vec::new();
        reader.read_to_end(&mut read).unwrap();
        assert_eq!(read, data);
    }
}
