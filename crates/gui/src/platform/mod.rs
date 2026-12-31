//! What differs between systems: how numbers, dates and folders are named, and how a file is shown.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::look::Contrast;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use self::windows as system;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use self::unix as system;

/// The system's separators, for whole numbers and sizes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Numbers {
    /// Between thousands. May be empty.
    pub group: String,
    pub decimal: String,
}

impl Default for Numbers {
    fn default() -> Self {
        Self {
            group: ",".to_owned(),
            decimal: ".".to_owned(),
        }
    }
}

/// Read once, when the app starts.
pub fn numbers() -> Numbers {
    system::numbers()
}

/// How much larger the system wants text, from 1 to 2.25. Only Windows has a setting that a program can read.
pub fn text_scale() -> f32 {
    #[cfg(windows)]
    return system::text_scale();
    #[cfg(not(windows))]
    1.0
}

/// The contrast theme, if one is on. Only Windows has them.
pub fn contrast() -> Option<Contrast> {
    #[cfg(windows)]
    return system::contrast();
    #[cfg(not(windows))]
    None
}

/// Calls `changed`, on another thread, when either of those may have changed.
pub fn watch_look(changed: impl Fn() + Send + 'static) {
    #[cfg(windows)]
    system::watch_look(changed);
    #[cfg(not(windows))]
    drop(changed);
}

/// The system's short date and time, or nothing.
pub fn format_time(time: SystemTime) -> String {
    system::format_time(time).unwrap_or_default()
}

/// Whether the system asks for less motion. May take a moment: call it off the UI thread.
pub fn reduce_motion() -> bool {
    system::reduce_motion()
}

/// Opens the file manager with `path` selected. Returns at once.
pub fn reveal(path: &Path) {
    system::reveal(path);
}

/// Opens a file of ours with whatever the system uses for it. Never call this with a file from an archive.
pub fn open_file(path: &Path) {
    system::open_file(path);
}

/// The folders that are shown by name alone, with the name the system uses.
pub fn known_folders() -> Vec<(PathBuf, String)> {
    system::known_folders()
}

pub fn downloads() -> Option<PathBuf> {
    system::downloads()
}

pub fn home() -> Option<PathBuf> {
    std::env::home_dir()
}

/// Where the settings file and the licence notices are kept.
pub fn config_dir() -> Option<PathBuf> {
    system::config_dir()
}

/// Whether files here were probably "opened" by a browser or a mail app, so that extracting beside them would lose
/// them. Reads the disk.
pub fn in_temporary_folder(path: &Path) -> bool {
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
    let path = canonical(path);
    system::temporary_folders()
        .iter()
        .any(|temp| path.starts_with(canonical(temp)))
}

/// Physical pixels of the largest screen. Only macOS needs it, to choose the renderer.
pub fn largest_screen_pixels() -> Option<u64> {
    system::largest_screen_pixels()
}

/// Whether files can be dropped on a window: not on Wayland if the compositor has no drag and drop.
pub fn can_drop() -> bool {
    #[cfg(all(unix, not(target_os = "macos")))]
    return crate::dnd::can_drop();
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    true
}
