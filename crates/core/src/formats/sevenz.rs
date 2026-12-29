//! 7z. Not built yet (phase 3).

use std::fs::File;
use std::path::Path;

use crate::archive::{Archive, Backend};
use crate::detect::Format;
use crate::error::{Error, Result};
use crate::job::JobContext;

pub(crate) struct SevenZBackend;

/// Whether the first bytes of a file are those of a 7z archive.
pub(crate) fn probe(head: &[u8]) -> bool {
    head.starts_with(b"7z\xbc\xaf\x27\x1c")
}

/// Looks for a 7z archive that does not start at the beginning of the file, or
/// whose name is all that identifies it.
pub(crate) fn probe_unmarked(_path: &Path, _file: &mut File) -> Result<bool> {
    Ok(false)
}

impl Backend for SevenZBackend {
    fn open(&self, _path: &Path, _format: Format, _job: &JobContext) -> Result<Box<dyn Archive>> {
        Err(Error::unsupported("7z archives are not supported yet"))
    }
}
