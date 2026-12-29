//! Tar: v7, ustar, pax and GNU, alone or inside gzip. Sparse files are reported
//! as unsupported.

mod header;
mod reader;

use std::io::BufReader;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use crate::archive::{Archive, Backend, Selection};
use crate::detect::Format;
use crate::entry::Entry;
use crate::error::{Error, Result};
use crate::formats::gzip::{GzipStream, INPUT_BUFFER};
use crate::input::InputReader;
use crate::job::JobContext;
use crate::sink::{Pipeline, Sink};

pub(crate) use header::BLOCK;
use reader::{TarInput, TarReader};

/// Whether a block is a tar header.
pub(crate) fn probe(block: &[u8]) -> bool {
    let Ok(block) = <&[u8; BLOCK]>::try_from(block) else {
        return false;
    };
    &block[257..262] == b"ustar" || header::Header(block).checksum_matches()
}

pub(crate) struct TarBackend;

impl Backend for TarBackend {
    fn open(&self, path: &Path, format: Format, job: &JobContext) -> Result<Box<dyn Archive>> {
        let input = InputReader::open(path, job)?;
        let size = input
            .file()
            .metadata()
            .map_err(|e| Error::io(format!("reading {}", path.display()), e))?
            .len();
        Ok(Box::new(TarArchive {
            path: path.to_owned(),
            format,
            size,
        }))
    }
}

struct TarArchive {
    path: PathBuf,
    format: Format,
    size: u64,
}

/// The two places a tar can come from.
enum Input {
    Plain(BufReader<InputReader>),
    Gzip(Box<GzipStream<BufReader<InputReader>>>),
}

impl TarArchive {
    fn reader(&self, job: &JobContext) -> Result<TarReader<Input>> {
        job.progress().start(self.size);
        let input = InputReader::open(&self.path, job)?;
        let input = if self.format == Format::TarGz {
            let input = BufReader::with_capacity(INPUT_BUFFER, input);
            Input::Gzip(Box::new(GzipStream::new(input)))
        } else {
            Input::Plain(BufReader::with_capacity(INPUT_BUFFER, input))
        };
        Ok(TarReader::new(input))
    }
}

impl Archive for TarArchive {
    fn format(&self) -> Format {
        self.format
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn input_size(&self) -> u64 {
        self.size
    }

    fn list(
        &mut self,
        job: &JobContext,
        visit: &mut dyn FnMut(&Entry) -> ControlFlow<()>,
    ) -> Result<()> {
        let mut reader = self.reader(job)?;
        while let Some(entry) = reader.next_entry()? {
            job.check_cancelled()?;
            if visit(&entry).is_break() {
                return Ok(());
            }
        }
        reader.verify_end()
    }

    fn extract(&mut self, job: &JobContext, selection: &Selection, sink: &Sink) -> Result<()> {
        let reader = self.reader(job)?;
        sink.pipelined(|pipeline| extract_entries(reader, selection, sink, pipeline))
    }
}

fn extract_entries<R: TarInput>(
    mut reader: TarReader<R>,
    selection: &Selection,
    sink: &Sink,
    pipeline: &Pipeline<'_>,
) -> Result<()> {
    while let Some(entry) = reader.next_entry()? {
        sink.check()?;
        if selection.is_done_at(entry.index) {
            return Ok(());
        }
        if !selection.contains(entry.index) {
            continue;
        }
        // A refused entry's data is skipped by the reader.
        let Some(ticket) = sink.claim(&entry)? else {
            continue;
        };
        let mut output = pipeline.open(ticket)?;
        if output.wants_data() {
            output.copy_from(&mut reader.data())?;
        }
        output.finish()?;
    }
    reader.verify_end()
}
