//! Where to extract when the user does not say.

use std::ffi::OsString;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use crate::archive::Archive;
use crate::error::Result;
use crate::job::JobContext;
use crate::safety::{self, Rules};

/// Suffixes that are part of the format and not of the name.
const SUFFIXES: [&str; 8] = [
    ".tar.gz", ".tgz", ".tar", ".gz", ".zip", ".7z", ".rar", ".7z.001",
];

/// `parent` if the archive has at most one top-level item, so that it cannot
/// scatter files about; otherwise a folder in `parent` named after the archive.
///
/// This lists the archive, stopping at the second top-level item. A compressed
/// tar with a single top-level item is therefore read twice.
pub fn default_destination(
    archive: &mut dyn Archive,
    job: &JobContext,
    parent: &Path,
) -> Result<PathBuf> {
    let mut top: Option<Vec<u8>> = None;
    let mut several = false;
    archive.list(job, &mut |entry| {
        let path = entry.path.output_bytes();
        // An unsafe path will not be written, so it does not count.
        if let Ok(components) = safety::split_path(&path, Rules::NATIVE)
            && let Some(&first) = components.first()
        {
            match &top {
                None => top = Some(first.to_vec()),
                Some(seen) if seen != first => {
                    several = true;
                    return ControlFlow::Break(());
                }
                Some(_) => {}
            }
        }
        ControlFlow::Continue(())
    })?;
    Ok(if several {
        parent.join(folder_name(archive.path()))
    } else {
        parent.to_owned()
    })
}

/// The archive's file name without its archive suffix.
fn folder_name(archive: &Path) -> OsString {
    let name = archive.file_name().unwrap_or_default();
    let bytes = name.as_encoded_bytes();
    let stem = SUFFIXES
        .iter()
        .filter(|suffix| {
            bytes.len() > suffix.len()
                && bytes[bytes.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes())
        })
        .map(|suffix| suffix.len())
        .max()
        .map(|length| &bytes[..bytes.len() - length]);
    match stem {
        Some(stem) if !matches!(stem, b"." | b"..") => safety::os_name(stem),
        // A folder with the archive's own name would collide with it.
        _ => {
            let mut name = name.to_owned();
            name.push("_extracted");
            name
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_named_after_the_archive() {
        for (archive, folder) in [
            ("x/linux-6.tar.gz", "linux-6"),
            ("A.TGZ", "A"),
            ("a.7z.001", "a"),
            ("notes.zip", "notes"),
            ("noextension", "noextension_extracted"),
            (".zip", ".zip_extracted"),
            ("...zip", "...zip_extracted"),
        ] {
            assert_eq!(folder_name(Path::new(archive)), folder, "{archive}");
        }
    }
}
