//! 7z.
//!
//! `sevenz-rust2` reads the header. Everything from there is here: the decoder
//! chains, which are bounded in memory and output, the parallel LZMA2 decoder,
//! decryption, and the scheduling of blocks.

mod aes;
mod coders;
mod extract;
mod lzma2;
mod model;
mod source;

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::archive::{Archive, Backend, Selection};
use crate::detect::Format;
use crate::entry::{Entry, EntryKind, EntryPath};
use crate::error::{Error, IoOp, Result};
use crate::job::JobContext;
use crate::password::{Password, Rejection, Trial};
use crate::sink::Sink;

use aes::KeyCache;
use extract::{Counting, Reading};
use model::{HeaderError, Model};
use source::{Source, split_name};

/// A link target longer than this is no path.
const MAX_TARGET: u64 = 32 * 1024;
/// Set in the Windows attributes when the upper half holds a Unix mode.
const UNIX_EXTENSION: u32 = 0x8000;
const FILE_TYPE: u32 = 0o170_000;
const SYMLINK: u32 = 0o120_000;
/// 1970 as 7z counts: in 100 ns from 1601.
const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;

pub(crate) struct SevenZBackend;

/// Whether the first bytes of a file are those of a 7z archive.
pub(crate) fn probe(head: &[u8]) -> bool {
    head.starts_with(b"7z\xbc\xaf\x27\x1c")
}

/// Looks for a 7z archive that does not start at the beginning of the file, or
/// whose name is all that identifies it.
pub(crate) fn probe_unmarked(path: &Path, file: &mut File) -> Result<bool> {
    // A later volume of a set: opening it finds the first.
    if let Some(split) = split_name(path)
        && split.is_7z()
        && split.number > 1
    {
        return Ok(true);
    }
    // A self-extractor: a program with an archive behind it.
    let io_error = |e| Error::io(IoOp::Read, path, e);
    file.seek(SeekFrom::Start(0)).map_err(io_error)?;
    let mut head = Vec::new();
    file.take(4).read_to_end(&mut head).map_err(io_error)?;
    if is_program(&head) {
        return source::has_appended_archive(path);
    }
    Ok(false)
}

fn is_program(head: &[u8]) -> bool {
    head.starts_with(b"MZ")
        || head.starts_with(b"\x7fELF")
        || matches!(
            head,
            [0xfe, 0xed, 0xfa, 0xce | 0xcf]
                | [0xce | 0xcf, 0xfa, 0xed, 0xfe]
                | [0xca, 0xfe, 0xba, 0xbe]
        )
}

impl Backend for SevenZBackend {
    fn open(&self, path: &Path, _format: Format, job: &JobContext) -> Result<Box<dyn Archive>> {
        let source = Arc::new(Source::open(path)?);
        source.check_start_header()?;
        let mut proven = Vec::new();
        let model = match model::read(&source, job, &sevenz_rust2::Password::empty()) {
            Ok(model) => model,
            Err(HeaderError::Other(error)) => return Err(error),
            Err(HeaderError::Encrypted) => {
                let (model, password) = unlock_header(&source, job)?;
                proven.push(password);
                model
            }
        };
        Ok(Box::new(SevenZArchive {
            source,
            model,
            keys: KeyCache::default(),
            proven: Mutex::new(proven),
            targets: HashMap::new(),
        }))
    }
}

/// Reads an encrypted header.
fn unlock_header(source: &Arc<Source>, job: &JobContext) -> Result<(Model, Password)> {
    job.unlock(source.path(), None, |password| {
        let attempt = sevenz_rust2::Password::new(password.expose());
        match model::read(source, job, &attempt) {
            Ok(model) => Ok(Trial::Opened((model, password.clone()))),
            Err(HeaderError::Encrypted) => Ok(Trial::Rejected(Rejection::MaybeWrong)),
            Err(HeaderError::Other(error)) if coders::blames_data(&error) => {
                Ok(Trial::Rejected(Rejection::MaybeWrong))
            }
            Err(HeaderError::Other(error)) => Err(error),
        }
    })
}

struct SevenZArchive {
    source: Arc<Source>,
    model: Model,
    keys: KeyCache,
    /// Passwords known to be right.
    proven: Mutex<Vec<Password>>,
    /// The targets of the symbolic links read so far.
    targets: HashMap<usize, Vec<u8>>,
}

/// The Unix mode an entry carries, if it carries one.
fn unix_mode(file: &model::File) -> Option<u32> {
    (file.has_windows_attributes && file.windows_attributes & UNIX_EXTENSION != 0)
        .then_some(file.windows_attributes >> 16)
}

fn is_link(file: &model::File) -> bool {
    !file.is_anti_item
        && !file.is_directory
        && unix_mode(file).is_some_and(|mode| mode & FILE_TYPE == SYMLINK)
}

fn time(ticks: u64) -> Option<SystemTime> {
    let apart = ticks.abs_diff(UNIX_EPOCH_TICKS);
    let apart = Duration::new(apart / 10_000_000, (apart % 10_000_000) as u32 * 100);
    if ticks >= UNIX_EPOCH_TICKS {
        UNIX_EPOCH.checked_add(apart)
    } else {
        UNIX_EPOCH.checked_sub(apart)
    }
}

impl SevenZArchive {
    fn reading<'a>(&'a self, job: &'a JobContext) -> Reading<'a> {
        Reading {
            source: &self.source,
            job,
            model: &self.model,
            keys: &self.keys,
            proven: &self.proven,
        }
    }

    /// The name of an entry stored without one, as when data was compressed
    /// from standard input: the archive's, less its extension.
    fn stored_name(&self, index: usize) -> String {
        let name = &self.model.files[index].name;
        if !name.is_empty() {
            return name.clone();
        }
        let mut path = self.source.path().to_owned();
        if split_name(&path).is_some_and(|split| split.is_7z()) {
            path.set_extension("");
        }
        path.file_stem()
            .map_or_else(|| "data".into(), |stem| stem.to_string_lossy().into_owned())
    }

    fn entry(&self, index: usize) -> Entry {
        let file = &self.model.files[index];
        let block = self.model.block_of[index]
            .filter(|_| file.has_stream)
            .map(|block| &self.model.blocks[block]);
        let mode = unix_mode(file);
        let kind = if file.is_anti_item {
            // It marks a file for deletion. Nothing is ever deleted.
            EntryKind::Other("anti-items")
        } else if file.is_directory {
            EntryKind::Directory
        } else {
            match mode.map(|mode| mode & FILE_TYPE) {
                Some(SYMLINK) => match self.targets.get(&index) {
                    Some(target) => EntryKind::Symlink(EntryPath::from_bytes(target.clone())),
                    None if file.size > MAX_TARGET => EntryKind::Other("over-long symbolic links"),
                    // Its target is encrypted or damaged, or not read yet.
                    None => EntryKind::File,
                },
                // A device, pipe or socket has no data of its own, so an entry
                // marked as one that has some is a file: `7zz a -si` records
                // the mode of the pipe it read.
                Some(0o010_000 | 0o020_000 | 0o060_000 | 0o140_000)
                    if !(file.has_stream && file.size > 0) =>
                {
                    EntryKind::Other("device files")
                }
                _ => EntryKind::File,
            }
        };
        let name = self.stored_name(index);
        let mut entry = Entry::new(
            index as u64,
            EntryPath::decoded(name.as_bytes(), name.as_str()),
            kind,
        );
        if entry.kind == EntryKind::File {
            entry.size = Some(if file.has_stream { file.size } else { 0 });
        }
        if let Some(block) = block {
            entry.compressed_size = (block.files.len() == 1).then(|| block.packed());
            entry.encrypted = block.encrypted;
            entry.method = Some(block.method.clone().into());
        }
        if file.has_last_modified_date {
            entry.modified = time(file.last_modified_date.into());
        }
        entry.unix_mode = mode.map(|mode| mode & 0o7777);
        // With a Unix mode in them, the attributes were not made on Windows.
        entry.dos_attributes =
            (file.has_windows_attributes && mode.is_none()).then_some(file.windows_attributes);
        if file.has_stream && file.has_crc {
            entry.crc32 = Some(file.crc as u32);
        }
        entry
    }

    /// Reads the targets of those of `indices`, in archive order, that are
    /// symbolic links. Returns how far into each block the sink was told of.
    fn read_targets(
        &mut self,
        job: &JobContext,
        indices: impl Iterator<Item = usize>,
        counting: Option<Counting<'_>>,
    ) -> Result<HashMap<usize, u64>> {
        let links: Vec<usize> = indices
            .filter(|&index| {
                let file = &self.model.files[index];
                is_link(file)
                    && file.has_stream
                    && file.size <= MAX_TARGET
                    && !self.targets.contains_key(&index)
            })
            .collect();
        if links.is_empty() {
            return Ok(HashMap::new());
        }
        let found = self.reading(job).links(&links, counting)?;
        self.targets.extend(found.targets);
        Ok(found.counted)
    }
}

impl Archive for SevenZArchive {
    fn format(&self) -> Format {
        Format::SevenZ
    }

    fn path(&self) -> Option<&Path> {
        Some(self.source.path())
    }

    fn volumes(&self) -> Vec<PathBuf> {
        self.source.paths()
    }

    fn input_size(&self) -> Option<u64> {
        Some(self.source.total())
    }

    fn lists_cheaply(&self) -> bool {
        true
    }

    fn list(
        &mut self,
        job: &JobContext,
        visit: &mut dyn FnMut(&Entry) -> ControlFlow<()>,
    ) -> Result<()> {
        // Listing asks no password for the sake of a link's target.
        self.read_targets(job, 0..self.model.files.len(), None)?;
        self.list_sizes(job, visit)
    }

    /// The header has everything but the targets of links.
    fn list_sizes(
        &mut self,
        job: &JobContext,
        visit: &mut dyn FnMut(&Entry) -> ControlFlow<()>,
    ) -> Result<()> {
        for index in 0..self.model.files.len() {
            job.check_cancelled()?;
            if visit(&self.entry(index)).is_break() {
                break;
            }
        }
        Ok(())
    }

    fn extract(&mut self, job: &JobContext, selection: &Selection, sink: &Sink) -> Result<()> {
        let mut selected = Vec::new();
        for index in 0..self.model.files.len() {
            job.check_cancelled()?;
            let entry = self.entry(index);
            if selection.contains(&entry) {
                selected.push(entry);
            } else {
                sink.pass_over()?;
            }
        }
        let indices: Vec<usize> = selected.iter().map(|entry| entry.index as usize).collect();
        let chosen: HashSet<usize> = indices.iter().copied().collect();
        let counting = Counting {
            sink,
            selected: &chosen,
        };
        let counted = self.read_targets(job, indices.into_iter(), Some(counting))?;
        for entry in &mut selected {
            let index = entry.index as usize;
            if self.targets.contains_key(&index) {
                *entry = self.entry(index);
            }
        }
        self.reading(job).extract(selected, sink, &counted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_count_from_1601() {
        assert_eq!(time(UNIX_EPOCH_TICKS), Some(UNIX_EPOCH));
        assert_eq!(
            time(UNIX_EPOCH_TICKS + 15_000_000),
            Some(UNIX_EPOCH + Duration::from_millis(1500))
        );
        assert_eq!(
            time(UNIX_EPOCH_TICKS - 10_000_000),
            Some(UNIX_EPOCH - Duration::from_secs(1))
        );
    }
}
