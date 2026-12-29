//! What an archive holds.

use std::borrow::Cow;
use std::time::SystemTime;

use crate::error::UnsafeReason;

/// A path as stored in an archive. Nothing here has been checked for safety:
/// the sink does that.
///
/// `/` separates components. On Windows the sink also treats `\` as a
/// separator; a backend for a format where `\` separates components on every
/// platform (ZIP written on DOS, RAR4) converts it to `/` itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryPath {
    raw: Vec<u8>,
    text: String,
    /// The stored bytes are the name itself and are not valid UTF-8.
    bytes_are_name: bool,
}

impl EntryPath {
    /// For formats that store names as plain bytes (tar, gzip). On Unix the
    /// bytes are written to disk unchanged; on Windows invalid UTF-8 is replaced.
    pub fn from_bytes(raw: impl Into<Vec<u8>>) -> Self {
        let raw = raw.into();
        let (text, bytes_are_name) = match std::str::from_utf8(&raw) {
            Ok(text) => (text.to_owned(), false),
            Err(_) => (String::from_utf8_lossy(&raw).into_owned(), true),
        };
        Self {
            raw,
            text,
            bytes_are_name,
        }
    }

    /// For formats that say how names are encoded (ZIP, 7z, RAR). `text` is
    /// what gets written to disk; `raw` is kept for display.
    pub fn decoded(raw: impl Into<Vec<u8>>, text: impl Into<String>) -> Self {
        Self {
            raw: raw.into(),
            text: text.into(),
            bytes_are_name: false,
        }
    }

    /// The bytes as stored in the archive.
    pub fn raw(&self) -> &[u8] {
        &self.raw
    }

    /// The decoded path. Not exact when [`is_exact`](Self::is_exact) is false.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// False if the stored bytes could not be decoded, so that
    /// [`as_str`](Self::as_str) has replacement characters.
    pub fn is_exact(&self) -> bool {
        !self.bytes_are_name
    }

    /// The bytes the sink splits into components and writes.
    pub(crate) fn output_bytes(&self) -> Cow<'_, [u8]> {
        if cfg!(unix) && self.bytes_are_name {
            Cow::Borrowed(&self.raw)
        } else {
            Cow::Borrowed(self.text.as_bytes())
        }
    }
}

impl From<&str> for EntryPath {
    fn from(text: &str) -> Self {
        Self::decoded(text.as_bytes(), text)
    }
}

impl std::fmt::Display for EntryPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

/// The type of an entry.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum EntryKind {
    /// A regular file with data.
    File,
    /// A directory.
    Directory,
    /// A symbolic link. The target is relative to the link's own directory.
    Symlink(EntryPath),
    /// A hard link. The target is the path of an earlier entry in the archive.
    Hardlink(EntryPath),
    /// Something the sink cannot create, named in the plural, such as
    /// `named pipes`.
    Other(&'static str),
}

impl EntryKind {
    /// The identifier used in machine-readable output.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Directory => "dir",
            Self::Symlink(_) => "symlink",
            Self::Hardlink(_) => "hardlink",
            Self::Other(_) => "other",
        }
    }
}

/// A date and time with no time zone, as ZIP stores them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(missing_docs)]
pub struct CivilTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

/// One member of an archive.
#[derive(Clone, Debug)]
pub struct Entry {
    /// Position in the archive, counting from 0.
    pub index: u64,
    /// Where the entry says it goes.
    pub path: EntryPath,
    /// What it is.
    pub kind: EntryKind,
    /// Size of the data once extracted, if the archive records it. Never trusted.
    pub size: Option<u64>,
    /// Size of the data in the archive, if the format records it per entry.
    pub compressed_size: Option<u64>,
    /// Modification time, and what the sink gives the file.
    pub modified: Option<SystemTime>,
    /// Set when the archive stores no time zone: the time exactly as stored, for
    /// display. `modified` is then that time read as local time.
    pub civil_modified: Option<CivilTime>,
    /// Unix permission bits, if the archive records them.
    pub unix_mode: Option<u32>,
    /// DOS (Windows) attribute bits, if the archive records them. On Windows the
    /// sink restores read-only (`0x01`) and hidden (`0x02`) and no others: a
    /// system file from an archive would only be harder to see and remove.
    pub dos_attributes: Option<u32>,
    /// Metadata that macOS added when the archive was made, not one of the
    /// files packed: what is in a `__MACOSX` folder of a ZIP, or an AppleDouble
    /// `._name` beside `name` in a tar. Extraction leaves these out unless
    /// [`SinkOptions::skip_macos_metadata`](crate::SinkOptions::skip_macos_metadata)
    /// is off.
    pub macos_metadata: bool,
    /// Whether the data needs a password.
    pub encrypted: bool,
    /// How the data is stored, in lower case (`deflate`, `aes256+lzma2`), if
    /// the format records it per entry.
    pub method: Option<Cow<'static, str>>,
    /// CRC-32 of the data, if recorded.
    pub crc32: Option<u32>,
}

impl Entry {
    /// An entry with everything optional left unknown.
    pub fn new(index: u64, path: EntryPath, kind: EntryKind) -> Self {
        Self {
            index,
            path,
            kind,
            size: None,
            compressed_size: None,
            modified: None,
            civil_modified: None,
            unix_mode: None,
            dos_attributes: None,
            macos_metadata: false,
            encrypted: false,
            method: None,
            crc32: None,
        }
    }

    /// Why extraction on this platform would refuse the entry's name or link
    /// target, or `None`. The sink uses the same check; it can also refuse for
    /// what it finds on disk.
    pub fn unsafe_reason(&self) -> Option<UnsafeReason> {
        crate::sink::refusal(self)
    }
}
