//! What tinker-archive does with a RAR archive: volumes, passwords, memory, and
//! the order in which entries are decoded.
//!
//! The decoder can run only once at a time in a process, so entries are decoded
//! one after another, in archive order, and the sink's writer threads create
//! and write the files meanwhile. The decoder threads large files itself.

mod extract;

use std::collections::VecDeque;
use std::fs;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use super::RarBackend;
use super::adapter::{self, Allowance, Item, Kind, OpenFailure, Reader};
use crate::archive::{Archive, Backend, Selection};
use crate::detect::Format;
use crate::entry::{Entry, EntryKind, EntryPath};
use crate::error::{Error, Result};
use crate::job::JobContext;
use crate::password::{Password, Rejection, Trial};
use crate::sink::Sink;

/// More volumes than any real set has.
const MAX_VOLUMES: usize = 100_000;
/// How far past a missing volume to look for more of the set.
const MAX_GAP: usize = 16;
/// Headers read in one turn with the decoder, which other jobs wait for.
const BATCH: usize = 256;

impl Backend for RarBackend {
    fn open(&self, path: &Path, _format: Format, job: &JobContext) -> Result<Box<dyn Archive>> {
        let allowance = allowance(job);
        let (mut opened, password) = open_headers(path, job, &allowance)?;
        let mut first = path.to_owned();
        if let Some(numbered) = opened.numbered
            && !opened.is_first
            && let Some(start) = adapter::first_volume(path, numbered, job.cancel_token())
            && start != path
        {
            if !start.is_file() {
                return Err(Error::MissingVolume {
                    volume: adapter::file_name(&start),
                });
            }
            opened = probe(&start, password.as_ref(), &allowance).map_err(|f| f.error)?;
            first = start;
        }

        let volumes = match opened.numbered {
            Some(numbered) => present_volumes(&first, numbered),
            None => vec![first.clone()],
        };
        let size = volumes
            .iter()
            .filter_map(|volume| fs::metadata(volume).ok())
            .map(|metadata| metadata.len())
            .fold(0u64, u64::saturating_add);

        Ok(Box::new(RarArchive {
            first,
            volumes,
            size,
            password,
        }))
    }
}

/// The files of the set that begins at `first`, those past a missing one
/// included, so that a front end given every part handles the set once.
fn present_volumes(first: &Path, numbered: bool) -> Vec<PathBuf> {
    let mut volumes = vec![first.to_owned()];
    let mut name = first.to_owned();
    let mut missing = 0;
    while volumes.len() < MAX_VOLUMES
        && missing <= MAX_GAP
        && let Some(next) = adapter::next_volume(&name, numbered)
        && next != name
    {
        if next.is_file() {
            volumes.push(next.clone());
            missing = 0;
        } else {
            missing += 1;
        }
        name = next;
    }
    volumes
}

fn allowance(job: &JobContext) -> Allowance {
    Allowance {
        threads: job.threads(),
        memory: job.memory().total(),
        cancel: job.cancel_token().clone(),
    }
}

/// What the first header of a volume tells about it.
struct Opened {
    /// For one of a set of volumes, whether they are numbered `partN`.
    numbered: Option<bool>,
    is_first: bool,
}

/// Opens a volume and reads one header, which is where a password that does not
/// fit encrypted headers shows.
fn probe(
    path: &Path,
    password: Option<&Password>,
    allowance: &Allowance,
) -> Result<Opened, OpenFailure> {
    let mut reader = Reader::scan(path, password, allowance)?;
    if let Err(failure) = reader.next() {
        // A set that stops here is reported when it is read, after what comes
        // before.
        if !matches!(failure.error, Error::MissingVolume { .. }) {
            return Err(OpenFailure {
                error: failure.error,
                wants_password: reader.wants_password(),
            });
        }
    }
    Ok(Opened {
        numbered: reader.volume_set(),
        is_first: reader.is_first_volume(),
    })
}

/// Probes `path`, asking for a password if its headers are encrypted.
fn open_headers(
    path: &Path,
    job: &JobContext,
    allowance: &Allowance,
) -> Result<(Opened, Option<Password>)> {
    match probe(path, None, allowance) {
        Ok(opened) => Ok((opened, None)),
        Err(failure) if failure.wants_password => job.unlock(path, None, |password| {
            match probe(path, Some(password), allowance) {
                Ok(opened) => Ok(Trial::Opened((opened, Some(password.clone())))),
                Err(failure) if failure.wants_password => {
                    Ok(Trial::Rejected(match failure.error {
                        Error::WrongPassword { .. } => Rejection::Wrong,
                        _ => Rejection::MaybeWrong,
                    }))
                }
                Err(failure) => Err(failure.error),
            }
        }),
        Err(failure) => Err(failure.error),
    }
}

struct RarArchive {
    /// The first volume.
    first: PathBuf,
    volumes: Vec<PathBuf>,
    /// Bytes of all the volumes.
    size: u64,
    /// For the headers, if they are encrypted.
    password: Option<Password>,
}

/// Reads headers, joining the parts of files split over volumes.
struct Scanner {
    reader: Reader,
    /// Headers read and not yet handed out.
    read: VecDeque<Item>,
    index: u64,
    /// A file whose last part has not been read.
    open: Option<Item>,
    /// What ended the reading, to report after the entry it interrupted.
    failed: Option<Error>,
    done: bool,
    /// Where stored symbolic links point is wanted, which has to be decoded.
    targets: bool,
}

/// One entry, with what was learned from all its parts.
struct Scanned {
    index: u64,
    item: Item,
}

impl Scanner {
    fn new(archive: &RarArchive, job: &JobContext, targets: bool) -> Result<Self> {
        let reader = Reader::scan(&archive.first, archive.password.as_ref(), &allowance(job))
            .map_err(|failure| failure.error)?;
        Ok(Self {
            reader,
            read: VecDeque::new(),
            index: 0,
            open: None,
            failed: None,
            done: false,
            targets,
        })
    }

    /// Reads the next headers into `read`. Nothing is waited for meanwhile
    /// but the disk, so other jobs are not held up for long.
    fn fill(&mut self, job: &JobContext) -> Result<()> {
        let _turn = adapter::hold(job.cancel_token())?;
        while !self.done && self.read.len() < BATCH {
            let mut item = match self.reader.next() {
                Ok(Some(item)) => item,
                Ok(None) => {
                    self.done = true;
                    break;
                }
                Err(failure) => {
                    self.failed = Some(failure.error);
                    self.done = true;
                    break;
                }
            };
            // The target of an encrypted link needs the password, which only
            // extraction asks for.
            if self.targets
                && matches!(item.kind, Kind::StoredSymlink)
                && (!item.encrypted || self.reader.wants_password())
                && let Ok(target) = self.reader.link_target()
            {
                item.kind = Kind::Symlink(target);
            }
            if let Err(failure) = self.reader.skip() {
                self.failed = Some(failure.error);
                self.done = true;
            }
            self.read.push_back(item);
        }
        Ok(())
    }

    fn next(&mut self, job: &JobContext) -> Result<Option<Scanned>> {
        loop {
            job.check_cancelled()?;
            if self.read.is_empty() && !self.done {
                self.fill(job)?;
            }
            let Some(mut item) = self.read.pop_front() else {
                if let Some(item) = self.open.take() {
                    return Ok(Some(self.number(item)));
                }
                return match self.failed.take() {
                    Some(error) => Err(error),
                    None => Ok(None),
                };
            };

            match self.open.take() {
                Some(mut whole) if item.continued => {
                    whole.packed = whole.packed.saturating_add(item.packed);
                    // Only the last part has the checksum of the whole.
                    whole.crc32 = item.crc32;
                    whole.continues = item.continues;
                    item = whole;
                }
                Some(whole) => {
                    // Its last part never came. This one is a new entry.
                    let whole = self.number(whole);
                    self.open = Some(item);
                    return Ok(Some(whole));
                }
                None => {}
            }
            if item.continues {
                self.open = Some(item);
            } else {
                return Ok(Some(self.number(item)));
            }
        }
    }

    fn number(&mut self, item: Item) -> Scanned {
        let index = self.index;
        self.index += 1;
        Scanned { index, item }
    }
}

/// The entry for an item. `kind` is the item's, unless it has been resolved.
fn entry(index: u64, item: &Item, kind: &Kind) -> Entry {
    let kind = match kind {
        Kind::File | Kind::Copy(_) => EntryKind::File,
        Kind::Directory => EntryKind::Directory,
        Kind::Symlink(target) => EntryKind::Symlink(target.clone()),
        Kind::StoredSymlink => EntryKind::Symlink(EntryPath::from("")),
        Kind::Hardlink(target) => EntryKind::Hardlink(target.clone()),
        Kind::Unknown => EntryKind::Other("entries of an unknown kind"),
    };
    let mut entry = Entry::new(index, item.path.clone(), kind);
    if entry.kind == EntryKind::File {
        entry.size = item.size;
        entry.crc32 = item.crc32;
    }
    entry.compressed_size = Some(item.packed);
    entry.modified = item.modified;
    entry.civil_modified = item.civil;
    entry.unix_mode = item.unix_mode;
    entry.dos_attributes = item.dos_attributes;
    entry.encrypted = item.encrypted;
    entry.method = (entry.kind == EntryKind::File).then(|| item.method.clone());
    entry
}

impl Archive for RarArchive {
    fn format(&self) -> Format {
        Format::Rar
    }

    fn path(&self) -> Option<&Path> {
        Some(&self.first)
    }

    fn volumes(&self) -> Vec<PathBuf> {
        self.volumes.clone()
    }

    fn input_size(&self) -> Option<u64> {
        Some(self.size)
    }

    fn lists_cheaply(&self) -> bool {
        true
    }

    fn list(
        &mut self,
        job: &JobContext,
        visit: &mut dyn FnMut(&Entry) -> ControlFlow<()>,
    ) -> Result<()> {
        job.progress().start(self.size);
        self.headers(job, true, visit)
    }

    /// Where a stored link points has no size, so it is not decoded.
    fn list_sizes(
        &mut self,
        job: &JobContext,
        visit: &mut dyn FnMut(&Entry) -> ControlFlow<()>,
    ) -> Result<()> {
        self.headers(job, false, visit)
    }

    fn extract(&mut self, job: &JobContext, selection: &Selection, sink: &Sink) -> Result<()> {
        extract::run(self, job, selection, sink)
    }
}

impl RarArchive {
    /// Visits every entry, reading the headers once.
    fn headers(
        &self,
        job: &JobContext,
        targets: bool,
        visit: &mut dyn FnMut(&Entry) -> ControlFlow<()>,
    ) -> Result<()> {
        let mut scanner = Scanner::new(self, job, targets)?;
        while let Some(Scanned { index, item }) = scanner.next(job)? {
            if visit(&entry(index, &item, &item.kind)).is_break() {
                break;
            }
        }
        Ok(())
    }
}
