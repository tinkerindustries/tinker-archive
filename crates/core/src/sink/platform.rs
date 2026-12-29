//! The operating system differences the sink cares about.

use std::ffi::OsStr;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::path::Path;

#[cfg(windows)]
mod win {
    pub(super) const FILE_WRITE_ATTRIBUTES: u32 = 0x0000_0100;
    pub(super) const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    pub(super) const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
}

/// Bytes this user can still write on the file system that holds `directory`,
/// if the system says.
#[allow(unsafe_code)]
pub(crate) fn free_space(directory: &Path) -> Option<u64> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

        let name: Vec<u16> = directory.as_os_str().encode_wide().chain([0]).collect();
        let mut free = 0u64;
        // SAFETY: `name` ends in NUL and outlives the call, `free` is a valid
        // place for the answer, and the other two may be null. The standard
        // library has no way to ask.
        let done = unsafe {
            GetDiskFreeSpaceExW(
                name.as_ptr(),
                &mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (done != 0).then_some(free)
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;

        let name = std::ffi::CString::new(directory.as_os_str().as_bytes()).ok()?;
        let mut stat = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
        // SAFETY: `name` ends in NUL and `stat` is valid to write one result
        // to. The standard library has no way to ask.
        if unsafe { libc::statvfs(name.as_ptr(), stat.as_mut_ptr()) } != 0 {
            return None;
        }
        // SAFETY: the call succeeded, and zero is a value for every field.
        let stat = unsafe { stat.assume_init() };
        // The field types differ between systems.
        #[allow(clippy::unnecessary_cast, clippy::useless_conversion)]
        Some((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = directory;
        None
    }
}

/// Creates a new file for writing. Fails if anything, including a link, is
/// already at `path`.
pub(super) fn create_new_file(path: &Path, mode: Option<u32>) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // The process umask applies, as it does for tar.
        options.mode(mode.unwrap_or(0o666) & 0o777);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Without this, creating over a dangling link would create its target.
        options.custom_flags(win::FILE_FLAG_OPEN_REPARSE_POINT);
        let _ = mode;
    }
    options.open(path)
}

/// Opens a directory so that its times can be set, without following a link.
pub(super) fn open_directory(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options
            .access_mode(win::FILE_WRITE_ATTRIBUTES)
            .custom_flags(win::FILE_FLAG_BACKUP_SEMANTICS | win::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    #[cfg(not(windows))]
    {
        options.read(true);
    }
    options.open(path)
}

/// Whether this is a symbolic link or a junction.
pub(super) fn is_link(metadata: &Metadata) -> bool {
    metadata.file_type().is_symlink()
}

/// Removes a link itself, never what it points at.
pub(super) fn remove_link(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        if fs::symlink_metadata(path)?.file_type().is_symlink_dir() {
            return fs::remove_dir(path);
        }
    }
    fs::remove_file(path)
}

/// Removes a file or link that is in the way, read-only or not.
pub(super) fn remove_existing(path: &Path) -> io::Result<()> {
    if is_link(&fs::symlink_metadata(path)?) {
        return remove_link(path);
    }
    clear_read_only(path);
    fs::remove_file(path)
}

/// Moves `from` over `to`, which is a file or a link.
pub(super) fn replace(from: &Path, to: &Path) -> io::Result<()> {
    clear_read_only(to);
    #[cfg(windows)]
    {
        // Virus scanners and indexers hold new files open for a moment.
        for _ in 0..10 {
            match fs::rename(from, to) {
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                done => return done,
            }
        }
    }
    fs::rename(from, to)
}

/// Windows refuses to replace or delete a read-only file.
fn clear_read_only(path: &Path) {
    #[cfg(windows)]
    if let Ok(metadata) = fs::symlink_metadata(path) {
        let mut permissions = metadata.permissions();
        if metadata.is_file() && permissions.readonly() {
            // This is the Windows attribute; the Unix concern of the lint does not apply.
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            let _ = fs::set_permissions(path, permissions);
        }
    }
    #[cfg(not(windows))]
    let _ = path;
}

/// Creates a symbolic link at `at`. `directory` matters only on Windows.
pub(super) fn symlink(target: &OsStr, at: &Path, directory: bool) -> io::Result<()> {
    #[cfg(unix)]
    {
        let _ = directory;
        std::os::unix::fs::symlink(target, at)
    }
    #[cfg(windows)]
    {
        // Windows does not follow `/` inside a link target.
        let target = target.to_string_lossy().replace('/', "\\");
        if directory {
            std::os::windows::fs::symlink_dir(&target, at)
        } else {
            std::os::windows::fs::symlink_file(&target, at)
        }
    }
}

/// Whether making a symbolic link failed because the user may not make them:
/// Windows wants Developer Mode or administrator rights.
pub(super) fn is_privilege_error(error: &io::Error) -> bool {
    const ERROR_PRIVILEGE_NOT_HELD: i32 = 1314;
    cfg!(windows) && error.raw_os_error() == Some(ERROR_PRIVILEGE_NOT_HELD)
}

/// Applies a directory's mode from the archive, within what the umask left.
pub(super) fn set_directory_mode(path: &Path, mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let current = fs::symlink_metadata(path)?.permissions().mode() & 0o7777;
        // Keeps a set-group-id bit inherited from the parent, and adds none.
        let wanted = (current & mode & 0o777) | (current & 0o7000);
        if wanted != current {
            fs::set_permissions(path, fs::Permissions::from_mode(wanted))?;
        }
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
    Ok(())
}

/// The mark an operating system puts on downloaded files, read from the archive
/// and copied to everything extracted from it.
///
/// Windows keeps it in the `Zone.Identifier` stream, macOS in the
/// `com.apple.quarantine` attribute. Linux has none.
#[derive(Clone, Debug)]
pub(super) struct DownloadMark(
    #[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))] Vec<u8>,
);

#[cfg(target_os = "macos")]
const QUARANTINE: &str = "com.apple.quarantine";

#[cfg(windows)]
fn zone_stream(path: &Path) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(":Zone.Identifier");
    name.into()
}

impl DownloadMark {
    /// The mark on `path`, or `None` if it has none.
    pub(super) fn read(path: &Path) -> io::Result<Option<Self>> {
        #[cfg(windows)]
        {
            use std::io::Read;
            match File::open(zone_stream(path)) {
                Ok(stream) => {
                    let mut mark = Vec::new();
                    stream.take(64 * 1024).read_to_end(&mut mark)?;
                    Ok(Some(Self(mark)))
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound || no_streams_here(&e) => Ok(None),
                Err(e) => Err(e),
            }
        }
        #[cfg(target_os = "macos")]
        {
            match xattr::get_deref(path, QUARANTINE) {
                Ok(value) => Ok(value.map(Self)),
                Err(e) if e.kind() == io::ErrorKind::Unsupported => Ok(None),
                Err(e) => Err(e),
            }
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = path;
            Ok(None)
        }
    }

    /// Puts the mark on a file or directory. A file system that cannot hold it
    /// (FAT, for instance) is not an error.
    pub(super) fn apply(&self, path: &Path) -> io::Result<()> {
        #[cfg(windows)]
        {
            // A directory has no zone of its own.
            if fs::symlink_metadata(path)?.is_dir() {
                return Ok(());
            }
            match fs::write(zone_stream(path), &self.0) {
                Err(e) if no_streams_here(&e) => Ok(()),
                done => done,
            }
        }
        #[cfg(target_os = "macos")]
        {
            match xattr::set(path, QUARANTINE, &self.0) {
                Err(e) if e.kind() == io::ErrorKind::Unsupported => Ok(()),
                done => done,
            }
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = path;
            Ok(())
        }
    }
}

#[cfg(windows)]
fn no_streams_here(error: &io::Error) -> bool {
    const ERROR_NOT_SUPPORTED: i32 = 50;
    const ERROR_INVALID_NAME: i32 = 123;
    matches!(
        error.raw_os_error(),
        Some(ERROR_NOT_SUPPORTED | ERROR_INVALID_NAME)
    )
}
