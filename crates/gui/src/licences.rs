//! The licence notices of everything the app and `tka` ship, which About's `Licences` opens. The build script makes
//! them, and fails if a crate comes without a licence text that it cannot supply: see `notices.rs` beside it.

use std::fs;
use std::path::{Path, PathBuf};

use crate::platform;

/// Made by the build script from what cargo says goes into the two programs.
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
    fn the_notices_cover_both_programs_and_every_crate() {
        // The first is linked by `tka` alone, the second by the app alone.
        for wanted in ["\nclap ", "\nslint "] {
            assert!(NOTICES.contains(wanted), "{wanted:?}");
        }
        for wanted in [
            "Slint Royalty-free Desktop, Mobile, and Web Applications License",
            "carry no licence text of their own",
            "Copyright notices for The Rust Standard Library",
        ] {
            assert!(NOTICES.contains(wanted), "{wanted}");
        }
        // Built by the compiler and not linked, so not listed.
        assert!(!NOTICES.contains("\nslint-macros "));
        // Slint's other licences are not the ones it is used under.
        assert!(!NOTICES.contains("GNU GENERAL PUBLIC LICENSE"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_linux_notices_carry_the_lgpl_for_kde_blur() {
        for wanted in [
            "SPDX-FileCopyrightText: 2015 Martin Gräßlin",
            "GNU LESSER GENERAL PUBLIC LICENSE",
        ] {
            assert!(NOTICES.contains(wanted), "{wanted}");
        }
    }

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
