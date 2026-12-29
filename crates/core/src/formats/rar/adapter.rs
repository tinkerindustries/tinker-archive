//! The one place that knows which decoder reads RAR. To replace the decoder,
//! rewrite this file and keep its interface.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tinker_archive_unrar as unrar;

use crate::cp437;
use crate::entry::{CivilTime, EntryPath};
use crate::error::{Damage, Error, IoOp, Limit};
use crate::job::CancelToken;
use crate::password::Password;

/// What an entry is, as its header says.
#[derive(Clone, Debug)]
pub(super) enum Kind {
    File,
    Directory,
    Symlink(EntryPath),
    /// A symbolic link whose target is read with [`Reader::link_target`].
    StoredSymlink,
    Hardlink(EntryPath),
    /// A file with the same data as an earlier one, named by its path.
    Copy(String),
    Unknown,
}

/// One header. A file that is split over volumes has one for each part.
#[derive(Clone, Debug)]
pub(super) struct Item {
    pub path: EntryPath,
    pub kind: Kind,
    pub size: Option<u64>,
    pub packed: u64,
    /// Memory the dictionary needs, 0 if the data is stored.
    pub window: u64,
    /// Compressed with the RAR 3 and 4 method, whose PPMd mode takes memory
    /// the header does not mention.
    pub may_use_ppmd: bool,
    pub modified: Option<SystemTime>,
    pub civil: Option<CivilTime>,
    pub unix_mode: Option<u32>,
    /// Attributes given by Windows or DOS.
    pub dos_attributes: Option<u32>,
    pub encrypted: bool,
    /// The archive can say whether a password is right without decoding.
    pub password_check: bool,
    /// Decoding needs the entries before.
    pub solid: bool,
    pub method: Cow<'static, str>,
    pub crc32: Option<u32>,
    /// Continued from the volume before.
    pub continued: bool,
    /// Continues in the next volume.
    pub continues: bool,
}

/// Why something failed.
#[derive(Debug)]
pub(super) struct Failure {
    pub error: Error,
    /// The reader can carry on with the next header. If not, it must be
    /// thrown away.
    pub position_kept: bool,
}

#[derive(Debug)]
pub(super) struct OpenFailure {
    pub error: Error,
    /// The headers are encrypted.
    pub wants_password: bool,
}

/// How much the decoder may take, and when to give up waiting for it.
#[derive(Clone, Debug)]
pub(super) struct Allowance {
    pub threads: usize,
    pub memory: u64,
    pub cancel: CancelToken,
}

/// The decoder for this thread alone, across several quick calls. It serves
/// one thread at a time, so nothing may be waited for while this is held.
pub(super) fn hold(cancel: &CancelToken) -> Result<unrar::Hold, Error> {
    unrar::hold(&|| cancel.is_cancelled()).ok_or(Error::Cancelled)
}

pub(super) struct Reader {
    archive: unrar::Archive,
    path: PathBuf,
    memory: u64,
    /// The window of the entry last read, for the memory error.
    window: u64,
    /// The archive is solid as a whole.
    solid: bool,
}

impl Reader {
    /// Opens a volume for reading headers, entries split over volumes
    /// appearing once for each part.
    pub fn scan(
        path: &Path,
        password: Option<&Password>,
        allowance: &Allowance,
    ) -> Result<Self, OpenFailure> {
        Self::open(path, unrar::Mode::ListParts, password, allowance)
    }

    /// Opens a volume for decoding.
    pub fn decode(
        path: &Path,
        password: Option<&Password>,
        allowance: &Allowance,
    ) -> Result<Self, OpenFailure> {
        Self::open(path, unrar::Mode::Extract, password, allowance)
    }

    fn open(
        path: &Path,
        mode: unrar::Mode,
        password: Option<&Password>,
        allowance: &Allowance,
    ) -> Result<Self, OpenFailure> {
        let password = password.map(Password::expose);
        let cancel = allowance.cancel.clone();
        let opened = unrar::Archive::open(
            path,
            mode,
            password,
            allowance.threads,
            allowance.memory,
            move || cancel.is_cancelled(),
        );
        match opened {
            Ok(archive) => {
                let solid = archive.is_solid();
                Ok(Self {
                    archive,
                    path: path.to_owned(),
                    memory: allowance.memory,
                    window: 0,
                    solid,
                })
            }
            Err(failed) => Err(OpenFailure {
                error: match failed.error {
                    unrar::Error::Open => Error::io(
                        IoOp::Read,
                        path,
                        std::io::Error::other("the file could not be opened"),
                    ),
                    other => map(other, path, 0, allowance.memory),
                },
                wants_password: failed.asked_password,
            }),
        }
    }

    /// Whether this is one of a set of volumes, and if so whether they are
    /// numbered `partN`.
    pub fn volume_set(&self) -> Option<bool> {
        self.archive
            .is_volume()
            .then(|| self.archive.numbered_volumes())
    }

    /// Whether the archive says it is the first of its set. Old ones do not.
    pub fn is_first_volume(&self) -> bool {
        self.archive.is_first_volume()
    }

    /// Whether the headers turned out to be encrypted.
    pub fn wants_password(&self) -> bool {
        self.archive.has_encrypted_headers() || self.archive.asked_password()
    }

    /// The next header, or `None` at the end. [`skip`](Self::skip) or
    /// [`read`](Self::read) must follow before the header after.
    pub fn next(&mut self) -> Result<Option<Item>, Failure> {
        let header = match self.archive.read_header() {
            Ok(Some(header)) => header,
            Ok(None) => return Ok(None),
            Err(error) => return Err(self.failure(error, false)),
        };
        self.window = header.window_size;
        match self.item(header) {
            Ok(item) => Ok(Some(item)),
            Err(error) => Err(self.failure(error, false)),
        }
    }

    /// Passes over the entry without decoding it.
    pub fn skip(&mut self) -> Result<(), Failure> {
        self.archive
            .skip()
            .map_err(|error| self.failure(error, false))
    }

    /// Decodes the entry into `sink`, which returns false to stop. The data is
    /// checked only when this returns without an error.
    pub fn read(&mut self, sink: impl FnMut(&[u8]) -> bool) -> Result<(), Failure> {
        self.archive.extract(sink).map_err(|error| {
            // After these UnRAR has moved on to the next header as usual.
            let kept = matches!(
                error,
                unrar::Error::BadData | unrar::Error::BadPassword | unrar::Error::UnknownFormat
            );
            self.failure(error, kept)
        })
    }

    pub fn set_password(&mut self, password: Option<&Password>) -> Result<(), Error> {
        self.archive
            .set_password(password.map(Password::expose))
            .map_err(|error| map(error, &self.path, self.window, self.memory))
    }

    /// Whether the password set opens the entry, if the archive can tell
    /// without decoding.
    pub fn check_password(&mut self) -> Result<Option<bool>, Error> {
        self.archive
            .check_password()
            .map_err(|error| map(error, &self.path, self.window, self.memory))
    }

    /// The largest dictionary to decode with from now on.
    pub fn set_window_limit(&mut self, bytes: u64) -> Result<(), Error> {
        self.archive
            .set_window_limit(bytes)
            .map_err(|error| map(error, &self.path, self.window, self.memory))
    }

    /// The target of a [`Kind::StoredSymlink`] just read.
    pub fn link_target(&mut self) -> Result<EntryPath, Failure> {
        match self.archive.link_data() {
            Ok(bytes) => Ok(EntryPath::from_bytes(bytes)),
            Err(error) => Err(self.failure(error, true)),
        }
    }

    fn failure(&mut self, error: unrar::Error, position_kept: bool) -> Failure {
        let missing = self.archive.missing_volume();
        let error = match missing {
            // Whatever else UnRAR says, this is the reason.
            Some(volume) => Error::MissingVolume {
                volume: file_name(&volume),
            },
            None => map(error, &self.path, self.window, self.memory),
        };
        let position_kept = position_kept && !matches!(error, Error::MissingVolume { .. });
        Failure {
            error,
            position_kept,
        }
    }

    fn item(&mut self, header: unrar::Header) -> Result<Item, unrar::Error> {
        let path = self.path_of(&header)?;
        let kind = match header.redirection {
            Some(unrar::Redirection::UnixSymlink) if !header.rar5 => Kind::StoredSymlink,
            Some(unrar::Redirection::UnixSymlink) => Kind::Symlink(target(&header.target.text)),
            Some(unrar::Redirection::WindowsSymlink | unrar::Redirection::Junction) => {
                // These hold Windows paths whatever made the archive. An
                // absolute one starts `\??\`, so it stays absolute here and
                // is refused.
                Kind::Symlink(target(&header.target.text.replace('\\', "/")))
            }
            Some(unrar::Redirection::HardLink) => Kind::Hardlink(target(&header.target.text)),
            Some(unrar::Redirection::FileCopy) => {
                Kind::Copy(separators(&header.target.text).into_owned())
            }
            Some(unrar::Redirection::Unknown) => Kind::Unknown,
            None if header.directory => Kind::Directory,
            None => Kind::File,
        };

        // RAR 4 stores local time with no zone.
        let civil = (!header.rar5 && header.mtime_ns.is_some()).then(|| civil(header.local_time));
        let stored = header.method == 0;
        let decoded = matches!(kind, Kind::File) && !stored;
        let method = if stored {
            Cow::Borrowed("store")
        } else {
            Cow::Owned(format!("m{}", header.method))
        };
        let method = match (header.encrypted, header.rar5, header.unpack_version) {
            (true, true, _) => Cow::Owned(format!("aes256+{method}")),
            (true, false, 29 | 36) => Cow::Owned(format!("aes128+{method}")),
            _ => method,
        };

        Ok(Item {
            path,
            size: header.unpacked_size,
            packed: header.packed_size,
            window: if decoded { header.window_size } else { 0 },
            may_use_ppmd: decoded && !header.rar5 && header.unpack_version >= 29,
            modified: header.mtime_ns.and_then(system_time),
            civil,
            // Elsewhere the attributes are those of Windows or DOS.
            unix_mode: header.unix_host.then_some(header.attributes & 0o7777),
            dos_attributes: (!header.unix_host).then_some(header.attributes),
            encrypted: header.encrypted,
            password_check: header.password_check,
            // RAR 1.5 does not say which files are solid.
            solid: header.solid || (self.solid && !header.rar5 && header.unpack_version <= 15),
            method,
            crc32: header.crc32,
            continued: header.continued,
            continues: header.continues,
            kind,
        })
    }

    fn path_of(&mut self, header: &unrar::Header) -> Result<EntryPath, unrar::Error> {
        let text = separators(&header.name.text).into_owned();
        // A RAR 4 name that was not stored as Unicode is in a code page the
        // archive does not say.
        let legacy = !header.rar5 && (!header.unicode_name || !text.is_ascii());
        let stored = if legacy {
            self.archive.raw_name()?
        } else {
            None
        };
        Ok(match stored {
            Some(raw) => legacy_name(
                raw,
                text,
                header.unicode_name,
                header.unix_host,
                std::env::consts::OS,
            ),
            None => EntryPath::from(text.as_str()),
        })
    }
}

/// The name of a RAR 4 entry, from its stored bytes and from `text`, which is
/// UnRAR's reading of them. `os` is [`std::env::consts::OS`], passed in so that
/// the rule of every system can be tested on any.
fn legacy_name(
    mut raw: Vec<u8>,
    text: String,
    unicode_name: bool,
    unix_host: bool,
    os: &str,
) -> EntryPath {
    // A Unicode name is followed by its encoded form.
    if let Some(end) = raw.iter().position(|&b| b == 0) {
        raw.truncate(end);
    }
    for byte in &mut raw {
        if *byte == b'\\' {
            *byte = b'/';
        }
    }
    if !unicode_name && !raw.is_ascii() {
        match std::str::from_utf8(&raw) {
            // Unix tools store the bytes of their locale, today UTF-8, which
            // UnRAR on Windows would read in the DOS code page.
            Ok(name) if unix_host => {
                // As UnRAR does with every other name.
                let name = if os == "windows" {
                    name.replace(':', "_")
                } else {
                    name.to_owned()
                };
                return EntryPath::decoded(raw, name);
            }
            // APFS takes only UTF-8, so such bytes are read as code page 437,
            // as for ZIP. UnRAR's reading is no use there: on macOS it stops at
            // the first byte that is not UTF-8.
            Err(_) if os == "macos" => {
                let name = cp437::decode(&raw);
                return EntryPath::decoded(raw, name);
            }
            // On other Unixes such bytes are written as they are.
            Err(_) if os != "windows" => return EntryPath::from_bytes(raw),
            _ => {}
        }
    }
    EntryPath::decoded(raw, text)
}

/// UnRAR gives names in the platform's separators.
fn separators(name: &str) -> Cow<'_, str> {
    if cfg!(windows) && name.contains('\\') {
        Cow::Owned(name.replace('\\', "/"))
    } else {
        Cow::Borrowed(name)
    }
}

fn target(text: &str) -> EntryPath {
    EntryPath::from(separators(text).as_ref())
}

fn system_time(nanoseconds: i64) -> Option<SystemTime> {
    let magnitude = Duration::from_nanos(nanoseconds.unsigned_abs());
    if nanoseconds >= 0 {
        UNIX_EPOCH.checked_add(magnitude)
    } else {
        UNIX_EPOCH.checked_sub(magnitude)
    }
}

fn civil([year, month, day, hour, minute, second]: [u32; 6]) -> CivilTime {
    let narrow = |field: u32| u8::try_from(field).unwrap_or(0);
    CivilTime {
        year: u16::try_from(year).unwrap_or(0),
        month: narrow(month),
        day: narrow(day),
        hour: narrow(hour),
        minute: narrow(minute),
        second: narrow(second),
    }
}

fn map(error: unrar::Error, archive: &Path, window: u64, memory: u64) -> Error {
    match error {
        unrar::Error::NoMemory | unrar::Error::LargeDictionary => {
            Error::LimitExceeded(Limit::Memory {
                needed: window,
                max: memory,
            })
        }
        unrar::Error::BadData => Error::Corrupt(Damage::Checksum),
        unrar::Error::BadArchive => Error::corrupt("not a valid RAR archive"),
        unrar::Error::UnknownFormat => Error::UnsupportedMethod {
            method: "newer than RAR 7".to_owned(),
        },
        unrar::Error::Open => Error::corrupt("a volume could not be opened"),
        unrar::Error::Read => Error::Truncated,
        unrar::Error::MissingPassword => Error::PasswordRequired,
        unrar::Error::BadPassword => Error::WrongPassword { certain: true },
        unrar::Error::Stopped => Error::Cancelled,
        unrar::Error::Path => Error::io(
            IoOp::Read,
            archive,
            std::io::Error::other("the path is not valid Unicode"),
        ),
        other => Error::corrupt(format!("UnRAR could not read it ({other:?})")),
    }
}

pub(super) fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// The first volume of the set `path` belongs to, by its name.
pub(super) fn first_volume(path: &Path, numbered: bool, cancel: &CancelToken) -> Option<PathBuf> {
    unrar::first_volume(path, numbered, &|| cancel.is_cancelled())
}

pub(super) fn next_volume(path: &Path, numbered: bool) -> Option<PathBuf> {
    unrar::next_volume(path, numbered)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "café.txt" in the DOS code page, which is not UTF-8.
    const DOS: &[u8] = b"dir\\caf\x82.txt";

    #[test]
    fn a_name_that_is_not_utf8_is_written_as_the_system_allows() {
        let name = |os| legacy_name(DOS.to_vec(), "dir/café.txt".into(), false, false, os);
        // Windows: UnRAR read it in the code page of the machine.
        assert_eq!(name("windows").as_str(), "dir/café.txt");
        // Linux and the like: the stored bytes are the name.
        for os in ["linux", "freebsd"] {
            assert!(!name(os).is_exact(), "{os}");
            assert_eq!(name(os).raw(), b"dir/caf\x82.txt", "{os}");
        }
        // macOS: code page 437, so that the name is one APFS takes.
        assert!(name("macos").is_exact());
        assert_eq!(name("macos").as_str(), "dir/café.txt");
    }

    #[test]
    fn utf8_from_unix_is_read_as_utf8_everywhere() {
        let name = |os| {
            let stored = "a:é".as_bytes().to_vec();
            legacy_name(stored, "misread".into(), false, true, os)
        };
        assert_eq!(name("windows").as_str(), "a_é");
        assert_eq!(name("linux").as_str(), "a:é");
        assert_eq!(name("macos").as_str(), "a:é");
    }
}
