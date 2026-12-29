//! The only code that creates files and directories.
//!
//! Every path handed in is relative to the destination and has passed
//! [`crate::safety`]. What is checked here is what only the disk knows: links
//! already in the way, and things that already exist.

use std::collections::HashSet;
use std::fs::{self, File, FileTimes};
use std::io::{self, BufWriter, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::SystemTime;

use super::Overwrite;
use super::platform::{self, DownloadMark};
use crate::error::{Error, Result, UnsafeReason};
use crate::util::lock;

/// Highest number tried by [`Overwrite::Rename`].
const MAX_RENAMES: u32 = 10_000;

/// What happened to a request to create something.
pub(super) enum Made<T> {
    Done(T),
    /// Something was there and the policy is to keep it.
    Skipped,
}

pub(super) struct Disk {
    root: PathBuf,
    overwrite: Overwrite,
    mark: Option<DownloadMark>,
    /// Directories known to be real directories. They stay so: nothing here
    /// ever removes or replaces a directory.
    verified: RwLock<HashSet<PathBuf>>,
    created_directories: Mutex<Vec<PathBuf>>,
    temporaries: AtomicU64,
}

impl Disk {
    /// Creates `destination` if it is not there. Links in the destination path
    /// itself are followed: the caller chose it.
    pub(super) fn new(
        destination: &Path,
        overwrite: Overwrite,
        mark_from: Option<&Path>,
    ) -> Result<Self> {
        let context = || format!("opening the destination {}", destination.display());
        fs::create_dir_all(destination).map_err(|e| Error::io(context(), e))?;
        let root = fs::canonicalize(destination).map_err(|e| Error::io(context(), e))?;
        let mark = match mark_from {
            Some(archive) => DownloadMark::read(archive)
                .map_err(|e| Error::io("reading the download mark of the archive", e))?,
            None => None,
        };
        Ok(Self {
            root,
            overwrite,
            mark,
            verified: RwLock::default(),
            created_directories: Mutex::default(),
            temporaries: AtomicU64::new(0),
        })
    }

    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    pub(super) fn path(&self, relative: &Path) -> PathBuf {
        if relative.as_os_str().is_empty() {
            self.root.clone()
        } else {
            self.root.join(relative)
        }
    }

    pub(super) fn mark(&self) -> Option<&DownloadMark> {
        self.mark.as_ref()
    }

    pub(super) fn take_created_directories(&self) -> Vec<PathBuf> {
        std::mem::take(&mut lock(&self.created_directories))
    }

    /// Makes `relative` and its parents real directories.
    pub(super) fn ensure_directory(&self, relative: &Path) -> Result<Made<()>> {
        if relative.as_os_str().is_empty() || self.is_verified(relative) {
            return Ok(Made::Done(()));
        }
        let mut prefix = PathBuf::new();
        for component in relative.components() {
            let Component::Normal(name) = component else {
                return Err(Error::Unsafe(UnsafeReason::ParentComponent));
            };
            prefix.push(name);
            if !self.is_verified(&prefix)
                && let Made::Skipped = self.one_directory(&prefix)?
            {
                return Ok(Made::Skipped);
            }
        }
        Ok(Made::Done(()))
    }

    fn is_verified(&self, relative: &Path) -> bool {
        self.verified
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(relative)
    }

    fn set_verified(&self, relative: &Path) {
        self.verified
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(relative.to_owned());
    }

    /// The parent of `relative` is already verified.
    fn one_directory(&self, relative: &Path) -> Result<Made<()>> {
        let path = self.path(relative);
        let io_error = |e| Error::io(format!("creating the directory {}", relative.display()), e);
        let mut replaced = false;
        loop {
            let error = match fs::create_dir(&path) {
                Ok(()) => {
                    lock(&self.created_directories).push(relative.to_owned());
                    break;
                }
                Err(error) => error,
            };
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                return Err(io_error(error));
            };
            if platform::is_link(&metadata) {
                return Err(Error::Unsafe(UnsafeReason::ThroughLink));
            }
            if metadata.is_dir() {
                break;
            }
            match self.overwrite {
                Overwrite::Replace if !replaced => {
                    platform::remove_existing(&path).map_err(io_error)?;
                    replaced = true;
                }
                Overwrite::Skip => return Ok(Made::Skipped),
                _ => return Err(Error::AlreadyExists),
            }
        }
        self.set_verified(relative);
        Ok(Made::Done(()))
    }

    /// Creates the file for an entry, applying the overwrite policy.
    pub(super) fn create_file(&self, relative: &Path, mode: Option<u32>) -> Result<Made<FileOut>> {
        let parent = relative.parent().unwrap_or(Path::new(""));
        if let Made::Skipped = self.ensure_directory(parent)? {
            return Ok(Made::Skipped);
        }
        let io_error = |e| Error::io(format!("creating {}", relative.display()), e);
        let path = self.path(relative);
        let error = match platform::create_new_file(&path, mode) {
            Ok(file) => return Ok(Made::Done(FileOut::new(file, path, relative, mode))),
            Err(error) => error,
        };
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            return Err(io_error(error));
        };
        match self.overwrite {
            Overwrite::Fail => Err(Error::AlreadyExists),
            Overwrite::Skip => Ok(Made::Skipped),
            Overwrite::Rename => {
                let (renamed, file) = self.first_free(relative, |candidate| {
                    platform::create_new_file(candidate, mode)
                })?;
                let mut out = FileOut::new(file, self.path(&renamed), relative, mode);
                out.renamed = Some(renamed);
                Ok(Made::Done(out))
            }
            Overwrite::Replace => {
                if metadata.is_dir() {
                    return Err(Error::AlreadyExists);
                }
                // Written beside the old file and moved over it when complete,
                // so that a failure leaves the old one, and nothing is ever
                // written through a link or into a hard-linked file.
                let temporary = self.temporary_path(parent);
                let file = platform::create_new_file(&temporary, mode).map_err(io_error)?;
                let mut out = FileOut::new(file, temporary, relative, mode);
                out.replaces = Some(path);
                Ok(Made::Done(out))
            }
        }
    }

    /// Creates a link with `make`, applying the overwrite policy. Returns where
    /// it went, relative to the destination.
    pub(super) fn place_link(
        &self,
        relative: &Path,
        make: impl Fn(&Path) -> io::Result<()>,
    ) -> Result<Made<PathBuf>> {
        let parent = relative.parent().unwrap_or(Path::new(""));
        if let Made::Skipped = self.ensure_directory(parent)? {
            return Ok(Made::Skipped);
        }
        let io_error = |e| Error::io(format!("linking {}", relative.display()), e);
        let path = self.path(relative);
        let error = match make(&path) {
            Ok(()) => return Ok(Made::Done(relative.to_owned())),
            Err(error) => error,
        };
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            return Err(io_error(error));
        };
        match self.overwrite {
            Overwrite::Fail => Err(Error::AlreadyExists),
            Overwrite::Skip => Ok(Made::Skipped),
            Overwrite::Rename => Ok(Made::Done(self.first_free(relative, make)?.0)),
            Overwrite::Replace => {
                if metadata.is_dir() {
                    return Err(Error::AlreadyExists);
                }
                if platform::is_link(&metadata) {
                    platform::remove_link(&path).map_err(io_error)?;
                    make(&path).map_err(io_error)?;
                } else {
                    let temporary = self.temporary_path(parent);
                    make(&temporary).map_err(io_error)?;
                    let moved = platform::replace(&temporary, &path);
                    // Still there if the move failed, or if both names were
                    // already the same file, which makes renaming do nothing.
                    let _ = fs::remove_file(&temporary);
                    moved.map_err(io_error)?;
                }
                Ok(Made::Done(relative.to_owned()))
            }
        }
    }

    /// Runs `create` on `name (2).ext`, `name (3).ext`, ... until one is free.
    fn first_free<T>(
        &self,
        relative: &Path,
        create: impl Fn(&Path) -> io::Result<T>,
    ) -> Result<(PathBuf, T)> {
        for number in 2..=MAX_RENAMES {
            let candidate = numbered(relative, number);
            let path = self.path(&candidate);
            match create(&path) {
                Ok(made) => return Ok((candidate, made)),
                Err(error) => {
                    if fs::symlink_metadata(&path).is_err() {
                        return Err(Error::io(
                            format!("creating {}", candidate.display()),
                            error,
                        ));
                    }
                }
            }
        }
        Err(Error::AlreadyExists)
    }

    fn temporary_path(&self, parent: &Path) -> PathBuf {
        let number = self.temporaries.fetch_add(1, Ordering::Relaxed);
        self.path(parent)
            .join(format!(".tka-{}-{number}.tmp", std::process::id()))
    }

    /// Whether `relative` is a regular file reached only through real
    /// directories.
    pub(super) fn is_plain_file(&self, relative: &Path) -> bool {
        let mut path = self.root.clone();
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
}

/// `dir/name.ext` becomes `dir/name (2).ext`.
fn numbered(relative: &Path, number: u32) -> PathBuf {
    let mut name = relative.file_stem().unwrap_or_default().to_owned();
    name.push(format!(" ({number})"));
    if let Some(extension) = relative.extension() {
        name.push(".");
        name.push(extension);
    }
    relative.with_file_name(name)
}

/// A file being written. Unless committed, it is removed when dropped.
pub(super) struct FileOut {
    file: Option<BufWriter<File>>,
    path: PathBuf,
    /// Where `path` is moved to on commit.
    replaces: Option<PathBuf>,
    /// The entry's path, relative to the destination.
    relative: PathBuf,
    /// The path used instead, under [`Overwrite::Rename`].
    renamed: Option<PathBuf>,
    mode: Option<u32>,
    committed: bool,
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

    /// Flushes, applies metadata, and puts the file in its final place. Returns
    /// the entry's path and, if it was renamed, the path it got.
    pub(super) fn commit(
        mut self,
        mark: Option<&DownloadMark>,
        modified: Option<SystemTime>,
    ) -> io::Result<(PathBuf, Option<PathBuf>)> {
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
        Ok((
            std::mem::take(&mut self.relative),
            std::mem::take(&mut self.renamed),
        ))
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
    fn renaming_numbers_the_stem() {
        for (from, to) in [
            ("a.txt", "a (2).txt"),
            ("d/e/a.tar.gz", "d/e/a.tar (2).gz"),
            ("noext", "noext (2)"),
            (".hidden", ".hidden (2)"),
        ] {
            assert_eq!(numbered(Path::new(from), 2), Path::new(to));
        }
    }
}
