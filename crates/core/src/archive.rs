//! What a format backend implements, and how a front end drives it.

use std::collections::BTreeSet;
use std::ops::ControlFlow;
use std::path::Path;

use crate::detect::{Format, detect};
use crate::entry::Entry;
use crate::error::{Error, Result};
use crate::formats;
use crate::job::JobContext;
use crate::sink::{Report, Sink};

/// Opens archives of one kind.
pub trait Backend: Sync {
    /// Opens the archive at `path`, which detection says is `format`.
    ///
    /// Read what listing needs and no more. A format that encrypts its headers
    /// asks [`JobContext::password`] here.
    fn open(&self, path: &Path, format: Format, job: &JobContext) -> Result<Box<dyn Archive>>;
}

/// An open archive.
pub trait Archive: Send {
    /// What detection found.
    fn format(&self) -> Format;

    /// The file that was opened (the first volume of a split archive).
    fn path(&self) -> &Path;

    /// Bytes of the archive, all volumes together. The compression ratio limit
    /// and the progress bar are measured against it.
    fn input_size(&self) -> u64;

    /// Calls `visit` for every entry in archive order, until it says to stop.
    /// It may be called again, and before [`extract`](Self::extract).
    fn list(
        &mut self,
        job: &JobContext,
        visit: &mut dyn FnMut(&Entry) -> ControlFlow<()>,
    ) -> Result<()>;

    /// Puts the selected entries into `sink`.
    ///
    /// Returns an error only for what stops the whole job. Failures of single
    /// entries are recorded in the sink, and the others carry on.
    fn extract(&mut self, job: &JobContext, selection: &Selection, sink: &Sink) -> Result<()>;
}

/// Detects the format of `path` and opens it.
pub fn open(path: &Path, job: &JobContext) -> Result<Box<dyn Archive>> {
    job.check_cancelled()?;
    let format = detect(path)?;
    formats::backend(format).open(path, format, job)
}

/// Which entries to extract.
#[derive(Clone, Debug, Default)]
pub enum Selection {
    /// Every entry.
    #[default]
    All,
    /// The entries with these [`Entry::index`] values.
    Indices(BTreeSet<u64>),
}

impl Selection {
    /// Whether the entry at `index` is wanted.
    pub fn contains(&self, index: u64) -> bool {
        match self {
            Self::All => true,
            Self::Indices(indices) => indices.contains(&index),
        }
    }

    /// Whether nothing at `index` or after it is wanted, so that a sequential
    /// reader can stop.
    pub fn is_done_at(&self, index: u64) -> bool {
        match self {
            Self::All => false,
            Self::Indices(indices) => indices.last().is_none_or(|&last| index > last),
        }
    }
}

/// The result of running an archive into a sink.
#[derive(Debug)]
pub struct Outcome {
    /// What was done, including the entries that failed.
    pub report: Report,
    /// What stopped the job, if something did.
    pub error: Option<Error>,
}

impl Outcome {
    /// Whether the job ran to the end and every entry worked.
    pub fn is_success(&self) -> bool {
        self.error.is_none() && self.report.is_clean()
    }
}

/// Extracts (or tests, depending on the sink) and finishes the sink.
pub fn run(
    archive: &mut dyn Archive,
    job: &JobContext,
    selection: &Selection,
    sink: Sink,
) -> Outcome {
    let result = archive.extract(job, selection, &sink);
    let error = result.and_then(|()| sink.check()).err();
    Outcome {
        report: sink.finish(),
        error,
    }
}
