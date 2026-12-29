//! Telling whether something on disk is still what a job made, and deleting it
//! only if it is. Used by [`Journal::discard`](super::Journal::discard).
//!
//! The order is always the same: open it, look at what was opened, and delete
//! that. On Windows the deletion goes through the handle that was looked at, so
//! nothing can be swapped in between. Unix has no such call: there the name is
//! looked at again just before it is removed.

use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// What distinguishes one file or folder from another, and one state of a file
/// from another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Identity {
    /// The file system's own number for it, where it gives one.
    id: Option<(u64, u64)>,
    size: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
    /// Unix mode bits, or the Windows read-only, hidden and system attributes.
    mode: u32,
}

impl Identity {
    /// The bytes it holds.
    pub(super) fn size(&self) -> u64 {
        self.size
    }

    /// Whether both describe one file that has not been written to since.
    pub(super) fn same_file(&self, other: &Self) -> bool {
        self == other
    }

    /// Whether a file holds what it held: the same one by number, of the same
    /// size and not written to since. Its mode does not matter.
    pub(super) fn same_contents(&self, other: &Self) -> bool {
        self.id == other.id && self.size == other.size && self.modified == other.modified
    }

    /// Whether both describe one folder. What is in it changes its size and
    /// time, so only what it is counts, and it has to be known.
    pub(super) fn same_folder(&self, other: &Self) -> bool {
        (self.id.is_some() || self.created.is_some())
            && self.id == other.id
            && self.created == other.created
    }

    /// Whether both are one file or folder, changed or not.
    pub(super) fn same_object(&self, other: &Self) -> bool {
        self.id.is_some() && self.id == other.id
    }

    /// What is at `path`, without following a link there.
    pub(super) fn of(path: &Path) -> io::Result<(Self, Metadata)> {
        #[cfg(windows)]
        {
            let file = windows::open(path, windows::Open::Look)?;
            Self::of_handle(&file)
        }
        #[cfg(not(windows))]
        {
            let metadata = fs::symlink_metadata(path)?;
            Ok((Self::from_metadata(&metadata), metadata))
        }
    }

    #[cfg(windows)]
    fn of_handle(file: &File) -> io::Result<(Self, Metadata)> {
        use std::os::windows::fs::MetadataExt;

        let metadata = file.metadata()?;
        let identity = Self {
            id: windows::file_id(file),
            size: metadata.len(),
            modified: metadata.modified().ok(),
            created: metadata.created().ok(),
            // Read-only, hidden and system. Others come and go by themselves,
            // as when a file is uploaded by a synchronising client.
            mode: metadata.file_attributes() & 0x7,
        };
        Ok((identity, metadata))
    }

    #[cfg(not(windows))]
    fn from_metadata(metadata: &Metadata) -> Self {
        #[cfg(unix)]
        let (id, mode) = {
            use std::os::unix::fs::MetadataExt;
            (
                Some((metadata.dev(), metadata.ino())),
                metadata.mode() & 0o7777,
            )
        };
        #[cfg(not(unix))]
        let (id, mode) = (None, u32::from(metadata.permissions().readonly()));
        Self {
            id,
            size: metadata.len(),
            modified: metadata.modified().ok(),
            created: metadata.created().ok(),
            mode,
        }
    }
}

/// What has to be at a path for it to be deleted.
pub(super) enum Expected<'a> {
    File {
        identity: &'a Identity,
        /// CRC-32 of what was written, if it was taken.
        crc: Option<u32>,
    },
    Link {
        identity: &'a Identity,
        target: &'a Path,
    },
    Folder {
        identity: &'a Identity,
    },
}

/// What came of trying to delete.
pub(super) enum Removal {
    Removed,
    /// Nothing is at the path.
    Gone,
    /// Something else is there, or it has been written to.
    Changed,
    /// A folder with things in it.
    NotEmpty,
}

impl Expected<'_> {
    fn matches(&self, path: &Path, found: &Identity, metadata: &Metadata) -> bool {
        let link = metadata.file_type().is_symlink();
        match self {
            Self::File { identity, .. } => !link && !metadata.is_dir() && identity.same_file(found),
            Self::Link { identity, target } => {
                link && identity.same_file(found)
                    && fs::read_link(path).is_ok_and(|now| now == *target)
            }
            Self::Folder { identity } => !link && metadata.is_dir() && identity.same_folder(found),
        }
    }
}

/// Whether `file`, read from here to its end, holds what had this CRC-32.
fn holds(file: &mut File, crc: u32) -> io::Result<bool> {
    let mut hasher = crc32fast::Hasher::new();
    let mut buffer = vec![0; 128 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => return Ok(hasher.finalize() == crc),
            Ok(read) => hasher.update(&buffer[..read]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// Whether what is at `path` is as expected, contents included.
pub(super) fn is_unchanged(path: &Path, expected: &Expected<'_>) -> bool {
    let Ok((found, metadata)) = Identity::of(path) else {
        return false;
    };
    if !expected.matches(path, &found, &metadata) {
        return false;
    }
    match expected {
        Expected::File { crc: Some(crc), .. } => File::open(path)
            .and_then(|mut file| holds(&mut file, *crc))
            .unwrap_or(false),
        _ => true,
    }
}

/// Deletes what is at `path` if it is what is expected, and nothing else. A
/// folder is deleted only if it is empty.
pub(super) fn remove_if_unchanged(path: &Path, expected: &Expected<'_>) -> io::Result<Removal> {
    #[cfg(windows)]
    {
        windows::remove_if_unchanged(path, expected)
    }
    #[cfg(not(windows))]
    {
        unix_remove(path, expected)
    }
}

#[cfg(not(windows))]
fn unix_remove(path: &Path, expected: &Expected<'_>) -> io::Result<Removal> {
    let gone = |e: io::Error| match e.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Ok(Removal::Gone),
        _ => Err(e),
    };
    let (found, metadata) = match Identity::of(path) {
        Ok(found) => found,
        Err(e) => return gone(e),
    };
    if !expected.matches(path, &found, &metadata) {
        return Ok(Removal::Changed);
    }
    if let Expected::File { crc: Some(crc), .. } = expected {
        let mut file = open_to_check(path, &metadata)?;
        let opened = Identity::from_metadata(&file.metadata()?);
        if !opened.same_object(&found) || !holds(&mut file, *crc)? {
            return Ok(Removal::Changed);
        }
        // Again, now that reading it is over.
        let (now, metadata) = match Identity::of(path) {
            Ok(found) => found,
            Err(e) => return gone(e),
        };
        if !expected.matches(path, &now, &metadata) {
            return Ok(Removal::Changed);
        }
    }
    let removed = match expected {
        Expected::Folder { .. } => fs::remove_dir(path),
        _ => fs::remove_file(path),
    };
    match removed {
        Ok(()) => Ok(Removal::Removed),
        Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => Ok(Removal::NotEmpty),
        Err(e) => gone(e),
    }
}

/// Opens a file to read it back, giving its owner the right to for the moment
/// if its mode from the archive has none.
#[cfg(not(windows))]
fn open_to_check(path: &Path, metadata: &Metadata) -> io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    match options.open(path) {
        #[cfg(unix)]
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            use std::os::unix::fs::PermissionsExt;
            let original = metadata.permissions();
            let readable = fs::Permissions::from_mode(original.mode() | 0o400);
            fs::set_permissions(path, readable).map_err(|_| error)?;
            let file = options.open(path);
            fs::set_permissions(path, original)?;
            file
        }
        opened => {
            let _ = metadata;
            opened
        }
    }
}

/// Where the parent of `path` really is now, to compare with where it was.
pub(super) fn real_parent(path: &Path) -> Option<PathBuf> {
    fs::canonicalize(path.parent()?).ok()
}

#[cfg(windows)]
mod windows {
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use std::time::Duration;

    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_DISPOSITION_FLAG_DELETE,
        FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
        FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX, FileDispositionInfo,
        FileDispositionInfoEx, GetFileInformationByHandle, SetFileInformationByHandle,
    };

    use super::{Expected, Identity, Removal, holds};

    const DELETE: u32 = 0x0001_0000;
    const GENERIC_READ: u32 = 0x8000_0000;
    const FILE_READ_ATTRIBUTES: u32 = 0x80;
    const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
    const SHARE_READ: u32 = 1;
    const SHARE_ALL: u32 = 7;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;

    pub(super) enum Open {
        /// Attributes only, getting in nobody's way.
        Look,
        /// To read it and delete it, with nobody else writing, renaming or
        /// deleting it meanwhile.
        File,
        Folder,
    }

    pub(super) fn open(path: &Path, how: Open) -> io::Result<File> {
        let (access, share) = match how {
            Open::Look => (FILE_READ_ATTRIBUTES, SHARE_ALL),
            Open::File => (GENERIC_READ | DELETE | FILE_WRITE_ATTRIBUTES, SHARE_READ),
            // Explorer keeps folders it shows open.
            Open::Folder => (
                FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES | DELETE,
                SHARE_ALL,
            ),
        };
        OpenOptions::new()
            .access_mode(access)
            .share_mode(share)
            .custom_flags(BACKUP_SEMANTICS | OPEN_REPARSE_POINT)
            .open(path)
    }

    /// The volume and file numbers, if the file system has them.
    #[allow(unsafe_code)]
    pub(super) fn file_id(file: &File) -> Option<(u64, u64)> {
        let mut information = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the handle is open for as long as `file` is borrowed, and
        // `information` is valid to write one result to. The standard library
        // does not give these numbers on stable Rust.
        let done = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) };
        let index =
            u64::from(information.nFileIndexHigh) << 32 | u64::from(information.nFileIndexLow);
        (done != 0 && index != 0).then_some((u64::from(information.dwVolumeSerialNumber), index))
    }

    /// Marks what `file` has open for deletion. The name goes at once where the
    /// file system can do that.
    #[allow(unsafe_code)]
    fn delete(file: &File) -> io::Result<()> {
        let now = FILE_DISPOSITION_INFO_EX {
            Flags: FILE_DISPOSITION_FLAG_DELETE
                | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
                | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
        };
        // SAFETY: the handle is open, and the pointer and size are those of one
        // structure of the kind the class names. Only a handle lets the thing
        // that was checked be the thing that is deleted.
        let done = unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FileDispositionInfoEx,
                std::ptr::from_ref(&now).cast(),
                size_of_val(&now) as u32,
            )
        };
        if done != 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        // ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED, ERROR_INVALID_PARAMETER:
        // a file system, such as FAT, without the newer kind of deletion.
        if !matches!(error.raw_os_error(), Some(1 | 50 | 87)) {
            return Err(error);
        }
        let permissions = file.metadata()?.permissions();
        let read_only = permissions.readonly();
        if read_only {
            let mut writable = permissions.clone();
            // This is the Windows attribute; the Unix concern of the lint does
            // not apply.
            #[allow(clippy::permissions_set_readonly_false)]
            writable.set_readonly(false);
            file.set_permissions(writable)?;
        }
        let later = FILE_DISPOSITION_INFO { DeleteFile: 1 };
        // SAFETY: as above.
        let done = unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FileDispositionInfo,
                std::ptr::from_ref(&later).cast(),
                size_of_val(&later) as u32,
            )
        };
        if done != 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if read_only {
            let _ = file.set_permissions(permissions);
        }
        Err(error)
    }

    pub(super) fn remove_if_unchanged(path: &Path, expected: &Expected<'_>) -> io::Result<Removal> {
        let how = || match expected {
            Expected::Folder { .. } => Open::Folder,
            _ => Open::File,
        };
        // Virus scanners and indexers hold new files open for a moment.
        let mut tries = 0;
        let mut file = loop {
            match open(path, how()) {
                Ok(file) => break file,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                    ) =>
                {
                    return Ok(Removal::Gone);
                }
                // ERROR_SHARING_VIOLATION.
                Err(e) if e.raw_os_error() == Some(32) && tries < 10 => {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) => return Err(e),
            }
        };
        let (found, metadata) = Identity::of_handle(&file)?;
        if !expected.matches(path, &found, &metadata) {
            return Ok(Removal::Changed);
        }
        if let Expected::File { crc: Some(crc), .. } = expected
            && !holds(&mut file, *crc)?
        {
            return Ok(Removal::Changed);
        }
        match delete(&file) {
            Ok(()) => Ok(Removal::Removed),
            Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => Ok(Removal::NotEmpty),
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A junction on Windows, which anyone may make, and a symbolic link
    /// elsewhere.
    #[test]
    fn a_link_is_removed_and_not_what_it_leads_to() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("folder");
        let link = root.path().join("link");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("file"), "kept").unwrap();
        tinker_archive_testkit::link_dir(&folder, &link).unwrap();
        let (identity, _) = Identity::of(&link).unwrap();
        let target = fs::read_link(&link).unwrap();

        // Not what was recorded: a folder, and a link leading elsewhere.
        let elsewhere = root.path().join("elsewhere");
        for expected in [
            Expected::Folder {
                identity: &identity,
            },
            Expected::Link {
                identity: &identity,
                target: &elsewhere,
            },
        ] {
            let removal = remove_if_unchanged(&link, &expected).unwrap();
            assert!(matches!(removal, Removal::Changed));
        }

        let expected = Expected::Link {
            identity: &identity,
            target: &target,
        };
        let removal = remove_if_unchanged(&link, &expected).unwrap();
        assert!(matches!(removal, Removal::Removed));
        assert!(fs::symlink_metadata(&link).is_err());
        assert_eq!(fs::read(folder.join("file")).unwrap(), b"kept");
        let removal = remove_if_unchanged(&link, &expected).unwrap();
        assert!(matches!(removal, Removal::Gone));
    }
}
