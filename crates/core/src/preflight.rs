//! What a front end can ask before it starts: what is already in the way, and
//! whether the destination will do. Nothing here changes what is there.

use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::entry::{Entry, EntryKind};
use crate::sink::{SinkOptions, free_space};

/// What is already where an archive's entries would go.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Clashes {
    /// Files and links that are there where a file or link would be written.
    pub existing: u64,
    /// Places an entry cannot go whatever the user answers: a folder where a
    /// file would go, or a file or link where a folder is needed.
    pub blocked: u64,
    /// The first of those counted in `existing`, under the destination.
    pub first: Option<PathBuf>,
}

/// What is at a folder an entry needs.
#[derive(Clone, Copy)]
enum Folder {
    There,
    Missing,
    Blocked,
}

/// Compares where `entries` would go under `destination` with what is there.
/// Give it the selected entries of a complete listing.
///
/// Only names and file types are read. It takes as long as looking up each
/// entry, so call it on a worker thread.
pub fn clashes<'a>(
    destination: &Path,
    entries: impl IntoIterator<Item = &'a Entry>,
    options: &SinkOptions,
) -> Clashes {
    let mut found = Clashes::default();
    let mut folders: HashMap<PathBuf, Folder> = HashMap::new();
    let mut counted: HashSet<PathBuf> = HashSet::new();
    let root = match fs::metadata(destination) {
        Ok(metadata) if metadata.is_dir() => Folder::There,
        Ok(_) => Folder::Blocked,
        Err(_) => Folder::Missing,
    };
    for entry in entries {
        let Some(target) = options.target_of(entry) else {
            continue;
        };
        let is_folder = entry.kind == EntryKind::Directory;
        let mut state = root;
        let mut path = PathBuf::new();
        let mut components = target.components().peekable();
        while let Some(component) = components.next() {
            path.push(component);
            let is_last = components.peek().is_none();
            if matches!(state, Folder::Blocked) {
                if counted.insert(target.clone()) {
                    found.blocked += 1;
                }
                break;
            }
            if matches!(state, Folder::Missing) {
                break;
            }
            if is_last && !is_folder {
                match fs::symlink_metadata(destination.join(&path)) {
                    Ok(metadata) if metadata.is_dir() => {
                        if counted.insert(path.clone()) {
                            found.blocked += 1;
                        }
                    }
                    Ok(_) => {
                        if counted.insert(path.clone()) {
                            found.existing += 1;
                            found.first.get_or_insert_with(|| destination.join(&path));
                        }
                    }
                    Err(_) => {}
                }
                break;
            }
            state = *folders.entry(path.clone()).or_insert_with(|| {
                match fs::symlink_metadata(destination.join(&path)) {
                    Ok(metadata) if metadata.is_dir() => Folder::There,
                    Ok(_) => Folder::Blocked,
                    Err(_) => Folder::Missing,
                }
            });
            if is_last && matches!(state, Folder::Blocked) && counted.insert(path.clone()) {
                found.blocked += 1;
            }
        }
    }
    found
}

/// What is known about a folder to extract into.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DestinationInfo {
    /// Whether something can be written there now. A folder that does not exist
    /// is writable if it could be made.
    pub writable: bool,
    /// Bytes this user can still write on its file system, if the system says.
    pub free: Option<u64>,
    /// A name for the disk it is on, such as `Data (D:)`, `Macintosh HD` or the
    /// folder a Linux file system is mounted on.
    pub volume: Option<String>,
    /// The same for two folders on one file system. It means nothing else, and
    /// is not the same from one start of the computer to the next.
    pub file_system: Option<u64>,
}

/// Looks at a folder to extract into. It makes and removes an empty file to see
/// whether it can be written to, and may wait on a slow or absent disk.
pub fn check_destination(folder: &Path) -> DestinationInfo {
    let Ok(folder) = std::path::absolute(folder) else {
        return DestinationInfo::default();
    };
    let Some(existing) = folder.ancestors().find(|path| path.exists()) else {
        return DestinationInfo::default();
    };
    if !existing.is_dir() {
        return DestinationInfo::default();
    }
    let (volume, file_system) = volume_of(existing);
    DestinationInfo {
        writable: probe(existing).is_ok(),
        free: free_space(existing),
        volume,
        file_system,
    }
}

/// Makes a file in `folder` that is gone again at once.
fn probe(folder: &Path) -> io::Result<()> {
    static PROBES: AtomicU64 = AtomicU64::new(0);
    let number = PROBES.fetch_add(1, Ordering::Relaxed);
    let path = folder.join(format!(".tka-probe-{}-{number}.tmp", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const DELETE_ON_CLOSE: u32 = 0x0400_0000;
        options.custom_flags(DELETE_ON_CLOSE);
    }
    let file = options.open(&path)?;
    drop(file);
    #[cfg(not(windows))]
    fs::remove_file(&path)?;
    Ok(())
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn volume_of(folder: &Path) -> (Option<String>, Option<u64>) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{GetVolumeInformationW, GetVolumePathNameW};

    let name: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    let mut root = vec![0u16; 1024];
    // SAFETY: `name` ends in NUL and `root` is as long as it is said to be. The
    // standard library has nothing about volumes.
    let done = unsafe { GetVolumePathNameW(name.as_ptr(), root.as_mut_ptr(), root.len() as u32) };
    if done == 0 {
        return (None, None);
    }
    let mut label = [0u16; 261];
    let mut serial = 0u32;
    // SAFETY: `root` now holds a NUL-terminated path, `label` is as long as it
    // is said to be, `serial` is a valid place for the answer, and what is not
    // asked for may be null.
    let labelled = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            label.as_mut_ptr(),
            label.len() as u32,
            &mut serial,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
        )
    };
    let text = |wide: &[u16]| {
        let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
        String::from_utf16_lossy(&wide[..end])
    };
    let root = text(&root);
    let root = root.trim_end_matches('\\');
    let label = if labelled != 0 {
        text(&label)
    } else {
        String::new()
    };
    let name = if label.is_empty() {
        root.to_owned()
    } else {
        format!("{label} ({root})")
    };
    (Some(name), (labelled != 0).then_some(u64::from(serial)))
}

#[cfg(unix)]
fn volume_of(folder: &Path) -> (Option<String>, Option<u64>) {
    use std::os::unix::fs::MetadataExt;

    let device = fs::metadata(folder).ok().map(|metadata| metadata.dev());
    (volume_name(folder), device)
}

/// External and network disks are mounted in `/Volumes` under their names. The
/// startup disk has a link there that leads to `/`.
#[cfg(target_os = "macos")]
fn volume_name(folder: &Path) -> Option<String> {
    let real = fs::canonicalize(folder).ok()?;
    let name = match real.strip_prefix("/Volumes") {
        Ok(rest) => rest.components().next()?.as_os_str().to_owned(),
        Err(_) => fs::read_dir("/Volumes")
            .ok()?
            .flatten()
            .find(|entry| fs::read_link(entry.path()).is_ok_and(|to| to == Path::new("/")))?
            .file_name(),
    };
    Some(name.to_string_lossy().into_owned())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn volume_name(folder: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;

    let real = fs::canonicalize(folder).ok()?;
    let device = fs::metadata(&real).ok()?.dev();
    let mount = real
        .ancestors()
        .take_while(|path| fs::metadata(path).is_ok_and(|m| m.dev() == device))
        .last()?;
    let name = mount.file_name().unwrap_or(mount.as_os_str());
    Some(name.to_string_lossy().into_owned())
}

#[cfg(not(any(windows, unix)))]
fn volume_of(_: &Path) -> (Option<String>, Option<u64>) {
    (None, None)
}
