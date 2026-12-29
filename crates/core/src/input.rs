//! Reading the archive, with progress and cancellation.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::error::{Error, IoOp, Result};
use crate::job::{CancelToken, JobContext, Progress};

enum Source {
    File(File, PathBuf),
    Stream(Box<dyn Read + Send>),
}

/// Archive input that counts what is read into [`Progress::input_done`] and
/// fails reads once the job is cancelled.
///
/// Workers may each open their own. Wrap it in a `BufReader` for small reads.
pub struct InputReader {
    source: Source,
    cancel: CancelToken,
    progress: Arc<Progress>,
}

impl InputReader {
    /// Opens the file at `path`.
    pub fn open(path: &Path, job: &JobContext) -> Result<Self> {
        let file = File::open(path).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => Error::NotFound,
            _ => Error::io(IoOp::Read, path, e),
        })?;
        Ok(Self::new(Source::File(file, path.to_owned()), job))
    }

    /// Reads a stream, which cannot seek.
    pub fn stream(reader: Box<dyn Read + Send>, job: &JobContext) -> Self {
        Self::new(Source::Stream(reader), job)
    }

    fn new(source: Source, job: &JobContext) -> Self {
        Self {
            source,
            cancel: job.cancel_token().clone(),
            progress: job.progress().clone(),
        }
    }

    /// The size of the file. `None` for a stream.
    pub fn size(&self) -> Result<Option<u64>> {
        match &self.source {
            Source::File(file, path) => file
                .metadata()
                .map(|m| Some(m.len()))
                .map_err(|e| Error::io(IoOp::Read, path, e)),
            Source::Stream(_) => Ok(None),
        }
    }
}

impl Read for InputReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.cancel.check()?;
        let read = match &mut self.source {
            Source::File(file, _) => file.read(buffer)?,
            Source::Stream(reader) => reader.read(buffer)?,
        };
        self.progress
            .input_done
            .fetch_add(read as u64, Ordering::Relaxed);
        Ok(read)
    }
}

impl Seek for InputReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        match &mut self.source {
            Source::File(file, _) => file.seek(to),
            Source::Stream(_) => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "a stream cannot seek",
            )),
        }
    }
}
