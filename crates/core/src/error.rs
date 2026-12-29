//! The one error type. Front ends match on [`Error::kind`] and take the data
//! from the variant; the `Display` text is a plain fallback.
//!
//! Scope is in how an error arrives: one that ended a single entry is in the
//! [`Report`](crate::Report) and goes to the [`Observer`](crate::Observer); one
//! that ended the archive is returned, as
//! [`Outcome::error`](crate::Outcome::error).

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::detect::{Format, Guess};

/// Shorthand for results with [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Why a name or a link was refused. See the safety rules in `docs/PLAN.md`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum UnsafeReason {
    /// The path starts at a root, including UNC paths.
    AbsolutePath,
    /// The path has a `..` component.
    ParentComponent,
    /// A Windows drive letter or device path.
    DriveOrDevice,
    /// A `:` elsewhere on Windows, which would name a data stream.
    ColonInName,
    /// A Windows device name such as `CON` or `NUL`.
    ReservedName,
    /// A component ends with a dot or a space, which Windows would strip.
    TrailingDotOrSpace,
    /// A character the platform does not allow in a file name.
    InvalidCharacter,
    /// The path is empty.
    EmptyName,
    /// The path is too long or too deeply nested.
    TooLong,
    /// The path goes through a symbolic link or junction.
    ThroughLink,
    /// A link whose target is an absolute path.
    AbsoluteLinkTarget,
    /// A link whose target leaves the destination.
    LinkOutsideDestination,
    /// A link whose target loops.
    LinkLoop,
}

impl UnsafeReason {
    /// A stable identifier, for machine-readable output.
    pub fn code(self) -> &'static str {
        match self {
            Self::AbsolutePath => "absolute_path",
            Self::ParentComponent => "parent_path",
            Self::DriveOrDevice => "device_or_drive",
            Self::ColonInName => "stream",
            Self::ReservedName => "reserved_name",
            Self::TrailingDotOrSpace => "trailing_dot_or_space",
            Self::InvalidCharacter => "invalid_character",
            Self::EmptyName => "empty_name",
            Self::TooLong => "too_long",
            Self::ThroughLink => "through_link",
            Self::AbsoluteLinkTarget | Self::LinkOutsideDestination | Self::LinkLoop => {
                "link_outside"
            }
        }
    }
}

impl std::fmt::Display for UnsafeReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::AbsolutePath => "it is an absolute path",
            Self::ParentComponent => "it points outside the folder",
            Self::DriveOrDevice => "it names a drive or device",
            Self::ColonInName => "it contains a colon",
            Self::ReservedName => "it is a name Windows reserves",
            Self::TrailingDotOrSpace => "it ends in a dot or space",
            Self::InvalidCharacter => "it contains a character that is not allowed",
            Self::EmptyName => "the name is empty",
            Self::TooLong => "it is too long or too deep",
            Self::ThroughLink => "it goes through a link",
            Self::AbsoluteLinkTarget => "the link target is absolute",
            Self::LinkOutsideDestination => "it leads outside the folder",
            Self::LinkLoop => "the link target loops",
        })
    }
}

/// Which limit stopped an archive, with the value it was set to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Limit {
    /// Total bytes of output.
    TotalBytes {
        /// The limit.
        max: u64,
        /// The bytes of output that broke it, or that the archive declares.
        output: u64,
    },
    /// Number of entries.
    Entries {
        /// The limit. The archive is stopped at the first entry past it.
        max: u64,
    },
    /// Output bytes per compressed byte read.
    Ratio {
        /// The limit.
        max: u64,
        /// The bytes of output that broke it, or that the archive declares.
        output: u64,
        /// The bytes of the archive they came from.
        input: u64,
    },
    /// Decoding needs more memory than the budget.
    Memory {
        /// Bytes needed.
        needed: u64,
        /// The budget.
        max: u64,
    },
    /// A header or metadata record larger than the parser accepts. Not
    /// configurable.
    Metadata {
        /// The limit.
        max: u64,
    },
}

impl std::fmt::Display for Limit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TotalBytes { max, .. } => write!(f, "more than {max} bytes of output"),
            Self::Entries { max } => write!(f, "more than {max} entries"),
            Self::Ratio { max, .. } => write!(f, "it expands more than {max} times"),
            Self::Memory { needed, max } => {
                write!(f, "it needs {needed} bytes of memory, more than {max}")
            }
            Self::Metadata { max } => write!(f, "a header record larger than {max} bytes"),
        }
    }
}

/// How the data is damaged.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Damage {
    /// A checksum does not match.
    Checksum,
    /// The archive does not follow its format; the text says how.
    Format(String),
}

impl std::fmt::Display for Damage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Checksum => f.write_str("checksum does not match"),
            Self::Format(detail) => f.write_str(detail),
        }
    }
}

/// What is already at the output path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Existing {
    /// A file or link.
    File,
    /// A folder, where a file or link was to go.
    Folder,
    /// A file, where a folder was needed.
    FileInTheWay,
}

/// What was being done when the operating system refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum IoOp {
    Read,
    Write,
    Create,
    Remove,
}

impl IoOp {
    /// The verb, in lower case.
    pub fn verb(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Create => "create",
            Self::Remove => "remove",
        }
    }
}

/// Every error the engine reports.
#[derive(Clone, Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// There is no such file.
    #[error("no such file")]
    NotFound,
    /// The path is a folder.
    #[error("this is a folder, not an archive")]
    IsDirectory,
    /// The content is not a known archive.
    #[error("not an archive")]
    NotAnArchive {
        /// What it looks like instead.
        looks_like: Option<Guess>,
    },
    /// A known kind of archive that cannot be read.
    #[error("{format} archives are not supported")]
    UnsupportedFormat {
        /// Its name, such as `zip` or `xz`.
        format: &'static str,
    },
    /// The format needs a file it can seek in.
    #[error("{} archives cannot be read from a pipe", format.name())]
    NeedsSeek {
        /// The format.
        format: Format,
    },
    /// A compression or encryption method that is not supported.
    #[error("compression method {method} is not supported")]
    UnsupportedMethod {
        /// Its name.
        method: String,
    },
    /// An entry that cannot be created, such as a device or a sparse file.
    #[error("{what} are not supported")]
    UnsupportedEntry {
        /// What, in the plural.
        what: &'static str,
    },
    /// The data is damaged.
    #[error("the archive is damaged ({0})")]
    Corrupt(Damage),
    /// The data stops before the archive says it should.
    #[error("the archive ends too early")]
    Truncated,
    /// A part of a split archive is missing.
    #[error("{volume} is missing")]
    MissingVolume {
        /// Its file name.
        volume: String,
    },
    /// The data is encrypted and no password was supplied.
    #[error("a password is needed")]
    PasswordRequired,
    /// No supplied password opens the data.
    #[error("wrong password{}", if *certain { "" } else { ", or the archive is damaged" })]
    WrongPassword {
        /// False if the format cannot tell a wrong password from damage.
        certain: bool,
    },
    /// A limit was reached.
    #[error("stopped: {0}")]
    LimitExceeded(Limit),
    /// The entry's name would break a safety rule, so it was not written.
    #[error("unsafe name, not extracted ({0})")]
    Unsafe(UnsafeReason),
    /// The link would leave the destination, so it was not made.
    #[error("link to {target} not created ({reason})")]
    UnsafeLink {
        /// Why.
        reason: UnsafeReason,
        /// The target as the archive gives it.
        target: String,
    },
    /// Windows did not allow creating a symbolic link.
    #[error("Windows did not allow creating a symbolic link")]
    LinkNotPermitted,
    /// Something is already at the output path and stays.
    #[error("{}", match .0 {
        Existing::File => "already exists",
        Existing::Folder => "a folder with that name already exists",
        Existing::FileInTheWay => "a file is in the way",
    })]
    Exists(Existing),
    /// The disk is full.
    #[error("the disk is full")]
    NoSpace,
    /// Any other error from the operating system.
    #[error("{}: cannot {} ({source})", path.display(), op.verb())]
    Io {
        /// What was being done.
        op: IoOp,
        /// To what.
        path: PathBuf,
        /// The error from the operating system.
        #[source]
        source: Arc<io::Error>,
    },
    /// The job was cancelled.
    #[error("cancelled")]
    Cancelled,
}

/// The category of an [`Error`], without its data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[allow(missing_docs)]
pub enum ErrorKind {
    NotFound,
    IsDirectory,
    NotAnArchive,
    UnsupportedFormat,
    NeedsSeek,
    UnsupportedMethod,
    UnsupportedEntry,
    Corrupt,
    Truncated,
    MissingVolume,
    PasswordRequired,
    WrongPassword,
    LimitExceeded,
    UnsafeName,
    UnsafeLink,
    LinkNotPermitted,
    Exists,
    NoSpace,
    Io,
    Cancelled,
}

impl ErrorKind {
    /// The identifier used in machine-readable output.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::IsDirectory => "is_directory",
            Self::NotAnArchive => "not_an_archive",
            Self::UnsupportedFormat => "unsupported_format",
            Self::NeedsSeek => "needs_seek",
            Self::UnsupportedMethod => "unsupported_method",
            Self::UnsupportedEntry => "unsupported_entry",
            Self::Corrupt => "corrupt",
            Self::Truncated => "truncated",
            Self::MissingVolume => "missing_volume",
            Self::PasswordRequired => "password_required",
            Self::WrongPassword => "wrong_password",
            Self::LimitExceeded => "limit_exceeded",
            Self::UnsafeName => "unsafe_name",
            Self::UnsafeLink => "unsafe_link",
            Self::LinkNotPermitted => "link_not_permitted",
            Self::Exists => "exists",
            Self::NoSpace => "no_space",
            Self::Io => "io",
            Self::Cancelled => "cancelled",
        }
    }
}

impl Error {
    /// The category of this error.
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::NotFound => ErrorKind::NotFound,
            Self::IsDirectory => ErrorKind::IsDirectory,
            Self::NotAnArchive { .. } => ErrorKind::NotAnArchive,
            Self::UnsupportedFormat { .. } => ErrorKind::UnsupportedFormat,
            Self::NeedsSeek { .. } => ErrorKind::NeedsSeek,
            Self::UnsupportedMethod { .. } => ErrorKind::UnsupportedMethod,
            Self::UnsupportedEntry { .. } => ErrorKind::UnsupportedEntry,
            Self::Corrupt(_) => ErrorKind::Corrupt,
            Self::Truncated => ErrorKind::Truncated,
            Self::MissingVolume { .. } => ErrorKind::MissingVolume,
            Self::PasswordRequired => ErrorKind::PasswordRequired,
            Self::WrongPassword { .. } => ErrorKind::WrongPassword,
            Self::LimitExceeded(_) => ErrorKind::LimitExceeded,
            Self::Unsafe(_) => ErrorKind::UnsafeName,
            Self::UnsafeLink { .. } => ErrorKind::UnsafeLink,
            Self::LinkNotPermitted => ErrorKind::LinkNotPermitted,
            Self::Exists(_) => ErrorKind::Exists,
            Self::NoSpace => ErrorKind::NoSpace,
            Self::Io { .. } => ErrorKind::Io,
            Self::Cancelled => ErrorKind::Cancelled,
        }
    }

    /// Damage that is not a checksum, described by `detail`.
    pub fn corrupt(detail: impl Into<String>) -> Self {
        Self::Corrupt(Damage::Format(detail.into()))
    }

    /// An operating system error. A full disk becomes [`Error::NoSpace`].
    pub fn io(op: IoOp, path: impl AsRef<Path>, source: io::Error) -> Self {
        if source.kind() == io::ErrorKind::StorageFull {
            return Self::NoSpace;
        }
        Self::Io {
            op,
            path: path.as_ref().to_owned(),
            source: Arc::new(source),
        }
    }

    /// Classifies an error that came out of reading or decoding archive data.
    /// `archive` names the input if the operating system is at fault.
    ///
    /// An [`Error`] that was carried through `io::Error` (by cancellation, or by
    /// a reader of ours) comes back unchanged. Data that ends early becomes
    /// [`Error::Truncated`], invalid data [`Error::Corrupt`].
    pub fn from_read(error: io::Error, archive: &Path) -> Self {
        if let Some(inner) = error.get_ref().and_then(|e| e.downcast_ref::<Error>()) {
            return inner.clone();
        }
        match error.kind() {
            io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput => {
                let detail = error.to_string();
                if detail.contains("checksum") {
                    Self::Corrupt(Damage::Checksum)
                } else {
                    Self::corrupt(detail)
                }
            }
            io::ErrorKind::UnexpectedEof => Self::Truncated,
            _ => Self::io(IoOp::Read, archive, error),
        }
    }
}

impl From<Error> for io::Error {
    fn from(error: Error) -> Self {
        io::Error::other(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_survive_a_trip_through_io_error() {
        let carried: io::Error = Error::Cancelled.into();
        let back = Error::from_read(carried, Path::new("a"));
        assert_eq!(back.kind(), ErrorKind::Cancelled);
    }

    #[test]
    fn read_errors_are_classified() {
        for (from, to) in [
            (io::ErrorKind::UnexpectedEof, ErrorKind::Truncated),
            (io::ErrorKind::InvalidData, ErrorKind::Corrupt),
            (io::ErrorKind::PermissionDenied, ErrorKind::Io),
            (io::ErrorKind::StorageFull, ErrorKind::NoSpace),
        ] {
            let error = Error::from_read(from.into(), Path::new("a"));
            assert_eq!(error.kind(), to);
        }
    }
}
