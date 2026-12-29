//! A named pipe that only this user can open.
//!
//! Its name carries the user's SID, the Windows session (a window must appear on the desktop the user is looking at)
//! and whether the process is elevated. The access list keeps other users out, and the name keeps instances apart.
//! Neither keeps an ordinary program of the same user from an elevated instance, which would have it write files with
//! rights the program lacks: that takes a mandatory label on the elevated instance's pipe.

// The pipe and who may open it are the Windows API's to say.
#![allow(unsafe_code)]

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE,
    INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW,
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
    SE_KERNEL_OBJECT,
};
use windows_sys::Win32::Security::{
    DACL_SECURITY_INFORMATION, GetTokenInformation, LABEL_SECURITY_INFORMATION,
    OBJECT_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    SECURITY_ATTRIBUTES, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER, TokenElevation, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeServerProcessId, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    WaitNamedPipeW,
};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, OpenProcessToken,
};
use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

/// The other end may learn who we are but may not act as us.
const IDENTIFICATION_ONLY: u32 = 0x0001_0000;

struct Identity {
    sid: String,
    session: u32,
    elevated: bool,
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn checked(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn code(error: u32) -> Option<i32> {
    Some(error.cast_signed())
}

/// A string that Windows allocated, which is freed.
///
/// # Safety
/// `text` is a terminated string from a call that allocates with `LocalAlloc`.
unsafe fn take_string(text: *mut u16) -> String {
    let mut len = 0;
    // SAFETY: the string is terminated, so every step up to the terminator is inside it.
    while unsafe { *text.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: `len` units were just read.
    let owned = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) });
    // SAFETY: allocated by the call, and not used again.
    unsafe { LocalFree(text.cast()) };
    owned
}

fn identity() -> io::Result<Identity> {
    let mut token: HANDLE = null_mut();
    // SAFETY: the pseudo-handle of this process is always valid; `token` receives a new handle.
    checked(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) })?;
    // u64s, so that the structure at the start is aligned.
    let mut buffer = [0u64; 32];
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut used = 0;
    // SAFETY: both buffers are as large as the sizes passed.
    let read = unsafe {
        checked(GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut used,
        ))
        .and_then(|()| {
            checked(GetTokenInformation(
                token,
                TokenElevation,
                (&raw mut elevation).cast(),
                size_of::<TOKEN_ELEVATION>() as u32,
                &mut used,
            ))
        })
    };
    // SAFETY: closing the handle opened above.
    unsafe { CloseHandle(token) };
    read?;
    let mut text = null_mut();
    // SAFETY: the buffer holds a TOKEN_USER, whose SID points into the same buffer.
    checked(unsafe {
        ConvertSidToStringSidW((*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut text)
    })?;
    // SAFETY: the call above succeeded and allocated it.
    let sid = unsafe { take_string(text) };
    let mut session = 0;
    // SAFETY: a query about our own process.
    checked(unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) })?;
    Ok(Identity {
        sid,
        session,
        elevated: elevation.TokenIsElevated != 0,
    })
}

fn pipe_name(name: &str, who: &Identity) -> String {
    let elevated = if who.elevated { "-elevated" } else { "" };
    format!(r"\\.\pipe\{name}-{}-{}{elevated}", who.sid, who.session)
}

/// The integrity level an elevated instance asks of those who open its pipe, as SDDL writes it.
const HIGH: &str = "HI";

/// Who owns the pipe and who may open it. With a `level`, nothing below that integrity level may write to it, read
/// from it or add an instance of it, whoever it runs as.
fn descriptor_text(sid: &str, level: Option<&str>) -> String {
    let label = level.map(|level| format!("S:(ML;;NWNR;;;{level})"));
    // The owner is set explicitly because an elevated process would otherwise make the Administrators group the
    // owner, and newcomers check the owner.
    format!(
        "O:{sid}D:P(A;;GA;;;{sid}){}",
        label.as_deref().unwrap_or_default()
    )
}

/// Makes one instance of the pipe, owned by and open to this user only. A process may give it a `level` up to its own
/// without any privilege.
fn create(pipe: &str, sid: &str, level: Option<&str>, first: bool) -> io::Result<OwnedHandle> {
    let sddl = wide(&descriptor_text(sid, level));
    let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: `sddl` is terminated; the descriptor is freed below.
    checked(unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    })?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let flags = if first {
        FILE_FLAG_FIRST_PIPE_INSTANCE
    } else {
        0
    };
    let pipe = wide(pipe);
    // SAFETY: the name and attributes outlive the call.
    let handle = unsafe {
        CreateNamedPipeW(
            pipe.as_ptr(),
            PIPE_ACCESS_DUPLEX | flags,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            4096,
            4096,
            0,
            &attributes,
        )
    };
    let result = if handle == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        // SAFETY: a new handle that nothing else owns.
        Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
    };
    // SAFETY: allocated by the conversion above and no longer used.
    unsafe { LocalFree(descriptor) };
    result
}

pub struct Listener {
    next: OwnedHandle,
    pipe: String,
    sid: String,
    level: Option<&'static str>,
}

/// `Some` if this process now owns the pipe, `None` if another one does.
pub fn listen(name: &str) -> io::Result<Option<Listener>> {
    let who = identity()?;
    let pipe = pipe_name(name, &who);
    let level = who.elevated.then_some(HIGH);
    match create(&pipe, &who.sid, level, true) {
        Ok(next) => Ok(Some(Listener {
            next,
            pipe,
            sid: who.sid,
            level,
        })),
        Err(error) if error.raw_os_error() == code(ERROR_ACCESS_DENIED) => Ok(None),
        Err(error) => Err(error),
    }
}

impl Listener {
    pub fn accept(mut self, mut each: impl FnMut(File)) {
        loop {
            // SAFETY: `next` is a pipe instance that has no client yet.
            let connected = unsafe { ConnectNamedPipe(self.next.as_raw_handle(), null_mut()) } != 0
                || io::Error::last_os_error().raw_os_error() == code(ERROR_PIPE_CONNECTED);
            // The next instance exists before this one is served, so the name never disappears.
            let Ok(next) = create(&self.pipe, &self.sid, self.level, false) else {
                return;
            };
            let this = std::mem::replace(&mut self.next, next);
            if connected {
                each(File::from(this));
            }
        }
    }
}

/// The pipe's owner, and the parts `wanted` of its security descriptor as SDDL.
fn security_of(pipe: &File, wanted: OBJECT_SECURITY_INFORMATION) -> io::Result<(String, String)> {
    let mut owner = null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: an open handle; the descriptor is freed below.
    let read = unsafe {
        GetSecurityInfo(
            pipe.as_raw_handle(),
            SE_KERNEL_OBJECT,
            wanted | OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        )
    };
    if read != 0 {
        return Err(io::Error::from_raw_os_error(read.cast_signed()));
    }
    // The SID itself: in SDDL, the built-in administrator and a few others are two letters.
    let mut sid = null_mut();
    // SAFETY: `owner` points into the descriptor, which is not yet freed.
    let named = checked(unsafe { ConvertSidToStringSidW(owner, &mut sid) });
    let mut text = null_mut();
    // SAFETY: the descriptor came from the call above.
    let converted = checked(unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor,
            SDDL_REVISION_1,
            wanted | OWNER_SECURITY_INFORMATION,
            &mut text,
            null_mut(),
        )
    });
    // SAFETY: allocated by GetSecurityInfo.
    unsafe { LocalFree(descriptor) };
    // Each is freed if it was made, whether or not the other was.
    // SAFETY: the conversion succeeded and allocated it.
    let sid = named.map(|()| unsafe { take_string(sid) });
    // SAFETY: the conversion succeeded and allocated it.
    let text = converted.map(|()| unsafe { take_string(text) });
    Ok((sid?, text?))
}

pub fn connect(name: &str, patience: Duration) -> io::Result<File> {
    let who = identity()?;
    let pipe = pipe_name(name, &who);
    let started = Instant::now();
    let stream = loop {
        match OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(IDENTIFICATION_ONLY)
            .open(&pipe)
        {
            Ok(stream) => break stream,
            Err(error)
                if error.raw_os_error() == code(ERROR_PIPE_BUSY)
                    && started.elapsed() < patience =>
            {
                let pipe = wide(&pipe);
                // SAFETY: a terminated name.
                unsafe { WaitNamedPipeW(pipe.as_ptr(), 50) };
            }
            Err(error) => return Err(error),
        }
    };
    // Another user could have made a pipe with this name first. It would not be owned by us.
    let (owner, label) = security_of(&stream, LABEL_SECURITY_INFORMATION)?;
    if owner != who.sid {
        return Err(io::Error::other("the pipe belongs to someone else"));
    }
    // And an ordinary program of this user could have made the elevated instance's, which it cannot label as high.
    if who.elevated && !label.contains(&format!(";;;{HIGH})")) {
        return Err(io::Error::other(
            "the pipe was not made by an elevated instance",
        ));
    }
    let mut server = 0;
    // SAFETY: an open client handle of a pipe.
    if unsafe { GetNamedPipeServerProcessId(stream.as_raw_handle(), &mut server) } != 0 {
        // We were just started by the user, so we may pass on the right to come to the front.
        // SAFETY: takes any process id; a wrong one only fails.
        unsafe { AllowSetForegroundWindow(server) };
    }
    Ok(stream)
}

pub fn security(name: &str) -> io::Result<String> {
    let stream = connect(name, Duration::from_millis(500))?;
    Ok(security_of(&stream, DACL_SECURITY_INFORMATION)?.1)
}

/// A named pipe is gone with the last handle to it.
pub fn remove_leftovers(_name: &str) {}

pub fn path_bytes(path: &Path) -> Vec<u8> {
    path.as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect()
}

pub fn path_from_bytes(bytes: &[u8]) -> Option<PathBuf> {
    let (pairs, rest) = bytes.as_chunks::<2>();
    let wide: Vec<u16> = pairs.iter().map(|&pair| u16::from_le_bytes(pair)).collect();
    // No path contains NUL, and one would cut it short further on.
    (rest.is_empty() && !wide.is_empty() && !wide.contains(&0))
        .then(|| PathBuf::from(OsString::from_wide(&wide)))
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::Foundation::ERROR_PRIVILEGE_NOT_HELD;

    use super::*;

    fn test_pipe(what: &str) -> String {
        format!(r"\\.\pipe\tka-test-label-{what}-{}", std::process::id())
    }

    fn label_of(pipe: &str) -> (String, String) {
        let stream = OpenOptions::new()
            .read(true)
            .write(true)
            .open(pipe)
            .expect("opens");
        security_of(&stream, LABEL_SECURITY_INFORMATION).expect("readable")
    }

    #[test]
    fn only_the_elevated_pipe_is_labelled() {
        let plain = descriptor_text("S-1-5-21-1", None);
        assert_eq!(plain, "O:S-1-5-21-1D:P(A;;GA;;;S-1-5-21-1)");
        let elevated = descriptor_text("S-1-5-21-1", Some(HIGH));
        assert_eq!(elevated, format!("{plain}S:(ML;;NWNR;;;HI)"));
    }

    /// An ordinary process labels a pipe at its own level, which shows that the label takes no privilege and leaves
    /// the owner as it was. An elevated one does the same at the level it uses.
    #[test]
    fn a_label_at_this_level_is_set_and_the_owner_stays() {
        let who = identity().expect("who");
        let level = if who.elevated { HIGH } else { "ME" };
        let pipe = test_pipe("own");
        let _server = create(&pipe, &who.sid, Some(level), true).expect("made");
        let (owner, label) = label_of(&pipe);
        assert_eq!(owner, who.sid);
        // Windows may write flags of its own between the `S:` and the entry.
        assert!(label.contains(&format!("(ML;;NWNR;;;{level})")), "{label}");
    }

    /// So an ordinary program cannot pass a pipe of its own off as the elevated instance's.
    #[test]
    fn an_ordinary_process_cannot_label_a_pipe_high() {
        let who = identity().expect("who");
        if who.elevated {
            return;
        }
        let refused = create(&test_pipe("high"), &who.sid, Some(HIGH), true)
            .expect_err("a privilege is needed");
        assert_eq!(refused.raw_os_error(), code(ERROR_PRIVILEGE_NOT_HELD));
    }
}
