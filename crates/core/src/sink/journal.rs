//! What a job made, so that it can be deleted again or the job continued.
//!
//! Nothing is kept unless the caller gives the sink a [`Journal`].
//!
//! The rule for deleting: only what is recorded as made by this job, and only
//! while it is still as the job left it. Whatever replaced something else is not
//! the job's to delete. A folder goes only when it is empty. When in doubt it
//! stays, and is reported.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::identity::{
    Expected, Identity, Removal, is_unchanged, real_parent, remove_if_unchanged,
};
use super::plan::same_name_key;
use crate::archive::Archive;
use crate::job::CancelToken;
use crate::safety::fold_key;
use crate::util::lock;

/// A record of the files and folders one job made.
///
/// Put one in [`SinkOptions::journal`](crate::SinkOptions::journal) to be able
/// to [`discard`](Self::discard) what the job made, or to continue it: run
/// [`extract()`](crate::extract()) again with the same journal and the files
/// already finished are left as they are, and everything goes where it went the
/// first time, whatever [`Destination`](crate::Destination) is given.
///
/// Use one journal for one archive. It is held in memory, some hundreds of bytes
/// for each file. An archive whose file has been written to or replaced since is
/// taken for another one, and written in full; so is a stream, which cannot be
/// recognised.
///
/// [`has_created`](Self::has_created) and [`created`](Self::created) never wait.
/// [`discard`](Self::discard), and an extraction started while it runs, can.
#[derive(Debug)]
pub struct Journal {
    state: Mutex<State>,
    made: Arc<Made>,
}

impl Default for Journal {
    fn default() -> Self {
        let made = Arc::<Made>::default();
        let state = State {
            made: made.clone(),
            ..State::default()
        };
        Self {
            state: Mutex::new(state),
            made,
        }
    }
}

/// How much the job has made. It is kept apart from the rest, which is locked
/// for as long as a discard takes, so that asking never waits.
#[derive(Debug, Default)]
struct Made {
    files: AtomicU64,
    folders: AtomicU64,
}

impl Made {
    fn count(&self, record: &Record) -> &AtomicU64 {
        if record.is_folder() {
            &self.folders
        } else {
            &self.files
        }
    }

    fn add(&self, record: &Record) {
        if record.owned {
            self.count(record).fetch_add(1, Ordering::Relaxed);
        }
    }

    fn subtract(&self, record: &Record) {
        if record.owned {
            self.count(record).fetch_sub(1, Ordering::Relaxed);
        }
    }
}

/// What an archive is known again by from one run to the next: its files, the
/// first one first, and what each was like.
#[derive(Debug, Default)]
pub(crate) struct Source(Vec<(PathBuf, Option<Identity>)>);

impl Source {
    pub(crate) fn of(archive: &dyn Archive) -> Self {
        let first = archive.path().map(Path::to_owned);
        let mut paths: Vec<PathBuf> = first.into_iter().collect();
        // Without a path it is a stream, whatever else it says.
        if !paths.is_empty() {
            for volume in archive.volumes() {
                if !paths.contains(&volume) {
                    paths.push(volume);
                }
            }
        }
        Self::of_paths(paths)
    }

    fn of_paths(paths: Vec<PathBuf>) -> Self {
        let look = |path: PathBuf| {
            let found = fs::canonicalize(&path).and_then(|real| Identity::of(&real));
            (path, found.ok().map(|(identity, _)| identity))
        };
        Self(paths.into_iter().map(look).collect())
    }

    /// Whether `now` is the archive this was, with its contents as they were.
    /// A volume found since does not make it another one.
    fn same_as(&self, now: &Self) -> bool {
        let (Some((first, _)), Some((other, _))) = (self.0.first(), now.0.first()) else {
            return false;
        };
        first == other
            && self.0.iter().all(|(path, before)| {
                let found = now.0.iter().find(|(p, _)| p == path);
                found.is_none_or(|(_, after)| match (before, after) {
                    (Some(before), Some(after)) => before.same_contents(after),
                    _ => false,
                })
            })
    }
}

#[derive(Debug, Default)]
struct State {
    /// By [`bucket`]. Usually one each.
    records: HashMap<Vec<u8>, Vec<Record>>,
    /// Where each finished entry went.
    by_index: HashMap<u64, Finished>,
    placed: Option<Placed>,
    /// The archive the finished entries are of.
    source: Source,
    /// Sinks writing now.
    writers: u32,
    made: Arc<Made>,
}

#[derive(Debug)]
struct Record {
    path: PathBuf,
    what: What,
    identity: Identity,
    /// Made by the job, and not in place of something else.
    owned: bool,
    /// The entry it came from.
    index: Option<u64>,
}

#[derive(Debug)]
enum What {
    File { crc: Option<u32> },
    Link { target: PathBuf },
    Folder,
}

impl Record {
    fn expected(&self) -> Expected<'_> {
        let identity = &self.identity;
        match &self.what {
            What::File { crc } => Expected::File {
                identity,
                crc: *crc,
            },
            What::Link { target } => Expected::Link { identity, target },
            What::Folder => Expected::Folder { identity },
        }
    }

    fn is_folder(&self) -> bool {
        matches!(self.what, What::Folder)
    }
}

#[derive(Debug)]
struct Finished {
    /// Where the entry said.
    planned: PathBuf,
    /// Where it went, under another name if renamed.
    actual: PathBuf,
}

/// Where a job put things, so that continuing it puts the rest there too.
#[derive(Clone, Debug, Default)]
pub(crate) struct Placed {
    /// The folder paths were relative to, as it was named.
    pub(crate) destination: PathBuf,
    /// The name wanted for it, when it had to be a folder of the job's own.
    pub(crate) new_folder: Option<std::ffi::OsString>,
    /// The one item at the top that may take another name: its name in the
    /// archive, and on disk if it has been made.
    pub(crate) top: Option<(std::ffi::OsString, Option<std::ffi::OsString>)>,
    /// Still to move into this folder if a second top-level name turns up.
    pub(crate) late: Option<LateFolder>,
}

/// The folder a late decision would move into.
#[derive(Clone, Debug)]
pub(crate) struct LateFolder {
    pub(crate) folder: std::ffi::OsString,
    /// Set when it must be a folder of the job's own, under the next free name:
    /// whether it is to be made even for a single item of another name.
    pub(crate) new: Option<bool>,
}

/// What [`Journal::discard`] did.
#[derive(Debug, Default)]
pub struct Discarded {
    /// Files and links deleted.
    pub files: u64,
    /// Folders deleted.
    pub folders: u64,
    /// What the job made or wrote that is still there, and why.
    pub kept: Vec<Kept>,
    /// It was cancelled: there may be more to delete, with another call.
    pub cancelled: bool,
}

/// Something [`Journal::discard`] left.
#[derive(Debug)]
pub struct Kept {
    /// Where it is.
    pub path: PathBuf,
    /// Why.
    pub reason: KeptReason,
}

/// Why something was left.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum KeptReason {
    /// It is not as the job left it: written to, replaced or touched since, or a
    /// folder on the way to it has become something else.
    Changed,
    /// The job wrote it over something that was there.
    Replaced,
    /// A folder with things in it that were not deleted.
    NotEmpty,
    /// The operating system refused.
    Failed(Arc<io::Error>),
}

/// Marks a sink as writing into a journal.
pub(super) struct Writing(Arc<Journal>);

impl Writing {
    pub(super) fn journal(&self) -> &Arc<Journal> {
        &self.0
    }
}

impl Drop for Writing {
    fn drop(&mut self) {
        let mut state = lock(&self.0.state);
        state.writers = state.writers.saturating_sub(1);
    }
}

/// A key equal for paths the file system would treat as one.
fn key(path: &Path) -> Vec<u8> {
    let mut key = Vec::new();
    for component in path.components() {
        key.extend(same_name_key(component.as_os_str()));
        key.push(0);
    }
    key
}

/// Where the record of `path` is kept: with those of every path that differs
/// from it in case alone, on any platform, because a disk that ignores case can
/// be mounted anywhere.
fn bucket(path: &Path) -> Vec<u8> {
    let mut bucket = Vec::new();
    for component in path.components() {
        bucket.extend(fold_key(component.as_os_str().as_encoded_bytes()).into_bytes());
        bucket.push(0);
    }
    bucket
}

/// Which of two paths that lead to one object the disk has names for.
#[derive(Debug, PartialEq, Eq)]
enum Spelled {
    /// Two names of the object, such as hard links to one file.
    Both,
    /// One name, still spelled as it was: APFS keeps that when a file is renamed
    /// onto it under another spelling.
    Old,
    /// One name, spelled as it is now.
    New,
}

/// `old` and `new` differ, in their spelling alone, and lead to one object.
/// `listed` says whether a path's folder has an entry of exactly its name, and
/// `one_folder` whether both paths are in one folder. What cannot be told is
/// taken to be [`Spelled::New`].
fn spelled(
    old: &Path,
    new: &Path,
    one_folder: impl FnOnce() -> bool,
    mut listed: impl FnMut(&Path) -> io::Result<bool>,
) -> Spelled {
    // Only the folders are spelled differently, so listing cannot tell.
    if old.file_name().map(spelling) == new.file_name().map(spelling) {
        return if one_folder() {
            Spelled::New
        } else {
            Spelled::Both
        };
    }
    match (listed(old), listed(new)) {
        (Ok(true), Ok(true)) => Spelled::Both,
        (Ok(true), Ok(false)) => Spelled::Old,
        _ => Spelled::New,
    }
}

/// Whether both paths lead to one object.
fn same_now(a: &Path, b: &Path) -> bool {
    let look = |path: &Path| Identity::of(path).ok();
    matches!((look(a), look(b)), (Some((a, _)), Some((b, _))) if a.same_object(&b))
}

/// Whether the folders of the two paths are one, or may be.
fn in_one_folder(a: &Path, b: &Path) -> bool {
    let folder = |path: &Path| path.parent().and_then(|folder| Identity::of(folder).ok());
    match (folder(a), folder(b)) {
        (Some((a, _)), Some((b, _))) => a.same_object(&b),
        _ => true,
    }
}

/// `path` without the folder `prefix`, comparing as the file system does.
fn below<'a>(path: &'a Path, prefix: &Path) -> Option<impl Iterator<Item = Component<'a>>> {
    let mut components = path.components();
    for wanted in prefix.components() {
        let found = components.next()?;
        if same_name_key(found.as_os_str()) != same_name_key(wanted.as_os_str()) {
            return None;
        }
    }
    Some(components)
}

fn moved_path(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    let mut moved = to.to_owned();
    moved.extend(below(path, from)?);
    Some(moved)
}

impl State {
    fn find(&self, path: &Path) -> Option<&Record> {
        let records = self.records.get(&bucket(path))?;
        records
            .iter()
            .find(|record| record.path == path)
            .or_else(|| match records.as_slice() {
                // Under another spelling: one the platform takes for the same
                // name, or that leads to the same now, as a mounted disk may.
                [only] if key(&only.path) == key(path) || same_now(&only.path, path) => Some(only),
                _ => None,
            })
    }

    /// Records what was made, and returns the path it is recorded under.
    fn insert(&mut self, record: Record) -> PathBuf {
        let mut listings = Listings::default();
        self.insert_listing(record, |path| listings.spelled_as(path))
    }

    fn insert_listing(
        &mut self,
        mut record: Record,
        mut listed: impl FnMut(&Path) -> io::Result<bool>,
    ) -> PathBuf {
        let records = self.records.entry(bucket(&record.path)).or_default();
        let mut kept_spelling = None;
        // The same name, or another spelling of it that now leads to the same.
        records.retain(|old| {
            let stays = old.path != record.path && {
                let same =
                    Identity::of(&old.path).is_ok_and(|(now, _)| now.same_object(&record.identity));
                !same || {
                    let one_folder = || in_one_folder(&old.path, &record.path);
                    match spelled(&old.path, &record.path, one_folder, &mut listed) {
                        Spelled::Both => true,
                        Spelled::Old => {
                            kept_spelling = Some(old.path.clone());
                            false
                        }
                        Spelled::New => false,
                    }
                }
            };
            if !stays {
                self.made.subtract(old);
            }
            stays
        });
        if let Some(path) = kept_spelling {
            record.path = path;
        }
        let path = record.path.clone();
        self.made.add(&record);
        records.push(record);
        path
    }

    fn remove(&mut self, path: &Path) {
        let bucket = bucket(path);
        if let Some(records) = self.records.get_mut(&bucket) {
            records.retain(|record| {
                let stays = record.path != path;
                if !stays {
                    self.made.subtract(record);
                }
                stays
            });
            if records.is_empty() {
                self.records.remove(&bucket);
            }
        }
    }
}

impl Journal {
    /// An empty record.
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    /// Whether the job has made anything that [`discard`](Self::discard) would
    /// try to delete.
    pub fn has_created(&self) -> bool {
        self.created() != (0, 0)
    }

    /// How many files and links, and how many folders, the job has made.
    pub fn created(&self) -> (u64, u64) {
        (
            self.made.files.load(Ordering::Relaxed),
            self.made.folders.load(Ordering::Relaxed),
        )
    }

    /// Deletes what this job made, and nothing else: no file that was there
    /// before, that the job wrote over, or that has been changed or added
    /// since. Folders are deleted only when empty. What stays is in
    /// [`Discarded::kept`].
    ///
    /// Files are read back to see that they have not changed. Returns `None`,
    /// having done nothing, while an extraction is still writing into this
    /// journal. It can take a while: call it on a worker thread.
    pub fn discard(&self, cancel: &CancelToken) -> Option<Discarded> {
        let mut state = lock(&self.state);
        if state.writers > 0 {
            return None;
        }
        let mut done = Discarded::default();
        let mut files: Vec<PathBuf> = Vec::new();
        let mut folders: Vec<PathBuf> = Vec::new();
        for record in state.records.values().flatten() {
            if record.is_folder() {
                folders.push(record.path.clone());
            } else {
                files.push(record.path.clone());
            }
        }
        files.sort();
        // Deepest first.
        folders.sort_by(|a, b| {
            let depth = |p: &PathBuf| p.components().count();
            depth(b).cmp(&depth(a)).then_with(|| a.cmp(b))
        });
        let locked = unlock_folders(&state, &folders);
        let mut listings = Listings::default();

        for path in files.iter().chain(&folders) {
            if cancel.is_cancelled() {
                done.cancelled = true;
                break;
            }
            let Some(record) = state.find(path) else {
                continue;
            };
            let folder = record.is_folder();
            let keep = |reason| Kept {
                path: path.clone(),
                reason,
            };
            if !record.owned {
                if fs::symlink_metadata(path).is_ok() {
                    done.kept.push(keep(KeptReason::Replaced));
                }
                continue;
            }
            // A folder on the way that has turned into a link would lead the
            // deletion somewhere else.
            let parent_moved = real_parent(path)
                .zip(path.parent())
                .is_some_and(|(real, expected)| key(&real) != key(expected));
            if parent_moved {
                done.kept.push(keep(KeptReason::Changed));
                continue;
            }
            // A disk that ignores case finds a file under any spelling, also
            // one the user has since given it.
            match listings.spelled_as(path) {
                Ok(true) => {}
                Ok(false) => {
                    if fs::symlink_metadata(path).is_ok() {
                        done.kept.push(keep(KeptReason::Changed));
                    } else {
                        state.remove(path);
                    }
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    state.remove(path);
                    continue;
                }
                Err(e) => {
                    done.kept.push(keep(KeptReason::Failed(Arc::new(e))));
                    continue;
                }
            }
            match remove_if_unchanged(path, &record.expected()) {
                Ok(Removal::Removed) => {
                    if folder {
                        done.folders += 1;
                    } else {
                        done.files += 1;
                    }
                    state.remove(path);
                }
                Ok(Removal::Gone) => state.remove(path),
                Ok(Removal::Changed) => done.kept.push(keep(KeptReason::Changed)),
                Ok(Removal::NotEmpty) => done.kept.push(keep(KeptReason::NotEmpty)),
                Err(e) => done.kept.push(keep(KeptReason::Failed(Arc::new(e)))),
            }
        }
        relock_folders(locked);
        if !state.records.values().flatten().any(|record| record.owned) {
            // Nothing of the job's is left: it can start over.
            state.records.clear();
            state.by_index.clear();
            state.placed = None;
            state.source = Source::default();
        }
        Some(done)
    }

    pub(super) fn writing(self: &Arc<Self>) -> Writing {
        lock(&self.state).writers += 1;
        Writing(self.clone())
    }

    /// Records what is at `path`, and returns the path as the disk spells it.
    fn record(&self, path: &Path, what: What, owned: bool, index: Option<u64>) -> PathBuf {
        // What cannot be looked at cannot be vouched for, so is not recorded.
        let Ok((identity, _)) = Identity::of(path) else {
            lock(&self.state).remove(path);
            return path.to_owned();
        };
        lock(&self.state).insert(Record {
            path: path.to_owned(),
            what,
            identity,
            owned,
            index,
        })
    }

    fn finished_at(&self, index: u64, planned: &Path, actual: &Path) {
        lock(&self.state).by_index.insert(
            index,
            Finished {
                planned: planned.to_owned(),
                actual: actual.to_owned(),
            },
        );
    }

    /// A file was committed at `actual` for the entry that said `planned`.
    pub(super) fn file(&self, index: u64, planned: &Path, actual: &Path, crc: u32, owned: bool) {
        let actual = self.record(actual, What::File { crc: Some(crc) }, owned, Some(index));
        self.finished_at(index, planned, &actual);
    }

    /// A hard link to `target` was made.
    pub(super) fn hard_link(
        &self,
        index: u64,
        planned: &Path,
        actual: &Path,
        target: &Path,
        owned: bool,
    ) {
        let crc = match lock(&self.state).find(target) {
            Some(Record {
                what: What::File { crc },
                ..
            }) => *crc,
            _ => None,
        };
        let actual = self.record(actual, What::File { crc }, owned, Some(index));
        self.finished_at(index, planned, &actual);
    }

    /// A symbolic link was made.
    pub(super) fn link(&self, index: u64, planned: &Path, actual: &Path, owned: bool) {
        let Ok(target) = fs::read_link(actual) else {
            return;
        };
        let actual = self.record(actual, What::Link { target }, owned, Some(index));
        self.finished_at(index, planned, &actual);
    }

    /// The job made a folder.
    pub(super) fn folder(&self, path: &Path) {
        self.record(path, What::Folder, true, None);
    }

    /// The job gave a folder of its own its times and mode, which on macOS can
    /// move its creation time.
    pub(super) fn folder_finished(&self, path: &Path) {
        let Ok((now, metadata)) = Identity::of(path) else {
            return;
        };
        let mut state = lock(&self.state);
        if let Some(records) = state.records.get_mut(&bucket(path)) {
            for record in records {
                if record.path == path && metadata.is_dir() && record.identity.same_object(&now) {
                    record.identity = now.clone();
                }
            }
        }
    }

    /// Whether the job made what is at `path` and it has not changed: replacing
    /// it then keeps it the job's.
    pub(super) fn owns(&self, path: &Path) -> bool {
        let state = lock(&self.state);
        state
            .find(path)
            .is_some_and(|record| record.owned && is_unchanged(path, &record.expected()))
    }

    /// Whether the job made the folder, file or link at `path` and it is still
    /// that one.
    pub(super) fn made_it(&self, path: &Path) -> bool {
        let state = lock(&self.state);
        state.find(path).is_some_and(|record| {
            let same = |now: &Identity| {
                record.identity.same_object(now)
                    || if record.is_folder() {
                        record.identity.same_folder(now)
                    } else {
                        record.identity.same_file(now)
                    }
            };
            record.owned && Identity::of(path).is_ok_and(|(now, _)| same(&now))
        })
    }

    /// The folders the job made at or below `root`, relative to it.
    pub(super) fn folders_below(&self, root: &Path) -> Vec<PathBuf> {
        lock(&self.state)
            .records
            .values()
            .flatten()
            .filter(|record| record.owned && record.is_folder())
            .filter_map(|record| Some(below(&record.path, root)?.collect()))
            .collect()
    }

    /// Whether an earlier run finished the entry, so that it is worth asking
    /// [`finished`](Self::finished).
    pub(super) fn knows(&self, index: u64) -> bool {
        lock(&self.state).by_index.contains_key(&index)
    }

    /// Where an entry that was finished went and its size, if what was written
    /// there is still there: then there is nothing to write again.
    pub(super) fn finished(&self, index: u64, planned: &Path) -> Option<(PathBuf, u64)> {
        let state = lock(&self.state);
        let finished = state.by_index.get(&index)?;
        if key(&finished.planned) != key(planned) {
            return None;
        }
        let record = state.find(&finished.actual)?;
        // A later entry may since have taken the place of this one.
        if record.index < Some(index) {
            return None;
        }
        let (now, _) = Identity::of(&finished.actual).ok()?;
        record
            .identity
            .same_file(&now)
            .then(|| (finished.actual.clone(), record.identity.size()))
    }

    /// Everything under `from` is now under `to`.
    pub(super) fn moved(&self, from: &Path, to: &Path) {
        let mut state = lock(&self.state);
        for mut record in std::mem::take(&mut state.records).into_values().flatten() {
            if let Some(path) = moved_path(&record.path, from, to) {
                record.path = path;
            }
            state
                .records
                .entry(bucket(&record.path))
                .or_default()
                .push(record);
        }
        for finished in state.by_index.values_mut() {
            for path in [&mut finished.planned, &mut finished.actual] {
                if let Some(moved) = moved_path(path, from, to) {
                    *path = moved;
                }
            }
        }
    }

    /// The job itself removed `path`.
    pub(super) fn removed(&self, path: &Path) {
        lock(&self.state).remove(path);
    }

    /// The archive about to be extracted. Entries finished for another one are
    /// no reason to leave anything of this one out; what was made stays
    /// recorded.
    pub(super) fn reading(&self, source: Source) {
        let mut state = lock(&self.state);
        if !state.source.same_as(&source) {
            state.by_index.clear();
            state.placed = None;
        }
        state.source = source;
    }

    pub(super) fn remember(&self, placed: Placed) {
        lock(&self.state).placed = Some(placed);
    }

    /// Where the job that read this archive put things, if it made anything.
    pub(crate) fn placed(&self, source: &Source) -> Option<Placed> {
        let state = lock(&self.state);
        state
            .placed
            .clone()
            .filter(|_| state.source.same_as(source))
    }
}

/// The names that are in the folders looked at, each read once.
#[derive(Default)]
struct Listings(HashMap<PathBuf, HashSet<Vec<u8>>>);

impl Listings {
    /// Whether the folder of `path` has an entry of exactly that name.
    fn spelled_as(&mut self, path: &Path) -> io::Result<bool> {
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
            return Ok(false);
        };
        if !self.0.contains_key(folder) {
            let names = fs::read_dir(folder)?
                .map(|entry| entry.map(|entry| spelling(&entry.file_name())))
                .collect::<io::Result<_>>()?;
            self.0.insert(folder.to_owned(), names);
        }
        Ok(self.0[folder].contains(&spelling(name)))
    }
}

/// A name as it is compared with what a folder lists. HFS+ on macOS lists names
/// decomposed, whatever they were created as.
fn spelling(name: &OsStr) -> Vec<u8> {
    #[cfg(target_os = "macos")]
    if let Some(name) = name.to_str() {
        use unicode_normalization::UnicodeNormalization;
        return name.nfd().collect::<String>().into_bytes();
    }
    name.as_encoded_bytes().to_vec()
}

/// Folders the archive made read-only, which nothing could be deleted from.
/// Returns what to put back.
fn unlock_folders(state: &State, folders: &[PathBuf]) -> Vec<(PathBuf, fs::Permissions)> {
    let mut locked = Vec::new();
    #[cfg(unix)]
    for path in folders.iter().rev() {
        use std::os::unix::fs::PermissionsExt;
        let Some(record) = state.find(path).filter(|record| record.owned) else {
            continue;
        };
        let Ok((now, metadata)) = Identity::of(path) else {
            continue;
        };
        let mode = metadata.permissions().mode();
        if metadata.is_dir() && record.identity.same_folder(&now) && mode & 0o700 != 0o700 {
            let writable = fs::Permissions::from_mode(mode | 0o700);
            if fs::set_permissions(path, writable).is_ok() {
                locked.push((path.clone(), metadata.permissions()));
            }
        }
    }
    #[cfg(not(unix))]
    let _ = (state, folders, &mut locked);
    locked
}

/// Gives the folders that are still there their modes back.
fn relock_folders(locked: Vec<(PathBuf, fs::Permissions)>) {
    for (path, permissions) in locked.into_iter().rev() {
        let _ = fs::set_permissions(path, permissions);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use super::*;

    #[test]
    fn what_was_made_is_answered_while_the_journal_is_busy() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("folder");
        let file = folder.join("file");
        fs::create_dir(&folder).unwrap();
        fs::write(&file, "x").unwrap();
        let journal = Journal::new();
        journal.folder(&folder);
        // Twice, as when the job replaces its own file.
        journal.file(0, &file, &file, 0, true);
        journal.file(0, &file, &file, 0, true);

        // As a discard holds it.
        let busy = lock(&journal.state);
        let (send, answer) = mpsc::channel();
        let asking = journal.clone();
        thread::spawn(move || send.send((asking.has_created(), asking.created())));
        let answer = answer.recv_timeout(Duration::from_secs(10));
        drop(busy);
        assert_eq!(answer, Ok((true, (1, 1))));

        journal.removed(&file);
        journal.removed(&folder);
        assert_eq!(journal.created(), (0, 0));
        assert!(!journal.has_created());
    }

    #[test]
    fn a_volume_found_since_does_not_make_it_another_archive() {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("a.001");
        let second = root.path().join("a.002");
        fs::write(&first, "one").unwrap();
        fs::write(&second, "two").unwrap();
        let short = Source::of_paths(vec![first.clone()]);
        let both = Source::of_paths(vec![first.clone(), second.clone()]);
        assert!(short.same_as(&both));
        assert!(both.same_as(&short));

        fs::write(&second, "changed").unwrap();
        let changed = Source::of_paths(vec![first, second]);
        assert!(!both.same_as(&changed));
        assert!(!Source::default().same_as(&Source::default()));
    }

    #[test]
    fn what_two_spellings_of_one_object_are() {
        let (old, new) = (Path::new("d/Same"), Path::new("d/same"));
        let choose = |old_listed: bool, new_listed: bool| {
            let listed = |path: &Path| Ok(if path == old { old_listed } else { new_listed });
            spelled(old, new, || true, listed)
        };
        assert_eq!(choose(true, true), Spelled::Both);
        assert_eq!(choose(true, false), Spelled::Old);
        assert_eq!(choose(false, true), Spelled::New);
        assert_eq!(choose(false, false), Spelled::New);
        let unlisted = |_: &Path| Err(io::Error::from(io::ErrorKind::PermissionDenied));
        assert_eq!(spelled(old, new, || true, unlisted), Spelled::New);

        // With one name, only whether the folders are one can tell.
        let (old, new) = (Path::new("D/x"), Path::new("d/x"));
        let never = |_: &Path| unreachable!();
        assert_eq!(spelled(old, new, || true, never), Spelled::New);
        assert_eq!(spelled(old, new, || false, never), Spelled::Both);
    }

    /// What APFS does when a file is renamed onto another spelling of its name:
    /// played here with a listing that says so.
    #[test]
    fn a_name_the_disk_keeps_stays_recorded_as_it_is_spelled() {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("Same");
        let new = root.path().join("same");
        fs::write(&old, "x").unwrap();
        let journal = Journal::new();
        journal.file(0, &old, &old, 0, true);
        // One file under both, as on a disk that ignores case.
        if fs::symlink_metadata(&new).is_err() {
            fs::hard_link(&old, &new).unwrap();
        }
        let (identity, _) = Identity::of(&new).unwrap();
        let record = Record {
            path: new.clone(),
            what: What::File { crc: Some(0) },
            identity,
            owned: true,
            index: Some(1),
        };
        let kept = lock(&journal.state).insert_listing(record, |path| Ok(path == old));
        assert_eq!(kept, old);
        assert_eq!(journal.created(), (1, 0));
        let state = lock(&journal.state);
        let records: Vec<&Path> = state
            .records
            .values()
            .flatten()
            .map(|record| record.path.as_path())
            .collect();
        assert_eq!(records, [old.as_path()]);
        assert_eq!(state.find(&new).map(|record| record.index), Some(Some(1)));
    }
}
