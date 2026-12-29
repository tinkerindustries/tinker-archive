//! A named pipe that only this user can open.
//!
//! Its name carries the user's SID, the Windows session (a window must appear on the desktop the user is looking at)
//! and whether the process is elevated (an elevated instance must not take orders from an ordinary program). The
//! access list is what keeps others out; the name only keeps instances apart.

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
    DACL_SECURITY_INFORMATION, GetTokenInformation, OWNER_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER,
    TokenElevation, TokenUser,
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

/// Makes one instance of the pipe, owned by and open to this user only.
fn create(pipe: &str, sid: &str, first: bool) -> io::Result<OwnedHandle> {
    // The owner is set explicitly because an elevated process would otherwise make the Administrators group the
    // owner, and newcomers check the owner.
    let sddl = wide(&format!("O:{sid}D:P(A;;GA;;;{sid})"));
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
}

/// `Some` if this process now owns the pipe, `None` if another one does.
pub fn listen(name: &str) -> io::Result<Option<Listener>> {
    let who = identity()?;
    let pipe = pipe_name(name, &who);
    match create(&pipe, &who.sid, true) {
        Ok(next) => Ok(Some(Listener {
            next,
            pipe,
            sid: who.sid,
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
            let Ok(next) = create(&self.pipe, &self.sid, false) else {
                return;
            };
            let this = std::mem::replace(&mut self.next, next);
            if connected {
                each(File::from(this));
            }
        }
    }
}

fn owner_and_access(pipe: &File) -> io::Result<String> {
    let mut owner = null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
    let wanted = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    // SAFETY: an open handle; the descriptor is freed below.
    let read = unsafe {
        GetSecurityInfo(
            pipe.as_raw_handle(),
            SE_KERNEL_OBJECT,
            wanted,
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
    let mut text = null_mut();
    // SAFETY: the descriptor came from the call above.
    let converted = checked(unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor,
            SDDL_REVISION_1,
            wanted,
            &mut text,
            null_mut(),
        )
    });
    // SAFETY: allocated by GetSecurityInfo.
    unsafe { LocalFree(descriptor) };
    converted?;
    // SAFETY: the conversion succeeded and allocated it.
    Ok(unsafe { take_string(text) })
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
    if !owner_and_access(&stream)?.starts_with(&format!("O:{}D:", who.sid)) {
        return Err(io::Error::other("the pipe belongs to someone else"));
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
    owner_and_access(&connect(name, Duration::from_millis(500))?)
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
