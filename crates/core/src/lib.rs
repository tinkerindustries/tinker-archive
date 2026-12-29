//! The tinker-archive engine. It extracts archives and never creates them.
//!
//! A front end [`open`]s an archive, then [`list`]s it, [`test()`]s it, or
//! [`extract()`]s it to a [`Destination`]:
//!
//! ```no_run
//! use tinker_archive_core as core;
//!
//! # fn main() -> Result<(), core::Error> {
//! let job = core::JobContext::new();
//! let path = std::path::Path::new("photos.tar.gz");
//! let mut archive = core::open(path, &job)?;
//! let destination = core::Destination::Auto {
//!     base: ".".into(),
//!     folder: core::folder_name(path, ".".as_ref()),
//! };
//! let options = core::SinkOptions::for_archive(archive.as_ref());
//! let outcome = core::extract(
//!     archive.as_mut(),
//!     &destination,
//!     &core::Selection::All,
//!     options,
//!     &job,
//! );
//! println!("{} files, {} failed", outcome.report.files, outcome.report.failed);
//! # Ok(())
//! # }
//! ```
//!
//! A front end that wants to drive the output itself builds a [`Sink`] and
//! calls [`run`]. `docs/architecture.md` explains how to add a format.

mod appledouble;
mod archive;
mod cp437;
mod detect;
mod entry;
mod error;
mod extract;
mod formats;
mod input;
mod job;
mod names;
mod password;
mod placement;
mod pool;
mod preflight;
mod safety;
pub mod schedule;
mod sink;
mod staging;
mod util;

pub use archive::{Archive, Backend, Outcome, Selection, open, open_stream, run};
pub use detect::{Format, Guess, detect};
pub use entry::{CivilTime, Entry, EntryKind, EntryPath};
pub use error::{Damage, Error, ErrorKind, Existing, IoOp, Limit, Result, UnsafeReason};
pub use extract::{Destination, extract, folder_name, list, test};
pub use input::InputReader;
pub use job::{
    CancelToken, JobContext, MemoryBudget, MemoryReservation, Progress, ProgressSnapshot, Warning,
    default_memory_budget,
};
pub use names::{archive_name, display_name, next_free_name};
pub use password::{Password, PasswordProvider, PasswordReply, PasswordRequest, Rejection, Trial};
pub use placement::{Placement, TopItems};
pub use pool::{JobPool, Place};
pub use preflight::{Clashes, DestinationInfo, check_destination, clashes};
pub use sink::{
    Conflict, ConflictResolver, Discarded, EntryEvent, EntryStatus, EntryWriter, Failure, Journal,
    Kept, KeptReason, Limits, Merged, Observer, Overwrite, Pipeline, Report, Resolution, Sink,
    SinkOptions, Ticket, TopLevel,
};
pub use staging::Staging;
