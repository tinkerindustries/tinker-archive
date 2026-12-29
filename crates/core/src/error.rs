//! The one error type. Front ends match on [`Error::kind`].

use std::io;
use std::sync::Arc;

/// Shorthand for results with [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Why an entry was refused. See the safety rules in `docs/PLAN.md`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum UnsafeReason {
    /// The path starts at a root, including UNC and device paths.
    AbsolutePath,
    /// The path has a `..` component.
    ParentComponent,
    /// The path has a `:` (drive letter or alternate data stream) on Windows.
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

impl std::fmt::Display for UnsafeReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::AbsolutePath => "the path is absolute",
            Self::ParentComponent => "the path contains '..'",
            Self::ColonInName => "the path contains ':' (a drive letter or data stream)",
            Self::ReservedName => "the name is reserved by Windows",
            Self::TrailingDotOrSpace => "the name ends with a dot or a space",
            Self::InvalidCharacter => "the name contains a character that is not allowed",
            Self::EmptyName => "the name is empty",
            Self::TooLong => "the path is too long or too deep",
            Self::ThroughLink => "the path goes through a link",
            Self::AbsoluteLinkTarget => "the link target is absolute",
            Self::LinkOutsideDestination => "the link target leaves the destination",
            Self::LinkLoop => "the link target loops",
        })
    }
}

/// Which configured limit stopped the job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Limit {
    /// Total bytes of output.
    TotalBytes,
    /// Number of entries.
    Entries,
    /// Output bytes per input byte.
    CompressionRatio,
    /// The memory budget is too small for what the archive needs.
    Memory,
    /// A header or metadata record is larger than the parser accepts.
    Metadata,
}

impl std::fmt::Display for Limit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::TotalBytes => "total output size",
            Self::Entries => "number of entries",
            Self::CompressionRatio => "compression ratio",
            Self::Memory => "memory budget",
            Self::Metadata => "size of archive metadata",
        })
    }
}

/// Every error the engine reports.
#[derive(Clone, Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The data is encrypted and no password was supplied.
    #[error("a password is required")]
    PasswordRequired,
    /// The supplied password does not open the data.
    #[error("wrong password")]
    WrongPassword,
    /// The archive does not follow its format, or a checksum does not match.
    #[error("corrupt archive: {0}")]
    Corrupt(String),
    /// A format, compression method or entry type that is not supported.
    #[error("unsupported: {0}")]
    Unsupported(String),
    /// The entry would break a safety rule, so it was not written.
    #[error("unsafe entry: {0}")]
    Unsafe(UnsafeReason),
    /// A configured limit was reached.
    #[error("limit exceeded: {0}")]
    LimitExceeded(Limit),
    /// Something is already at the output path and the overwrite policy keeps it.
    #[error("already exists")]
    AlreadyExists,
    /// The operating system reported an error.
    #[error("{context}: {source}")]
    Io {
        /// What was being done.
        context: String,
        /// The error from the operating system.
        #[source]
        source: Arc<io::Error>,
    },
    /// The job was cancelled.
    #[error("cancelled")]
    Cancelled,
}

/// The category of an [`Error`], without its details.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// See [`Error::PasswordRequired`].
    PasswordRequired,
    /// See [`Error::WrongPassword`].
    WrongPassword,
    /// See [`Error::Corrupt`].
    Corrupt,
    /// See [`Error::Unsupported`].
    Unsupported,
    /// See [`Error::Unsafe`].
    UnsafeEntry,
    /// See [`Error::LimitExceeded`].
    LimitExceeded,
    /// See [`Error::AlreadyExists`].
    AlreadyExists,
    /// See [`Error::Io`].
    Io,
    /// See [`Error::Cancelled`].
    Cancelled,
}

impl ErrorKind {
    /// A stable lower-case identifier, for machine-readable output.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PasswordRequired => "password-required",
            Self::WrongPassword => "wrong-password",
            Self::Corrupt => "corrupt",
            Self::Unsupported => "unsupported",
            Self::UnsafeEntry => "unsafe-entry",
            Self::LimitExceeded => "limit-exceeded",
            Self::AlreadyExists => "already-exists",
            Self::Io => "io",
            Self::Cancelled => "cancelled",
        }
    }
}

impl Error {
    /// The category of this error.
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::PasswordRequired => ErrorKind::PasswordRequired,
            Self::WrongPassword => ErrorKind::WrongPassword,
            Self::Corrupt(_) => ErrorKind::Corrupt,
            Self::Unsupported(_) => ErrorKind::Unsupported,
            Self::Unsafe(_) => ErrorKind::UnsafeEntry,
            Self::LimitExceeded(_) => ErrorKind::LimitExceeded,
            Self::AlreadyExists => ErrorKind::AlreadyExists,
            Self::Io { .. } => ErrorKind::Io,
            Self::Cancelled => ErrorKind::Cancelled,
        }
    }

    /// A [`Error::Corrupt`] with a message.
    pub fn corrupt(message: impl Into<String>) -> Self {
        Self::Corrupt(message.into())
    }

    /// A [`Error::Unsupported`] with a message.
    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::Unsupported(message.into())
    }

    /// An [`Error::Io`]. `context` says what was being done.
    pub fn io(context: impl Into<String>, source: io::Error) -> Self {
        Self::Io {
            context: context.into(),
            source: Arc::new(source),
        }
    }

    /// Classifies an error that came out of reading or decoding archive data.
    ///
    /// An [`Error`] that was carried through `io::Error` (by cancellation, or by a
    /// reader of ours) comes back unchanged. Invalid or truncated data becomes
    /// [`Error::Corrupt`]; anything else is [`Error::Io`].
    pub fn from_read(error: io::Error) -> Self {
        if let Some(inner) = error.get_ref().and_then(|e| e.downcast_ref::<Error>()) {
            return inner.clone();
        }
        match error.kind() {
            io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput => {
                Self::Corrupt(error.to_string())
            }
            io::ErrorKind::UnexpectedEof => Self::Corrupt("unexpected end of data".into()),
            _ => Self::io("reading the archive", error),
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
        assert_eq!(Error::from_read(carried).kind(), ErrorKind::Cancelled);
    }

    #[test]
    fn bad_data_is_corrupt_and_other_failures_are_io() {
        let eof = io::Error::from(io::ErrorKind::UnexpectedEof);
        assert_eq!(Error::from_read(eof).kind(), ErrorKind::Corrupt);
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        assert_eq!(Error::from_read(denied).kind(), ErrorKind::Io);
    }
}
