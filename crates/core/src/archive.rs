//! What a format backend implements, and how a front end drives it.

use std::collections::BTreeSet;
use std::io::Read;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::detect::{Format, detect, detect_stream};
use crate::entry::Entry;
use crate::error::{Error, Result};
use crate::formats;
use crate::job::JobContext;
use crate::sink::{Report, Sink};

/// Opens archives of one kind.
pub trait Backend: Sync {
    /// Opens the archive at `path`, which detection says is `format`. For a
    /// split archive `path` may be any of its volumes.
    ///
    /// Read what listing needs and no more. A format that encrypts its headers
    /// asks for a password here, with [`JobContext::unlock`].
    fn open(&self, path: &Path, format: Format, job: &JobContext) -> Result<Box<dyn Archive>>;

    /// Opens an archive that arrives as a stream. Only for formats that can be
    /// read from the front without seeking.
    fn open_stream(
        &self,
        reader: Box<dyn Read + Send>,
        format: Format,
        job: &JobContext,
    ) -> Result<Box<dyn Archive>> {
        let _ = (reader, job);
        Err(Error::NeedsSeek { format })
    }
}

/// An open archive.
pub trait Archive: Send {
    /// What detection found.
    fn format(&self) -> Format;

    /// The file that was opened, the first volume of a split archive. `None`
    /// for a stream.
    fn path(&self) -> Option<&Path>;

    /// Every file the archive is made of.
    fn volumes(&self) -> Vec<PathBuf> {
        self.path().map(Path::to_owned).into_iter().collect()
    }

    /// Bytes of the archive, all volumes together, if known. The compression
    /// ratio limit and the progress bar are measured against it.
    fn input_size(&self) -> Option<u64>;

    /// Whether extracting checks the contents against a checksum or the like,
    /// so that a successful test says they are intact.
    fn verifies_content(&self) -> bool {
        true
    }

    /// Whether listing reads an index, not the whole archive, so that it can be
    /// done first to plan an extraction.
    fn lists_cheaply(&self) -> bool;

    /// Calls `visit` for every entry in archive order, until it says to stop.
    ///
    /// Of an archive with a [`path`](Self::path) it may be called again, and
    /// before [`extract`](Self::extract). A stream is read once: whichever of
    /// the two comes second fails with [`Error::NeedsSeek`].
    fn list(
        &mut self,
        job: &JobContext,
        visit: &mut dyn FnMut(&Entry) -> ControlFlow<()>,
    ) -> Result<()>;

    /// [`list`](Self::list) when only the sizes are wanted, before an extraction
    /// into a folder already chosen. A backend may leave out what it would have
    /// to decode in order to list, such as the target of a link, which then shows
    /// as a file: extraction decodes it, and counts it against the limits.
    fn list_sizes(
        &mut self,
        job: &JobContext,
        visit: &mut dyn FnMut(&Entry) -> ControlFlow<()>,
    ) -> Result<()> {
        self.list(job, visit)
    }

    /// Puts the selected entries into `sink`.
    ///
    /// Returns an error only for what ends the whole archive. Failures of
    /// single entries are recorded in the sink, and the others carry on.
    fn extract(&mut self, job: &JobContext, selection: &Selection, sink: &Sink) -> Result<()>;
}

/// Detects the format of `path` and opens it.
pub fn open(path: &Path, job: &JobContext) -> Result<Box<dyn Archive>> {
    job.check_cancelled()?;
    let format = detect(path)?;
    formats::backend(format).open(path, format, job)
}

/// Detects the format of a stream and opens it. It works for tar, tar.gz and
/// gzip; other formats give [`Error::NeedsSeek`].
pub fn open_stream(reader: Box<dyn Read + Send>, job: &JobContext) -> Result<Box<dyn Archive>> {
    job.check_cancelled()?;
    let (format, reader) = detect_stream(reader)?;
    formats::backend(format).open_stream(reader, format, job)
}

/// Which entries to extract.
#[derive(Clone, Default)]
pub enum Selection {
    /// Every entry.
    #[default]
    All,
    /// The entries with these [`Entry::index`] values.
    Indices(BTreeSet<u64>),
    /// The entries the function accepts. It may be called more than once for an
    /// entry, so it should give the same answer each time.
    Filter(Arc<dyn Fn(&Entry) -> bool + Send + Sync>),
}

impl std::fmt::Debug for Selection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::All => f.write_str("All"),
            Self::Indices(indices) => f.debug_tuple("Indices").field(indices).finish(),
            Self::Filter(_) => f.write_str("Filter"),
        }
    }
}

impl Selection {
    /// Whether `entry` is wanted.
    pub fn contains(&self, entry: &Entry) -> bool {
        match self {
            Self::All => true,
            Self::Indices(indices) => indices.contains(&entry.index),
            Self::Filter(filter) => filter(entry),
        }
    }

    /// Whether nothing at `index` or after it is wanted, so that a sequential
    /// reader can stop.
    pub fn is_done_at(&self, index: u64) -> bool {
        match self {
            Self::All | Self::Filter(_) => false,
            Self::Indices(indices) => indices.last().is_none_or(|&last| index > last),
        }
    }
}

/// The result of running an archive into a sink.
#[derive(Debug)]
pub struct Outcome {
    /// What was done, including the entries that failed.
    pub report: Report,
    /// What ended the archive early, if something did.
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
    mut sink: Sink,
) -> Outcome {
    // Also for a sink the caller built, so that its journal does not take
    // another archive's entries for this one's.
    sink.reading(archive);
    let extraction = archive.extract(job, selection, &sink);
    sink.finish(extraction)
}
