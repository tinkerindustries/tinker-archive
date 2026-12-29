//! The licence notices of everything the binary ships, which About's `Licences` opens.

use std::fs;
use std::path::{Path, PathBuf};

use crate::platform;

/// Made by the build script from what cargo says goes into this binary.
pub const NOTICES: &str = include_str!(concat!(env!("OUT_DIR"), "/notices.txt"));

const NAME: &str = "licences.txt";

fn write(folder: &Path) -> std::io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    let path = folder.join(NAME);
    fs::write(&path, NOTICES)?;
    Ok(path)
}

/// Writes the notices beside the settings and opens them. A failure is silent.
pub fn show(folder: Option<&Path>) {
    if let Some(Ok(path)) = folder.map(write) {
        platform::open_file(&path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notices_name_what_must_be_named() {
        for wanted in [
            "Tinker Archive",
            "slint",
            "Atkinson Hyperlegible",
            "Phosphor",
        ] {
            assert!(NOTICES.contains(wanted), "{wanted}");
        }
        // UnRAR's licence goes with every binary that reads RAR.
        assert_eq!(NOTICES.contains("UnRAR source code"), cfg!(feature = "rar"),);
    }
}
