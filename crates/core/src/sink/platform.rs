//! The operating system differences the sink cares about.

use std::ffi::OsStr;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::path::Path;
use std::time::SystemTime;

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

/// Gives the link at `path` itself a modification time. What it points at is
/// not touched.
#[allow(unsafe_code)]
pub(super) fn set_link_times(path: &Path, modified: SystemTime) -> io::Result<()> {
    #[cfg(windows)]
    {
        // The options that open a directory open a link itself too.
        open_directory(path)?.set_times(std::fs::FileTimes::new().set_modified(modified))
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;

        let name = std::ffi::CString::new(path.as_os_str().as_bytes())?;
        let (seconds, nanoseconds) = match modified.duration_since(SystemTime::UNIX_EPOCH) {
            Ok(after) => (
                i64::try_from(after.as_secs()).ok(),
                i64::from(after.subsec_nanos()),
            ),
            Err(before) => {
                let before = before.duration();
                let nanoseconds = i64::from(before.subsec_nanos());
                let borrow = i64::from(nanoseconds > 0);
                (
                    i64::try_from(before.as_secs())
                        .ok()
                        .map(|seconds| -seconds - borrow),
                    borrow * 1_000_000_000 - nanoseconds,
                )
            }
        };
        let too_far = || io::Error::other("the time is out of range");
        // SAFETY: zero is a value for every field, on the systems that have
        // more than these two.
        let mut times: [libc::timespec; 2] = unsafe { std::mem::zeroed() };
        times[0].tv_nsec = libc::UTIME_OMIT;
        // The fields are 32 bits on some systems.
        #[allow(clippy::useless_conversion)]
        {
            let seconds = seconds.and_then(|seconds| seconds.try_into().ok());
            times[1].tv_sec = seconds.ok_or_else(too_far)?;
            times[1].tv_nsec = nanoseconds.try_into().map_err(|_| too_far())?;
        }
        // SAFETY: `name` ends in NUL and `times` holds the two the call reads.
        // The standard library cannot set the times of a link.
        let done = unsafe {
            libc::utimensat(
                libc::AT_FDCWD,
                name.as_ptr(),
                times.as_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if done == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = (path, modified);
        Ok(())
    }
}

/// The DOS attributes that are restored: read-only and hidden. Never system.
#[cfg(windows)]
const RESTORED_ATTRIBUTES: u32 = 0x01 | 0x02;

/// Gives the open `file` the read-only and hidden bits of `attributes`, on
/// Windows. Others have no such thing. The handle needs the right to write
/// attributes, which one opened for writing has.
#[allow(unsafe_code)]
pub(super) fn set_attributes(file: &File, attributes: u32) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_BASIC_INFO, FileBasicInfo, SetFileInformationByHandle,
        };

        let wanted = attributes & RESTORED_ATTRIBUTES;
        if wanted == 0 {
            return Ok(());
        }
        // Times left at zero are not changed.
        let information = FILE_BASIC_INFO {
            FileAttributes: file.metadata()?.file_attributes() | wanted,
            ..FILE_BASIC_INFO::default()
        };
        // SAFETY: the handle is open while `file` is borrowed, and the pointer
        // and size are those of the structure the class names. The standard
        // library can set read-only but not hidden.
        let done = unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FileBasicInfo,
                std::ptr::from_ref(&information).cast(),
                size_of_val(&information) as u32,
            )
        };
        if done == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    #[cfg(not(windows))]
    let _ = (file, attributes);
    Ok(())
}

/// Hides a directory, on Windows, if `attributes` say so. A directory is not
/// made read-only: Windows does not take that to mean what it says.
pub(super) fn hide_directory(path: &Path, attributes: u32) -> io::Result<()> {
    #[cfg(windows)]
    if attributes & 0x02 != 0 {
        use std::os::windows::fs::OpenOptionsExt;
        let directory = OpenOptions::new()
            // Reading attributes too, which the change starts from.
            .access_mode(win::FILE_WRITE_ATTRIBUTES | 0x80)
            .custom_flags(win::FILE_FLAG_BACKUP_SEMANTICS | win::FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        return set_attributes(&directory, 0x02);
    }
    #[cfg(not(windows))]
    let _ = (path, attributes);
    Ok(())
}

/// Says in the kind of `error` that it is the name that was refused, where the
/// platform says so in other ways.
pub(super) fn name_refused(error: io::Error) -> io::Error {
    #[cfg(windows)]
    // ERROR_INVALID_NAME and ERROR_FILENAME_EXCED_RANGE.
    let refused = matches!(error.raw_os_error(), Some(123 | 206));
    #[cfg(unix)]
    let refused = matches!(
        error.raw_os_error(),
        Some(libc::EILSEQ | libc::EINVAL | libc::ENAMETOOLONG)
    );
    #[cfg(not(any(windows, unix)))]
    let refused = false;
    if refused && error.kind() != io::ErrorKind::InvalidFilename {
        io::Error::new(io::ErrorKind::InvalidFilename, error.to_string())
    } else {
        error
    }
}

/// Whether this is a symbolic link or a junction.
pub(crate) fn is_link(metadata: &Metadata) -> bool {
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
pub(crate) fn remove_existing(path: &Path) -> io::Result<()> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn the_time_of_a_link_is_set_on_the_link_itself() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("folder");
        let link = root.path().join("link");
        fs::create_dir(&folder).unwrap();
        tinker_archive_testkit::link_dir(&folder, &link).unwrap();
        let before = fs::metadata(&folder).unwrap().modified().unwrap();
        let wanted = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);

        set_link_times(&link, wanted).unwrap();
        let of_link = fs::symlink_metadata(&link).unwrap().modified().unwrap();
        assert_eq!(of_link, wanted);
        assert_eq!(fs::metadata(&folder).unwrap().modified().unwrap(), before);
    }
}
