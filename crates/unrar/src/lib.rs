//! Reading RAR archives with the official UnRAR source.
//!
//! This crate is **not** MIT. It holds UnRAR, which has its own licence, with
//! this condition:
//!
//! > UnRAR source code may be used in any software to handle RAR archives
//! > without limitations free of charge, but cannot be used to develop RAR
//! > (WinRAR) compatible archiver and to re-create RAR compression algorithm,
//! > which is proprietary. Distribution of modified UnRAR source code in
//! > separate form or as a part of other software is permitted, provided that
//! > full text of this paragraph, starting from "UnRAR source code" words, is
//! > included in license, or in documentation if license is not available, and
//! > in source code comments of resulting package.
//!
//! The interface can only read. UnRAR runs in its test mode, so it writes
//! nothing: data comes back through a closure, and names, links, times and
//! modes are reported for the caller to act on.
//!
//! UnRAR keeps state in globals, so one gate lets one thread in at a time.
//! Calls from several threads are safe but do not run side by side. Callers get
//! in by turns, and stop waiting when cancelled. The closure given to
//! [`Archive::extract`] runs inside, so it must not wait for anything that
//! could be long in coming, such as a person.

// Calling C++ is what this crate is for.
#![allow(unsafe_code)]

mod ffi;
mod gate;

use std::any::Any;
use std::ffi::c_void;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};

use zeroize::Zeroizing;

/// The longest name UnRAR handles, in units.
const MAX_NAME: usize = 0x10000;

/// Longer than any password RAR can use.
const MAX_PASSWORD: usize = 512;

/// What went wrong, as UnRAR says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// Not enough memory.
    NoMemory,
    /// Damaged data, or a checksum that does not match.
    BadData,
    /// Not a RAR archive, or one too damaged to read.
    BadArchive,
    /// A format or compression method newer than this UnRAR.
    UnknownFormat,
    /// A file could not be opened, including a missing volume.
    Open,
    /// Reading failed.
    Read,
    /// A password is needed and none was given.
    MissingPassword,
    /// The password is wrong.
    BadPassword,
    /// The dictionary is larger than the limit allows.
    LargeDictionary,
    /// The closure asked to stop.
    Stopped,
    /// The path cannot be passed to UnRAR: it is not valid Unicode.
    Path,
    /// Anything else, with UnRAR's code.
    Other(i32),
}

impl Error {
    fn from_code(code: i32) -> Self {
        match code {
            ffi::ERAR_NO_MEMORY => Self::NoMemory,
            ffi::ERAR_BAD_DATA => Self::BadData,
            ffi::ERAR_BAD_ARCHIVE => Self::BadArchive,
            ffi::ERAR_UNKNOWN_FORMAT => Self::UnknownFormat,
            ffi::ERAR_EOPEN => Self::Open,
            ffi::ERAR_EREAD => Self::Read,
            ffi::ERAR_MISSING_PASSWORD => Self::MissingPassword,
            ffi::ERAR_BAD_PASSWORD => Self::BadPassword,
            ffi::ERAR_LARGE_DICT | ffi::ERAR_USER_LIMIT => Self::LargeDictionary,
            other => Self::Other(other),
        }
    }

    fn check(code: i32) -> Result<(), Self> {
        match code {
            ffi::ERAR_SUCCESS => Ok(()),
            code => Err(Self::from_code(code)),
        }
    }
}

/// How an archive is opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// For reading headers: each entry once.
    List,
    /// For reading headers: entries that continue into another volume appear
    /// again there, with [`Header::continued`] set.
    ListParts,
    /// For decoding.
    Extract,
}

/// The kind of link or reference an entry is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Redirection {
    UnixSymlink,
    WindowsSymlink,
    Junction,
    HardLink,
    /// A file stored once and repeated.
    FileCopy,
    Unknown,
}

/// A name as UnRAR decoded it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Name {
    pub text: String,
    /// False if something in it had no Unicode character.
    pub exact: bool,
}

/// One entry's header. Nothing in it is checked: it is what the archive says.
#[derive(Clone, Debug)]
pub struct Header {
    pub name: Name,
    /// `None` if the archive does not record it.
    pub unpacked_size: Option<u64>,
    /// Of the part in this volume.
    pub packed_size: u64,
    /// The dictionary decoding needs.
    pub window_size: u64,
    /// Nanoseconds since 1970.
    pub mtime_ns: Option<i64>,
    /// The same time in the local zone, which is how RAR 4 stores it: year,
    /// month, day, hour, minute and second.
    pub local_time: [u32; 6],
    /// Continued from the previous volume.
    pub continued: bool,
    /// Continues in the next volume.
    pub continues: bool,
    pub encrypted: bool,
    /// Needs the entries before it to be decoded.
    pub solid: bool,
    pub directory: bool,
    /// Made on Unix, so `attributes` is a mode.
    pub unix_host: bool,
    /// The RAR 5 format or later, not the older one.
    pub rar5: bool,
    /// A RAR 4 name stored as Unicode.
    pub unicode_name: bool,
    pub attributes: u32,
    pub unpack_version: u32,
    /// 0 is stored, 1 to 5 compressed.
    pub method: u32,
    /// Of the unpacked data, if recorded and not keyed by the password.
    pub crc32: Option<u32>,
    pub redirection: Option<Redirection>,
    /// The target of a redirection. Empty for a RAR 4 symbolic link: see
    /// [`Archive::link_data`].
    pub target: Name,
    /// The archive can say whether a password is right without decoding.
    pub password_check: bool,
}

/// Where the callback sends what it hears, during one call.
#[derive(Default)]
struct State {
    sink: Option<Sink>,
    /// Volumes opened after the first, in order.
    opened: Vec<PathBuf>,
    missing: Option<PathBuf>,
    stopped: bool,
    panic: Option<Box<dyn Any + Send>>,
}

/// A borrowed closure, its lifetime erased for the length of one call.
#[derive(Clone, Copy)]
struct Sink {
    closure: *mut c_void,
    call: unsafe fn(*mut c_void, &[u8]) -> bool,
}

/// # Safety
/// `closure` must point to a live `F` that nothing else is using.
unsafe fn call_closure<F: FnMut(&[u8]) -> bool>(closure: *mut c_void, data: &[u8]) -> bool {
    // SAFETY: the caller's contract.
    let closure = unsafe { &mut *closure.cast::<F>() };
    closure(data)
}

/// What the shim calls. It may not unwind into C++.
unsafe extern "C" fn callback(
    user: *mut c_void,
    what: i32,
    data: *const c_void,
    size: usize,
) -> i32 {
    // SAFETY: `user` is the `State` boxed in the `Archive` whose method is now
    // running, and that method does not touch it while it is inside the call.
    let state = unsafe { &mut *user.cast::<State>() };
    let outcome = panic::catch_unwind(AssertUnwindSafe(|| match what {
        ffi::TKA_DATA => {
            let Some(sink) = state.sink else {
                return true;
            };
            let data = if size == 0 {
                &[]
            } else {
                // SAFETY: UnRAR passes the block it has just decoded, `size`
                // bytes long, which stays put until the callback returns.
                unsafe { std::slice::from_raw_parts(data.cast::<u8>(), size) }
            };
            // SAFETY: the closure outlives the call that set `sink`.
            unsafe { (sink.call)(sink.closure, data) }
        }
        ffi::TKA_VOLUME_MISSING | ffi::TKA_VOLUME_OPENED => {
            let units = if size == 0 {
                &[]
            } else {
                // SAFETY: the shim passes a vector of `size` units.
                unsafe { std::slice::from_raw_parts(data.cast::<u32>(), size) }
            };
            let path = path_from_units(units);
            if what == ffi::TKA_VOLUME_MISSING {
                state.missing = Some(path);
            } else {
                state.opened.push(path);
            }
            true
        }
        _ => true,
    }));
    match outcome {
        Ok(true) => 0,
        Ok(false) => {
            state.stopped = true;
            1
        }
        Err(payload) => {
            state.panic = Some(payload);
            state.stopped = true;
            1
        }
    }
}

/// UnRAR for the caller alone, across several calls, so that a run of quick
/// ones does not wait for a turn before each. Do not wait for anything while
/// holding it.
pub struct Hold(#[allow(dead_code)] gate::Guard);

/// Waits for UnRAR, or returns `None` once `cancelled` says so.
#[must_use]
pub fn hold(cancelled: &dyn Fn() -> bool) -> Option<Hold> {
    gate::enter(cancelled).map(Hold)
}

#[cfg(windows)]
fn path_units(path: &Path) -> Result<Vec<u32>, Error> {
    use std::os::windows::ffi::OsStrExt;
    Ok(path.as_os_str().encode_wide().map(u32::from).collect())
}

#[cfg(not(windows))]
fn path_units(path: &Path) -> Result<Vec<u32>, Error> {
    let text = path.to_str().ok_or(Error::Path)?;
    Ok(text.chars().map(u32::from).collect())
}

#[cfg(windows)]
fn path_from_units(units: &[u32]) -> PathBuf {
    use std::os::windows::ffi::OsStringExt;
    // Each unit is one UTF-16 code unit widened.
    let wide: Vec<u16> = units.iter().map(|&u| u as u16).collect();
    std::ffi::OsString::from_wide(&wide).into()
}

#[cfg(not(windows))]
fn path_from_units(units: &[u32]) -> PathBuf {
    decode(units).text.into()
}

/// Reads one of UnRAR's wide strings. Its units are UTF-16 on Windows and code
/// points elsewhere, except that a RAR 4 name stored as Unicode is decoded into
/// UTF-16 everywhere. So surrogate pairs are joined on every system.
fn decode(units: &[u32]) -> Name {
    let mut exact = true;
    let mut text = String::with_capacity(units.len());
    let mut units = units.iter().copied().peekable();
    while let Some(unit) = units.next() {
        let low =
            units.next_if(|low| (0xD800..0xDC00).contains(&unit) && (0xDC00..0xE000).contains(low));
        let point = match low {
            Some(low) => 0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00),
            None => unit,
        };
        text.push(char::from_u32(point).unwrap_or_else(|| {
            exact = false;
            char::REPLACEMENT_CHARACTER
        }));
    }
    Name { text, exact }
}

/// A password goes to UnRAR as UTF-16 on every system. It makes the keys of
/// RAR 3 and 4 from the low 16 bits of each unit, and joins surrogate pairs
/// again where it wants UTF-8, for RAR 5.
fn password_units(password: &str) -> Zeroizing<Vec<u32>> {
    // Sized once, so that no copy is left behind by growing.
    let mut units = Zeroizing::new(Vec::with_capacity(password.len()));
    units.extend(password.encode_utf16().map(u32::from));
    units.truncate(MAX_PASSWORD);
    units
}

/// The first volume of the set that `path` belongs to, by name: `part1` for the
/// numbered scheme, `.rar` for the older one.
pub fn first_volume(path: &Path, numbered: bool, cancelled: &dyn Fn() -> bool) -> Option<PathBuf> {
    // Looking for it can mean reading other files with UnRAR.
    let _unrar = gate::enter(cancelled)?;
    volume_name(path, true, numbered)
}

/// The volume that follows `path`, by name.
pub fn next_volume(path: &Path, numbered: bool) -> Option<PathBuf> {
    volume_name(path, false, numbered)
}

fn volume_name(path: &Path, first: bool, numbered: bool) -> Option<PathBuf> {
    let units = path_units(path).ok()?;
    if units.is_empty() || units.len() >= MAX_NAME {
        return None;
    }
    let mut out = vec![0u32; units.len() + 8];
    // SAFETY: both pointers come with the length of what they point to.
    let length = unsafe {
        ffi::tka_unrar_volume_name(
            units.as_ptr(),
            units.len(),
            i32::from(first),
            i32::from(numbered),
            out.as_mut_ptr(),
            out.len(),
        )
    };
    (length > 0 && length <= out.len()).then(|| path_from_units(&out[..length]))
}

/// An open archive.
pub struct Archive {
    raw: NonNull<ffi::TkaArchive>,
    /// Boxed so that the address the shim holds stays put. Only reached through
    /// the pointer while a call is running.
    state: NonNull<State>,
    /// From the main header.
    flags: u32,
    /// Asked while waiting for a turn.
    cancelled: Box<dyn Fn() -> bool + Send>,
}

// SAFETY: the handle belongs to this value alone, UnRAR ties nothing in it to
// the thread that made it (the locale the shim sets lasts one call), and every
// use of it is from inside the gate or touches only this handle.
unsafe impl Send for Archive {}

impl Archive {
    /// Opens `path`. A `password` is needed here only if the headers are
    /// encrypted. `threads` is how many UnRAR may decode with, and
    /// `memory_limit` the largest allocation it may make for a dictionary.
    /// Once `cancelled` says so, calls that would have to wait for their turn
    /// give [`Error::Stopped`] instead.
    pub fn open(
        path: &Path,
        mode: Mode,
        password: Option<&str>,
        threads: usize,
        memory_limit: u64,
        cancelled: impl Fn() -> bool + Send + 'static,
    ) -> Result<Self, OpenError> {
        let failed = |error| OpenError {
            error,
            asked_password: false,
        };
        let units = path_units(path).map_err(failed)?;
        let mode = match mode {
            Mode::List => ffi::RAR_OM_LIST,
            Mode::ListParts => ffi::RAR_OM_LIST_INCSPLIT,
            Mode::Extract => ffi::RAR_OM_EXTRACT,
        };
        let threads = u32::try_from(threads.max(1)).unwrap_or(u32::MAX).min(64);
        let max_alloc = u32::try_from(memory_limit.div_ceil(1 << 20)).unwrap_or(u32::MAX);

        let mut archive = Self::new(Box::new(cancelled)).map_err(failed)?;
        archive.set_password(password).map_err(failed)?;
        let mut flags = 0;
        let code = {
            let _unrar = archive.enter().map_err(failed)?;
            // SAFETY: the handle is live, and `units` comes with its length.
            unsafe {
                ffi::tka_unrar_open(
                    archive.raw.as_ptr(),
                    units.as_ptr(),
                    units.len(),
                    mode,
                    threads,
                    max_alloc,
                    &mut flags,
                )
            }
        };
        archive.resume();
        if let Err(error) = Error::check(code) {
            return Err(OpenError {
                error,
                asked_password: archive.asked_password(),
            });
        }
        archive.flags = flags;
        Ok(archive)
    }

    /// A handle with nothing open.
    fn new(cancelled: Box<dyn Fn() -> bool + Send>) -> Result<Self, Error> {
        // Before anything is allocated, so that giving up leaves nothing behind.
        let unrar = gate::enter(&*cancelled).ok_or(Error::Stopped)?;
        let state = NonNull::from(Box::leak(Box::<State>::default()));
        // SAFETY: `state` stays allocated until the handle has been freed.
        let raw = unsafe { ffi::tka_unrar_new(callback, state.as_ptr().cast()) };
        drop(unrar);
        let Some(raw) = NonNull::new(raw) else {
            // SAFETY: the shim kept nothing, so the box is ours again.
            drop(unsafe { Box::from_raw(state.as_ptr()) });
            return Err(Error::NoMemory);
        };
        Ok(Self {
            raw,
            state,
            flags: 0,
            cancelled,
        })
    }

    fn enter(&self) -> Result<gate::Guard, Error> {
        gate::enter(&*self.cancelled).ok_or(Error::Stopped)
    }

    /// Part of a set of volumes.
    pub fn is_volume(&self) -> bool {
        self.flags & ffi::ROADF_VOLUME != 0
    }

    /// The set names its volumes `name.partN.rar`, not `name.rNN`.
    pub fn numbered_volumes(&self) -> bool {
        self.flags & ffi::ROADF_NEWNUMBERING != 0
    }

    /// The first volume of its set. Old archives do not say.
    pub fn is_first_volume(&self) -> bool {
        self.flags & ffi::ROADF_FIRSTVOLUME != 0
    }

    pub fn is_solid(&self) -> bool {
        self.flags & ffi::ROADF_SOLID != 0
    }

    /// The names and sizes are encrypted too.
    pub fn has_encrypted_headers(&self) -> bool {
        self.flags & ffi::ROADF_ENCHEADERS != 0
    }

    /// Volumes opened since the archive was, in order.
    pub fn opened_volumes(&mut self) -> Vec<PathBuf> {
        self.state().opened.clone()
    }

    /// The volume that was looked for and not found.
    pub fn missing_volume(&mut self) -> Option<PathBuf> {
        self.state().missing.clone()
    }

    /// Whether UnRAR has asked for a password since one was last set.
    pub fn asked_password(&self) -> bool {
        // SAFETY: the handle is live, and this reads only what it holds.
        unsafe { ffi::tka_unrar_asked_password(self.raw.as_ptr()) != 0 }
    }

    /// Like the other calls, this fails with [`Error::Stopped`] rather than
    /// wait when cancelled. The password is then unchanged.
    pub fn set_password(&mut self, password: Option<&str>) -> Result<(), Error> {
        let units = password.map(password_units);
        let (pointer, length) = units
            .as_ref()
            .map_or((ptr::null(), 0), |u| (u.as_ptr(), u.len()));
        let _unrar = self.enter()?;
        // SAFETY: the handle is live, and the pointer comes with its length.
        unsafe { ffi::tka_unrar_set_password(self.raw.as_ptr(), pointer, length) };
        Ok(())
    }

    /// Sets the largest dictionary the decoder may use from now on. Only
    /// dictionaries over 4 GiB are measured against it.
    pub fn set_window_limit(&mut self, bytes: u64) -> Result<(), Error> {
        let _unrar = self.enter()?;
        // SAFETY: the handle is live.
        unsafe { ffi::tka_unrar_set_window_limit(self.raw.as_ptr(), bytes) };
        Ok(())
    }

    /// Reads the next header, or `None` at the end.
    ///
    /// Every header read must be followed by [`skip`](Self::skip) or
    /// [`extract`](Self::extract) before the next.
    pub fn read_header(&mut self) -> Result<Option<Header>, Error> {
        let mut raw = ffi::Header::default();
        let _unrar = self.enter()?;
        // SAFETY: the handle is live and `raw` is the struct the shim fills.
        let code = unsafe { ffi::tka_unrar_read_header(self.raw.as_ptr(), &mut raw) };
        self.resume();
        if code == ffi::ERAR_END_ARCHIVE {
            return Ok(None);
        }
        Error::check(code)?;
        // SAFETY: on success the two strings are vectors in the handle, good
        // until the next call on it, which the gate and `&mut self` hold off.
        let (name, target) = unsafe {
            (
                units_at(raw.name, raw.name_len),
                units_at(raw.target, raw.target_len),
            )
        };
        let has = |flag: u32| raw.flags & flag != 0;
        Ok(Some(Header {
            name: decode(name),
            unpacked_size: (!has(ffi::TKA_UNKNOWN_SIZE)).then_some(raw.unpacked_size),
            packed_size: raw.packed_size,
            window_size: raw.window_size,
            mtime_ns: has(ffi::TKA_HAS_MTIME).then_some(raw.mtime_ns),
            local_time: raw.local,
            continued: has(ffi::TKA_SPLIT_BEFORE),
            continues: has(ffi::TKA_SPLIT_AFTER),
            encrypted: has(ffi::TKA_ENCRYPTED),
            solid: has(ffi::TKA_SOLID),
            directory: has(ffi::TKA_DIRECTORY),
            unix_host: has(ffi::TKA_UNIX_HOST),
            rar5: has(ffi::TKA_RAR5),
            unicode_name: has(ffi::TKA_UNICODE_NAME),
            attributes: raw.attributes,
            unpack_version: raw.unp_ver,
            method: raw.method,
            crc32: has(ffi::TKA_HAS_CRC32).then_some(raw.crc32),
            redirection: match raw.redirection {
                0 => None,
                1 => Some(Redirection::UnixSymlink),
                2 => Some(Redirection::WindowsSymlink),
                3 => Some(Redirection::Junction),
                4 => Some(Redirection::HardLink),
                5 => Some(Redirection::FileCopy),
                _ => Some(Redirection::Unknown),
            },
            target: decode(target),
            password_check: has(ffi::TKA_PASSWORD_CHECK),
        }))
    }

    /// Moves past the entry whose header was just read without decoding it.
    ///
    /// In a solid archive an entry can only be decoded after those before it,
    /// back to one that is not [`solid`](Header::solid): decode those with
    /// [`extract`](Self::extract) and discard what comes.
    pub fn skip(&mut self) -> Result<(), Error> {
        let _unrar = self.enter()?;
        // SAFETY: the handle is live.
        let code = unsafe { ffi::tka_unrar_process(self.raw.as_ptr(), 0) };
        self.resume();
        Error::check(code)
    }

    /// Decodes the entry whose header was just read, passing its data to `sink`
    /// block by block, and checks it against the archive's checksum.
    ///
    /// The data is not to be trusted until this returns `Ok`. `sink` returns
    /// false to stop, which gives [`Error::Stopped`] and leaves the archive
    /// unusable. Needs [`Mode::Extract`].
    pub fn extract<F: FnMut(&[u8]) -> bool>(&mut self, mut sink: F) -> Result<(), Error> {
        let _unrar = self.enter()?;
        let state = self.state();
        state.stopped = false;
        state.sink = Some(Sink {
            closure: ptr::from_mut(&mut sink).cast(),
            call: call_closure::<F>,
        });
        // SAFETY: the handle is live, and `sink` outlives the call.
        let code = unsafe { ffi::tka_unrar_process(self.raw.as_ptr(), 1) };
        let state = self.state();
        state.sink = None;
        let stopped = std::mem::take(&mut state.stopped);
        self.resume();
        if stopped {
            return Err(Error::Stopped);
        }
        Error::check(code)
    }

    /// Whether the password set is that of the entry just read, or `None` if
    /// the archive cannot tell without decoding.
    pub fn check_password(&mut self) -> Result<Option<bool>, Error> {
        let _unrar = self.enter()?;
        // SAFETY: the handle is live.
        Ok(
            match unsafe { ffi::tka_unrar_check_password(self.raw.as_ptr()) } {
                0 => Some(false),
                1 => Some(true),
                _ => None,
            },
        )
    }

    /// The target of the RAR 4 Unix symbolic link just read, which is stored as
    /// its data.
    pub fn link_data(&mut self) -> Result<Vec<u8>, Error> {
        let mut buffer = vec![0u8; MAX_NAME];
        let mut length = 0;
        let _unrar = self.enter()?;
        // SAFETY: the handle is live, and the buffer comes with its length.
        let code = unsafe {
            ffi::tka_unrar_link_data(
                self.raw.as_ptr(),
                buffer.as_mut_ptr(),
                buffer.len(),
                &mut length,
            )
        };
        self.resume();
        Error::check(code)?;
        buffer.truncate(length);
        Ok(buffer)
    }

    /// The stored bytes of the name just read, for a RAR 4 archive with
    /// readable headers.
    pub fn raw_name(&mut self) -> Result<Option<Vec<u8>>, Error> {
        let mut buffer = vec![0u8; MAX_NAME];
        let _unrar = self.enter()?;
        // SAFETY: the handle is live, and the buffer comes with its length.
        let length = unsafe {
            ffi::tka_unrar_raw_name(self.raw.as_ptr(), buffer.as_mut_ptr(), buffer.len())
        };
        if length == 0 || length > buffer.len() {
            return Ok(None);
        }
        buffer.truncate(length);
        Ok(Some(buffer))
    }

    fn state(&mut self) -> &mut State {
        // SAFETY: the state lives as long as `self`, and the shim uses its
        // pointer only during a call, when no reference made here is in use.
        unsafe { self.state.as_mut() }
    }

    /// Carries on a panic that was caught at the C++ boundary.
    fn resume(&mut self) {
        if let Some(payload) = self.state().panic.take() {
            panic::resume_unwind(payload);
        }
    }
}

/// # Safety
/// `pointer` must be valid for `length` units for as long as the result is used.
unsafe fn units_at<'a>(pointer: *const u32, length: usize) -> &'a [u32] {
    if pointer.is_null() || length == 0 {
        &[]
    } else {
        // SAFETY: the caller's contract.
        unsafe { std::slice::from_raw_parts(pointer, length) }
    }
}

/// What is left of a dropped [`Archive`], until UnRAR is free to close it.
struct Remains {
    raw: NonNull<ffi::TkaArchive>,
    state: NonNull<State>,
}

// SAFETY: as for `Archive`; nothing else has these pointers any more.
unsafe impl Send for Remains {}

impl Remains {
    fn free(self) {
        // SAFETY: the handle is live and this is its last use, from inside the
        // gate. After it the shim no longer has the state, so the box can be
        // freed.
        unsafe {
            ffi::tka_unrar_free(self.raw.as_ptr());
            drop(Box::from_raw(self.state.as_ptr()));
        }
    }
}

impl Drop for Archive {
    fn drop(&mut self) {
        let remains = Remains {
            raw: self.raw,
            state: self.state,
        };
        // Waits its turn, so that the files are closed when this returns. A
        // cancelled job does not wait: its files are closed as soon as whoever
        // is inside leaves.
        match gate::enter(&*self.cancelled) {
            Some(_unrar) => remains.free(),
            None => gate::bury(move || remains.free()),
        }
    }
}

/// Why an archive did not open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenError {
    pub error: Error,
    /// The headers are encrypted: UnRAR asked for a password.
    pub asked_password: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surrogate_pairs_are_joined_and_code_points_kept() {
        let name = |units: &[u32]| decode(units);
        let exact = |text: &str| Name {
            text: text.to_owned(),
            exact: true,
        };
        // "a𝐀é" as UTF-16 and as code points.
        assert_eq!(name(&[0x61, 0xD835, 0xDC00, 0xE9]), exact("a𝐀é"));
        assert_eq!(name(&[0x61, 0x1D400, 0xE9]), exact("a𝐀é"));
        // Half a pair is not a character, wherever it stands.
        for units in [&[0xD835, 0x61][..], &[0x61, 0xD835], &[0xDC00, 0x61]] {
            let found = name(units);
            assert!(!found.exact, "{units:x?}");
            assert_eq!(found.text.chars().count(), 2, "{units:x?}");
            assert!(found.text.contains('\u{fffd}') && found.text.contains('a'));
        }
    }

    #[test]
    fn a_password_is_utf16_on_every_system() {
        assert_eq!(password_units("a𝐀é")[..], [0x61, 0xD835, 0xDC00, 0xE9]);
    }
}
