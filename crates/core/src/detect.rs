//! Format detection. Content decides; the extension only breaks ties.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::error::{Error, Result};
use crate::formats::{gzip, rar, sevenz, tar, zip};

/// An archive format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Format {
    /// ZIP and its relatives (jar, apk, docx, ...).
    Zip,
    /// 7z.
    SevenZ,
    /// RAR 4, 5 and 7.
    Rar,
    /// An uncompressed tar.
    Tar,
    /// One gzip-compressed file.
    Gzip,
    /// A gzip-compressed tar, treated as one archive.
    TarGz,
}

impl Format {
    /// A short lower-case name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::SevenZ => "7z",
            Self::Rar => "rar",
            Self::Tar => "tar",
            Self::Gzip => "gzip",
            Self::TarGz => "tar.gz",
        }
    }
}

/// Works out what `path` is from its first bytes.
pub fn detect(path: &Path) -> Result<Format> {
    let context = || format!("reading {}", path.display());
    let mut file = File::open(path).map_err(|e| Error::io(context(), e))?;
    let metadata = file.metadata().map_err(|e| Error::io(context(), e))?;
    if !metadata.is_file() {
        return Err(Error::unsupported("not a file"));
    }
    let head = read_block(&mut file).map_err(|e| Error::io(context(), e))?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();

    if zip::probe(&head) {
        return Ok(Format::Zip);
    }
    if sevenz::probe(&head) {
        return Ok(Format::SevenZ);
    }
    if rar::probe(&head) {
        return Ok(Format::Rar);
    }
    if gzip::probe(&head) {
        file.seek(SeekFrom::Start(0))
            .map_err(|e| Error::io(context(), e))?;
        return Ok(inside_gzip(file, &name));
    }
    if tar::probe(&head) {
        return Ok(Format::Tar);
    }
    // An empty tar is nothing but zeros.
    let empty_tar = !head.is_empty() && head.iter().all(|&b| b == 0);
    // Archives with something else in front, such as self-extracting ones.
    if zip::probe_unmarked(path, &mut file)? {
        return Ok(Format::Zip);
    }
    if sevenz::probe_unmarked(path, &mut file)? {
        return Ok(Format::SevenZ);
    }
    if rar::probe_unmarked(path, &mut file)? {
        return Ok(Format::Rar);
    }
    // A damaged tar gets a better error from the tar reader than from here.
    if empty_tar && name.ends_with(".tar") || !head.is_empty() && name.ends_with(".tar") {
        return Ok(Format::Tar);
    }
    for (magic, what) in [
        (&b"\xfd7zXZ\0"[..], "xz"),
        (b"\x28\xb5\x2f\xfd", "zstd"),
        (b"BZh", "bzip2"),
    ] {
        if head.starts_with(magic) {
            return Err(Error::unsupported(format!(
                "{what} compression is not supported yet"
            )));
        }
    }
    Err(Error::unsupported("not a recognised archive"))
}

fn read_block(reader: &mut impl Read) -> std::io::Result<Vec<u8>> {
    let mut block = Vec::with_capacity(tar::BLOCK);
    reader.take(tar::BLOCK as u64).read_to_end(&mut block)?;
    Ok(block)
}

/// Decompresses one block to see whether a tar is inside.
fn inside_gzip(file: File, name: &str) -> Format {
    let named_tar = name.ends_with(".tar.gz") || name.ends_with(".tgz");
    match read_block(&mut gzip::GzipStream::new(std::io::BufReader::new(file))) {
        Ok(block) if tar::probe(&block) => Format::TarGz,
        Ok(block) if named_tar && block.len() == tar::BLOCK && block.iter().all(|&b| b == 0) => {
            Format::TarGz
        }
        Ok(_) => Format::Gzip,
        // Damaged: whichever the name says will report it.
        Err(_) if named_tar => Format::TarGz,
        Err(_) => Format::Gzip,
    }
}
