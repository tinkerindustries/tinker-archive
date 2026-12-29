// The system has no safe interface for these. Each block says why it is sound.
#![allow(unsafe_code)]
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use super::Numbers;

/// Starts a program without waiting for it, and reaps it from a thread.
fn start(command: &mut Command) -> bool {
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else {
        return false;
    };
    let _ = std::thread::Builder::new()
        .name("reap".to_owned())
        .spawn(move || child.wait());
    true
}

fn seconds_since_1970(time: SystemTime) -> Option<i64> {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_secs()).ok(),
        Err(before) => i64::try_from(before.duration().as_secs()).ok().map(|s| -s),
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::path::{Path, PathBuf};
    use std::time::SystemTime;

    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSScreen, NSWorkspace};
    use objc2_foundation::{
        NSDate, NSDateFormatter, NSDateFormatterStyle, NSFileManager, NSLocale, NSString,
    };

    use super::{Command, Numbers, seconds_since_1970, start};

    /// There is no text size here that a program can read.
    pub fn text_scale() -> f32 {
        1.0
    }

    pub fn numbers() -> Numbers {
        let locale = NSLocale::currentLocale();
        Numbers {
            group: locale.groupingSeparator().to_string(),
            decimal: locale.decimalSeparator().to_string(),
        }
    }

    pub fn format_time(time: SystemTime) -> Option<String> {
        let date = NSDate::dateWithTimeIntervalSince1970(seconds_since_1970(time)? as f64);
        let formatter = NSDateFormatter::new();
        formatter.setDateStyle(NSDateFormatterStyle::ShortStyle);
        formatter.setTimeStyle(NSDateFormatterStyle::ShortStyle);
        Some(formatter.stringFromDate(&date).to_string())
    }

    pub fn reduce_motion() -> bool {
        NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
    }

    pub fn reveal(path: &Path) {
        start(Command::new("/usr/bin/open").arg("-R").arg(path));
    }

    pub fn open_file(path: &Path) {
        // -t: in the text editor, whatever the extension says.
        start(Command::new("/usr/bin/open").arg("-t").arg(path));
    }

    pub fn known_folders() -> Vec<(PathBuf, String)> {
        let Some(home) = std::env::home_dir() else {
            return Vec::new();
        };
        let manager = NSFileManager::defaultManager();
        ["Desktop", "Documents", "Downloads"]
            .iter()
            .map(|name| {
                let path = home.join(name);
                let shown = path.to_str().map(|text| {
                    manager
                        .displayNameAtPath(&NSString::from_str(text))
                        .to_string()
                });
                (path, shown.unwrap_or_else(|| (*name).to_owned()))
            })
            .collect()
    }

    pub fn downloads() -> Option<PathBuf> {
        std::env::home_dir().map(|home| home.join("Downloads"))
    }

    pub fn config_dir() -> Option<PathBuf> {
        std::env::home_dir().map(|home| home.join("Library/Application Support/Tinker Archive"))
    }

    pub fn temporary_folders() -> Vec<PathBuf> {
        vec![std::env::temp_dir(), PathBuf::from("/tmp")]
    }

    pub fn largest_screen_pixels() -> Option<u64> {
        let main = MainThreadMarker::new()?;
        NSScreen::screens(main)
            .iter()
            .map(|screen| {
                let size = screen.frame().size;
                let scale = screen.backingScaleFactor();
                (size.width * scale * size.height * scale) as u64
            })
            .max()
    }
}

#[cfg(target_os = "macos")]
pub use mac::*;

#[cfg(not(target_os = "macos"))]
mod linux {
    use std::ffi::CStr;
    use std::path::{Path, PathBuf};
    use std::sync::Once;
    use std::time::SystemTime;

    use super::{Command, Numbers, Stdio, seconds_since_1970, start};

    /// Takes the number and date formats from the environment. Rust's own formatting does not read them.
    fn locale() {
        static SET: Once = Once::new();
        SET.call_once(|| {
            // SAFETY: an empty name is the environment's. Called once, at the start, before any thread of ours reads
            // the locale.
            unsafe {
                libc::setlocale(libc::LC_NUMERIC, c"".as_ptr());
                libc::setlocale(libc::LC_TIME, c"".as_ptr());
            }
        });
    }

    fn text(pointer: *const libc::c_char) -> String {
        if pointer.is_null() {
            return String::new();
        }
        // SAFETY: the C library gives null-terminated strings, and this one is copied at once.
        unsafe { CStr::from_ptr(pointer) }
            .to_string_lossy()
            .into_owned()
    }

    /// There is no text size here that a program can read.
    pub fn text_scale() -> f32 {
        1.0
    }

    pub fn numbers() -> Numbers {
        locale();
        // SAFETY: localeconv never returns null, and its strings are copied before anything can change them.
        let (group, decimal) = unsafe {
            let conventions = libc::localeconv();
            (
                text((*conventions).thousands_sep),
                text((*conventions).decimal_point),
            )
        };
        Numbers {
            group,
            decimal: if decimal.is_empty() {
                ".".to_owned()
            } else {
                decimal
            },
        }
    }

    pub fn format_time(time: SystemTime) -> Option<String> {
        locale();
        // musl warns that its `time_t` will widen; converting into it is right either way.
        #[allow(deprecated)]
        let seconds = libc::time_t::try_from(seconds_since_1970(time)?).ok()?;
        // SAFETY: an all-zero tm is a valid value for localtime_r to overwrite.
        let mut parts: libc::tm = unsafe { std::mem::zeroed() };
        // SAFETY: both pointers are to locals of the right types.
        if unsafe { libc::localtime_r(&seconds, &mut parts) }.is_null() {
            return None;
        }
        // SAFETY: nl_langinfo returns a string of the C library's for a valid item.
        let clock = text(unsafe { libc::nl_langinfo(libc::T_FMT) });
        let twelve = clock.contains("%r") || clock.contains("%I") || clock.contains("%l");
        let format = if twelve { c"%x %I:%M %p" } else { c"%x %H:%M" };
        let mut buffer = [0u8; 128];
        // SAFETY: the length given is that of the buffer, the format is null-terminated and `parts` was filled above.
        let written = unsafe {
            libc::strftime(
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                format.as_ptr(),
                &parts,
            )
        };
        (written > 0).then(|| String::from_utf8_lossy(&buffer[..written]).into_owned())
    }

    /// GNOME's switch. Other desktops have none that can be read this way.
    pub fn reduce_motion() -> bool {
        Command::new("gsettings")
            .args(["get", "org.gnome.desktop.interface", "enable-animations"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .is_ok_and(|out| out.stdout.trim_ascii() == b"false")
    }

    /// A `file://` URL: every byte that could end the argument or mean something is written as `%XX`.
    fn file_url(path: &Path) -> String {
        use std::fmt::Write as _;
        use std::os::unix::ffi::OsStrExt as _;
        let mut url = "file://".to_owned();
        for &byte in path.as_os_str().as_bytes() {
            if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
                url.push(char::from(byte));
            } else {
                let _ = write!(url, "%{byte:02X}");
            }
        }
        url
    }

    pub fn reveal(path: &Path) {
        let path = path.to_owned();
        let _ = std::thread::Builder::new()
            .name("reveal".to_owned())
            .spawn(move || {
                // The file manager's own interface selects the item. Without one, its folder is opened.
                let shown = Command::new("dbus-send")
                    .args([
                        "--session",
                        "--print-reply",
                        "--dest=org.freedesktop.FileManager1",
                        "/org/freedesktop/FileManager1",
                        "org.freedesktop.FileManager1.ShowItems",
                    ])
                    .arg(format!("array:string:{}", file_url(&path)))
                    .arg("string:")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|status| status.success());
                if !shown && let Some(folder) = path.parent() {
                    start(Command::new("xdg-open").arg(folder));
                }
            });
    }

    pub fn open_file(path: &Path) {
        start(Command::new("xdg-open").arg(path));
    }

    /// A folder from `user-dirs.dirs`, which names the translated ones.
    fn user_dir(key: &str, fallback: &str) -> Option<PathBuf> {
        let home = std::env::home_dir()?;
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        let listed = std::fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default();
        let named = listed.lines().find_map(|line| {
            let value = line.trim().strip_prefix(key)?.strip_prefix('=')?;
            let value = value.trim().trim_matches('"');
            match value.strip_prefix("$HOME/") {
                Some(rest) if !rest.is_empty() => Some(home.join(rest)),
                _ => Some(PathBuf::from(value)).filter(|p| p.is_absolute() && *p != home),
            }
        });
        Some(named.unwrap_or_else(|| home.join(fallback)))
    }

    pub fn known_folders() -> Vec<(PathBuf, String)> {
        [
            ("XDG_DESKTOP_DIR", "Desktop"),
            ("XDG_DOCUMENTS_DIR", "Documents"),
            ("XDG_DOWNLOAD_DIR", "Downloads"),
        ]
        .iter()
        .filter_map(|(key, fallback)| {
            let path = user_dir(key, fallback)?;
            let name = path.file_name()?.to_string_lossy().into_owned();
            Some((path, name))
        })
        .collect()
    }

    pub fn downloads() -> Option<PathBuf> {
        user_dir("XDG_DOWNLOAD_DIR", "Downloads")
    }

    pub fn config_dir() -> Option<PathBuf> {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::home_dir().map(|home| home.join(".config")))
            .map(|base| base.join("tinker-archive"))
    }

    pub fn temporary_folders() -> Vec<PathBuf> {
        vec![std::env::temp_dir(), PathBuf::from("/tmp")]
    }

    pub fn largest_screen_pixels() -> Option<u64> {
        None
    }
}

#[cfg(not(target_os = "macos"))]
pub use linux::*;
