//! Reading the archive file, with progress and cancellation.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::error::{Error, Result};
use crate::job::{CancelToken, JobContext, Progress};

/// An archive file that counts what is read into [`Progress::input_done`] and
/// fails reads once the job is cancelled.
///
/// Workers may each open their own. Wrap it in a `BufReader` for small reads.
pub struct InputReader {
    file: File,
    cancel: CancelToken,
    progress: Arc<Progress>,
}

impl InputReader {
    /// Opens `path`.
    pub fn open(path: &Path, job: &JobContext) -> Result<Self> {
        let file =
            File::open(path).map_err(|e| Error::io(format!("opening {}", path.display()), e))?;
        Ok(Self {
            file,
            cancel: job.cancel_token().clone(),
            progress: job.progress().clone(),
        })
    }

    /// The file itself, for its metadata.
    pub fn file(&self) -> &File {
        &self.file
    }
}

impl Read for InputReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.cancel.check()?;
        let read = self.file.read(buffer)?;
        self.progress
            .input_done
            .fetch_add(read as u64, Ordering::Relaxed);
        Ok(read)
    }
}

impl Seek for InputReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.file.seek(to)
    }
}

impl Progress {
    /// Zeroes the counters for a new listing or extraction of `input_total`
    /// bytes. A backend calls it first thing.
    pub fn start(&self, input_total: u64) {
        for counter in [
            &self.input_done,
            &self.output_total,
            &self.output_done,
            &self.entries_total,
            &self.entries_done,
        ] {
            counter.store(0, Ordering::Relaxed);
        }
        self.input_total.store(input_total, Ordering::Relaxed);
    }
}
