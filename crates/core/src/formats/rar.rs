//! RAR. Not built yet (phase 4).

use std::fs::File;
use std::path::Path;

use crate::archive::{Archive, Backend};
use crate::detect::Format;
use crate::error::{Error, Result};
use crate::job::JobContext;

pub(crate) struct RarBackend;

/// Whether the first bytes of a file are those of RAR 4 or RAR 5 and later.
pub(crate) fn probe(head: &[u8]) -> bool {
    head.starts_with(b"Rar!\x1a\x07\x00") || head.starts_with(b"Rar!\x1a\x07\x01\x00")
}

/// Looks for a RAR archive that does not start at the beginning of the file,
/// such as a self-extracting one.
pub(crate) fn probe_unmarked(_path: &Path, _file: &mut File) -> Result<bool> {
    Ok(false)
}

impl Backend for RarBackend {
    fn open(&self, _path: &Path, _format: Format, _job: &JobContext) -> Result<Box<dyn Archive>> {
        Err(Error::unsupported("RAR archives are not supported yet"))
    }
}
