//! The files an archive is made of, read as one.
//!
//! There are two kinds of split ZIP. 7-Zip cuts the file into `a.zip.001`,
//! `a.zip.002` and so on, and offsets count from the start of the whole. PKZIP
//! writes `a.z01`, `a.z02` and a last part `a.zip`, and offsets count from the
//! start of the part they name.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::error::{Error, IoOp, Result};
use crate::input::InputReader;
use crate::job::JobContext;

/// More parts than any set has; it bounds the search.
const MAX_VOLUMES: u32 = 65_536;

/// What the name of a file says about the set it belongs to.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Naming {
    /// A file on its own, or the last part of a `.z01` set.
    Plain,
    /// One of `stem.001`, `stem.002`, ... where `stem` ends in `.zip`.
    Numbered { stem: PathBuf },
    /// One of the `.z01` parts, whose last is `main`.
    Spanned { main: PathBuf },
}

pub(super) fn naming(path: &Path) -> Naming {
    let Some(extension) = path.extension().and_then(|e| e.to_str()) else {
        return Naming::Plain;
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if extension.len() >= 3 && digits(extension) {
        let stem = path.with_extension("");
        if stem
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
        {
            return Naming::Numbered { stem };
        }
    }
    if let Some(number) = extension.strip_prefix(['z', 'Z'])
        && number.len() >= 2
        && digits(number)
    {
        let upper = extension.starts_with('Z');
        let main = path.with_extension(if upper { "ZIP" } else { "zip" });
        return Naming::Spanned { main };
    }
    Naming::Plain
}

#[derive(Debug)]
struct Part {
    path: PathBuf,
    /// Where it starts in the whole.
    start: u64,
    size: u64,
}

/// The parts of one archive, in order.
#[derive(Debug)]
pub(super) struct Volumes {
    parts: Vec<Part>,
}

impl Volumes {
    /// Just this file.
    pub(super) fn single(path: &Path) -> Result<Self> {
        let size = size_of_file(path)?.ok_or(Error::NotFound)?;
        Ok(Self {
            parts: vec![Part {
                path: path.to_owned(),
                start: 0,
                size,
            }],
        })
    }

    /// `stem.001` and every part that follows it without a gap.
    pub(super) fn numbered(stem: &Path) -> Result<Self> {
        let name = |number: u32| {
            let mut name = OsString::from(stem);
            name.push(format!(".{number:03}"));
            PathBuf::from(name)
        };
        let mut volumes = Self { parts: Vec::new() };
        for number in 1..=MAX_VOLUMES {
            let path = name(number);
            match size_of_file(&path)? {
                Some(size) => volumes.push(path, size)?,
                None if number == 1 => return Err(missing(&path)),
                None => break,
            }
        }
        Ok(volumes)
    }

    /// The `disks` parts of a set whose last is `main`.
    pub(super) fn spanned(main: &Path, disks: u32) -> Result<Self> {
        if disks > MAX_VOLUMES {
            return Err(Error::corrupt("it says it has more parts than a set can"));
        }
        let upper = main
            .extension()
            .is_some_and(|e| e.to_str().is_some_and(|e| e.starts_with('Z')));
        let z = if upper { 'Z' } else { 'z' };
        let mut volumes = Self { parts: Vec::new() };
        for number in 1..disks {
            let path = main.with_extension(format!("{z}{number:02}"));
            let size = size_of_file(&path)?.ok_or_else(|| missing(&path))?;
            volumes.push(path, size)?;
        }
        let size = size_of_file(main)?.ok_or_else(|| missing(main))?;
        volumes.push(main.to_owned(), size)?;
        Ok(volumes)
    }

    fn push(&mut self, path: PathBuf, size: u64) -> Result<()> {
        let start = self.total();
        if start.checked_add(size).is_none() {
            return Err(Error::corrupt("the parts are too large to count"));
        }
        self.parts.push(Part { path, start, size });
        Ok(())
    }

    pub(super) fn total(&self) -> u64 {
        self.parts.last().map_or(0, |p| p.start + p.size)
    }

    pub(super) fn count(&self) -> usize {
        self.parts.len()
    }

    /// Where part `disk`, counted from 0, starts in the whole.
    pub(super) fn start_of(&self, disk: u32) -> Option<u64> {
        let part = self.parts.get(usize::try_from(disk).ok()?)?;
        Some(part.start)
    }

    pub(super) fn paths(&self) -> Vec<PathBuf> {
        self.parts.iter().map(|p| p.path.clone()).collect()
    }

    /// The name the part after the last would have, in a numbered set.
    pub(super) fn next_numbered(&self, stem: &Path) -> String {
        let name = stem.file_name().unwrap_or_default().to_string_lossy();
        format!("{name}.{:03}", self.parts.len() + 1)
    }
}

fn size_of_file(path: &Path) -> Result<Option<u64>> {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(Some(metadata.len())),
        Ok(_) => Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::io(IoOp::Read, path, e)),
    }
}

fn missing(path: &Path) -> Error {
    Error::MissingVolume {
        volume: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
    }
}

/// Reads the parts as one file. Each worker has its own.
pub(super) struct Source {
    volumes: Arc<Volumes>,
    job: JobContext,
    /// The open part, and where its file pointer is.
    open: Option<(usize, InputReader, u64)>,
    position: u64,
}

impl Source {
    pub(super) fn new(volumes: Arc<Volumes>, job: &JobContext) -> Self {
        Self {
            volumes,
            job: job.clone(),
            open: None,
            position: 0,
        }
    }

    /// Fills `buffer` from `offset`. Fails with `UnexpectedEof` if the archive
    /// ends first.
    pub(super) fn read_at(&mut self, offset: u64, buffer: &mut [u8]) -> io::Result<()> {
        self.position = offset;
        self.read_exact(buffer)
    }
}

impl Read for Source {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        // The part that holds the position. Empty parts hold nothing.
        let after = self
            .volumes
            .parts
            .partition_point(|p| p.start <= self.position);
        let Some(index) = after.checked_sub(1) else {
            return Ok(0);
        };
        let part = &self.volumes.parts[index];
        let within = self.position - part.start;
        let left = part.size.saturating_sub(within);
        if left == 0 || buffer.is_empty() {
            return Ok(0);
        }
        let wanted = buffer
            .len()
            .min(usize::try_from(left).unwrap_or(usize::MAX));
        if self.open.as_ref().is_none_or(|(open, ..)| *open != index) {
            let file = InputReader::open(&part.path, &self.job)?;
            self.open = Some((index, file, 0));
        }
        let Some((_, file, at)) = &mut self.open else {
            return Ok(0);
        };
        if *at != within {
            *at = file.seek(SeekFrom::Start(within))?;
        }
        let read = file.read(&mut buffer[..wanted])?;
        *at += read as u64;
        self.position += read as u64;
        Ok(read)
    }
}

impl Seek for Source {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::Current(by) => self.position.checked_add_signed(by),
            SeekFrom::End(by) => self.volumes.total().checked_add_signed(by),
        };
        self.position = target.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        Ok(self.position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_say_which_set_a_file_is_in() {
        let numbered = |stem: &str| Naming::Numbered { stem: stem.into() };
        let spanned = |main: &str| Naming::Spanned { main: main.into() };
        assert_eq!(naming(Path::new("d/a.zip.001")), numbered("d/a.zip"));
        assert_eq!(naming(Path::new("a.ZIP.012")), numbered("a.ZIP"));
        assert_eq!(naming(Path::new("a.z01")), spanned("a.zip"));
        assert_eq!(naming(Path::new("a.Z100")), spanned("a.ZIP"));
        for plain in ["a.zip", "a.001", "a.7z.001", "a.z", "a.z1", "a.zipx", "a"] {
            assert_eq!(naming(Path::new(plain)), Naming::Plain, "{plain}");
        }
    }

    #[test]
    fn parts_read_as_one() {
        let dir = tempfile::tempdir().unwrap();
        for (name, data) in [("a.zip.001", "abc"), ("a.zip.002", ""), ("a.zip.003", "de")] {
            fs::write(dir.path().join(name), data).unwrap();
        }
        let volumes = Volumes::numbered(&dir.path().join("a.zip")).unwrap();
        assert_eq!((volumes.total(), volumes.count()), (5, 3));
        let job = JobContext::new();
        let mut source = Source::new(Arc::new(volumes), &job);
        let mut all = String::new();
        source.read_to_string(&mut all).unwrap();
        assert_eq!(all, "abcde");
        let mut middle = [0; 2];
        source.read_at(2, &mut middle).unwrap();
        assert_eq!(&middle, b"cd");
        let error = source.read_at(4, &mut middle).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    }
}
