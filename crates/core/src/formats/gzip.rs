//! Gzip: the decompressing stream, and a lone `.gz` file as a one-entry archive.

use std::fs;
use std::io::{self, BufRead, BufReader, Cursor, Read};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::SystemTime;

use flate2::bufread::GzDecoder;

use crate::archive::{Archive, Backend, Selection};
use crate::detect::{Format, Recorder};
use crate::entry::{Entry, EntryKind, EntryPath};
use crate::error::{Error, IoOp, Result};
use crate::input::InputReader;
use crate::job::{JobContext, Warning};
use crate::sink::Sink;

/// How much compressed input is read at a time.
pub(crate) const INPUT_BUFFER: usize = 128 * 1024;

pub(crate) fn probe(head: &[u8]) -> bool {
    head.starts_with(&[0x1f, 0x8b])
}

/// Decompresses a gzip file, all of its members, checking each checksum.
///
/// The stream ends after the last member. Zeros after it are accepted, as gzip
/// accepts them (tape blocks leave them); anything else there is left alone and
/// noted in [`trailing_data`](Self::trailing_data).
pub(crate) struct GzipStream<R: BufRead> {
    /// `None` once the end is reached.
    member: Option<GzDecoder<Pushback<R>>>,
    trailing_data: bool,
}

impl<R: BufRead> GzipStream<R> {
    pub(crate) fn new(input: R) -> Self {
        let input = Pushback {
            saved: [0; 2],
            next: 0,
            end: 0,
            inner: input,
        };
        Self {
            member: Some(GzDecoder::new(input)),
            trailing_data: false,
        }
    }

    /// Whether something other than zeros followed the last member.
    pub(crate) fn trailing_data(&self) -> bool {
        self.trailing_data
    }
}

impl<R: BufRead> Read for GzipStream<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while let Some(member) = &mut self.member {
            let read = member.read(buffer)?;
            if read > 0 || buffer.is_empty() {
                return Ok(read);
            }
            // The member ended and its checksum matched.
            let Some(member) = self.member.take() else {
                break;
            };
            let mut input = member.into_inner();
            match input.after_member()? {
                After::Member => self.member = Some(GzDecoder::new(input)),
                After::Nothing => {}
                After::Data => self.trailing_data = true,
            }
        }
        Ok(0)
    }
}

/// What follows a gzip member.
enum After {
    Member,
    Nothing,
    Data,
}

/// A reader that two looked-at bytes can be put back into.
struct Pushback<R> {
    saved: [u8; 2],
    next: usize,
    end: usize,
    inner: R,
}

impl<R: BufRead> Pushback<R> {
    fn after_member(&mut self) -> io::Result<After> {
        let mut head = [0; 2];
        let mut length = 0;
        while length < head.len() {
            match self.read(&mut head[length..])? {
                0 => break,
                read => length += read,
            }
        }
        if length == 2 && head == [0x1f, 0x8b] {
            (self.saved, self.next, self.end) = (head, 0, 2);
            return Ok(After::Member);
        }
        let mut zeros = head[..length].iter().all(|&b| b == 0);
        while zeros {
            let buffer = self.fill_buf()?;
            if buffer.is_empty() {
                return Ok(After::Nothing);
            }
            zeros = buffer.iter().all(|&b| b == 0);
            let length = buffer.len();
            self.consume(length);
        }
        Ok(After::Data)
    }
}

impl<R: BufRead> Read for Pushback<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.next < self.end {
            let available = &self.saved[self.next..self.end];
            let taken = available.len().min(buffer.len());
            buffer[..taken].copy_from_slice(&available[..taken]);
            self.next += taken;
            return Ok(taken);
        }
        self.inner.read(buffer)
    }
}

impl<R: BufRead> BufRead for Pushback<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.next < self.end {
            return Ok(&self.saved[self.next..self.end]);
        }
        self.inner.fill_buf()
    }

    fn consume(&mut self, amount: usize) {
        if self.next < self.end {
            self.next += amount;
        } else {
            self.inner.consume(amount);
        }
    }
}

pub(crate) struct GzipBackend;

impl Backend for GzipBackend {
    fn open(&self, path: &Path, _format: Format, job: &JobContext) -> Result<Box<dyn Archive>> {
        let metadata = fs::metadata(path).map_err(|e| Error::io(IoOp::Read, path, e))?;
        // The name inside the header is up to whoever made the file, so the
        // archive's own name is used, as `gunzip` does, when it has the suffix.
        let name = match stripped_name(path) {
            Some(name) => name,
            None => {
                header_name(InputReader::open(path, job)?).unwrap_or_else(|| fallback_name(path))
            }
        };
        Ok(Box::new(GzipArchive {
            source: Source::File(path.to_owned()),
            size: Some(metadata.len()),
            modified: metadata.modified().ok(),
            name,
        }))
    }

    fn open_stream(
        &self,
        reader: Box<dyn Read + Send>,
        _format: Format,
        _job: &JobContext,
    ) -> Result<Box<dyn Archive>> {
        let mut recorder = Recorder::new(reader);
        let name = header_name(&mut recorder).unwrap_or_else(|| EntryPath::from("data"));
        let (seen, rest) = recorder.into_parts();
        Ok(Box::new(GzipArchive {
            source: Source::Stream(Some(Box::new(Cursor::new(seen).chain(rest)))),
            size: None,
            modified: None,
            name,
        }))
    }
}

/// The file name without `.gz`, with `.tgz` becoming `.tar`.
fn stripped_name(path: &Path) -> Option<EntryPath> {
    let name = path.file_name()?.as_encoded_bytes();
    for (suffix, replacement) in [(".gz", ""), (".tgz", ".tar")] {
        let Some(split) = name.len().checked_sub(suffix.len()) else {
            continue;
        };
        if split > 0 && name[split..].eq_ignore_ascii_case(suffix.as_bytes()) {
            let mut stem = name[..split].to_vec();
            stem.extend_from_slice(replacement.as_bytes());
            if stem != b"." && stem != b".." {
                return Some(EntryPath::from_bytes(stem));
            }
        }
    }
    None
}

/// The last component of the name stored in the first member. A damaged header
/// gives none here and an error when the data is read.
fn header_name(input: impl Read) -> Option<EntryPath> {
    let mut decoder = GzDecoder::new(BufReader::new(input));
    // Reading is what parses the header.
    let _ = decoder.read(&mut [0]);
    decoder
        .header()
        .and_then(|header| header.filename())
        .and_then(|name| name.split(|&b| b == b'/' || b == b'\\').next_back())
        .filter(|name| !matches!(*name, b"" | b"." | b".."))
        .map(EntryPath::from_bytes)
}

fn fallback_name(path: &Path) -> EntryPath {
    let mut name = path
        .file_name()
        .map(|name| name.as_encoded_bytes().to_vec())
        .unwrap_or_default();
    name.extend_from_slice(b"-extracted");
    EntryPath::from_bytes(name)
}

enum Source {
    File(PathBuf),
    /// `None` once read.
    Stream(Option<Box<dyn Read + Send>>),
}

struct GzipArchive {
    source: Source,
    /// Compressed size, unknown for a stream.
    size: Option<u64>,
    modified: Option<SystemTime>,
    name: EntryPath,
}

impl GzipArchive {
    fn entry(&self) -> Entry {
        let mut entry = Entry::new(0, self.name.clone(), EntryKind::File);
        entry.compressed_size = self.size;
        entry.modified = self.modified;
        entry.method = Some("deflate".into());
        entry
    }
}

impl Archive for GzipArchive {
    fn format(&self) -> Format {
        Format::Gzip
    }

    fn path(&self) -> Option<&Path> {
        match &self.source {
            Source::File(path) => Some(path),
            Source::Stream(_) => None,
        }
    }

    fn input_size(&self) -> Option<u64> {
        self.size
    }

    fn lists_cheaply(&self) -> bool {
        true
    }

    fn list(
        &mut self,
        job: &JobContext,
        visit: &mut dyn FnMut(&Entry) -> ControlFlow<()>,
    ) -> Result<()> {
        job.progress().start(self.size.unwrap_or(0));
        job.check_cancelled()?;
        // The one entry is known without reading, so a stream stays unread.
        let _ = visit(&self.entry());
        Ok(())
    }

    fn extract(&mut self, job: &JobContext, selection: &Selection, sink: &Sink) -> Result<()> {
        job.progress().start(self.size.unwrap_or(0));
        job.progress().entries_total.store(1, Ordering::Relaxed);
        let entry = self.entry();
        if !selection.contains(&entry) {
            return Ok(());
        }
        let (input, shown) = match &mut self.source {
            Source::File(path) => (InputReader::open(path, job)?, path.clone()),
            Source::Stream(stream) => {
                let stream = stream.take().ok_or(Error::NeedsSeek {
                    format: Format::Gzip,
                })?;
                (InputReader::stream(stream, job), PathBuf::from("stdin"))
            }
        };
        let mut stream = GzipStream::new(BufReader::with_capacity(INPUT_BUFFER, input));
        sink.pipelined(|pipeline| {
            let Some(ticket) = sink.claim(&entry)? else {
                return Ok(());
            };
            let mut output = pipeline.open(ticket)?;
            if output.wants_data()
                && let Err(error) = output.copy_from(&mut stream)?
            {
                return Err(Error::from_read(error, &shown));
            }
            output.finish()
        })?;
        if stream.trailing_data() {
            job.warn(Warning::TrailingData);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn member(data: &[u8]) -> Vec<u8> {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), Default::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    /// Reads with a tiny input buffer, to cross member boundaries awkwardly.
    fn decompress(data: &[u8], capacity: usize) -> io::Result<(Vec<u8>, bool)> {
        let mut out = Vec::new();
        let mut stream = GzipStream::new(BufReader::with_capacity(capacity, data));
        stream.read_to_end(&mut out)?;
        Ok((out, stream.trailing_data()))
    }

    #[test]
    fn members_are_joined_and_zero_padding_is_ignored() {
        let mut data = [member(b"one "), member(b""), member(b"two")].concat();
        data.extend_from_slice(&[0; 1000]);
        for capacity in [1, 2, 3, 7, 8192] {
            let (out, trailing) = decompress(&data, capacity).unwrap();
            assert_eq!(out, b"one two");
            assert!(!trailing);
        }
    }

    #[test]
    fn other_data_after_the_end_is_noted() {
        for junk in [&b"junk"[..], b"\0\0\0junk", b"\x1f", b"x"] {
            let data = [&member(b"some data")[..], junk].concat();
            for capacity in [1, 8192] {
                let (out, trailing) = decompress(&data, capacity).unwrap();
                assert_eq!(out, b"some data");
                assert!(trailing, "{junk:?}");
            }
        }
    }

    #[test]
    fn damage_is_an_error() {
        let good = member(b"some data some data some data");
        let mut wrong_checksum = good.clone();
        let at = wrong_checksum.len() - 6;
        wrong_checksum[at] ^= 1;
        let cut = &good[..good.len() - 3];
        let second_cut = [&good[..], &good[..7]].concat();
        for (bad, kind) in [
            (&wrong_checksum[..], crate::ErrorKind::Corrupt),
            (cut, crate::ErrorKind::Truncated),
            (&second_cut, crate::ErrorKind::Truncated),
        ] {
            for capacity in [1, 8192] {
                let error = decompress(bad, capacity).unwrap_err();
                let error = Error::from_read(error, Path::new("a.gz"));
                assert_eq!(error.kind(), kind, "{error}");
            }
        }
    }
}
