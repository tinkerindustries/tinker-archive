//! The switches: every association and menu entry the app writes and removes, on Windows and Linux
//! (docs/design/packaging.md, section 2). The installer's `--integrate` and the Settings sheet both come here, so
//! there is one list of what is written.
//!
//! An entry is ours to remove only if its command names this program, or a program that no longer exists, so that one
//! copy of the app leaves another's entries alone. A switch is on if its entries name this program.
//!
//! Nothing here runs by itself: only `main` asks for [`system`], so that no test can reach the real registry or the
//! real folders.

use std::ffi::OsStr;
use std::io;
use std::sync::Arc;

#[cfg(any(test, all(unix, not(target_os = "macos"))))]
pub(crate) mod linux;
#[cfg(windows)]
pub(crate) mod windows;

/// One thing that can be on or off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    /// The app is offered for opening archives.
    Open,
    /// `Extract here` in the menu of an archive.
    Here,
    /// `Extract to folder` in the menu of an archive.
    Folder,
    /// `tka` on `PATH`. Windows only: it is the installer's, and is not in Settings.
    Path,
}

impl Switch {
    pub const ALL: [Self; 4] = [Self::Open, Self::Here, Self::Folder, Self::Path];

    /// As `--integrate` and the installer's tasks name it.
    pub fn word(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Here => "here",
            Self::Folder => "folder",
            Self::Path => "path",
        }
    }
}

/// A file manager of Linux that the two commands can be added to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileManager {
    /// GNOME's, which calls itself Files. Its program is `nautilus`.
    Files,
    Dolphin,
    Nemo,
    Thunar,
}

/// What the sheet says below the boxes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Note {
    #[default]
    Nothing,
    /// The commands are under `Show more options`.
    Windows11,
    /// Where the commands were added.
    Added(Vec<FileManager>),
}

/// The switches as the Settings sheet shows them. A switch that is `None` is not offered here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub open: Option<bool>,
    pub here: Option<bool>,
    pub folder: Option<bool>,
    /// The system has a page on which the app can be made the default.
    pub default_apps: bool,
    /// Windows, rather than a Linux file manager.
    pub explorer: bool,
    pub note: Note,
}

/// The entries of one system, under one root. Calls may take a moment, and may come from any thread.
pub trait Integration: Send + Sync {
    /// Whether this system has such a switch at all.
    fn has(&self, switch: Switch) -> bool;

    /// What is there now, read from the system.
    fn status(&self) -> Status;

    /// Turns a switch on, taking over the entries of another copy, or removes what is ours of it.
    fn set(&self, switch: Switch, on: bool) -> io::Result<()>;

    /// Writes what is on again, for this program's place. Entries of another copy that is there stay.
    fn refresh(&self) -> io::Result<()>;

    /// Whether an entry names a program that no longer exists.
    fn stale(&self) -> bool;

    /// Opens the system's page of default apps.
    fn open_default_apps(&self) {}
}

/// The entries of the person running the program. `None` where there is nothing to switch, as on macOS.
pub fn system() -> Option<Arc<dyn Integration>> {
    #[cfg(windows)]
    {
        windows::Windows::system().map(|it| Arc::new(it) as Arc<dyn Integration>)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        linux::Linux::system().map(|it| Arc::new(it) as Arc<dyn Integration>)
    }
    #[cfg(target_os = "macos")]
    {
        None
    }
}

/// Repairs entries that name a program that has gone, as after a zip's folder or an AppImage was moved. For each
/// normal start, off the UI thread. A failure is silent: there is nobody to tell.
pub fn repair(integration: &dyn Integration) {
    if integration.stale() {
        let _ = integration.refresh();
    }
}

/// What `--integrate` asks for.
#[derive(Debug, PartialEq, Eq)]
enum Wanted {
    /// Exactly these on, the others off.
    Exactly(Vec<Switch>),
    Refresh,
}

fn wanted(word: &str, integration: &dyn Integration) -> Option<Wanted> {
    match word {
        "refresh" => Some(Wanted::Refresh),
        "none" => Some(Wanted::Exactly(Vec::new())),
        _ => word
            .split(',')
            .map(|name| {
                Switch::ALL
                    .into_iter()
                    .find(|&s| s.word() == name && integration.has(s))
            })
            .collect::<Option<Vec<_>>>()
            .map(Wanted::Exactly),
    }
}

/// `--integrate <word>`. The message is for stderr. A word that is missing or unknown changes nothing.
pub fn command(integration: Option<&dyn Integration>, word: Option<&OsStr>) -> Result<(), String> {
    let Some(integration) = integration else {
        return Err("there is nothing to switch on this system".to_owned());
    };
    let wanted = word
        .and_then(OsStr::to_str)
        .and_then(|word| wanted(word, integration))
        .ok_or("--integrate takes one word: none, refresh, or a list of open,here,folder,path")?;
    match wanted {
        Wanted::Refresh => integration.refresh().map_err(|e| e.to_string()),
        Wanted::Exactly(on) => {
            // All of them are tried, so that one that fails does not leave the rest as they were: removing the app
            // should remove as much as can be.
            let mut first = Ok(());
            for switch in Switch::ALL.into_iter().filter(|&s| integration.has(s)) {
                if let Err(error) = integration.set(switch, on.contains(&switch))
                    && first.is_ok()
                {
                    first = Err(format!("{}: {error}", switch.word()));
                }
            }
            first
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::sync::{Mutex, PoisonError};

    use super::*;

    /// Notes what is asked of it.
    #[derive(Default)]
    struct Noted(Mutex<Vec<String>>);

    impl Noted {
        fn take(&self) -> Vec<String> {
            std::mem::take(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
        }

        fn note(&self, what: String) {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(what);
        }
    }

    impl Integration for Noted {
        fn has(&self, switch: Switch) -> bool {
            switch != Switch::Path
        }

        fn status(&self) -> Status {
            Status::default()
        }

        fn set(&self, switch: Switch, on: bool) -> io::Result<()> {
            self.note(format!("{} {on}", switch.word()));
            if switch == Switch::Here && on {
                return Err(io::Error::other("no"));
            }
            Ok(())
        }

        fn refresh(&self) -> io::Result<()> {
            self.note("refresh".to_owned());
            Ok(())
        }

        fn stale(&self) -> bool {
            false
        }
    }

    fn run(noted: &Noted, word: &str) -> Result<(), String> {
        command(Some(noted), Some(&OsString::from(word)))
    }

    #[test]
    fn exactly_the_listed_switches_are_on() {
        let noted = Noted::default();
        run(&noted, "open,folder").expect("done");
        assert_eq!(noted.take(), ["open true", "here false", "folder true"]);
        run(&noted, "none").expect("done");
        assert_eq!(noted.take(), ["open false", "here false", "folder false"]);
        run(&noted, "refresh").expect("done");
        assert_eq!(noted.take(), ["refresh"]);
    }

    #[test]
    fn one_that_fails_does_not_stop_the_others() {
        let noted = Noted::default();
        assert_eq!(run(&noted, "here,folder"), Err("here: no".to_owned()));
        assert_eq!(noted.take(), ["open false", "here true", "folder true"]);
    }

    #[test]
    fn a_word_that_is_missing_or_unknown_changes_nothing() {
        let noted = Noted::default();
        for word in [
            "",
            "all",
            "open,",
            "open,none",
            "open here",
            "--",
            "path",
            "Open",
        ] {
            assert!(run(&noted, word).is_err(), "{word:?}");
        }
        assert!(command(Some(&noted), None).is_err());
        assert!(command(None, Some(&OsString::from("none"))).is_err());
        assert!(noted.take().is_empty());
    }
}
