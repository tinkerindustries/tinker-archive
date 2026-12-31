// The system has no safe interface for these. Each block says why it is sound.
#![allow(unsafe_code)]
use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::{SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::Globalization::{
    DATE_SHORTDATE, GetDateFormatEx, GetLocaleInfoEx, GetTimeFormatEx, LOCALE_SDECIMAL,
    LOCALE_STHOUSAND, TIME_NOSECONDS,
};
use windows_sys::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, ILFree, SHFILEINFOW,
    SHGFI_DISPLAYNAME, SHGetFileInfoW, SHGetKnownFolderPath, SHOpenFolderAndSelectItems,
    SHParseDisplayName, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SW_SHOWNORMAL, SystemParametersInfoW,
};
use windows_sys::core::GUID;

use super::Numbers;

mod look;
pub use look::{contrast, watch as watch_look};

/// Where the settings of Accessibility are, for this user.
const ACCESSIBILITY: &str = "Software\\Microsoft\\Accessibility";

/// A null-terminated UTF-16 copy.
fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

fn from_wide(buffer: &[u16]) -> OsString {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    OsString::from_wide(&buffer[..end])
}

/// The text size of Settings, Accessibility. 1.0 when it has never been changed.
pub fn text_scale() -> f32 {
    let key = wide(ACCESSIBILITY);
    let value = wide("TextScaleFactor");
    let mut percent = 100u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: both names end in a null, `percent` is as large as `size` says, and only a DWORD is accepted.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            ptr::null_mut(),
            (&raw mut percent).cast(),
            &mut size,
        )
    };
    let percent = if read == 0 {
        percent.clamp(100, 225)
    } else {
        100
    };
    percent as f32 / 100.0
}

pub fn numbers() -> Numbers {
    let read = |kind: u32| {
        let mut buffer = [0u16; 16];
        // SAFETY: a null locale name is the user's default, and the length given is that of the buffer.
        let written =
            unsafe { GetLocaleInfoEx(ptr::null(), kind, buffer.as_mut_ptr(), buffer.len() as i32) };
        (written > 0).then(|| from_wide(&buffer).to_string_lossy().into_owned())
    };
    let fallback = Numbers::default();
    Numbers {
        group: read(LOCALE_STHOUSAND).unwrap_or(fallback.group),
        decimal: read(LOCALE_SDECIMAL).unwrap_or(fallback.decimal),
    }
}

pub fn format_time(time: SystemTime) -> Option<String> {
    // FILETIME counts 100ns from 1601.
    const EPOCH: u64 = 11_644_473_600;
    let since = match time.duration_since(UNIX_EPOCH) {
        Ok(after) => after.as_secs().checked_add(EPOCH)?,
        Err(before) => EPOCH.checked_sub(before.duration().as_secs())?,
    };
    let ticks = since.checked_mul(10_000_000)?;
    let file_time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let empty = SYSTEMTIME {
        wYear: 0,
        wMonth: 0,
        wDayOfWeek: 0,
        wDay: 0,
        wHour: 0,
        wMinute: 0,
        wSecond: 0,
        wMilliseconds: 0,
    };
    let (mut utc, mut local) = (empty, empty);
    // SAFETY: both pointers are to locals of the right types, and a null zone is the system's own.
    let converted = unsafe {
        FileTimeToSystemTime(&file_time, &mut utc) != 0
            && SystemTimeToTzSpecificLocalTime(ptr::null(), &utc, &mut local) != 0
    };
    if !converted {
        return None;
    }
    let mut date = [0u16; 64];
    let mut clock = [0u16; 64];
    // SAFETY: the lengths given are those of the buffers, and null names and formats mean the user's own.
    let written = unsafe {
        GetDateFormatEx(
            ptr::null(),
            DATE_SHORTDATE,
            &local,
            ptr::null(),
            date.as_mut_ptr(),
            date.len() as i32,
            ptr::null(),
        ) > 0
            && GetTimeFormatEx(
                ptr::null(),
                TIME_NOSECONDS,
                &local,
                ptr::null(),
                clock.as_mut_ptr(),
                clock.len() as i32,
            ) > 0
    };
    written.then(|| {
        format!(
            "{} {}",
            from_wide(&date).to_string_lossy(),
            from_wide(&clock).to_string_lossy()
        )
    })
}

pub fn reduce_motion() -> bool {
    let mut animates: i32 = 1;
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL to the pointer.
    let read = unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut animates).cast(), 0)
    };
    read != 0 && animates == 0
}

/// Runs `work` on a new thread with COM, which the shell calls need and may take a while.
fn shell_thread(work: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new()
        .name("shell".to_owned())
        .spawn(move || {
            // SAFETY: a new thread, so no other apartment has been chosen for it. COINIT_APARTMENTTHREADED is 2.
            let initialised = unsafe { CoInitializeEx(ptr::null(), 2) } >= 0;
            work();
            if initialised {
                // SAFETY: paired with the call above, on the same thread.
                unsafe { CoUninitialize() };
            }
        });
}

pub fn reveal(path: &Path) {
    let path = wide(path);
    shell_thread(move || {
        let mut item = ptr::null_mut();
        // SAFETY: the path is null-terminated and `item` receives an ID list that is freed below. With no child
        // items given, the shell opens the parent of the item and selects it.
        unsafe {
            if SHParseDisplayName(
                path.as_ptr(),
                ptr::null_mut(),
                &mut item,
                0,
                ptr::null_mut(),
            ) >= 0
            {
                SHOpenFolderAndSelectItems(item, 0, ptr::null(), 0);
                ILFree(item);
            }
        }
    });
}

pub fn open_file(path: &Path) {
    let path = wide(path);
    shell_thread(move || {
        let verb = wide("open");
        // SAFETY: both strings are null-terminated and outlive the call.
        unsafe {
            ShellExecuteW(
                ptr::null_mut(),
                verb.as_ptr(),
                path.as_ptr(),
                ptr::null(),
                ptr::null(),
                SW_SHOWNORMAL,
            );
        }
    });
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    let mut path = ptr::null_mut();
    // SAFETY: `path` receives a null-terminated string that is freed below, whether or not the call succeeded.
    unsafe {
        let found = SHGetKnownFolderPath(id, 0, ptr::null_mut(), &mut path) >= 0;
        let folder = (found && !path.is_null()).then(|| {
            let mut length = 0;
            while *path.add(length) != 0 {
                length += 1;
            }
            PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(
                path, length,
            )))
        });
        CoTaskMemFree(path.cast());
        folder
    }
}

/// The name Explorer shows, which is translated on a system in another language.
fn display_name(path: &Path) -> Option<String> {
    let path = wide(path);
    let mut info = SHFILEINFOW {
        hIcon: ptr::null_mut(),
        iIcon: 0,
        dwAttributes: 0,
        szDisplayName: [0; 260],
        szTypeName: [0; 80],
    };
    // SAFETY: the path is null-terminated and the size given is that of `info`.
    let found = unsafe {
        SHGetFileInfoW(
            path.as_ptr(),
            0,
            &mut info,
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_DISPLAYNAME,
        )
    };
    (found != 0).then(|| {
        from_wide(&info.szDisplayName)
            .to_string_lossy()
            .into_owned()
    })
}

pub fn known_folders() -> Vec<(PathBuf, String)> {
    [FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads]
        .iter()
        .filter_map(known_folder)
        .filter_map(|path| {
            let name = display_name(&path)
                .or_else(|| path.file_name().map(|n| n.to_string_lossy().into_owned()))?;
            Some((path, name))
        })
        .collect()
}

pub fn downloads() -> Option<PathBuf> {
    known_folder(&FOLDERID_Downloads)
}

pub fn config_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|base| PathBuf::from(base).join("Tinker Archive"))
}

pub fn temporary_folders() -> Vec<PathBuf> {
    vec![std::env::temp_dir()]
}

pub fn largest_screen_pixels() -> Option<u64> {
    None
}
