//! ZIP. Not built yet (phase 2).

use std::fs::File;
use std::path::Path;

use crate::archive::{Archive, Backend};
use crate::detect::Format;
use crate::error::{Error, Result};
use crate::job::JobContext;

pub(crate) struct ZipBackend;

/// Whether the first bytes of a file are those of a ZIP: a local header, an
/// empty central directory, or the marker of a split archive.
pub(crate) fn probe(head: &[u8]) -> bool {
    [b"PK\x03\x04", b"PK\x05\x06", b"PK\x07\x08"]
        .iter()
        .any(|magic| head.starts_with(*magic))
}

/// Looks for a ZIP that does not start at the beginning of the file, such as a
/// self-extracting one.
pub(crate) fn probe_unmarked(_path: &Path, _file: &mut File) -> Result<bool> {
    Ok(false)
}

impl Backend for ZipBackend {
    fn open(&self, _path: &Path, _format: Format, _job: &JobContext) -> Result<Box<dyn Archive>> {
        Err(Error::unsupported("ZIP archives are not supported yet"))
    }
}
