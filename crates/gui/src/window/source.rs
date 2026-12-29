//! One archive of a window: its engine thread and what it has said about it so far.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use tinker_archive_core as engine;
use tinker_archive_core::{Error, Format, Rejection};

use super::Shell;
use crate::state::{Name, PasswordQuestion};
use crate::strings as s;
use crate::text::{clean, clean_os, split_name};
use crate::work::{About, Asked, Engine, EngineSetup, Remembered, SideCommand};

pub(crate) struct Source {
    /// Which archive of the window, so that news of one that has gone is not taken for another's.
    pub number: u64,
    pub path: PathBuf,
    pub name: Name,
    pub engine: Engine,
    /// `ZIP`, `tar.gz` and so on; empty until it is known.
    pub format: &'static str,
    /// Every file the archive is made of.
    pub volumes: Vec<PathBuf>,
    pub input_size: Option<u64>,
    /// Listing reads an index, not the whole archive.
    pub cheap: bool,
    /// How the listing ended.
    pub listed: Option<engine::Result<()>>,
    /// Bytes that `Extract all` would write, if the archive says.
    pub unpacked: Option<u64>,
    pub locked: bool,
    pub files: u64,
    pub read: Option<f32>,
    /// The first top-level names.
    pub top: Vec<(OsString, bool)>,
    pub open_error: Option<Error>,
    /// Where files go by default.
    pub base: Option<PathBuf>,
    /// The file is no longer there.
    pub gone: bool,
}

impl Source {
    /// Starts to open `path`. With `rows`, what is listed goes to the window's list.
    pub fn open(shell: &mut Shell, path: PathBuf, rows: bool, passwords: Remembered) -> Self {
        let number = shell.next_archive();
        let name = name_of(&path);
        let _ = shell.side.send(SideCommand::Base {
            archive: number,
            path: path.clone(),
        });
        let engine = Engine::start(EngineSetup {
            archive: number,
            path: path.clone(),
            opener: shell.app.config.opener.clone(),
            pool: shell.app.pool.clone(),
            outbox: shell.outbox.clone(),
            rows: rows.then(|| shell.tree.clone()),
            passwords,
            clash_answer: shell.clash_answer.clone(),
        });
        Self {
            number,
            path,
            name,
            engine,
            format: "",
            volumes: Vec::new(),
            input_size: None,
            cheap: false,
            listed: None,
            unpacked: None,
            locked: false,
            files: 0,
            read: None,
            top: Vec::new(),
            open_error: None,
            base: None,
            gone: false,
        }
    }

    /// The archive's whole name, cleaned.
    pub fn title(&self) -> String {
        format!("{}{}", self.name.stem, self.name.ext)
    }

    /// The engine has opened it, and said what it is made of.
    pub fn opened(&self) -> bool {
        !self.volumes.is_empty()
    }

    /// The default base folder; the archive's own until the disk has been asked.
    pub fn own_base(&self) -> PathBuf {
        self.base.clone().unwrap_or_else(|| {
            let absolute = std::path::absolute(&self.path).unwrap_or_else(|_| self.path.clone());
            absolute
                .parent()
                .map_or_else(|| PathBuf::from("."), Path::to_owned)
        })
    }

    /// Takes in news about opening and listing; anything else is given back.
    pub fn take(&mut self, about: About) -> Option<About> {
        match about {
            About::Detected(format) => self.format = format_name(format),
            About::Opened {
                format,
                volumes,
                input_size,
                cheap,
            } => {
                self.format = format_name(format);
                self.volumes = volumes;
                self.input_size = input_size;
                self.cheap = cheap;
            }
            About::OpenFailed(error) => self.open_error = Some(error),
            About::Listing { files, read } => {
                self.files = files;
                self.read = read.or(self.read);
            }
            About::Listed {
                result,
                unpacked,
                locked,
                top,
            } => {
                self.top = top;
                self.listed = Some(result);
                self.unpacked = unpacked;
                self.locked = locked;
            }
            About::Gone => {
                self.gone = true;
                return Some(About::Gone);
            }
            other => return Some(other),
        }
        None
    }
}

fn name_of(path: &Path) -> Name {
    let text = clean_os(path.file_name().unwrap_or(path.as_os_str()));
    let (stem, ext) = split_name(&text);
    Name {
        stem: stem.to_owned(),
        ext: ext.to_owned(),
    }
}

fn format_name(format: Format) -> &'static str {
    match format {
        Format::Zip => "ZIP",
        Format::SevenZ => "7z",
        Format::Rar => "RAR",
        Format::Tar => "tar",
        Format::Gzip => "gzip",
        Format::TarGz => "tar.gz",
        _ => "",
    }
}

/// The sheet that asks for a password.
///
/// `answered` is the entry the last typed password was for, and `remembered` whether one has worked here.
pub(crate) fn password_question(
    archive: &str,
    asked: &Asked,
    remembered: bool,
    answered: Option<&Option<String>>,
    several: bool,
) -> PasswordQuestion {
    let heading = if several {
        s::archive_needs_password(archive)
    } else {
        match &asked.entry {
            Some(entry) if remembered && answered != Some(&asked.entry) => {
                let entry = clean(entry).0;
                let name = entry.rsplit('/').next().unwrap_or(&entry);
                s::entry_needs_another(name)
            }
            _ => s::PASSWORD_HEADING.to_owned(),
        }
    };
    let body = match &asked.entry {
        None => s::NAMES_LOCKED,
        Some(_) if several => "",
        Some(_) => s::NAMES_VISIBLE,
    };
    // Only a password that was typed for this is said to be wrong: one remembered from elsewhere is just not it.
    let wrong = asked
        .previous
        .filter(|_| answered == Some(&asked.entry))
        .map(|previous| match previous {
            Rejection::MaybeWrong => s::WRONG_OR_DAMAGED,
            _ => s::WRONG_PASSWORD,
        });
    PasswordQuestion {
        heading,
        body: body.to_owned(),
        wrong,
        several,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(entry: Option<&str>, previous: Option<Rejection>) -> Asked {
        Asked {
            entry: entry.map(str::to_owned),
            previous,
        }
    }

    #[test]
    fn the_first_question_says_what_is_locked() {
        let names = password_question("a.7z", &asked(None, None), false, None, false);
        assert_eq!(names.heading, "This archive needs a password");
        assert_eq!(names.body, "Even the file names are locked.");
        assert_eq!(names.wrong, None);

        let files = password_question("a.zip", &asked(Some("x"), None), false, None, false);
        assert_eq!(
            files.body,
            "You can see the file names, but the files are locked."
        );
    }

    #[test]
    fn only_a_typed_password_is_called_wrong() {
        let again = asked(Some("x"), Some(Rejection::Wrong));
        let remembered = password_question("a.zip", &again, true, None, false);
        assert_eq!(remembered.wrong, None);
        assert_eq!(remembered.heading, "“x” needs a different password");

        let answered = Some(Some("x".to_owned()));
        let typed = password_question("a.zip", &again, false, answered.as_ref(), false);
        assert_eq!(typed.wrong, Some(s::WRONG_PASSWORD));

        let maybe = asked(Some("x"), Some(Rejection::MaybeWrong));
        let maybe = password_question("a.zip", &maybe, false, answered.as_ref(), false);
        assert_eq!(maybe.wrong, Some(s::WRONG_OR_DAMAGED));
    }

    #[test]
    fn in_a_window_of_several_the_archive_is_named() {
        let question = password_question("photos.zip", &asked(Some("x"), None), false, None, true);
        assert_eq!(question.heading, "“photos.zip” needs a password");
        assert_eq!(question.body, "");
        assert!(question.several);
    }
}
