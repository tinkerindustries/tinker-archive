//! The little of the registry that the entries need, all under `HKEY_CURRENT_USER`.

// The system has no safe interface for these. Each block says why it is sound.
#![allow(unsafe_code)]

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::ptr;

use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, WIN32_ERROR,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE,
    REG_OPTION_NON_VOLATILE, REG_VALUE_TYPE, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW,
    RegDeleteKeyW, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegQueryInfoKeyW,
    RegQueryValueExW, RegSetValueExW,
};
pub(super) use windows_sys::Win32::System::Registry::{REG_EXPAND_SZ, REG_SZ};

/// The most a value is read to. The longest `Path` Windows takes is far shorter.
const LARGEST: u32 = 1 << 20;

/// A null-terminated UTF-16 copy.
pub(super) fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

fn check(status: WIN32_ERROR) -> io::Result<()> {
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status.cast_signed()))
    }
}

/// A text value as it is kept: its UTF-16 without the final null, and whether variables in it are to be expanded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Text {
    pub units: Vec<u16>,
    pub kind: REG_VALUE_TYPE,
}

impl Text {
    pub fn new(text: &OsStr, kind: REG_VALUE_TYPE) -> Self {
        Self {
            units: text.encode_wide().collect(),
            kind,
        }
    }

    pub fn to_os_string(&self) -> OsString {
        OsString::from_wide(&self.units)
    }
}

/// An open key.
pub(super) struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: opened by this type, and closed only here.
        unsafe { RegCloseKey(self.0) };
    }
}

impl Key {
    /// `None` if there is no such key.
    pub fn open(path: &str) -> io::Result<Option<Self>> {
        let path = wide(path);
        let mut key = ptr::null_mut();
        // SAFETY: the path is null-terminated, and `key` receives a handle only on success.
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                path.as_ptr(),
                0,
                KEY_QUERY_VALUE | KEY_SET_VALUE,
                &mut key,
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        check(status)?;
        Ok(Some(Self(key)))
    }

    /// Opens the key, making it and those above it if they are not there.
    pub fn create(path: &str) -> io::Result<Self> {
        let path = wide(path);
        let mut key = ptr::null_mut();
        // SAFETY: the path is null-terminated, and `key` receives a handle only on success.
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                path.as_ptr(),
                0,
                ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_QUERY_VALUE | KEY_SET_VALUE,
                ptr::null(),
                &mut key,
                ptr::null_mut(),
            )
        };
        check(status)?;
        Ok(Self(key))
    }

    /// A text value, unexpanded. `None` if it is not there; an error if it is there and is not text.
    pub fn text(&self, name: &str) -> io::Result<Option<Text>> {
        let name = wide(name);
        let mut size = 0u32;
        let mut kind = 0;
        // Again if the value grew between asking how large it is and reading it.
        for _ in 0..4 {
            // SAFETY: with no buffer, only the size and the type are written.
            let status = unsafe {
                RegQueryValueExW(
                    self.0,
                    name.as_ptr(),
                    ptr::null(),
                    &mut kind,
                    ptr::null_mut(),
                    &mut size,
                )
            };
            if status == ERROR_FILE_NOT_FOUND {
                return Ok(None);
            }
            check(status)?;
            if size > LARGEST {
                return Err(io::Error::other("the registry value is too large"));
            }
            let mut units = vec![0u16; (size as usize).div_ceil(2)];
            // SAFETY: the buffer holds at least `size` bytes, which is what the call is told.
            let status = unsafe {
                RegQueryValueExW(
                    self.0,
                    name.as_ptr(),
                    ptr::null(),
                    &mut kind,
                    units.as_mut_ptr().cast(),
                    &mut size,
                )
            };
            if status == ERROR_MORE_DATA {
                continue;
            }
            check(status)?;
            if kind != REG_SZ && kind != REG_EXPAND_SZ {
                return Err(io::Error::other("the registry value is not text"));
            }
            units.truncate(size as usize / 2);
            while units.last() == Some(&0) {
                units.pop();
            }
            return Ok(Some(Text { units, kind }));
        }
        Err(io::Error::other("the registry value kept changing"))
    }

    pub fn set_text(&self, name: &str, value: &Text) -> io::Result<()> {
        let name = wide(name);
        let units: Vec<u16> = value.units.iter().copied().chain([0]).collect();
        let bytes = u32::try_from(units.len() * 2)
            .map_err(|_| io::Error::other("the registry value is too large"))?;
        // SAFETY: the data is `bytes` long, and the name is null-terminated.
        let status = unsafe {
            RegSetValueExW(
                self.0,
                name.as_ptr(),
                0,
                value.kind,
                units.as_ptr().cast(),
                bytes,
            )
        };
        check(status)
    }

    /// `false` if there was no such value.
    pub fn delete_value(&self, name: &str) -> io::Result<bool> {
        let name = wide(name);
        // SAFETY: the name is null-terminated.
        let status = unsafe { RegDeleteValueW(self.0, name.as_ptr()) };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        check(status)?;
        Ok(true)
    }

    /// No values, the default one included, and no keys.
    pub fn is_empty(&self) -> io::Result<bool> {
        let (mut keys, mut values) = (0, 0);
        // SAFETY: only the two counts are asked for.
        let status = unsafe {
            RegQueryInfoKeyW(
                self.0,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
                &mut keys,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut values,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        check(status)?;
        Ok(keys == 0 && values == 0)
    }
}

/// Removes a key without keys under it. Its values would go with it: the caller has seen that there are none.
pub(super) fn delete_empty_key(path: &str) -> io::Result<()> {
    let path = wide(path);
    // SAFETY: the path is null-terminated.
    let status = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, path.as_ptr()) };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    check(status)
}

/// The build of Windows, which tells 11 from 10. It is only read.
pub(super) fn windows_build() -> Option<u32> {
    let key = wide("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
    let value = wide("CurrentBuildNumber");
    let mut buffer = [0u16; 16];
    let mut size = size_of_val(&buffer) as u32;
    // SAFETY: the names are null-terminated and `size` is that of the buffer. Only text is accepted, and it is
    // terminated by the call.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    check(status).ok()?;
    let end = buffer.iter().position(|&c| c == 0)?;
    String::from_utf16(&buffer[..end]).ok()?.parse().ok()
}

/// What only the tests do: look at a whole tree and take it away. Both refuse anything but a test's own key.
#[cfg(test)]
pub(super) mod testing {
    use windows_sys::Win32::System::Registry::{
        KEY_READ, RegDeleteTreeW, RegEnumKeyExW, RegEnumValueW,
    };

    use super::*;

    pub const PREFIX: &str = "Software\\TinkerArchive-Test-";

    fn guard(path: &str) {
        assert!(path.starts_with(PREFIX), "not a test's key: {path}");
    }

    pub fn delete_tree(path: &str) {
        guard(path);
        let whole = wide(path);
        // SAFETY: the path is null-terminated.
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, whole.as_ptr()) };
        // The key above holds one key for each test of this run, and goes with the last.
        if let Some((above, _)) = path.rsplit_once('\\')
            && above.starts_with(PREFIX)
        {
            let above = wide(above);
            // SAFETY: the path is null-terminated. A key with keys under it stays.
            unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, above.as_ptr()) };
        }
    }

    /// Every key and value under `path`, one line each, sorted. Paths are relative to it.
    pub fn dump(path: &str) -> Vec<String> {
        guard(path);
        let mut lines = Vec::new();
        walk(path, "", &mut lines);
        lines.sort();
        lines
    }

    fn walk(root: &str, relative: &str, lines: &mut Vec<String>) {
        let full = match relative {
            "" => root.to_owned(),
            _ => format!("{root}\\{relative}"),
        };
        let whole = wide(&full);
        let mut handle = ptr::null_mut();
        // SAFETY: the path is null-terminated, and `handle` receives a handle only on success.
        let status =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, whole.as_ptr(), 0, KEY_READ, &mut handle) };
        if status != ERROR_SUCCESS {
            return;
        }
        let key = Key(handle);
        for index in 0.. {
            let mut name = [0u16; 512];
            let mut length = name.len() as u32;
            let mut kind = 0;
            let mut data = [0u8; 4096];
            let mut size = data.len() as u32;
            // SAFETY: the lengths given are those of the buffers.
            let status = unsafe {
                RegEnumValueW(
                    key.0,
                    index,
                    name.as_mut_ptr(),
                    &mut length,
                    ptr::null(),
                    &mut kind,
                    data.as_mut_ptr(),
                    &mut size,
                )
            };
            if status != ERROR_SUCCESS {
                break;
            }
            let name = String::from_utf16_lossy(&name[..length as usize]);
            let bytes = &data[..size as usize];
            let text = || {
                let units: Vec<u16> = bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| u16::from_le_bytes(*pair))
                    .collect();
                String::from_utf16_lossy(&units)
                    .trim_end_matches('\0')
                    .to_owned()
            };
            let value = match kind {
                REG_SZ => text(),
                REG_EXPAND_SZ => format!("expand:{}", text()),
                other => format!("type {other}: {bytes:?}"),
            };
            lines.push(format!("{relative} [{name}] {value}"));
        }
        for index in 0.. {
            let mut name = [0u16; 256];
            let mut length = name.len() as u32;
            // SAFETY: the length given is that of the buffer, and nothing else is asked for.
            let status = unsafe {
                RegEnumKeyExW(
                    key.0,
                    index,
                    name.as_mut_ptr(),
                    &mut length,
                    ptr::null(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            if status != ERROR_SUCCESS {
                break;
            }
            let name = String::from_utf16_lossy(&name[..length as usize]);
            let child = match relative {
                "" => name,
                _ => format!("{relative}\\{name}"),
            };
            lines.push(format!("{child}\\"));
            walk(root, &child, lines);
        }
    }

    impl Key {
        /// A value of any type, as the tests need to make one.
        pub fn set_raw(&self, name: &str, kind: REG_VALUE_TYPE, data: &[u8]) -> io::Result<()> {
            let name = wide(name);
            // SAFETY: the data is as long as it is said to be, and the name is null-terminated.
            let status = unsafe {
                RegSetValueExW(
                    self.0,
                    name.as_ptr(),
                    0,
                    kind,
                    data.as_ptr(),
                    data.len() as u32,
                )
            };
            check(status)
        }
    }
}
