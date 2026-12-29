//! The only code that creates files and directories.
//!
//! Every path handed in is relative to the destination and has passed
//! [`crate::safety`]. What is checked here is what only the disk knows: links
//! already in the way, and things that already exist.

use std::borrow::Cow;
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, FileTimes, Metadata};
use std::io::{self, BufWriter, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime};

use super::journal::{Journal, Placed};
use super::plan::same_name_key;
use super::platform::{self, DownloadMark};
use crate::error::{Error, Existing, IoOp, Result, UnsafeReason};
use crate::job::CancelToken;
use crate::names::{self, MAX_NUMBER};
use crate::util::lock;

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

/// A link that was made.
pub(super) struct Linked {
    /// Where, as the entries name it.
    pub(super) at: PathBuf,
    /// Whether it is the job's own: not made in place of something else.
    pub(super) owned: bool,
    /// Whether it took the place of a file or link.
    pub(super) replaced: bool,
}

struct Root {
    /// The destination as the caller knows it.
    given: PathBuf,
    /// Its canonical form, once it exists.
    real: Option<PathBuf>,
    /// Set when the destination has to be a folder of the job's own: the name
    /// wanted for it, which the next free one is taken from.
    wanted: Option<OsString>,
    top: Top,
}

/// How the one item at the top of the destination is named.
enum Top {
    /// As the entries say.
    AsIs,
    /// It takes the next free name from `name`, chosen when it is first made.
    Pending { key: Vec<u8>, name: OsString },
    /// It is `actual` on disk. Entries go on calling it `name`.
    Decided {
        key: Vec<u8>,
        name: OsString,
        actual: OsString,
    },
}

/// `relative`, a path as the entries give it, as it is on disk.
fn at_in<'a>(top: &Top, relative: &'a Path) -> Cow<'a, Path> {
    if let Top::Decided { key, name, actual } = top
        && name != actual
    {
        let mut components = relative.components();
        if let Some(first) = components.next()
            && same_name_key(first.as_os_str()) == *key
        {
            let mut at = PathBuf::from(actual);
            at.extend(components);
            return Cow::Owned(at);
        }
    }
    Cow::Borrowed(relative)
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
    journal: Option<Arc<Journal>>,
    /// Held while the item at the top is being given its name.
    claiming: Mutex<()>,
    /// Set once the item at the top may take another name, so that the usual
    /// extraction need not ask for each file.
    may_rename_top: AtomicBool,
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
        journal: Option<Arc<Journal>>,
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
                wanted: None,
                top: Top::AsIs,
            }),
            mark,
            protected: protected
                .iter()
                .filter_map(|path| fs::canonicalize(path).ok())
                .collect(),
            verified: RwLock::default(),
            created_directories: Mutex::default(),
            files: Mutex::default(),
            journal,
            claiming: Mutex::default(),
            may_rename_top: AtomicBool::new(false),
        })
    }

    pub(super) fn journal(&self) -> Option<&Journal> {
        self.journal.as_deref()
    }

    /// The destination is to be a new folder inside the one given so far, with
    /// the next free name from `folder`. Only before anything is made in it.
    pub(super) fn use_new_folder(&self, folder: &OsStr) {
        let mut root = write(&self.root);
        root.given = root.given.join(folder);
        root.real = None;
        root.wanted = Some(folder.to_owned());
        root.top = Top::AsIs;
    }

    /// The item `name` at the top is to have the next free name from its own,
    /// chosen when it is made. Only before anything of it is made.
    pub(super) fn pend_top(&self, name: &OsStr) {
        let mut root = write(&self.root);
        if matches!(root.top, Top::AsIs) {
            self.may_rename_top.store(true, Ordering::Release);
            root.top = Top::Pending {
                key: same_name_key(name),
                name: name.to_owned(),
            };
        }
    }

    /// Goes back to where an earlier run with this journal put things, as far
    /// as what it made is still there. This was made for `placed.destination`.
    pub(super) fn resume(&self, placed: &Placed) {
        let Some(journal) = &self.journal else {
            return;
        };
        let mut root = write(&self.root);
        if let Some(wanted) = &placed.new_folder {
            let ours = fs::canonicalize(&root.given)
                .ok()
                .filter(|real| journal.made_it(real));
            if ours.is_none() {
                root.given = root.given.with_file_name(wanted);
            }
            root.real = ours;
            root.wanted = Some(wanted.clone());
        }
        if let Some((name, actual)) = &placed.top {
            let real = fs::canonicalize(&root.given).ok();
            let ours = actual.clone().filter(|actual| {
                real.as_ref()
                    .is_some_and(|real| journal.made_it(&real.join(actual)))
            });
            let key = same_name_key(name);
            let name = name.clone();
            self.may_rename_top.store(true, Ordering::Release);
            root.top = match ours {
                Some(actual) => Top::Decided { key, name, actual },
                None => Top::Pending { key, name },
            };
        }
    }

    /// Where things are going, for [`resume`](Self::resume). `None` if nothing
    /// has been made.
    pub(super) fn placed(&self) -> Option<Placed> {
        let root = read(&self.root);
        root.real.as_ref()?;
        Some(Placed {
            destination: root.given.clone(),
            new_folder: root.wanted.clone(),
            top: match &root.top {
                Top::Decided { name, actual, .. } => Some((name.clone(), Some(actual.clone()))),
                Top::Pending { name, .. } => Some((name.clone(), None)),
                Top::AsIs => None,
            },
            late: None,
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
            PathBuf::from(".")
        } else {
            root.given.clone()
        };
        let (given, is_new) = match &root.wanted {
            None => {
                let made = self.create_folders(&given)?;
                (given, !made.is_empty())
            }
            Some(wanted) => (self.create_new_folder(&given, wanted)?, true),
        };
        let real = fs::canonicalize(&given).map_err(|e| Error::io(IoOp::Create, &given, e))?;
        if is_new {
            lock(&self.created_directories).push(PathBuf::new());
        }
        if root.wanted.is_some() {
            root.given = given;
        }
        root.real = Some(real.clone());
        Ok(real)
    }

    /// Makes `path` and whatever is missing above it, and returns those made.
    fn create_folders(&self, path: &Path) -> Result<Vec<PathBuf>> {
        let made = create_folders(path)
            .map_err(|e| Error::io(IoOp::Create, path, platform::name_refused(e)))?;
        if let Some(journal) = &self.journal {
            for folder in &made {
                if let Ok(real) = fs::canonicalize(folder) {
                    journal.folder(&real);
                }
            }
        }
        Ok(made)
    }

    /// Makes a folder beside `given` under the next free name from `wanted`.
    fn create_new_folder(&self, given: &Path, wanted: &OsStr) -> Result<PathBuf> {
        if let Some(parent) = given.parent().filter(|p| !p.as_os_str().is_empty()) {
            self.create_folders(parent)?;
        }
        for number in 0..=MAX_NUMBER {
            let path = given.with_file_name(names::numbered(wanted, number, true));
            match fs::create_dir(&path) {
                Ok(()) => {
                    if let Some(journal) = &self.journal
                        && let Ok(real) = fs::canonicalize(&path)
                    {
                        journal.folder(&real);
                    }
                    return Ok(path);
                }
                Err(e) if is_taken(&e, &path) => {}
                Err(e) => {
                    return Err(Error::io(IoOp::Create, path, platform::name_refused(e)));
                }
            }
        }
        Err(Error::Exists(Existing::Folder))
    }

    /// The destination as the caller named it. A folder of the job's own that
    /// was never made has only the folder it would have been in.
    pub(super) fn destination(&self) -> PathBuf {
        let root = read(&self.root);
        match root.given.parent() {
            Some(parent) if root.wanted.is_some() && root.real.is_none() => parent.to_owned(),
            _ => root.given.clone(),
        }
    }

    /// `relative`, a path as the entries give it, as it is on disk: the item at
    /// the top may have another name.
    pub(super) fn at<'a>(&self, relative: &'a Path) -> Cow<'a, Path> {
        if !self.may_rename_top.load(Ordering::Acquire) {
            return Cow::Borrowed(relative);
        }
        at_in(&read(&self.root).top, relative)
    }

    /// The reverse of [`at`](Self::at).
    pub(super) fn as_entries_name_it(&self, actual_path: &Path) -> PathBuf {
        let root = read(&self.root);
        if let Top::Decided { name, actual, .. } = &root.top
            && let Ok(rest) = actual_path.strip_prefix(actual)
        {
            let mut relative = PathBuf::from(name);
            relative.extend(rest.components());
            return relative;
        }
        actual_path.to_owned()
    }

    /// The full path of `relative`, creating the destination if it is not there.
    pub(super) fn path(&self, relative: &Path) -> Result<PathBuf> {
        let root = self.root()?;
        Ok(root.join(self.at(relative)))
    }

    /// `relative` as the caller would name it.
    pub(super) fn shown(&self, relative: &Path) -> PathBuf {
        let root = read(&self.root);
        let relative = at_in(&root.top, relative);
        if root.given.as_os_str().is_empty() || root.given == Path::new(".") {
            relative.into_owned()
        } else {
            root.given.join(relative)
        }
    }

    /// Whether `relative` is the item at the top and has no name yet.
    pub(super) fn is_pending(&self, relative: &Path) -> bool {
        if !self.may_rename_top.load(Ordering::Acquire) {
            return false;
        }
        let mut components = relative.components();
        let (Some(first), None) = (components.next(), components.next()) else {
            return false;
        };
        matches!(&read(&self.root).top,
            Top::Pending { key, .. } if *key == same_name_key(first.as_os_str()))
    }

    /// If `relative` is the item at the top and has no name yet, makes it with
    /// `make` under the first free one, and returns where. `make` must fail if
    /// anything is there, so that two jobs cannot take one name.
    fn claim_top<T>(
        &self,
        relative: &Path,
        is_directory: bool,
        make: &dyn Fn(&Path) -> io::Result<T>,
        fail: &dyn Fn(io::Error) -> Error,
    ) -> Result<Option<(PathBuf, T)>> {
        if !self.is_pending(relative) {
            return Ok(None);
        }
        let root = self.root()?;
        let _claiming = lock(&self.claiming);
        let (key, name) = match &read(&self.root).top {
            Top::Pending { key, name } => (key.clone(), name.clone()),
            _ => return Ok(None),
        };
        for number in 0..=MAX_NUMBER {
            let actual = names::numbered(&name, number, is_directory);
            let path = root.join(&actual);
            match make(&path) {
                Ok(made) => {
                    write(&self.root).top = Top::Decided { key, name, actual };
                    return Ok(Some((path, made)));
                }
                Err(e) if is_taken(&e, &path) => {}
                Err(e) => return Err(fail(e)),
            }
        }
        Err(Error::Exists(Existing::File))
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
            if read(&self.verified).contains(&prefix) {
                continue;
            }
            let claimed = self.claim_top(&prefix, true, &|path| fs::create_dir(path), &|e| {
                self.create_error(&prefix, e)
            })?;
            if let Some((path, ())) = claimed {
                self.made_directory(&prefix, &path);
                write(&self.verified).insert(prefix.clone());
            } else if let Made::Skipped = self.one_directory(&root, &prefix, skip)? {
                return Ok(Made::Skipped);
            }
        }
        Ok(Made::Done(()))
    }

    /// The parent of `relative` is already verified.
    fn one_directory(&self, root: &Path, relative: &Path, skip: bool) -> Result<Made<()>> {
        let path = root.join(self.at(relative));
        match fs::create_dir(&path) {
            Ok(()) => self.made_directory(relative, &path),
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

    fn made_directory(&self, relative: &Path, path: &Path) {
        lock(&self.created_directories).push(relative.to_owned());
        if let Some(journal) = &self.journal {
            journal.folder(path);
        }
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
        Error::io(
            IoOp::Create,
            self.shown(relative),
            platform::name_refused(error),
        )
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
        // Nothing is in the way of an item whose name is still to be chosen.
        let top = relative.components().next();
        if top.is_some_and(|top| self.is_pending(Path::new(top.as_os_str()))) {
            return false;
        }
        self.path(relative)
            .is_ok_and(|path| fs::symlink_metadata(path).is_ok())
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
        let make = |path: &Path| platform::create_new_file(path, mode);
        if let Some((path, file)) = self.claim_top(relative, false, &make, &io_error)? {
            return Ok(Made::Done(self.file_out(file, path, relative, mode)));
        }
        let path = root.join(self.at(relative));
        let error = match make(&path) {
            Ok(file) => return Ok(Made::Done(self.file_out(file, path, relative, mode))),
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
                let (renamed, file) = self.first_free(&root, relative, make)?;
                let path = root.join(self.at(&renamed));
                let mut out = self.file_out(file, path, relative, mode);
                out.renamed = Some(renamed);
                Ok(Made::Done(out))
            }
            Decision::Replace if is_folder || protected => Err(in_the_way),
            Decision::Replace => {
                // Written beside the old file and moved over it when complete,
                // so that a failure leaves the old one, and nothing is ever
                // written through a link or into a hard-linked file.
                let temporary = Self::temporary_path(path.parent().unwrap_or(&root));
                let file = make(&temporary).map_err(io_error)?;
                let mut out = self.file_out(file, temporary, relative, mode);
                out.replaces = Some(path);
                Ok(Made::Done(out))
            }
        }
    }

    fn file_out(&self, file: File, path: PathBuf, relative: &Path, mode: Option<u32>) -> FileOut {
        let mut out = FileOut::new(file, path, relative, mode);
        out.crc = self.journal.is_some().then(crc32fast::Hasher::new);
        out
    }

    /// Creates a link with `make`.
    pub(super) fn place_link(
        &self,
        relative: &Path,
        skip: bool,
        decide: &Decide<'_>,
        make: impl Fn(&Path) -> io::Result<()>,
    ) -> Result<Made<Linked>> {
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
        let done = |at, owned| {
            Ok(Made::Done(Linked {
                at,
                owned,
                replaced: false,
            }))
        };
        if self.claim_top(relative, false, &make, &io_error)?.is_some() {
            return done(relative.to_owned(), true);
        }
        let path = root.join(self.at(relative));
        let error = match make(&path) {
            Ok(()) => return done(relative.to_owned(), true),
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
            Decision::Rename => done(self.first_free(&root, relative, make)?.0, true),
            Decision::Replace if is_folder || protected => Err(in_the_way),
            Decision::Replace => {
                let owned = self.journal().is_some_and(|journal| journal.owns(&path));
                // Made beside the old one first, so that it survives a failure.
                let beside = path.parent().unwrap_or(&root);
                let temporary = Self::temporary_path(beside);
                make(&temporary).map_err(io_error)?;
                let moved = platform::replace(&temporary, &path).or_else(|error| {
                    if !platform::is_link(&metadata) {
                        return Err(error);
                    }
                    let aside = Self::temporary_path(beside);
                    swap_link(&temporary, &path, &aside).map_err(|_| error)
                });
                // Still there if the move failed, or if both names were already
                // the same file, which makes renaming do nothing.
                let _ = platform::remove_existing(&temporary);
                moved.map_err(io_error)?;
                Ok(Made::Done(Linked {
                    at: relative.to_owned(),
                    owned,
                    replaced: true,
                }))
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
        for number in 1..=MAX_NUMBER {
            let candidate = numbered(relative, number);
            let path = root.join(self.at(&candidate));
            match create(&path) {
                Ok(made) => return Ok((candidate, made)),
                Err(error) if is_taken(&error, &path) => {}
                Err(error) => {
                    let error = platform::name_refused(error);
                    return Err(Error::io(IoOp::Create, self.shown(&candidate), error));
                }
            }
        }
        Err(Error::Exists(Existing::File))
    }

    fn temporary_path(directory: &Path) -> PathBuf {
        // Numbered across the process: two jobs can be writing in one folder.
        static TEMPORARIES: AtomicU64 = AtomicU64::new(0);
        let number = TEMPORARIES.fetch_add(1, Ordering::Relaxed);
        directory.join(format!(".tka-{}-{number}.tmp", std::process::id()))
    }

    /// Whether `relative` is a regular file reached only through real
    /// directories.
    pub(super) fn is_plain_file(&self, relative: &Path) -> bool {
        let Ok(mut path) = self.root() else {
            return false;
        };
        let relative = self.at(relative);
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

    /// Gives a link that has been made its time and, on macOS, its mark. Best
    /// effort, and never through the link.
    pub(super) fn finish_link(&self, relative: &Path, modified: Option<SystemTime>) {
        let Ok(path) = self.path(relative) else {
            return;
        };
        // Windows would write its zone stream through the link, and Linux has
        // no mark.
        #[cfg(target_os = "macos")]
        if let Some(mark) = &self.mark {
            let _ = mark.apply(&path);
        }
        if let Some(modified) = modified {
            let _ = platform::set_link_times(&path, modified);
        }
    }

    /// Gives a directory its mark, time and mode. Only a directory this job
    /// made gets the mark and mode: those of one that was there are the user's.
    pub(super) fn finish_directory(
        &self,
        relative: &Path,
        is_new: bool,
        modified: Option<SystemTime>,
        mode: Option<u32>,
        attributes: Option<u32>,
    ) -> Result<()> {
        let mut path = self.root()?;
        if !relative.as_os_str().is_empty() {
            path.push(self.at(relative));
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
        // Only hidden, and best effort, like the times.
        if is_new && let Some(attributes) = attributes {
            let _ = platform::hide_directory(&path, attributes);
        }
        if is_new && let Some(mode) = mode {
            platform::set_directory_mode(&path, mode).map_err(io_error)?;
        }
        if is_new && let Some(journal) = &self.journal {
            journal.folder_finished(&path);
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
            let temporary = Self::temporary_path(&base);
            move_through(&from, &temporary, &into, top, cancel)
        } else {
            // Failing if the folder has appeared meanwhile.
            fs::create_dir(&into)
                .and_then(|()| {
                    rename_patiently(&from, &into.join(top), cancel).inspect_err(|_| {
                        let _ = fs::remove_dir(&into);
                    })
                })
                .map_err(|_| MoveFailure::Back)
        };
        match moved {
            Ok(()) => {
                root.given = given;
                root.real = Some(into.clone());
                // Made here, so it is finished like any folder this job made.
                lock(&self.created_directories).push(PathBuf::new());
                self.note_move(&from, &into.join(top), &into);
                Nest::Done
            }
            Err(failure) => self.move_failed(&root, &base, &from, failure, cancel),
        }
    }

    /// [`nest`](Self::nest) for a destination that must be a folder of the job's
    /// own: the item at the top goes into a new one, under the next free name
    /// from `folder`, and takes back its own name there.
    pub(super) fn nest_new(&self, folder: &OsStr, cancel: &CancelToken) -> Nest {
        let item = match &read(&self.root).top {
            Top::Decided { name, actual, .. } => Some((name.clone(), actual.clone())),
            _ => None,
        };
        let base = read(&self.root).real.clone();
        let written = item
            .zip(base)
            .filter(|((_, actual), base)| fs::symlink_metadata(base.join(actual)).is_ok());
        let Some(((name, actual), base)) = written else {
            self.use_new_folder(folder);
            return Nest::Done;
        };
        let mut root = write(&self.root);
        let from = base.join(&actual);
        let temporary = Self::temporary_path(&base);
        if rename_patiently(&from, &temporary, cancel).is_err() {
            return self.move_failed(&root, &base, &from, MoveFailure::Back, cancel);
        }
        // Chosen now that the item is out of the way, as a preview would.
        let mut chosen = None;
        let mut failure = io::Error::from(io::ErrorKind::AlreadyExists);
        for number in 0..=MAX_NUMBER {
            let folder_name = names::numbered(folder, number, true);
            let into = base.join(&folder_name);
            match fs::create_dir(&into) {
                Ok(()) => {
                    chosen = Some((folder_name, into));
                    break;
                }
                Err(e) if is_taken(&e, &into) => {}
                Err(e) => {
                    failure = e;
                    break;
                }
            }
        }
        let moved = match &chosen {
            Some((_, into)) => {
                rename_patiently(&temporary, &into.join(&name), cancel).inspect_err(|_| {
                    let _ = fs::remove_dir(into);
                })
            }
            None => Err(failure),
        };
        match (moved, chosen) {
            (Ok(()), Some((folder_name, into))) => {
                root.given = root.given.join(folder_name);
                root.real = Some(into.clone());
                root.wanted = Some(folder.to_owned());
                root.top = Top::AsIs;
                lock(&self.created_directories).push(PathBuf::new());
                self.note_move(&from, &into.join(name), &into);
                Nest::Done
            }
            (moved, _) => {
                let error = moved.err().unwrap_or_else(|| io::ErrorKind::Other.into());
                // Back where it came from, so that it can be found.
                let failure = match rename_patiently(&temporary, &from, &CancelToken::new()) {
                    Ok(()) => MoveFailure::Back,
                    Err(_) => MoveFailure::Stranded(temporary, error),
                };
                self.move_failed(&root, &base, &from, failure, cancel)
            }
        }
    }

    /// Tells the journal that `from` is now `to`, inside the new folder `into`.
    fn note_move(&self, from: &Path, to: &Path, into: &Path) {
        if let Some(journal) = &self.journal {
            journal.moved(from, to);
            journal.folder(into);
        }
    }

    fn move_failed(
        &self,
        root: &Root,
        base: &Path,
        from: &Path,
        failure: MoveFailure,
        cancel: &CancelToken,
    ) -> Nest {
        let shown = |path: &Path| {
            path.strip_prefix(base)
                .map_or_else(|_| path.to_owned(), |rest| root.given.join(rest))
        };
        match failure {
            // It could not be put back, so it must not be taken for gone.
            MoveFailure::Stranded(temporary, error) => {
                if let Some(journal) = &self.journal {
                    journal.moved(from, &temporary);
                }
                let why = format!(
                    "it could not be moved into the folder ({error}) and is now {}",
                    shown(&temporary).display()
                );
                let error = io::Error::new(error.kind(), why);
                Nest::Failed(Error::io(IoOp::Create, shown(from), error))
            }
            // Cancelled: what is finished stays, as for any cancellation.
            MoveFailure::Back if cancel.is_cancelled() => Nest::Failed(Error::Cancelled),
            MoveFailure::Back => match self.undo(base, &root.top) {
                Ok(()) => Nest::Restart,
                Err((path, e)) => Nest::Failed(Error::io(IoOp::Remove, shown(&path), e)),
            },
        }
    }

    /// Removes the files and folders this job made under `base`, and nothing
    /// else, going on past failures and reporting the first. A folder that
    /// something else has put a file in is one of those failures.
    fn undo(&self, base: &Path, top: &Top) -> Result<(), (PathBuf, io::Error)> {
        let files = lock(&self.files).take().unwrap_or_default();
        let mut folders = lock(&self.created_directories).clone();
        // The destination itself stays.
        folders.retain(|folder| !folder.as_os_str().is_empty());
        folders.sort_by_key(|folder| std::cmp::Reverse(folder.components().count()));

        let mut first_failure = Ok(());
        let files = files.iter().map(|file| (file, false));
        for (relative, is_folder) in files.chain(folders.iter().map(|f| (f, true))) {
            let relative = at_in(top, relative);
            // Not through anything that has since become a link.
            if !real_parents(base, &relative) {
                continue;
            }
            let path = base.join(relative);
            let removed = if is_folder {
                fs::remove_dir(&path)
            } else {
                platform::remove_existing(&path)
            };
            match removed {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    first_failure = first_failure.and(Err((path, e)));
                }
                _ => {
                    if let Some(journal) = &self.journal {
                        journal.removed(&path);
                    }
                }
            }
        }
        first_failure
    }
}

/// How a move into a folder failed.
enum MoveFailure {
    /// The item is where it was.
    Back,
    /// The item is left at the path.
    Stranded(PathBuf, io::Error),
}

/// Makes `path` and whatever is missing above it, and returns those made,
/// outermost first.
fn create_folders(path: &Path) -> io::Result<Vec<PathBuf>> {
    match fs::create_dir(path) {
        Ok(()) => return Ok(vec![path.to_owned()]),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(_) if path.is_dir() => return Ok(Vec::new()),
        Err(e) => return Err(e),
    }
    let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return Err(io::ErrorKind::NotFound.into());
    };
    let mut made = create_folders(parent)?;
    match fs::create_dir(path) {
        Ok(()) => made.push(path.to_owned()),
        Err(_) if path.is_dir() => {}
        Err(e) => return Err(e),
    }
    Ok(made)
}

/// Whether making something at `path` failed because the name is in use. What
/// had it may be gone by now: another job can move its own item.
fn is_taken(error: &io::Error, path: &Path) -> bool {
    error.kind() == io::ErrorKind::AlreadyExists || fs::symlink_metadata(path).is_ok()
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
    let name = relative.file_name().unwrap_or_default();
    relative.with_file_name(names::numbered(name, number, false))
}

/// Makes `from` into `into/top` by way of `temporary`, for when `from` and
/// `into` are one name. On failure the item is put back.
fn move_through(
    from: &Path,
    temporary: &Path,
    into: &Path,
    top: &OsStr,
    cancel: &CancelToken,
) -> Result<(), MoveFailure> {
    rename_patiently(from, temporary, cancel).map_err(|_| MoveFailure::Back)?;
    let moved = fs::create_dir(into).and_then(|()| {
        rename_patiently(temporary, &into.join(top), cancel).inspect_err(|_| {
            let _ = fs::remove_dir(into);
        })
    });
    moved.map_err(|error| {
        // Back where it came from, so that it can be found.
        match rename_patiently(temporary, from, &CancelToken::new()) {
            Ok(()) => MoveFailure::Back,
            Err(_) => MoveFailure::Stranded(temporary.to_owned(), error),
        }
    })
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
    /// Taken of what is written, when there is a journal.
    crc: Option<crc32fast::Hasher>,
}

/// A committed file.
pub(super) struct Committed {
    /// The entry's path, relative to the destination.
    pub(super) relative: PathBuf,
    /// The path it got instead, if renamed.
    pub(super) renamed: Option<PathBuf>,
    /// Whether it took the place of a file or link.
    pub(super) replaced: bool,
    /// What a journal needs, if there is one.
    pub(super) journaled: Option<Journaled>,
}

/// A committed file, for the journal.
pub(super) struct Journaled {
    /// Where it is.
    pub(super) path: PathBuf,
    pub(super) crc: u32,
    /// Whether it is the job's own: not written over something else.
    pub(super) owned: bool,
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
            crc: None,
        }
    }

    /// The entry's path, relative to the destination.
    pub(super) fn relative(&self) -> &Path {
        &self.relative
    }

    /// Whether something is there that committing will replace.
    pub(super) fn replaces(&self) -> bool {
        self.replaces.is_some()
    }

    pub(super) fn write(&mut self, data: &[u8]) -> io::Result<()> {
        if let Some(crc) = &mut self.crc {
            crc.update(data);
        }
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
        attributes: Option<u32>,
        journal: Option<&Journal>,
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
        // After the mark, which a read-only file would not take. A file system
        // without these is not worth failing the entry for.
        if let Some(attributes) = attributes {
            let _ = platform::set_attributes(&file, attributes);
        }
        drop(file);
        let mut owned = true;
        if let Some(target) = &self.replaces {
            // Asked while the old file is still there.
            owned = journal.is_some_and(|journal| journal.owns(target));
            platform::replace(&self.path, target)?;
        }
        self.committed = true;
        let replaced = self.replaces.is_some();
        let journaled = self.crc.take().map(|crc| Journaled {
            path: self.replaces.take().unwrap_or_else(|| self.path.clone()),
            crc: crc.finalize(),
            owned,
        });
        Ok(Committed {
            replaced,
            journaled,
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

        let disk = Disk::new(&out, None, &[], None).unwrap();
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
