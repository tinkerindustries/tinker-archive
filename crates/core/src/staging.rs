//! A private folder in the temporary directory, to extract into before the
//! files are dragged somewhere.
//!
//! Extract to [`Staging::path`] as to any folder: the same rules apply, and the
//! download mark is copied.

use std::ffi::OsStr;
use std::fs;
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::error::{Error, IoOp, Result};
use crate::sink::{is_link, remove_existing};

const PREFIX: &str = "tinker-archive-";
/// How long a staging folder left behind is kept.
const KEPT_FOR: Duration = Duration::from_secs(24 * 60 * 60);

/// A staging folder.
///
/// Dropping it leaves it, since what was dragged may still be being copied:
/// call [`remove`](Self::remove) if nothing was.
#[derive(Debug)]
pub struct Staging {
    root: PathBuf,
    files: PathBuf,
}

impl Staging {
    /// Makes a new one that only this user can read.
    pub fn new() -> Result<Self> {
        Self::new_in(&std::env::temp_dir())
    }

    fn new_in(temporary: &Path) -> Result<Self> {
        let fail = |e| Error::io(IoOp::Create, temporary, e);
        let random = RandomState::new();
        let mut attempt = 0u32;
        let root = loop {
            let number = random.hash_one((std::process::id(), SystemTime::now(), attempt));
            let root = temporary.join(format!("{PREFIX}{number:016x}"));
            match make_private(&root) {
                Ok(()) => break root,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && attempt < 100 => {
                    attempt += 1;
                }
                Err(e) => return Err(fail(e)),
            }
        };
        // A level down, so that what an archive holds cannot change the times
        // that say how old the staging folder is.
        let files = root.join("files");
        make_private(&files).map_err(fail)?;
        Ok(Self { root, files })
    }

    /// The folder to extract into.
    pub fn path(&self) -> &Path {
        &self.files
    }

    /// What is in it, for dragging: the files and folders at the top, by name.
    pub fn items(&self) -> Result<Vec<PathBuf>> {
        let fail = |e| Error::io(IoOp::Read, &self.files, e);
        let mut items = fs::read_dir(&self.files)
            .map_err(fail)?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<io::Result<Vec<_>>>()
            .map_err(fail)?;
        items.sort();
        Ok(items)
    }

    /// Deletes the folder and everything in it. Links are deleted, not followed.
    pub fn remove(self) -> Result<()> {
        remove_tree(&self.root).map_err(|e| Error::io(IoOp::Remove, &self.root, e))
    }

    /// Deletes the staging folders that were left behind more than a day ago.
    /// Call it when the program starts. What cannot be deleted stays.
    pub fn remove_old() {
        remove_older(&std::env::temp_dir(), KEPT_FOR);
    }
}

fn remove_older(temporary: &Path, age: Duration) {
    let Ok(entries) = fs::read_dir(temporary) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let old = |metadata: &fs::Metadata| {
            metadata
                .modified()
                .ok()
                .and_then(|modified| modified.elapsed().ok())
                .is_some_and(|since| since >= age)
        };
        if is_ours(&entry.file_name())
            && fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir() && private(&m) && old(&m))
        {
            let _ = remove_tree(&path);
        }
    }
}

fn is_ours(name: &OsStr) -> bool {
    name.to_str()
        .and_then(|name| name.strip_prefix(PREFIX))
        .is_some_and(|number| number.len() == 16 && number.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Whether nobody else can change what is in the folder. Another user's could
/// have a folder turned into a link while it is being deleted.
#[cfg(unix)]
#[allow(unsafe_code)]
fn private(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: the call takes nothing and cannot fail. The standard library does
    // not say who the user is.
    let user = unsafe { libc::geteuid() };
    metadata.uid() == user && metadata.mode() & 0o077 == 0
}

/// The temporary directory is the user's own on Windows.
#[cfg(not(unix))]
fn private(_: &fs::Metadata) -> bool {
    true
}

fn make_private(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    fs::create_dir(path)
}

/// Deletes `path` and what is in it. Read-only files and folders do not stop it,
/// and links are not followed.
fn remove_tree(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if is_link(&metadata) || !metadata.is_dir() {
        return remove_existing(path);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = metadata.permissions().mode();
        if mode & 0o700 != 0o700 {
            fs::set_permissions(path, fs::Permissions::from_mode(mode | 0o700))?;
        }
    }
    let mut first_failure = Ok(());
    for entry in fs::read_dir(path)? {
        first_failure = first_failure.and(remove_tree(&entry?.path()));
    }
    first_failure.and_then(|()| fs::remove_dir(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_takes_everything_and_follows_nothing() {
        let temporary = tempfile::tempdir().unwrap();
        let elsewhere = temporary.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        fs::write(elsewhere.join("theirs"), "kept").unwrap();

        let staging = Staging::new_in(temporary.path()).unwrap();
        let folder = staging.path().join("d/e");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("f"), "f").unwrap();
        let mut read_only = fs::metadata(folder.join("f")).unwrap().permissions();
        read_only.set_readonly(true);
        fs::set_permissions(folder.join("f"), read_only).unwrap();
        tinker_archive_testkit::link_dir(&elsewhere, &staging.path().join("link")).unwrap();
        assert_eq!(staging.items().unwrap().len(), 2);

        let root = staging.root.clone();
        staging.remove().unwrap();
        assert!(!root.exists());
        assert_eq!(fs::read(elsewhere.join("theirs")).unwrap(), b"kept");
    }

    #[test]
    fn only_old_staging_folders_are_removed() {
        let temporary = tempfile::tempdir().unwrap();
        let staging = Staging::new_in(temporary.path()).unwrap();
        for other in [
            "tinker-archive-notes",
            "tinker-archive-0123456789abcdef0",
            "x",
        ] {
            fs::create_dir(temporary.path().join(other)).unwrap();
        }
        fs::write(temporary.path().join("tinker-archive-0123456789abcdef"), "").unwrap();

        remove_older(temporary.path(), KEPT_FOR);
        assert!(staging.path().is_dir());

        remove_older(temporary.path(), Duration::ZERO);
        assert!(!staging.root.exists());
        assert_eq!(fs::read_dir(temporary.path()).unwrap().count(), 4);
    }
}
