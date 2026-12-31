//! The contrast theme, and hearing of a change to it or to the text size.

use std::cell::Cell;
use std::ptr;

use windows_sys::Win32::Foundation::{
    HANDLE, HWND, LPARAM, LRESULT, WAIT_FAILED, WAIT_OBJECT_0, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_HOTLIGHT, COLOR_WINDOW,
    COLOR_WINDOWTEXT, GetSysColor,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_NOTIFY, REG_NOTIFY_CHANGE_LAST_SET, REG_NOTIFY_CHANGE_NAME,
    RegCloseKey, RegNotifyChangeKeyValue, RegOpenKeyExW,
};
use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE};
use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, MSG, MsgWaitForMultipleObjects, PM_REMOVE,
    PeekMessageW, QS_ALLINPUT, RegisterClassW, SPI_GETHIGHCONTRAST, SystemParametersInfoW,
    WM_SETTINGCHANGE, WM_SYSCOLORCHANGE, WM_THEMECHANGED, WNDCLASSW,
};

use super::{ACCESSIBILITY, wide};
use crate::look::Contrast;

pub fn contrast() -> Option<Contrast> {
    let mut info = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        dwFlags: 0,
        lpszDefaultScheme: ptr::null_mut(),
    };
    // SAFETY: `info` is as large as it says. The name it comes back with is the system's, and is not read.
    let read = unsafe {
        SystemParametersInfoW(SPI_GETHIGHCONTRAST, info.cbSize, (&raw mut info).cast(), 0)
    };
    if read == 0 || info.dwFlags & HCF_HIGHCONTRASTON == 0 {
        return None;
    }
    let color = |index| {
        // SAFETY: it takes any index and only returns a number, 0x00BBGGRR.
        let [_, blue, green, red] = unsafe { GetSysColor(index) }.to_be_bytes();
        u32::from_be_bytes([0, red, green, blue])
    };
    Some(Contrast {
        window: color(COLOR_WINDOW),
        text: color(COLOR_WINDOWTEXT),
        selected: color(COLOR_HIGHLIGHT),
        on_selected: color(COLOR_HIGHLIGHTTEXT),
        disabled: color(COLOR_GRAYTEXT),
        link: color(COLOR_HOTLIGHT),
    })
}

thread_local! {
    /// A message that something changed has come to the window below.
    static HEARD: Cell<bool> = const { Cell::new(false) };
}

unsafe extern "system" fn hear(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if matches!(
        message,
        WM_SETTINGCHANGE | WM_SYSCOLORCHANGE | WM_THEMECHANGED
    ) {
        HEARD.set(true);
    }
    // SAFETY: everything is passed on as it came.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// Calls `changed`, on a thread of its own, when the system's colours, theme or text size may have changed.
pub fn watch(changed: impl Fn() + Send + 'static) {
    let _ = std::thread::Builder::new()
        .name("look".to_owned())
        .spawn(move || listen(&changed));
}

/// The colours are told to every top-level window, so this makes one that is never shown. The text size is only
/// written to the registry.
fn listen(changed: &dyn Fn()) {
    let class = wide("TinkerArchiveLook");
    let mut key: HKEY = ptr::null_mut();
    // SAFETY: the class name is null-terminated and outlives both calls, `hear` has the signature that is asked for,
    // and what is not needed may be null. An unnamed event that resets itself is made and lives as long as the program.
    let event = unsafe {
        let program = GetModuleHandleW(ptr::null());
        let description = WNDCLASSW {
            lpfnWndProc: Some(hear),
            hInstance: program,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassW(&description);
        CreateWindowExW(
            0,
            class.as_ptr(),
            ptr::null(),
            0,
            0,
            0,
            0,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            program,
            ptr::null(),
        );
        CreateEventW(ptr::null(), 0, 0, ptr::null())
    };
    if event.is_null() {
        return;
    }
    let mut armed = false;
    loop {
        if !armed {
            armed = arm(&mut key, event);
        }
        // SAFETY: one handle, which is never closed.
        let woken = unsafe { MsgWaitForMultipleObjects(1, &event, 0, INFINITE, QS_ALLINPUT) };
        if woken == WAIT_FAILED {
            return;
        }
        if woken == WAIT_OBJECT_0 {
            // It is told once for each time it is asked. Asking again before the new value is read leaves no gap.
            armed = arm(&mut key, event);
            HEARD.set(true);
        }
        // SAFETY: `message` is written before it is read, and zero is a value for every field. This also delivers what
        // was sent and not posted, which is how a change is told.
        unsafe {
            let mut message: MSG = std::mem::zeroed();
            while PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&message);
            }
        }
        if HEARD.replace(false) {
            changed();
        }
    }
}

/// Where Windows makes the key for the text size, with the first setting that is put in it.
const PARENT: &str = r"Software\Microsoft";

/// Asks for `event` to be set at the next change of the text size, or when its key is made if there is none yet.
/// `key` is what was asked about before, or null.
fn arm(key: &mut HKEY, event: HANDLE) -> bool {
    [
        (ACCESSIBILITY, REG_NOTIFY_CHANGE_LAST_SET),
        (PARENT, REG_NOTIFY_CHANGE_NAME),
    ]
    .into_iter()
    .any(|(name, change)| {
        let name = wide(name);
        // SAFETY: the name is null-terminated, `key` holds either null or a key that is open and closed only here, and
        // `event` is never closed.
        unsafe {
            if !key.is_null() {
                RegCloseKey(*key);
                *key = ptr::null_mut();
            }
            if RegOpenKeyExW(HKEY_CURRENT_USER, name.as_ptr(), 0, KEY_NOTIFY, key) != 0 {
                *key = ptr::null_mut();
                return false;
            }
            RegNotifyChangeKeyValue(*key, 0, change, event, 1) == 0
        }
    })
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, SendMessageW};

    use super::*;

    #[test]
    fn a_change_of_theme_is_heard() {
        let (told, changes) = channel();
        watch(move || {
            let _ = told.send(());
        });
        let class = wide("TinkerArchiveLook");
        let heard = (0..100).any(|_| {
            // SAFETY: the class name is null-terminated, and a message to no window does nothing. Windows sends this
            // one to every window, with nothing in it.
            unsafe {
                let window = FindWindowW(class.as_ptr(), ptr::null());
                SendMessageW(window, WM_THEMECHANGED, 0, 0);
            }
            changes.recv_timeout(Duration::from_millis(100)).is_ok()
        });
        assert!(heard);
    }
}
