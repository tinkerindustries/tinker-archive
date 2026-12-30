//! A socket in a folder only this user can enter. A lock file decides who is the running instance, so a socket left
//! behind by a crash is not mistaken for a live one. Both files stay on disk after the process ends, so every start
//! copes with finding them.

// getuid and confstr.
#![allow(unsafe_code)]

use std::ffi::OsString;
use std::fs::{self, DirBuilder, File, TryLockError};
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::socket_names;

/// How long a newcomer that stalls is listened to.
const PATIENCE: Duration = Duration::from_secs(1);

/// The per-user temporary folder, as the system itself gives it. Not `$TMPDIR`, which is whatever the parent process
/// says: two launches that were told differently would not find each other. There is no fallback.
#[cfg(target_os = "macos")]
fn base() -> io::Result<PathBuf> {
    let mut buffer = [0u8; 1024];
    // SAFETY: confstr writes at most `buffer.len()` bytes, NUL included.
    let needed = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_TEMP_DIR,
            buffer.as_mut_ptr().cast(),
            buffer.len(),
        )
    };
    // `needed` counts the NUL, and is larger than the buffer if the value did not fit.
    if needed < 2 || needed > buffer.len() {
        return Err(io::Error::other("no per-user temporary folder"));
    }
    Ok(PathBuf::from(OsString::from_vec(
        buffer[..needed - 1].to_vec(),
    )))
}

/// `$XDG_RUNTIME_DIR`, or the temporary folder where there is none.
#[cfg(not(target_os = "macos"))]
fn base() -> io::Result<PathBuf> {
    Ok(std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|folder| !folder.is_empty())
        .map_or_else(std::env::temp_dir, PathBuf::from))
}

/// The folder for the socket and the lock. Its name carries the user ID in case the folder it is in is shared, and it
/// is used only if it is this user's and nobody else can enter it.
fn folder() -> io::Result<PathBuf> {
    // SAFETY: getuid cannot fail and touches no memory.
    let uid = unsafe { libc::getuid() };
    let folder = base()?.join(socket_names::folder(uid));
    match DirBuilder::new().mode(0o700).create(&folder) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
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
        .open(folder.join(socket_names::file(name, "lock")))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(None),
        Err(TryLockError::Error(error)) => return Err(error),
    }
    let path = folder.join(socket_names::file(name, "sock"));
    // Whoever made it is gone, or we would not have the lock.
    let _ = fs::remove_file(&path);
    // Says which path, since the likeliest reason is its length.
    let socket = UnixListener::bind(&path)
        .map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", path.display())))?;
    Ok(Some(Listener {
        socket,
        _lock: lock,
    }))
}

impl Listener {
    pub fn accept(self, mut each: impl FnMut(UnixStream)) {
        for stream in self.socket.incoming() {
            let Ok(stream) = stream else {
                // Out of file descriptors, say. Do not spin.
                std::thread::sleep(Duration::from_millis(50));
                continue;
            };
            if stream.set_read_timeout(Some(PATIENCE)).is_ok()
                && stream.set_write_timeout(Some(PATIENCE)).is_ok()
            {
                each(stream);
            }
        }
    }
}

pub fn connect(name: &str, patience: Duration) -> io::Result<UnixStream> {
    let path = folder()?.join(socket_names::file(name, "sock"));
    let started = Instant::now();
    // The instance that has just taken the lock may not have made its socket yet.
    let stream = loop {
        match UnixStream::connect(&path) {
            Ok(stream) => break stream,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) && started.elapsed() < patience =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => return Err(error),
        }
    };
    stream.set_read_timeout(Some(patience))?;
    stream.set_write_timeout(Some(patience))?;
    Ok(stream)
}

pub fn security(_name: &str) -> io::Result<String> {
    let folder = folder()?;
    let mode = fs::metadata(&folder)?.mode() & 0o777;
    Ok(format!("mode {mode:o}"))
}

pub fn remove_leftovers(name: &str) {
    let Ok(folder) = folder() else { return };
    for extension in ["sock", "lock"] {
        let _ = fs::remove_file(folder.join(socket_names::file(name, extension)));
    }
    // Fails while other files are in it, which is fine.
    let _ = fs::remove_dir(folder);
}

pub fn path_bytes(path: &Path) -> Vec<u8> {
    path.as_os_str().as_bytes().to_vec()
}

pub fn path_from_bytes(bytes: &[u8]) -> Option<PathBuf> {
    (!bytes.is_empty() && !bytes.contains(&0))
        .then(|| PathBuf::from(OsString::from_vec(bytes.to_vec())))
}
