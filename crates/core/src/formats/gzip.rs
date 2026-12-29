//! Gzip: the decompressing stream, and a lone `.gz` file as a one-entry archive.

use std::io::{self, BufRead, BufReader, Read};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use flate2::bufread::GzDecoder;

use crate::archive::{Archive, Backend, Selection};
use crate::detect::Format;
use crate::entry::{Entry, EntryKind, EntryPath};
use crate::error::{Error, Result};
use crate::input::InputReader;
use crate::job::JobContext;
use crate::sink::Sink;

/// How much compressed input is read at a time.
pub(crate) const INPUT_BUFFER: usize = 128 * 1024;

pub(crate) fn probe(head: &[u8]) -> bool {
    head.starts_with(&[0x1f, 0x8b])
}

/// Decompresses a gzip file, all of its members, checking each checksum.
///
/// Zeros after the last member are accepted, as gzip accepts them (tape blocks
/// leave them); other trailing data is an error.
pub(crate) struct GzipStream<R: BufRead> {
    /// `None` once the end is reached.
    member: Option<GzDecoder<Pushback<R>>>,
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
        }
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
            if input.another_member()? {
                self.member = Some(GzDecoder::new(input));
            }
        }
        Ok(0)
    }
}

/// A reader that two looked-at bytes can be put back into.
struct Pushback<R> {
    saved: [u8; 2],
    next: usize,
    end: usize,
    inner: R,
}

impl<R: BufRead> Pushback<R> {
    fn another_member(&mut self) -> io::Result<bool> {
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
            return Ok(true);
        }
        let mut zeros = head[..length].iter().all(|&b| b == 0);
        while zeros {
            let buffer = self.fill_buf()?;
            if buffer.is_empty() {
                return Ok(false);
            }
            zeros = buffer.iter().all(|&b| b == 0);
            let length = buffer.len();
            self.consume(length);
        }
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected data after the end of the gzip stream",
        ))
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
        let input = InputReader::open(path, job)?;
        let metadata = input
            .file()
            .metadata()
            .map_err(|e| Error::io(format!("reading {}", path.display()), e))?;
        // The name inside the header is up to whoever made the file, so the
        // archive's own name is used, as `gunzip` does.
        let name = match stripped_name(path) {
            Some(name) => name,
            None => header_name(input)?.unwrap_or_else(|| fallback_name(path)),
        };
        Ok(Box::new(GzipArchive {
            path: path.to_owned(),
            size: metadata.len(),
            modified: metadata.modified().ok(),
            name,
        }))
    }
}

/// The file name without `.gz`, with `.tgz` becoming `.tar`.
fn stripped_name(path: &Path) -> Option<EntryPath> {
    let name = path.file_name()?.as_encoded_bytes();
    for (suffix, replacement) in [(".gz", ""), (".tgz", ".tar"), (".svgz", ".svg")] {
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

/// The last component of the name stored in the first member.
fn header_name(input: InputReader) -> Result<Option<EntryPath>> {
    let mut decoder = GzDecoder::new(BufReader::new(input));
    // Reading is what parses the header.
    decoder.read(&mut [0]).map_err(Error::from_read)?;
    let name = decoder.header().and_then(|header| header.filename());
    Ok(name
        .and_then(|name| name.split(|&b| b == b'/' || b == b'\\').next_back())
        .filter(|name| !matches!(*name, b"" | b"." | b".."))
        .map(EntryPath::from_bytes))
}

fn fallback_name(path: &Path) -> EntryPath {
    let mut name = path
        .file_name()
        .map(|name| name.as_encoded_bytes().to_vec())
        .unwrap_or_default();
    name.extend_from_slice(b".out");
    EntryPath::from_bytes(name)
}

struct GzipArchive {
    path: PathBuf,
    size: u64,
    modified: Option<SystemTime>,
    name: EntryPath,
}

impl GzipArchive {
    fn entry(&self) -> Entry {
        let mut entry = Entry::new(0, self.name.clone(), EntryKind::File);
        entry.compressed_size = Some(self.size);
        entry.modified = self.modified;
        entry
    }
}

impl Archive for GzipArchive {
    fn format(&self) -> Format {
        Format::Gzip
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn input_size(&self) -> u64 {
        self.size
    }

    fn list(
        &mut self,
        job: &JobContext,
        visit: &mut dyn FnMut(&Entry) -> ControlFlow<()>,
    ) -> Result<()> {
        job.progress().start(self.size);
        job.check_cancelled()?;
        let _ = visit(&self.entry());
        Ok(())
    }

    fn extract(&mut self, job: &JobContext, selection: &Selection, sink: &Sink) -> Result<()> {
        job.progress().start(self.size);
        job.progress()
            .entries_total
            .store(1, std::sync::atomic::Ordering::Relaxed);
        if !selection.contains(0) {
            return Ok(());
        }
        let input = InputReader::open(&self.path, job)?;
        let mut stream = GzipStream::new(BufReader::with_capacity(INPUT_BUFFER, input));
        sink.pipelined(|pipeline| {
            let Some(ticket) = sink.claim(&self.entry())? else {
                return Ok(());
            };
            let mut output = pipeline.open(ticket)?;
            if output.wants_data() {
                output.copy_from(&mut stream)?;
            }
            output.finish()
        })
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
    fn decompress(data: &[u8], capacity: usize) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        GzipStream::new(BufReader::with_capacity(capacity, data)).read_to_end(&mut out)?;
        Ok(out)
    }

    #[test]
    fn members_are_joined_and_zero_padding_is_ignored() {
        let mut data = [member(b"one "), member(b""), member(b"two")].concat();
        data.extend_from_slice(&[0; 1000]);
        for capacity in [1, 2, 3, 7, 8192] {
            assert_eq!(decompress(&data, capacity).unwrap(), b"one two");
        }
    }

    #[test]
    fn damage_is_an_error() {
        let good = member(b"some data some data some data");
        let mut wrong_checksum = good.clone();
        let at = wrong_checksum.len() - 6;
        wrong_checksum[at] ^= 1;
        let mut trailing = good.clone();
        trailing.extend_from_slice(b"junk");
        let mut padded_junk = good.clone();
        padded_junk.extend_from_slice(b"\0\0\0junk");
        let cut = &good[..good.len() - 3];
        for bad in [&wrong_checksum[..], &trailing, &padded_junk, cut] {
            for capacity in [1, 8192] {
                let error = Error::from_read(decompress(bad, capacity).unwrap_err());
                assert_eq!(error.kind(), crate::ErrorKind::Corrupt, "{error}");
            }
        }
    }
}
