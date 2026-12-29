//! Tar: v7, ustar, pax and GNU, alone or inside gzip. Sparse files are reported
//! as unsupported.

mod header;
mod reader;

use std::fs;
use std::io::{BufReader, Read};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use crate::archive::{Archive, Backend, Selection};
use crate::detect::Format;
use crate::entry::Entry;
use crate::error::{Error, IoOp, Result};
use crate::formats::gzip::{GzipStream, INPUT_BUFFER};
use crate::input::InputReader;
use crate::job::{JobContext, Warning};
use crate::sink::{Pipeline, Sink};

pub(crate) use header::BLOCK;
use reader::{Input, TarReader};

/// Whether a block is a tar header.
pub(crate) fn probe(block: &[u8]) -> bool {
    let Ok(block) = <&[u8; BLOCK]>::try_from(block) else {
        return false;
    };
    &block[257..262] == b"ustar" || header::Header(block).checksum_matches()
}

pub(crate) struct TarBackend;

impl Backend for TarBackend {
    fn open(&self, path: &Path, format: Format, _job: &JobContext) -> Result<Box<dyn Archive>> {
        let size = fs::metadata(path)
            .map_err(|e| Error::io(IoOp::Read, path, e))?
            .len();
        Ok(Box::new(TarArchive {
            source: Source::File(path.to_owned()),
            format,
            size: Some(size),
        }))
    }

    fn open_stream(
        &self,
        reader: Box<dyn Read + Send>,
        format: Format,
        _job: &JobContext,
    ) -> Result<Box<dyn Archive>> {
        Ok(Box::new(TarArchive {
            source: Source::Stream(Some(reader)),
            format,
            size: None,
        }))
    }
}

enum Source {
    File(PathBuf),
    /// `None` once read.
    Stream(Option<Box<dyn Read + Send>>),
}

struct TarArchive {
    source: Source,
    format: Format,
    size: Option<u64>,
}

impl TarArchive {
    /// A reader at the start of the archive.
    fn reader(&mut self, job: &JobContext) -> Result<TarReader> {
        job.progress().start(self.size.unwrap_or(0));
        let format = self.format;
        let (input, name) = match &mut self.source {
            Source::File(path) => (InputReader::open(path, job)?, path.clone()),
            Source::Stream(stream) => {
                let stream = stream.take().ok_or(Error::NeedsSeek { format })?;
                (InputReader::stream(stream, job), PathBuf::from("stdin"))
            }
        };
        let input = BufReader::with_capacity(INPUT_BUFFER, input);
        let input = match (&self.source, format) {
            (_, Format::TarGz) => Input::Gzip(Box::new(GzipStream::new(input))),
            (Source::File(_), _) => Input::File(input),
            (Source::Stream(_), _) => Input::Stream(input),
        };
        Ok(TarReader::new(input, name))
    }
}

impl Archive for TarArchive {
    fn format(&self) -> Format {
        self.format
    }

    fn path(&self) -> Option<&Path> {
        match &self.source {
            Source::File(path) => Some(path),
            Source::Stream(_) => None,
        }
    }

    fn input_size(&self) -> Option<u64> {
        self.size
    }

    /// Gzip has a checksum; a tar has one for headers only.
    fn verifies_content(&self) -> bool {
        self.format == Format::TarGz
    }

    fn lists_cheaply(&self) -> bool {
        false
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
        if reader.verify_end()? {
            job.warn(Warning::TrailingData);
        }
        Ok(())
    }

    fn extract(&mut self, job: &JobContext, selection: &Selection, sink: &Sink) -> Result<()> {
        let mut reader = self.reader(job)?;
        let trailing_data =
            sink.pipelined(|pipeline| extract_entries(&mut reader, selection, sink, pipeline))?;
        if trailing_data {
            job.warn(Warning::TrailingData);
        }
        Ok(())
    }
}

/// Says whether there was data after the end that does not belong.
fn extract_entries(
    reader: &mut TarReader,
    selection: &Selection,
    sink: &Sink,
    pipeline: &Pipeline<'_>,
) -> Result<bool> {
    while let Some(entry) = reader.next_entry()? {
        sink.check()?;
        if selection.is_done_at(entry.index) {
            return Ok(false);
        }
        if !selection.contains(&entry) {
            continue;
        }
        // A refused entry's data is skipped by the reader.
        let Some(ticket) = sink.claim(&entry)? else {
            continue;
        };
        let mut output = pipeline.open(ticket)?;
        if output.wants_data()
            && let Err(error) = output.copy_from(&mut reader.data())?
        {
            return Err(reader.read_error(error));
        }
        output.finish()?;
    }
    reader.verify_end()
}
