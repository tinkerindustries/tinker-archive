//! The C interface of `cpp/shim.cpp`, and the UnRAR constants it passes on
//! (`vendor/unrar/dll.hpp`).

use std::ffi::c_void;

pub(crate) const ERAR_SUCCESS: i32 = 0;
pub(crate) const ERAR_END_ARCHIVE: i32 = 10;
pub(crate) const ERAR_NO_MEMORY: i32 = 11;
pub(crate) const ERAR_BAD_DATA: i32 = 12;
pub(crate) const ERAR_BAD_ARCHIVE: i32 = 13;
pub(crate) const ERAR_UNKNOWN_FORMAT: i32 = 14;
pub(crate) const ERAR_EOPEN: i32 = 15;
pub(crate) const ERAR_EREAD: i32 = 18;
pub(crate) const ERAR_MISSING_PASSWORD: i32 = 22;
pub(crate) const ERAR_BAD_PASSWORD: i32 = 24;
pub(crate) const ERAR_LARGE_DICT: i32 = 25;
pub(crate) const ERAR_USER_LIMIT: i32 = 26;

pub(crate) const RAR_OM_LIST: u32 = 0;
pub(crate) const RAR_OM_EXTRACT: u32 = 1;
pub(crate) const RAR_OM_LIST_INCSPLIT: u32 = 2;

pub(crate) const ROADF_VOLUME: u32 = 0x0001;
pub(crate) const ROADF_SOLID: u32 = 0x0008;
pub(crate) const ROADF_NEWNUMBERING: u32 = 0x0010;
pub(crate) const ROADF_ENCHEADERS: u32 = 0x0080;
pub(crate) const ROADF_FIRSTVOLUME: u32 = 0x0100;

pub(crate) const TKA_DATA: i32 = 1;
pub(crate) const TKA_VOLUME_MISSING: i32 = 2;
pub(crate) const TKA_VOLUME_OPENED: i32 = 3;

pub(crate) const TKA_SPLIT_BEFORE: u32 = 1 << 0;
pub(crate) const TKA_SPLIT_AFTER: u32 = 1 << 1;
pub(crate) const TKA_ENCRYPTED: u32 = 1 << 2;
pub(crate) const TKA_SOLID: u32 = 1 << 3;
pub(crate) const TKA_DIRECTORY: u32 = 1 << 4;
pub(crate) const TKA_HAS_MTIME: u32 = 1 << 5;
pub(crate) const TKA_UNIX_HOST: u32 = 1 << 6;
pub(crate) const TKA_UNKNOWN_SIZE: u32 = 1 << 7;
pub(crate) const TKA_RAR5: u32 = 1 << 8;
pub(crate) const TKA_UNICODE_NAME: u32 = 1 << 9;
pub(crate) const TKA_HAS_CRC32: u32 = 1 << 10;
pub(crate) const TKA_PASSWORD_CHECK: u32 = 1 << 12;

/// `tka_archive`.
#[repr(C)]
pub(crate) struct TkaArchive {
    _opaque: [u8; 0],
}

/// `tka_header`.
#[repr(C)]
pub(crate) struct Header {
    pub unpacked_size: u64,
    pub packed_size: u64,
    pub window_size: u64,
    pub mtime_ns: i64,
    pub flags: u32,
    pub attributes: u32,
    pub unp_ver: u32,
    pub method: u32,
    pub crc32: u32,
    pub redirection: u32,
    pub local: [u32; 6],
    pub name: *const u32,
    pub name_len: usize,
    pub target: *const u32,
    pub target_len: usize,
}

impl Default for Header {
    fn default() -> Self {
        Self {
            unpacked_size: 0,
            packed_size: 0,
            window_size: 0,
            mtime_ns: 0,
            flags: 0,
            attributes: 0,
            unp_ver: 0,
            method: 0,
            crc32: 0,
            redirection: 0,
            local: [0; 6],
            name: std::ptr::null(),
            name_len: 0,
            target: std::ptr::null(),
            target_len: 0,
        }
    }
}

pub(crate) type Callback =
    unsafe extern "C" fn(user: *mut c_void, what: i32, data: *const c_void, size: usize) -> i32;

unsafe extern "C" {
    pub(crate) fn tka_unrar_new(callback: Callback, user: *mut c_void) -> *mut TkaArchive;
    pub(crate) fn tka_unrar_free(archive: *mut TkaArchive);
    pub(crate) fn tka_unrar_set_password(
        archive: *mut TkaArchive,
        units: *const u32,
        length: usize,
    );
    pub(crate) fn tka_unrar_asked_password(archive: *const TkaArchive) -> i32;
    pub(crate) fn tka_unrar_open(
        archive: *mut TkaArchive,
        path: *const u32,
        length: usize,
        mode: u32,
        threads: u32,
        max_alloc_mb: u32,
        flags: *mut u32,
    ) -> i32;
    pub(crate) fn tka_unrar_set_window_limit(archive: *mut TkaArchive, bytes: u64);
    pub(crate) fn tka_unrar_read_header(archive: *mut TkaArchive, header: *mut Header) -> i32;
    pub(crate) fn tka_unrar_process(archive: *mut TkaArchive, deliver: i32) -> i32;
    pub(crate) fn tka_unrar_check_password(archive: *mut TkaArchive) -> i32;
    pub(crate) fn tka_unrar_link_data(
        archive: *mut TkaArchive,
        buffer: *mut u8,
        capacity: usize,
        length: *mut usize,
    ) -> i32;
    pub(crate) fn tka_unrar_raw_name(
        archive: *mut TkaArchive,
        buffer: *mut u8,
        capacity: usize,
    ) -> usize;
    pub(crate) fn tka_unrar_volume_name(
        path: *const u32,
        length: usize,
        first: i32,
        numbered: i32,
        out: *mut u32,
        capacity: usize,
    ) -> usize;
}
