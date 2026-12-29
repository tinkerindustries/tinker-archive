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
use reader::{AfterEnd, Input, TarReader};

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
        if reader.verify_end()?.trailing_data {
            job.warn(Warning::TrailingData);
        }
        Ok(())
    }

    fn extract(&mut self, job: &JobContext, selection: &Selection, sink: &Sink) -> Result<()> {
        // Getting past data costs decoding only when it is compressed.
        let compressed = self.format == Format::TarGz;
        let mut reader = self.reader(job)?;
        let after = sink.pipelined(|pipeline| {
            extract_entries(&mut reader, compressed, selection, sink, pipeline)
        })?;
        if after.trailing_data {
            job.warn(Warning::TrailingData);
        }
        Ok(())
    }
}

fn extract_entries(
    reader: &mut TarReader,
    compressed: bool,
    selection: &Selection,
    sink: &Sink,
    pipeline: &Pipeline<'_>,
) -> Result<AfterEnd> {
    let decoded = |bytes| if compressed { bytes } else { 0 };
    while let Some(entry) = reader.next_entry()? {
        sink.check()?;
        sink.discard(decoded(reader.take_overhead()))?;
        if selection.is_done_at(entry.index) {
            return Ok(AfterEnd::default());
        }
        if !selection.contains(&entry) {
            sink.pass_over()?;
        } else if let Some(ticket) = sink.claim(&entry)? {
            let mut output = pipeline.open(ticket)?;
            if output.wants_data()
                && let Err(error) = output.copy_from(&mut reader.data())?
            {
                return Err(reader.read_error(error));
            }
            output.finish()?;
        }
        // Whatever was not read is decoded on the way to the next entry.
        sink.discard(decoded(reader.unread()))?;
    }
    let after = reader.verify_end()?;
    sink.discard(decoded(
        reader.take_overhead().saturating_add(after.decoded),
    ))?;
    Ok(after)
}
