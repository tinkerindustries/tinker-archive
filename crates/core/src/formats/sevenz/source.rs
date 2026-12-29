//! The bytes of a 7z archive: one file or a set of volumes, possibly with a
//! self-extractor in front. Offsets are relative to the 7z signature.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::probe;
use crate::error::{Error, IoOp, Result};
use crate::job::{CancelToken, JobContext, Progress};

/// More volumes than any real set has.
const MAX_VOLUMES: u32 = 100_000;
/// How far into a program the start of an appended archive is looked for.
const SFX_SEARCH: u64 = 8 * 1024 * 1024;
/// The signature, version, start header CRC and start header.
pub(super) const START_HEADER: usize = 32;

/// A file that is part of the archive.
#[derive(Debug)]
struct Part {
    path: PathBuf,
    /// Where it starts in the archive as a whole.
    start: u64,
    len: u64,
}

/// The files of one archive.
#[derive(Debug)]
pub(super) struct Source {
    parts: Vec<Part>,
    /// Bytes before the 7z signature.
    base: u64,
    /// The name a missing next volume would have, for a split archive.
    next_volume: Option<String>,
}

impl Source {
    /// Finds every volume of the set `path` belongs to, and where the archive
    /// starts in it.
    pub(super) fn open(path: &Path) -> Result<Self> {
        let (parts, next_volume) = match split_name(path).filter(Split::is_volume) {
            Some(split) => split.volumes()?,
            None => (vec![part(path, 0)?], None),
        };
        let mut source = Self {
            parts,
            base: 0,
            next_volume,
        };
        let mut head = [0; START_HEADER];
        let read = source.read_at(0, &mut head)?;
        if !probe(&head[..read]) {
            // A self-extractor, or nothing we know.
            source.base = source
                .find_start()?
                .ok_or_else(|| Error::corrupt("there is no 7z header in this file"))?;
        }
        Ok(source)
    }

    /// The files of the set, in order.
    pub(super) fn paths(&self) -> Vec<PathBuf> {
        self.parts.iter().map(|part| part.path.clone()).collect()
    }

    /// The first volume.
    pub(super) fn path(&self) -> &Path {
        &self.parts[0].path
    }

    /// Bytes of all the files together.
    pub(super) fn total(&self) -> u64 {
        self.parts.last().map_or(0, |part| part.start + part.len)
    }

    /// Bytes from the signature to the end.
    pub(super) fn len(&self) -> u64 {
        self.total().saturating_sub(self.base)
    }

    /// Checks the lengths the start header gives against what is there, so that
    /// a missing volume is named rather than reported as damage.
    pub(super) fn check_start_header(&self) -> Result<()> {
        let mut head = [0; START_HEADER];
        if self.read_at(self.base, &mut head)? < START_HEADER {
            return Err(self.cut_short());
        }
        if let Some(end) = declared_end(&head)
            && end > self.len()
        {
            return Err(self.cut_short());
        }
        Ok(())
    }

    /// The error for data that ends before the archive says it should.
    pub(super) fn cut_short(&self) -> Error {
        match &self.next_volume {
            Some(volume) => Error::MissingVolume {
                volume: volume.clone(),
            },
            None => Error::Truncated,
        }
    }

    /// Reads at an offset in the files as a whole, as much as there is.
    fn read_at(&self, mut at: u64, buffer: &mut [u8]) -> Result<usize> {
        let mut done = 0;
        for part in &self.parts {
            if done == buffer.len() {
                break;
            }
            if at >= part.start + part.len {
                continue;
            }
            let io_error = |e| Error::io(IoOp::Read, &part.path, e);
            let mut file = File::open(&part.path).map_err(io_error)?;
            file.seek(SeekFrom::Start(at - part.start))
                .map_err(io_error)?;
            let wanted = (buffer.len() - done).min(clamp(part.start + part.len - at));
            let mut filled = 0;
            while filled < wanted {
                match file.read(&mut buffer[done + filled..done + wanted]) {
                    Ok(0) => break,
                    Ok(read) => filled += read,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(io_error(e)),
                }
            }
            done += filled;
            at += filled as u64;
            if filled < wanted {
                break;
            }
        }
        Ok(done)
    }

    /// Looks for a start header behind a program.
    fn find_start(&self) -> Result<Option<u64>> {
        const BLOCK: usize = 64 * 1024;
        let mut block = vec![0; BLOCK + START_HEADER];
        let mut at = 0;
        while at < SFX_SEARCH.min(self.total()) {
            let read = self.read_at(at, &mut block)?;
            let mut from = 0;
            while let Some(found) = block[from..read].iter().position(|&b| b == b'7') {
                let start = from + found;
                if start >= BLOCK {
                    break;
                }
                if let Some(head) = block.get(start..start + START_HEADER)
                    && start + START_HEADER <= read
                    && let Some(end) = declared_end(head)
                    && end <= self.total() - (at + start as u64)
                {
                    return Ok(Some(at + start as u64));
                }
                from = start + 1;
            }
            if read < block.len() {
                break;
            }
            at += BLOCK as u64;
        }
        Ok(None)
    }

    /// A reader of the archive, positioned at its signature.
    pub(super) fn reader(self: &Arc<Self>, job: &JobContext) -> SourceReader {
        SourceReader {
            source: self.clone(),
            position: 0,
            open: None,
            cancel: job.cancel_token().clone(),
            progress: job.progress().clone(),
        }
    }
}

/// Whether a program has a 7z archive appended to it.
pub(super) fn has_appended_archive(path: &Path) -> Result<bool> {
    let source = Source {
        parts: vec![part(path, 0)?],
        base: 0,
        next_volume: None,
    };
    Ok(source.find_start()?.is_some())
}

/// Where the archive a start header begins says it ends, if the header is
/// intact.
fn declared_end(head: &[u8]) -> Option<u64> {
    let head = head.get(..START_HEADER)?;
    if !probe(head) || head[6] != 0 {
        return None;
    }
    let crc = u32::from_le_bytes(head[8..12].try_into().ok()?);
    if crc32fast::hash(&head[12..32]) != crc {
        return None;
    }
    let offset = u64::from_le_bytes(head[12..20].try_into().ok()?);
    let size = u64::from_le_bytes(head[20..28].try_into().ok()?);
    Some(
        (START_HEADER as u64)
            .saturating_add(offset)
            .saturating_add(size),
    )
}

fn part(path: &Path, start: u64) -> Result<Part> {
    let metadata = fs::metadata(path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => Error::NotFound,
        _ => Error::io(IoOp::Read, path, e),
    })?;
    if !metadata.is_file() {
        let not_a_file = io::Error::new(io::ErrorKind::Unsupported, "not a regular file");
        return Err(Error::io(IoOp::Read, path, not_a_file));
    }
    Ok(Part {
        path: path.to_owned(),
        start,
        len: metadata.len(),
    })
}

/// The name of one volume of a split archive, `name.7z.001`.
pub(super) struct Split {
    /// The path without the number.
    stem: PathBuf,
    pub(super) number: u32,
    width: usize,
}

/// Takes the volume number off a path such as `a.7z.002`.
pub(super) fn split_name(path: &Path) -> Option<Split> {
    let extension = path.extension()?.to_str()?;
    if extension.len() < 3 || !extension.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(Split {
        stem: path.with_extension(""),
        number: extension.parse().ok()?,
        width: extension.len(),
    })
}

impl Split {
    /// Whether the name says it is part of a 7z archive.
    pub(super) fn is_7z(&self) -> bool {
        self.stem
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("7z"))
    }

    /// Whether to look for the rest of a set: `name.7z.002`, or a first volume
    /// by any name. `notes.2024` is a file like any other.
    fn is_volume(&self) -> bool {
        self.is_7z() || (self.number == 1 && self.width == 3)
    }

    fn volume(&self, number: u32) -> PathBuf {
        let mut name: OsString = self.stem.clone().into_os_string();
        name.push(format!(".{number:0width$}", width = self.width));
        name.into()
    }

    /// Every volume from the first to the last that is there, and the name the
    /// next would have.
    fn volumes(&self) -> Result<(Vec<Part>, Option<String>)> {
        let name = |number| {
            self.volume(number).file_name().map_or_else(
                || format!("volume {number}"),
                |n| n.to_string_lossy().into_owned(),
            )
        };
        let mut parts = Vec::new();
        let mut start = 0_u64;
        for number in 1..=MAX_VOLUMES {
            match part(&self.volume(number), start) {
                Ok(found) => {
                    start = start.saturating_add(found.len);
                    parts.push(found);
                }
                Err(Error::NotFound) => break,
                Err(e) => return Err(e),
            }
        }
        let count = u32::try_from(parts.len()).unwrap_or(MAX_VOLUMES);
        // A gap before the volume that was named.
        if count < self.number.max(1) {
            return Err(Error::MissingVolume {
                volume: name(count + 1),
            });
        }
        Ok((parts, Some(name(count + 1))))
    }
}

fn clamp(value: u64) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

/// Reads the archive, counting into [`Progress::input_done`] and failing once
/// the job is cancelled. Its errors carry an [`Error`].
pub(super) struct SourceReader {
    source: Arc<Source>,
    /// Relative to the signature.
    position: u64,
    /// The open volume and where its file is.
    open: Option<(usize, File, u64)>,
    cancel: CancelToken,
    progress: Arc<Progress>,
}

impl Read for SourceReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.cancel.check()?;
        let at = self.source.base.saturating_add(self.position);
        let parts = &self.source.parts;
        let index = parts.partition_point(|part| part.start + part.len <= at);
        let Some(part) = parts.get(index) else {
            return Ok(0);
        };
        let fail = |e: io::Error| -> io::Error { Error::io(IoOp::Read, &part.path, e).into() };
        let inside = at - part.start;
        let (_, file, position) = match &mut self.open {
            Some(open) if open.0 == index => open,
            open => {
                let file = File::open(&part.path).map_err(fail)?;
                open.insert((index, file, 0))
            }
        };
        if *position != inside {
            file.seek(SeekFrom::Start(inside)).map_err(fail)?;
            *position = inside;
        }
        let wanted = buffer.len().min(clamp(part.len - inside));
        let read = loop {
            match file.read(&mut buffer[..wanted]) {
                Ok(read) => break read,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(fail(e)),
            }
        };
        *position += read as u64;
        self.position += read as u64;
        self.progress
            .input_done
            .fetch_add(read as u64, Ordering::Relaxed);
        Ok(read)
    }
}

impl Seek for SourceReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(by) => self.source.len().checked_add_signed(by),
            SeekFrom::Current(by) => self.position.checked_add_signed(by),
        };
        self.position = target.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "a seek to before the start of the archive",
            )
        })?;
        Ok(self.position)
    }
}
