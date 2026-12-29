//! A named pipe that only this user can open.
//!
//! Its name carries the user's SID, the Windows session (a window must appear on the desktop the
//! user is looking at) and whether the process is elevated (an elevated instance must not take
//! orders from an ordinary program). The DACL is what keeps others out; the name only keeps
//! instances apart.

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL,
    LocalFree,
};
use windows::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW,
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
    SE_KERNEL_OBJECT,
};
use windows::Win32::Security::{
    DACL_SECURITY_INFORMATION, GetTokenInformation, OWNER_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER,
    TokenElevation, TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAGS_AND_ATTRIBUTES, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeServerProcessId, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    WaitNamedPipeW,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId, OpenProcessToken};
use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
use windows_core::{HSTRING, PWSTR};

/// SECURITY_IDENTIFICATION: the other end may learn who we are but may not act as us.
const IDENTIFICATION_ONLY: u32 = 0x0001_0000;

struct Identity {
    sid: String,
    session: u32,
    elevated: bool,
}

/// A string that Windows allocated.
fn take_string(text: PWSTR) -> io::Result<String> {
    // SAFETY: the call that filled `text` succeeded, so it is a terminated string that we free once.
    unsafe {
        let owned = text.to_string();
        LocalFree(Some(HLOCAL(text.0.cast())));
        owned.map_err(io::Error::other)
    }
}

fn identity() -> io::Result<Identity> {
    let mut token = HANDLE::default();
    // SAFETY: the pseudo-handle of this process is always valid; `token` receives a new handle.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }?;
    // u64s, so that the structure at the start is aligned.
    let mut buffer = [0u64; 32];
    let mut elevation = TOKEN_ELEVATION::default();
    let mut used = 0;
    // SAFETY: both buffers are as large as the sizes passed.
    let read = unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            256,
            &mut used,
        )
        .and_then(|()| {
            GetTokenInformation(
                token,
                TokenElevation,
                Some((&raw mut elevation).cast()),
                size_of::<TOKEN_ELEVATION>() as u32,
                &mut used,
            )
        })
    };
    // SAFETY: closing the handle opened above.
    let _ = unsafe { CloseHandle(token) };
    read?;
    let mut text = PWSTR::null();
    // SAFETY: the buffer holds a TOKEN_USER, whose SID points into the same buffer.
    unsafe { ConvertSidToStringSidW((*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut text) }?;
    let mut session = 0;
    // SAFETY: a query about our own process.
    unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) }?;
    Ok(Identity {
        sid: take_string(text)?,
        session,
        elevated: elevation.TokenIsElevated != 0,
    })
}

fn pipe_name(name: &str, who: &Identity) -> String {
    let elevated = if who.elevated { "-elevated" } else { "" };
    format!(r"\\.\pipe\{name}-{}-{}{elevated}", who.sid, who.session)
}

/// Makes one instance of the pipe, owned by and open to this user only.
fn create(pipe: &str, sid: &str, first: bool) -> windows_core::Result<OwnedHandle> {
    // The owner is set explicitly because an elevated process would otherwise make the
    // Administrators group the owner, and newcomers check the owner.
    let sddl = HSTRING::from(format!("O:{sid}D:P(A;;GA;;;{sid})"));
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `sddl` is terminated; the descriptor is freed below.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &sddl,
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
    }?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: false.into(),
    };
    let flags = if first {
        FILE_FLAG_FIRST_PIPE_INSTANCE
    } else {
        FILE_FLAGS_AND_ATTRIBUTES(0)
    };
    // SAFETY: the name and attributes outlive the call.
    let handle = unsafe {
        CreateNamedPipeW(
            &HSTRING::from(pipe),
            PIPE_ACCESS_DUPLEX | flags,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            4096,
            4096,
            0,
            Some(&attributes),
        )
    };
    let result = if handle.is_invalid() {
        Err(windows_core::Error::from_thread())
    } else {
        // SAFETY: a new handle that nothing else owns.
        Ok(unsafe { OwnedHandle::from_raw_handle(handle.0) })
    };
    // SAFETY: allocated by the conversion above and no longer used.
    unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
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
        Err(e) if e.code() == ERROR_ACCESS_DENIED.to_hresult() => Ok(None),
        Err(e) => Err(e.into()),
    }
}

impl Listener {
    pub fn accept(mut self, mut each: impl FnMut(File)) {
        loop {
            // SAFETY: `next` is a pipe instance that has no client yet.
            let connected = unsafe { ConnectNamedPipe(HANDLE(self.next.as_raw_handle()), None) };
            let connected = match connected {
                Ok(()) => true,
                Err(e) => e.code() == ERROR_PIPE_CONNECTED.to_hresult(),
            };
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

fn owner_and_dacl(pipe: &File) -> io::Result<String> {
    let mut owner = PSID::default();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    let wanted = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    // SAFETY: an open handle; the descriptor is freed below.
    unsafe {
        GetSecurityInfo(
            HANDLE(pipe.as_raw_handle()),
            SE_KERNEL_OBJECT,
            wanted,
            Some(&mut owner),
            None,
            None,
            None,
            Some(&mut descriptor),
        )
    }
    .ok()?;
    let mut text = PWSTR::null();
    // SAFETY: the descriptor came from the call above.
    let converted = unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor,
            SDDL_REVISION_1,
            wanted,
            &mut text,
            None,
        )
    };
    // SAFETY: allocated by GetSecurityInfo.
    unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
    converted?;
    take_string(text)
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
            Err(e)
                if e.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32)
                    && started.elapsed() < patience =>
            {
                // SAFETY: a terminated name.
                let _ = unsafe { WaitNamedPipeW(&HSTRING::from(&pipe), 50) };
            }
            Err(e) => return Err(e),
        }
    };
    // Another user could have made a pipe with this name first. It would not be owned by us.
    let security = owner_and_dacl(&stream)?;
    if !security.starts_with(&format!("O:{}D:", who.sid)) {
        return Err(io::Error::other("the pipe belongs to someone else"));
    }
    let mut server = 0;
    // SAFETY: an open client handle of a pipe.
    if unsafe { GetNamedPipeServerProcessId(HANDLE(stream.as_raw_handle()), &mut server) }.is_ok() {
        // We were just launched by the user, so we may pass the right to come to the front.
        // SAFETY: takes any process id; a wrong one only fails.
        let _ = unsafe { AllowSetForegroundWindow(server) };
    }
    Ok(stream)
}

/// Owner and DACL of the running instance's pipe, in SDDL, for the test.
pub fn security_description(name: &str) -> io::Result<String> {
    owner_and_dacl(&connect(name, Duration::from_millis(500))?)
}

/// A named pipe is gone with the last handle to it.
pub fn remove_leftovers(_name: &str) -> io::Result<()> {
    Ok(())
}

pub fn path_bytes(path: &Path) -> Vec<u8> {
    path.as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect()
}

pub fn path_from_bytes(bytes: &[u8]) -> Option<PathBuf> {
    let (pairs, rest) = bytes.as_chunks::<2>();
    let wide: Vec<u16> = pairs.iter().map(|&p| u16::from_le_bytes(p)).collect();
    // No path contains NUL, and one would cut it short further on.
    (rest.is_empty() && !wide.is_empty() && !wide.contains(&0))
        .then(|| PathBuf::from(OsString::from_wide(&wide)))
}
