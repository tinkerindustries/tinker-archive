//! A socket in a folder only this user can enter. A lock file decides who is the running instance,
//! so a socket left behind by a crash is not mistaken for a live one. Both files stay on disk after
//! the process ends, so every start has to cope with finding them.

use std::ffi::OsString;
use std::fs::{self, DirBuilder, File, TryLockError};
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The spike's own folder, so that its tests never touch the app's. Phase 5 uses `tinker-archive`.
const FOLDER: &str = "tinker-archive-spike";

/// `$XDG_RUNTIME_DIR` on Linux, the per-user temporary folder on macOS. The folder's name carries
/// the user ID in case `$TMPDIR` is shared.
fn folder() -> io::Result<PathBuf> {
    // SAFETY: getuid cannot fail and touches no memory.
    let uid = unsafe { libc::getuid() };
    let base = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    let folder = base.join(format!("{FOLDER}-{uid}"));
    match DirBuilder::new().mode(0o700).create(&folder) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    // Someone else may have made it first, in a shared temporary folder.
    let found = fs::symlink_metadata(&folder)?;
    if !found.is_dir() || found.uid() != uid || found.mode() & 0o077 != 0 {
        return Err(io::Error::other(
            "the socket folder is not private to this user",
        ));
    }
    Ok(folder)
}

pub struct Listener {
    socket: UnixListener,
    /// Held for as long as the process runs.
    _lock: File,
}

/// `Some` if this process is now the running instance, `None` if another one is.
pub fn listen(name: &str) -> io::Result<Option<Listener>> {
    let folder = folder()?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(folder.join(format!("{name}.lock")))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(None),
        Err(TryLockError::Error(e)) => return Err(e),
    }
    let path = folder.join(format!("{name}.sock"));
    // Whoever made it is gone, or we would not have the lock.
    let _ = fs::remove_file(&path);
    Ok(Some(Listener {
        socket: UnixListener::bind(path)?,
        _lock: lock,
    }))
}

impl Listener {
    pub fn accept(self, mut each: impl FnMut(UnixStream)) {
        for stream in self.socket.incoming().flatten() {
            // A newcomer that stalls is dropped, not waited for.
            let patience = Some(Duration::from_secs(1));
            if stream.set_read_timeout(patience).is_ok()
                && stream.set_write_timeout(patience).is_ok()
            {
                each(stream);
            }
        }
    }
}

pub fn connect(name: &str, patience: Duration) -> io::Result<UnixStream> {
    let path = folder()?.join(format!("{name}.sock"));
    let started = Instant::now();
    // The instance that has just taken the lock may not have made its socket yet.
    let stream = loop {
        match UnixStream::connect(&path) {
            Ok(stream) => break stream,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) && started.elapsed() < patience =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(e),
        }
    };
    stream.set_read_timeout(Some(patience))?;
    stream.set_write_timeout(Some(patience))?;
    Ok(stream)
}

/// For the tests: removes what instances of `name` left behind, and the folder if that empties it.
/// Only once they have all ended. Removing a held lock lets a second instance lock a new file of
/// the same name, so the app itself must never do this.
pub fn remove_leftovers(name: &str) -> io::Result<()> {
    let folder = folder()?;
    for extension in ["sock", "lock"] {
        match fs::remove_file(folder.join(format!("{name}.{extension}"))) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    // Fails while another run's files are in it, which is fine.
    let _ = fs::remove_dir(folder);
    Ok(())
}

/// The folder's permissions, for the test.
pub fn security_description(_name: &str) -> io::Result<String> {
    let folder = folder()?;
    let mode = fs::metadata(&folder)?.mode() & 0o777;
    Ok(format!("{} mode {mode:o}", folder.display()))
}

pub fn path_bytes(path: &Path) -> Vec<u8> {
    path.as_os_str().as_bytes().to_vec()
}

pub fn path_from_bytes(bytes: &[u8]) -> Option<PathBuf> {
    (!bytes.is_empty() && !bytes.contains(&0))
        .then(|| PathBuf::from(OsString::from_vec(bytes.to_vec())))
}
