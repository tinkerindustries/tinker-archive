//! The only code that creates files and directories.
//!
//! Every path handed in is relative to the destination and has passed
//! [`crate::safety`]. What is checked here is what only the disk knows: links
//! already in the way, and things that already exist.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs::{self, File, FileTimes, Metadata};
use std::io::{self, BufWriter, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime};

use super::platform::{self, DownloadMark};
use crate::error::{Error, Existing, IoOp, Result, UnsafeReason};
use crate::job::CancelToken;
use crate::util::lock;

/// Highest number tried when renaming.
const MAX_RENAMES: u32 = 10_000;
/// How long a move into the archive's folder is retried. Virus scanners and
/// indexers hold new files open for a moment.
const MOVE_PATIENCE: Duration = Duration::from_secs(2);

/// What happened to a request to create something.
pub(super) enum Made<T> {
    Done(T),
    /// Something was there and the policy is to keep it.
    Skipped,
}

/// What to do about something in the way, decided by the sink.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Decision {
    Fail,
    Skip,
    Replace,
    Rename,
}

/// Asks what to do about the file or link at a path. The flag says it must not
/// be replaced, so there is nothing to ask a person.
pub(super) type Decide<'a> = dyn Fn(&Path, &Metadata, bool) -> Result<Decision> + 'a;

/// How moving into the archive's folder ended.
pub(super) enum Nest {
    Done,
    /// The move failed and what had been written is gone.
    Restart,
    Failed(Error),
}

struct Root {
    /// The destination as the caller knows it.
    given: PathBuf,
    /// Its canonical form, once it exists.
    real: Option<PathBuf>,
}

pub(super) struct Disk {
    root: RwLock<Root>,
    mark: Option<DownloadMark>,
    protected: Vec<PathBuf>,
    /// Directories known to be real directories. They stay so: nothing here
    /// ever removes or replaces a directory.
    verified: RwLock<HashSet<PathBuf>>,
    created_directories: Mutex<Vec<PathBuf>>,
    /// New files made since [`Disk::record_files`], for undoing a late move.
    files: Mutex<Option<Vec<PathBuf>>>,
    temporaries: AtomicU64,
}

fn read<T>(lock: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn write<T>(lock: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    lock.write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Disk {
    /// The destination is created on first use. Links in its own path are
    /// followed: the caller chose it.
    pub(super) fn new(
        destination: &Path,
        mark_from: Option<&Path>,
        protected: &[PathBuf],
    ) -> Result<Self> {
        if fs::metadata(destination).is_ok_and(|m| !m.is_dir()) {
            let why = io::Error::new(io::ErrorKind::NotADirectory, "not a folder");
            return Err(Error::io(IoOp::Create, destination, why));
        }
        let mark = match mark_from {
            Some(archive) => {
                DownloadMark::read(archive).map_err(|e| Error::io(IoOp::Read, archive, e))?
            }
            None => None,
        };
        Ok(Self {
            root: RwLock::new(Root {
                given: destination.to_owned(),
                real: None,
            }),
            mark,
            protected: protected
                .iter()
                .filter_map(|path| fs::canonicalize(path).ok())
                .collect(),
            verified: RwLock::default(),
            created_directories: Mutex::default(),
            files: Mutex::default(),
            temporaries: AtomicU64::new(0),
        })
    }

    /// The canonical destination, created if it is not there.
    pub(super) fn root(&self) -> Result<PathBuf> {
        if let Some(real) = &read(&self.root).real {
            return Ok(real.clone());
        }
        let mut root = write(&self.root);
        if let Some(real) = &root.real {
            return Ok(real.clone());
        }
        let given = if root.given.as_os_str().is_empty() {
            Path::new(".")
        } else {
            &root.given
        };
        let io_error = |e| Error::io(IoOp::Create, given, e);
        let existed = given.is_dir();
        fs::create_dir_all(given).map_err(io_error)?;
        let real = fs::canonicalize(given).map_err(io_error)?;
        if !existed {
            lock(&self.created_directories).push(PathBuf::new());
        }
        root.real = Some(real.clone());
        Ok(real)
    }

    /// The destination as the caller named it.
    pub(super) fn destination(&self) -> PathBuf {
        read(&self.root).given.clone()
    }

    /// `relative` as the caller would name it.
    pub(super) fn shown(&self, relative: &Path) -> PathBuf {
        let root = read(&self.root);
        if root.given.as_os_str().is_empty() || root.given == Path::new(".") {
            relative.to_owned()
        } else {
            root.given.join(relative)
        }
    }

    pub(super) fn mark(&self) -> Option<&DownloadMark> {
        self.mark.as_ref()
    }

    pub(super) fn take_created_directories(&self) -> Vec<PathBuf> {
        std::mem::take(&mut lock(&self.created_directories))
    }

    /// Starts noting the new files, which [`nest`](Self::nest) needs.
    pub(super) fn record_files(&self) {
        *lock(&self.files) = Some(Vec::new());
    }

    /// Notes a committed file that did not take the place of another.
    pub(super) fn record_file(&self, relative: &Path) {
        if let Some(files) = lock(&self.files).as_mut() {
            files.push(relative.to_owned());
        }
    }

    /// Makes `relative` and its parents real directories. With `skip`, a file in
    /// the way is left and the answer is `Skipped`.
    pub(super) fn ensure_directory(&self, relative: &Path, skip: bool) -> Result<Made<()>> {
        let root = self.root()?;
        if relative.as_os_str().is_empty() || read(&self.verified).contains(relative) {
            return Ok(Made::Done(()));
        }
        let mut prefix = PathBuf::new();
        for component in relative.components() {
            let Component::Normal(name) = component else {
                return Err(Error::Unsafe(UnsafeReason::ParentComponent));
            };
            prefix.push(name);
            if !read(&self.verified).contains(&prefix)
                && let Made::Skipped = self.one_directory(&root, &prefix, skip)?
            {
                return Ok(Made::Skipped);
            }
        }
        Ok(Made::Done(()))
    }

    /// The parent of `relative` is already verified.
    fn one_directory(&self, root: &Path, relative: &Path, skip: bool) -> Result<Made<()>> {
        let path = root.join(relative);
        match fs::create_dir(&path) {
            Ok(()) => lock(&self.created_directories).push(relative.to_owned()),
            Err(error) => {
                let Ok(metadata) = fs::symlink_metadata(&path) else {
                    return Err(self.create_error(relative, error));
                };
                if platform::is_link(&metadata) {
                    return Err(Error::Unsafe(UnsafeReason::ThroughLink));
                }
                if !metadata.is_dir() {
                    return if skip {
                        Ok(Made::Skipped)
                    } else {
                        Err(Error::Exists(Existing::FileInTheWay))
                    };
                }
            }
        }
        write(&self.verified).insert(relative.to_owned());
        Ok(Made::Done(()))
    }

    /// Why `relative` could not be created.
    fn create_error(&self, relative: &Path, error: io::Error) -> Error {
        // macOS and some other file systems refuse names that are not UTF-8,
        // saying only "illegal byte sequence".
        #[cfg(unix)]
        let error = if error.raw_os_error() == Some(libc::EILSEQ) && relative.to_str().is_none() {
            io::Error::new(
                error.kind(),
                "the file system does not take names that are not valid UTF-8",
            )
        } else {
            error
        };
        Error::io(IoOp::Create, self.shown(relative), error)
    }

    /// Whether replacing what is at `path` would replace a protected file.
    fn is_protected(&self, path: &Path, metadata: &Metadata) -> bool {
        !self.protected.is_empty()
            && !platform::is_link(metadata)
            && fs::canonicalize(path).is_ok_and(|real| self.protected.contains(&real))
    }

    /// Whether something is where the entry at `relative` would go.
    #[cfg_attr(not(feature = "rar"), allow(dead_code))]
    pub(super) fn is_taken(&self, relative: &Path) -> bool {
        self.root()
            .is_ok_and(|root| fs::symlink_metadata(root.join(relative)).is_ok())
    }

    /// Creates the file for an entry. `decide` is asked about whatever is in the
    /// way.
    pub(super) fn create_file(
        &self,
        relative: &Path,
        mode: Option<u32>,
        skip: bool,
        decide: &Decide<'_>,
    ) -> Result<Made<FileOut>> {
        let parent = relative.parent().unwrap_or(Path::new(""));
        if let Made::Skipped = self.ensure_directory(parent, skip)? {
            return Ok(Made::Skipped);
        }
        let root = self.root()?;
        let io_error = |e| self.create_error(relative, e);
        let path = root.join(relative);
        let error = match platform::create_new_file(&path, mode) {
            Ok(file) => return Ok(Made::Done(FileOut::new(file, path, relative, mode))),
            Err(error) => error,
        };
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            return Err(io_error(error));
        };
        // A folder is never replaced, so there is nothing to ask about.
        let is_folder = metadata.is_dir();
        let protected = self.is_protected(&path, &metadata);
        let in_the_way = Error::Exists(if is_folder {
            Existing::Folder
        } else {
            Existing::File
        });
        match decide(&self.shown(relative), &metadata, protected || is_folder)? {
            Decision::Fail => Err(in_the_way),
            Decision::Skip => Ok(Made::Skipped),
            Decision::Rename => {
                let (renamed, file) = self.first_free(&root, relative, |candidate| {
                    platform::create_new_file(candidate, mode)
                })?;
                let mut out = FileOut::new(file, root.join(&renamed), relative, mode);
                out.renamed = Some(renamed);
                Ok(Made::Done(out))
            }
            Decision::Replace if is_folder || protected => Err(in_the_way),
            Decision::Replace => {
                // Written beside the old file and moved over it when complete,
                // so that a failure leaves the old one, and nothing is ever
                // written through a link or into a hard-linked file.
                let temporary = self.temporary_path(&root.join(parent));
                let file = platform::create_new_file(&temporary, mode).map_err(io_error)?;
                let mut out = FileOut::new(file, temporary, relative, mode);
                out.replaces = Some(path);
                Ok(Made::Done(out))
            }
        }
    }

    /// Creates a link with `make`. Returns where it went, relative to the
    /// destination.
    pub(super) fn place_link(
        &self,
        relative: &Path,
        skip: bool,
        decide: &Decide<'_>,
        make: impl Fn(&Path) -> io::Result<()>,
    ) -> Result<Made<PathBuf>> {
        let parent = relative.parent().unwrap_or(Path::new(""));
        if let Made::Skipped = self.ensure_directory(parent, skip)? {
            return Ok(Made::Skipped);
        }
        let root = self.root()?;
        let io_error = |e: io::Error| {
            if platform::is_privilege_error(&e) {
                Error::LinkNotPermitted
            } else {
                self.create_error(relative, e)
            }
        };
        let path = root.join(relative);
        let error = match make(&path) {
            Ok(()) => return Ok(Made::Done(relative.to_owned())),
            Err(error) => error,
        };
        // Without the right to make links, whether something is there is moot.
        if platform::is_privilege_error(&error) {
            return Err(Error::LinkNotPermitted);
        }
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            return Err(io_error(error));
        };
        let is_folder = metadata.is_dir();
        let protected = self.is_protected(&path, &metadata);
        let in_the_way = Error::Exists(if is_folder {
            Existing::Folder
        } else {
            Existing::File
        });
        match decide(&self.shown(relative), &metadata, protected || is_folder)? {
            Decision::Fail => Err(in_the_way),
            Decision::Skip => Ok(Made::Skipped),
            Decision::Rename => Ok(Made::Done(self.first_free(&root, relative, make)?.0)),
            Decision::Replace if is_folder || protected => Err(in_the_way),
            Decision::Replace => {
                // Made beside the old one first, so that it survives a failure.
                let temporary = self.temporary_path(&root.join(parent));
                make(&temporary).map_err(io_error)?;
                let moved = platform::replace(&temporary, &path).or_else(|error| {
                    if !platform::is_link(&metadata) {
                        return Err(error);
                    }
                    let aside = self.temporary_path(&root.join(parent));
                    swap_link(&temporary, &path, &aside).map_err(|_| error)
                });
                // Still there if the move failed, or if both names were already
                // the same file, which makes renaming do nothing.
                let _ = platform::remove_existing(&temporary);
                moved.map_err(io_error)?;
                Ok(Made::Done(relative.to_owned()))
            }
        }
    }

    /// Runs `create` on `name (1).ext`, `name (2).ext`, ... until one is free.
    fn first_free<T>(
        &self,
        root: &Path,
        relative: &Path,
        create: impl Fn(&Path) -> io::Result<T>,
    ) -> Result<(PathBuf, T)> {
        for number in 1..=MAX_RENAMES {
            let candidate = numbered(relative, number);
            let path = root.join(&candidate);
            match create(&path) {
                Ok(made) => return Ok((candidate, made)),
                Err(error) => {
                    if fs::symlink_metadata(&path).is_err() {
                        return Err(Error::io(IoOp::Create, self.shown(&candidate), error));
                    }
                }
            }
        }
        Err(Error::Exists(Existing::File))
    }

    fn temporary_path(&self, directory: &Path) -> PathBuf {
        let number = self.temporaries.fetch_add(1, Ordering::Relaxed);
        directory.join(format!(".tka-{}-{number}.tmp", std::process::id()))
    }

    /// Whether `relative` is a regular file reached only through real
    /// directories.
    pub(super) fn is_plain_file(&self, relative: &Path) -> bool {
        let Ok(mut path) = self.root() else {
            return false;
        };
        let mut components = relative.components().peekable();
        while let Some(component) = components.next() {
            path.push(component);
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                return false;
            };
            if components.peek().is_none() {
                return metadata.is_file();
            }
            if !metadata.is_dir() {
                return false;
            }
        }
        false
    }

    /// Gives a directory its mark, time and mode. Only a directory this job
    /// made gets the mark and mode: those of one that was there are the user's.
    pub(super) fn finish_directory(
        &self,
        relative: &Path,
        is_new: bool,
        modified: Option<SystemTime>,
        mode: Option<u32>,
    ) -> Result<()> {
        let mut path = self.root()?;
        if !relative.as_os_str().is_empty() {
            path.push(relative);
        }
        let io_error = |e| Error::io(IoOp::Write, self.shown(relative), e);
        if is_new && let Some(mark) = &self.mark {
            mark.apply(&path).map_err(io_error)?;
        }
        // Times are best effort, as for files.
        if let Some(modified) = modified
            && let Ok(directory) = platform::open_directory(&path)
        {
            let _ = directory.set_times(FileTimes::new().set_modified(modified));
        }
        if is_new && let Some(mode) = mode {
            platform::set_directory_mode(&path, mode).map_err(io_error)?;
        }
        Ok(())
    }

    /// Moves the item `top` of the destination into `folder` in it, and makes
    /// that folder the destination. `same` says both names are one to the file
    /// system. Nothing is being written while this runs.
    pub(super) fn nest(
        &self,
        top: &OsStr,
        folder: &OsStr,
        same: bool,
        cancel: &CancelToken,
    ) -> Nest {
        let mut root = write(&self.root);
        let given = root.given.join(folder);
        let Some(base) = root.real.clone() else {
            // Nothing has been written.
            root.given = given;
            return Nest::Done;
        };
        let from = base.join(top);
        let into = base.join(folder);
        if fs::symlink_metadata(&from).is_err() {
            root.given = given;
            root.real = None;
            return Nest::Done;
        }
        let moved = if same {
            let temporary = self.temporary_path(&base);
            move_through(&from, &temporary, &into, top, cancel)
        } else {
            // Failing if the folder has appeared meanwhile.
            fs::create_dir(&into).and_then(|()| {
                rename_patiently(&from, &into.join(top), cancel).inspect_err(|_| {
                    let _ = fs::remove_dir(&into);
                })
            })
        };
        match moved {
            Ok(()) => {
                root.given = given;
                root.real = Some(into);
                // Made here, so it is finished like any folder this job made.
                lock(&self.created_directories).push(PathBuf::new());
                Nest::Done
            }
            // Cancelled: what is finished stays, as for any cancellation.
            Err(_) if cancel.is_cancelled() => Nest::Failed(Error::Cancelled),
            Err(_) => match self.undo(&base) {
                Ok(()) => Nest::Restart,
                Err((path, e)) => {
                    let shown = path
                        .strip_prefix(&base)
                        .map_or_else(|_| path.clone(), |rest| root.given.join(rest));
                    Nest::Failed(Error::io(IoOp::Remove, shown, e))
                }
            },
        }
    }

    /// Removes the files and folders this job made under `base`, and nothing
    /// else, going on past failures and reporting the first. A folder that
    /// something else has put a file in is one of those failures.
    fn undo(&self, base: &Path) -> Result<(), (PathBuf, io::Error)> {
        let files = lock(&self.files).take().unwrap_or_default();
        let mut folders = lock(&self.created_directories).clone();
        // The destination itself stays.
        folders.retain(|folder| !folder.as_os_str().is_empty());
        folders.sort_by_key(|folder| std::cmp::Reverse(folder.components().count()));

        let mut first_failure = Ok(());
        let files = files.iter().map(|file| (file, false));
        for (relative, is_folder) in files.chain(folders.iter().map(|f| (f, true))) {
            // Not through anything that has since become a link.
            if !real_parents(base, relative) {
                continue;
            }
            let path = base.join(relative);
            let removed = if is_folder {
                fs::remove_dir(&path)
            } else {
                platform::remove_existing(&path)
            };
            if let Err(e) = removed
                && e.kind() != io::ErrorKind::NotFound
            {
                first_failure = first_failure.and(Err((path, e)));
            }
        }
        first_failure
    }
}

/// Whether every directory between `base` and `relative` is a real one.
fn real_parents(base: &Path, relative: &Path) -> bool {
    let mut path = base.to_owned();
    relative.parent().into_iter().flatten().all(|component| {
        path.push(component);
        fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir())
    })
}

/// Puts `new` where the link `path` is, for when renaming over it is refused,
/// as Windows does for a link to a folder. The old link is moved to `aside`
/// first, and back again if the new one cannot take its place.
fn swap_link(new: &Path, path: &Path, aside: &Path) -> io::Result<()> {
    fs::rename(path, aside)?;
    match fs::rename(new, path) {
        Ok(()) => platform::remove_link(aside),
        Err(error) => {
            fs::rename(aside, path)?;
            Err(error)
        }
    }
}

/// `dir/name.ext` becomes `dir/name (1).ext`.
fn numbered(relative: &Path, number: u32) -> PathBuf {
    let mut name = relative.file_stem().unwrap_or_default().to_owned();
    name.push(format!(" ({number})"));
    if let Some(extension) = relative.extension() {
        name.push(".");
        name.push(extension);
    }
    relative.with_file_name(name)
}

/// Makes `from` into `into/top` by way of `temporary`, for when `from` and
/// `into` are one name. On failure the item is put back.
fn move_through(
    from: &Path,
    temporary: &Path,
    into: &Path,
    top: &OsStr,
    cancel: &CancelToken,
) -> io::Result<()> {
    rename_patiently(from, temporary, cancel)?;
    let moved = fs::create_dir(into).and_then(|()| {
        rename_patiently(temporary, &into.join(top), cancel).inspect_err(|_| {
            let _ = fs::remove_dir(into);
        })
    });
    if moved.is_err() {
        // Back where it came from, so that it can be found.
        rename_patiently(temporary, from, &CancelToken::new())?;
    }
    moved
}

fn rename_patiently(from: &Path, to: &Path, cancel: &CancelToken) -> io::Result<()> {
    let deadline = Instant::now() + MOVE_PATIENCE;
    let mut pause = Duration::from_millis(10);
    loop {
        let result = rename(from, to);
        if result.is_ok() || cancel.is_cancelled() || Instant::now() >= deadline {
            return result;
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(100));
    }
}

#[cfg(test)]
thread_local! {
    /// Makes every move of a directory fail, to test what happens then.
    pub(crate) static FAIL_MOVES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn rename(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(test)]
    if FAIL_MOVES.get() {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied));
    }
    fs::rename(from, to)
}

/// A file being written. Unless committed, it is removed when dropped.
pub(super) struct FileOut {
    file: Option<BufWriter<File>>,
    path: PathBuf,
    /// Where `path` is moved to on commit.
    replaces: Option<PathBuf>,
    /// The entry's path, relative to the destination.
    relative: PathBuf,
    /// The path used instead, when renamed.
    renamed: Option<PathBuf>,
    mode: Option<u32>,
    committed: bool,
}

/// A committed file.
pub(super) struct Committed {
    /// The entry's path, relative to the destination.
    pub(super) relative: PathBuf,
    /// The path it got instead, if renamed.
    pub(super) renamed: Option<PathBuf>,
    /// Whether it took the place of a file or link.
    pub(super) replaced: bool,
}

impl FileOut {
    fn new(file: File, path: PathBuf, relative: &Path, mode: Option<u32>) -> Self {
        Self {
            file: Some(BufWriter::with_capacity(32 * 1024, file)),
            path,
            replaces: None,
            relative: relative.to_owned(),
            renamed: None,
            mode,
            committed: false,
        }
    }

    pub(super) fn write(&mut self, data: &[u8]) -> io::Result<()> {
        match &mut self.file {
            Some(file) => file.write_all(data),
            None => Err(io::Error::other("the file is already closed")),
        }
    }

    /// Flushes, applies metadata, and puts the file in its final place.
    pub(super) fn commit(
        mut self,
        mark: Option<&DownloadMark>,
        modified: Option<SystemTime>,
    ) -> io::Result<Committed> {
        let Some(writer) = self.file.take() else {
            return Err(io::Error::other("the file is already closed"));
        };
        let file = writer.into_inner().map_err(|e| e.into_error())?;
        if let Some(mark) = mark {
            self.apply_mark(mark, &file)?;
        }
        // Last, because writing the mark changes the time. A time the file
        // system cannot hold is not worth failing the entry for.
        if let Some(modified) = modified {
            let _ = file.set_times(FileTimes::new().set_modified(modified));
        }
        drop(file);
        if let Some(target) = &self.replaces {
            platform::replace(&self.path, target)?;
        }
        self.committed = true;
        Ok(Committed {
            replaced: self.replaces.is_some(),
            relative: std::mem::take(&mut self.relative),
            renamed: std::mem::take(&mut self.renamed),
        })
    }

    fn apply_mark(&self, mark: &DownloadMark, file: &File) -> io::Result<()> {
        // macOS refuses to set an attribute on a file without write permission,
        // so grant it for the moment.
        #[cfg(unix)]
        if self.mode.is_some_and(|mode| mode & 0o200 == 0) {
            use std::os::unix::fs::PermissionsExt;
            let original = file.metadata()?.permissions();
            file.set_permissions(fs::Permissions::from_mode(original.mode() | 0o200))?;
            mark.apply(&self.path)?;
            return file.set_permissions(original);
        }
        let _ = (file, self.mode);
        mark.apply(&self.path)
    }
}

impl Drop for FileOut {
    fn drop(&mut self) {
        if !self.committed {
            drop(self.file.take());
            let _ = platform::remove_existing(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_that_cannot_be_replaced_is_kept() {
        let root = tempfile::tempdir().unwrap();
        let elsewhere = root.path().join("elsewhere");
        let out = root.path().join("out");
        fs::create_dir_all(&elsewhere).unwrap();
        fs::create_dir_all(&out).unwrap();
        tinker_archive_testkit::link_dir(&elsewhere, &out.join("name")).unwrap();

        let disk = Disk::new(&out, None, &[]).unwrap();
        // Finds the old link in the way, then makes nothing, so that moving the
        // new one into place fails.
        let make = |at: &Path| match fs::symlink_metadata(at) {
            Ok(_) => Err(io::Error::from(io::ErrorKind::AlreadyExists)),
            Err(_) => Ok(()),
        };
        let replace = |_: &Path, _: &Metadata, _: bool| Ok(Decision::Replace);
        let placed = disk.place_link(Path::new("name"), false, &replace, make);
        assert!(placed.is_err());
        let left = fs::symlink_metadata(out.join("name")).unwrap();
        assert!(platform::is_link(&left));
        assert_eq!(fs::read_dir(&out).unwrap().count(), 1);
    }

    #[test]
    fn renaming_numbers_the_stem() {
        for (from, to) in [
            ("a.txt", "a (1).txt"),
            ("d/e/a.tar.gz", "d/e/a.tar (1).gz"),
            ("noext", "noext (1)"),
            (".env", ".env (1)"),
        ] {
            assert_eq!(numbered(Path::new(from), 1), Path::new(to));
        }
    }
}
