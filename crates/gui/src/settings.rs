//! The two settings and the last window size, in one JSON file (docs/design/gui.md, section 18). A file that cannot
//! be read means the defaults, without a message.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExtractTo {
    #[default]
    ArchiveFolder,
    Ask,
    Fixed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum After {
    #[default]
    Stay,
    ShowAndClose,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub extract_to: ExtractTo,
    /// The folder of `Always {folder}`.
    pub fixed_folder: Option<PathBuf>,
    pub after: After,
    /// The size of the last window that showed an archive, in logical pixels.
    pub window: Option<(u32, u32)>,
}

const NAME: &str = "settings.json";
/// Anything larger is not a file this app wrote.
const LARGEST: u64 = 64 * 1024;

impl Settings {
    /// Reads the settings in `folder`.
    pub fn load(folder: Option<&Path>) -> Self {
        let Some(folder) = folder else {
            return Self::default();
        };
        let path = folder.join(NAME);
        let small = fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= LARGEST);
        let text = small.then(|| fs::read(&path).ok()).flatten();
        text.and_then(|text| serde_json::from_slice::<Value>(&text).ok())
            .map(|value| Self::from_value(&value))
            .unwrap_or_default()
    }

    fn from_value(value: &Value) -> Self {
        let fixed_folder = value["fixed_folder"]
            .as_str()
            .map(PathBuf::from)
            .filter(|p| p.is_absolute());
        let extract_to = match value["extract_to"].as_str() {
            Some("ask") => ExtractTo::Ask,
            Some("fixed") if fixed_folder.is_some() => ExtractTo::Fixed,
            _ => ExtractTo::ArchiveFolder,
        };
        let after = match value["after"].as_str() {
            Some("show_and_close") => After::ShowAndClose,
            _ => After::Stay,
        };
        let size = |key: &str| {
            value[key]
                .as_u64()
                .and_then(|v| u32::try_from(v).ok())
                .filter(|&v| (100..=16_384).contains(&v))
        };
        let window = size("window_width").zip(size("window_height"));
        Self {
            extract_to,
            fixed_folder,
            after,
            window,
        }
    }

    /// Writes them, through a second file so that a crash leaves the old ones. A failure is silent: the next start
    /// has the defaults.
    pub fn save(&self, folder: Option<&Path>) {
        let Some(folder) = folder else { return };
        let mut value = json!({
            "extract_to": match self.extract_to {
                ExtractTo::ArchiveFolder => "archive_folder",
                ExtractTo::Ask => "ask",
                ExtractTo::Fixed => "fixed",
            },
            "after": match self.after {
                After::Stay => "stay",
                After::ShowAndClose => "show_and_close",
            },
        });
        if let Some(path) = self.fixed_folder.as_deref().and_then(Path::to_str) {
            value["fixed_folder"] = json!(path);
        }
        if let Some((width, height)) = self.window {
            value["window_width"] = json!(width);
            value["window_height"] = json!(height);
        }
        let write = || -> std::io::Result<()> {
            fs::create_dir_all(folder)?;
            let temporary = folder.join(format!("{NAME}.{}.tmp", std::process::id()));
            let mut file = fs::File::create(&temporary)?;
            file.write_all(value.to_string().as_bytes())?;
            drop(file);
            fs::rename(&temporary, folder.join(NAME))
        };
        let _ = write();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_or_absent_files_give_the_defaults() {
        let folder = tempfile::tempdir().expect("a temporary folder");
        assert_eq!(Settings::load(Some(folder.path())), Settings::default());
        for damaged in ["", "{", "[1]", "{\"extract_to\":5,\"window_width\":-1}"] {
            fs::write(folder.path().join(NAME), damaged).expect("written");
            assert_eq!(
                Settings::load(Some(folder.path())),
                Settings::default(),
                "{damaged}"
            );
        }
    }

    #[test]
    fn what_is_saved_is_read_back() {
        let folder = tempfile::tempdir().expect("a temporary folder");
        let settings = Settings {
            extract_to: ExtractTo::Fixed,
            fixed_folder: Some(folder.path().to_owned()),
            after: After::ShowAndClose,
            window: Some((800, 600)),
        };
        settings.save(Some(folder.path()));
        assert_eq!(Settings::load(Some(folder.path())), settings);
    }
}
