//! The tinker-archive engine. It extracts archives and never creates them.
//!
//! A front end [`open`]s an archive, then lists it, or runs it into a [`Sink`]:
//!
//! ```no_run
//! use tinker_archive_core as core;
//!
//! # fn main() -> Result<(), core::Error> {
//! let job = core::JobContext::new();
//! let mut archive = core::open("photos.tar.gz".as_ref(), &job)?;
//! let options = core::SinkOptions::for_archive(archive.as_ref());
//! let sink = core::Sink::extract("photos".as_ref(), options, &job)?;
//! let outcome = core::run(archive.as_mut(), &job, &core::Selection::All, sink);
//! println!("{} files, {} failed", outcome.report.files, outcome.report.failed);
//! # Ok(())
//! # }
//! ```
//!
//! `docs/architecture.md` explains how to add a format.

mod archive;
mod default_destination;
mod detect;
mod entry;
mod error;
mod formats;
mod input;
mod job;
mod safety;
pub mod schedule;
mod sink;
mod util;

pub use archive::{Archive, Backend, Outcome, Selection, open, run};
pub use default_destination::default_destination;
pub use detect::{Format, detect};
pub use entry::{Entry, EntryKind, EntryPath};
pub use error::{Error, ErrorKind, Limit, Result, UnsafeReason};
pub use input::InputReader;
pub use job::{
    CancelToken, DEFAULT_MEMORY_BUDGET, JobContext, MemoryBudget, MemoryReservation, Password,
    PasswordProvider, PasswordRequest, Progress, ProgressSnapshot,
};
pub use sink::{
    EntryWriter, Failure, Limits, Overwrite, Pipeline, Report, Sink, SinkOptions, Ticket,
};
