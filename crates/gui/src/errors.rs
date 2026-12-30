//! The engine's errors in the app's words (docs/design/gui.md, section 13).

use std::path::Path;

use tinker_archive_core::{Damage, Error, Existing, Guess, IoOp};

use crate::state::{Page, Stage};
use crate::strings as s;
use crate::text::{clean, clean_os, part_number};

/// The system's own words for what went wrong.
pub(crate) fn system_message(error: &std::io::Error) -> String {
    let text = error.to_string();
    // Rust adds the number, which says nothing to a reader.
    let text = text.split(" (os error").next().unwrap_or_default();
    s::sentence(text)
}

/// The reason beside one file that failed.
pub fn row_reason(error: &Error) -> String {
    match error {
        Error::UnsupportedMethod { method } => s::row_method(&clean(method).0),
        Error::UnsupportedEntry { what } => s::row_unsupported(what),
        Error::Corrupt(Damage::Checksum) => s::ROW_CHECKSUM.to_owned(),
        Error::Corrupt(Damage::Format(detail)) => s::row_damaged(&clean(detail).0),
        Error::Truncated => s::ROW_TRUNCATED.to_owned(),
        Error::PasswordRequired => s::ROW_PASSWORD_REQUIRED.to_owned(),
        Error::WrongPassword { .. } => s::ROW_WRONG_PASSWORD.to_owned(),
        Error::Unsafe(reason) => s::blocked(s::unsafe_reason(*reason)),
        Error::UnsafeLink { .. } => s::ROW_LINK_OUTSIDE.to_owned(),
        Error::LinkNotPermitted => s::ROW_LINK_NOT_PERMITTED.to_owned(),
        Error::Exists(Existing::Folder) => s::ROW_FOLDER_IN_THE_WAY.to_owned(),
        Error::Exists(_) => s::ROW_FILE_IN_THE_WAY.to_owned(),
        Error::NoSpace => s::ROW_NO_SPACE.to_owned(),
        Error::Io { source, .. } => s::row_write(&system_message(source)),
        other => s::sentence(&clean(&other.to_string()).0),
    }
}

fn guess_words(guess: Guess) -> Option<&'static str> {
    match guess {
        Guess::Pdf => Some("a PDF document"),
        Guess::Empty => Some("an empty file"),
        Guess::GitLfs => Some("a Git LFS pointer"),
        Guess::Program => Some("a program"),
        Guess::Text => Some("a text file"),
        _ => None,
    }
}

fn unsupported_words(format: &str) -> Option<&'static str> {
    match format {
        "ISO" => Some("a disc image (ISO)"),
        "DMG" => Some("a macOS disk image (DMG)"),
        "xz" => Some("an xz file"),
        "zstd" => Some("a zstd file"),
        "bzip2" => Some("a bzip2 file"),
        "CAB" => Some("a Windows cabinet (CAB)"),
        _ => None,
    }
}

fn page(heading: &str, body: String, hint: &str) -> Stage {
    Stage::CantOpen(Page {
        heading: heading.to_owned(),
        body,
        hint: hint.to_owned(),
    })
}

/// What the window shows when an archive as a whole could not be opened or read.
pub fn failed(error: &Error, archive: &Path) -> Stage {
    match error {
        Error::NotAnArchive {
            looks_like: Some(Guess::WebPage),
        } => page(s::WEB_PAGE, s::WEB_PAGE_BODY.to_owned(), ""),
        Error::NotAnArchive { looks_like } => page(
            s::NOT_AN_ARCHIVE,
            s::not_an_archive_body(looks_like.and_then(guess_words)),
            "",
        ),
        Error::UnsupportedFormat { format: "rar" } => {
            page(s::NOT_AN_ARCHIVE, s::NO_RAR.to_owned(), "")
        }
        Error::UnsupportedFormat { format } => page(
            s::NOT_AN_ARCHIVE,
            s::not_an_archive_body(unsupported_words(format)),
            "",
        ),
        Error::UnsupportedMethod { method } => {
            page(s::METHOD_HEADING, s::method_body(&clean(method).0), "")
        }
        Error::Corrupt(damage) => page(
            s::DAMAGED,
            s::sentence(&clean(&damage.to_string()).0),
            s::DAMAGED_HINT,
        ),
        Error::Truncated => page(s::DAMAGED, s::TRUNCATED_BODY.to_owned(), ""),
        Error::MissingVolume { volume } => Stage::MissingPart {
            part: part_number(volume),
            file: clean(volume).0,
        },
        Error::NotFound => page(s::MOVED_OR_DELETED, clean_os(archive.as_os_str()), ""),
        Error::Io {
            op: IoOp::Read,
            source,
            ..
        } => page(s::CANT_READ, system_message(source), s::CANT_READ_HINT),
        other => page(s::CANT_READ, s::sentence(&clean(&other.to_string()).0), ""),
    }
}

/// The message about a file that could not be removed.
pub fn removal(source: &std::io::Error) -> String {
    system_message(source)
}
