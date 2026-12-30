//! What the program was started with: `[--extract-here | --extract-to] [--] [archive]...`, the commands of the file
//! manager's menus, or `--integrate` and its word (docs/design/packaging.md, "File names that look like options").
//!
//! A file may be called anything, so an argument is an option only where no file name can be taken for one: before the
//! first file and before `--`. Every menu entry the app writes has `--` before the files.

use std::ffi::OsString;
use std::path::PathBuf;

use crate::single::{Command, Request};

/// What the program was started for.
#[derive(Debug, PartialEq, Eq)]
pub enum Launch {
    /// Open or extract.
    Request(Request),
    /// `--integrate`, the installer's switch, with its one word. `None`: the word is missing, or more follows it.
    Integrate(Option<OsString>),
}

/// Reads the arguments after the program's name. `macos` is whether this is a Mac, where the Finder passes a process
/// serial number to a program it starts.
pub fn read(arguments: impl IntoIterator<Item = OsString>, macos: bool) -> Launch {
    let mut arguments = arguments.into_iter().peekable();
    // Only as the very first argument: anywhere else it is a file's name.
    if arguments.peek().is_some_and(|a| a == "--integrate") {
        arguments.next();
        let word = arguments.next();
        return Launch::Integrate(word.filter(|_| arguments.next().is_none()));
    }

    let mut command = Command::Open;
    let mut paths = Vec::new();
    // Until the first argument that is not one of ours, or `--`.
    let mut options = true;
    for argument in arguments {
        if options {
            match argument.to_str() {
                Some("--extract-here") => {
                    command = Command::ExtractHere;
                    continue;
                }
                Some("--extract-to") => {
                    command = Command::ExtractTo;
                    continue;
                }
                Some("--") => {
                    options = false;
                    continue;
                }
                Some(text) if macos && text.starts_with("-psn_") => continue,
                _ => options = false,
            }
        }
        let path = PathBuf::from(argument);
        // The instance that gets this may be running in another folder.
        paths.push(std::path::absolute(&path).unwrap_or(path));
    }
    Launch::Request(Request { command, paths })
}

/// `keyAEPropData`: the parameter of an opening event that says what kind of start it was.
#[cfg(target_os = "macos")]
pub(crate) const PROPERTY_DATA: u32 = u32::from_be_bytes(*b"prdt");

/// What the Apple event that started a Mac app carries, as four-character codes.
#[cfg(any(target_os = "macos", test))]
#[derive(Clone, Copy)]
pub(crate) struct StartEvent {
    pub(crate) class: u32,
    pub(crate) id: u32,
    /// The value of [`PROPERTY_DATA`], if the event has that parameter.
    pub(crate) data: Option<u32>,
}

/// Whether a Mac app was started only to be opened, so that its empty window can be shown at once. That is so for
/// `kAEOpenApplication`, which `open`, the Finder, the Dock and a terminal send, unless it says
/// `keyAELaunchedAsServiceItem`. Anything else is followed by what the app was started for, and no event at all is too:
/// that is how a file from `open -a` and most starts for a service arrive.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn plain_start(event: Option<StartEvent>) -> bool {
    const CORE: u32 = u32::from_be_bytes(*b"aevt");
    const OPEN_APPLICATION: u32 = u32::from_be_bytes(*b"oapp");
    const AS_SERVICE: u32 = u32::from_be_bytes(*b"svit");
    event.is_some_and(|event| {
        (event.class, event.id) == (CORE, OPEN_APPLICATION) && event.data != Some(AS_SERVICE)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mac_start_is_plain_unless_something_is_to_follow() {
        let code = |name: &[u8; 4]| u32::from_be_bytes(*name);
        let event = |class, id, data: Option<&[u8; 4]>| {
            Some(StartEvent {
                class: code(class),
                id: code(id),
                data: data.map(code),
            })
        };
        // Opened from the Finder, the Dock, `open` or a terminal, and at login.
        assert!(plain_start(event(b"aevt", b"oapp", None)));
        assert!(plain_start(event(b"aevt", b"oapp", Some(b"lgit"))));
        // For files or a service, which mostly have no event, and for anything else.
        assert!(!plain_start(None));
        assert!(!plain_start(event(b"aevt", b"oapp", Some(b"svit"))));
        assert!(!plain_start(event(b"aevt", b"odoc", None)));
        assert!(!plain_start(event(b"aevt", b"pdoc", None)));
        assert!(!plain_start(event(b"GURL", b"oapp", None)));
    }

    /// Names that look like options (check 33).
    const NAMES: [&str; 7] = [
        "--integrate",
        "none",
        "--extract-here",
        "--extract-to",
        "--",
        "-psn_1.zip",
        "--appimage-help",
    ];

    fn launch(arguments: &[&str], macos: bool) -> Launch {
        read(arguments.iter().map(OsString::from), macos)
    }

    fn request(command: Command, names: &[&str]) -> Launch {
        Launch::Request(Request {
            command,
            paths: names
                .iter()
                .map(|name| std::path::absolute(name).expect("a path"))
                .collect(),
        })
    }

    #[test]
    fn options_come_before_the_files() {
        for macos in [false, true] {
            assert_eq!(launch(&[], macos), request(Command::Open, &[]));
            assert_eq!(
                launch(&["a.zip", "b.7z"], macos),
                request(Command::Open, &["a.zip", "b.7z"])
            );
            assert_eq!(
                launch(&["--extract-here", "a.zip"], macos),
                request(Command::ExtractHere, &["a.zip"])
            );
            assert_eq!(
                launch(&["--extract-to", "--", "a.zip"], macos),
                request(Command::ExtractTo, &["a.zip"])
            );
            assert_eq!(
                launch(&["--extract-to"], macos),
                request(Command::ExtractTo, &[])
            );
            assert_eq!(launch(&["--"], macos), request(Command::Open, &[]));
            // What is not ours is a file, and ends the options.
            assert_eq!(
                launch(&["--verbose", "--extract-here"], macos),
                request(Command::Open, &["--verbose", "--extract-here"])
            );
        }
    }

    #[test]
    fn every_name_after_two_hyphens_is_a_file() {
        for macos in [false, true] {
            for name in NAMES {
                assert_eq!(
                    launch(&["--", name], macos),
                    request(Command::Open, &[name]),
                    "{name}"
                );
                assert_eq!(
                    launch(&["--extract-here", "--", name, "a.zip"], macos),
                    request(Command::ExtractHere, &[name, "a.zip"]),
                    "{name}"
                );
            }
            let all: Vec<&str> = std::iter::once("--extract-to")
                .chain(std::iter::once("--"))
                .chain(NAMES)
                .collect();
            assert_eq!(launch(&all, macos), request(Command::ExtractTo, &NAMES));
        }
    }

    #[test]
    fn every_name_after_a_first_file_is_a_file() {
        for macos in [false, true] {
            for name in NAMES {
                assert_eq!(
                    launch(&["a.zip", name], macos),
                    request(Command::Open, &["a.zip", name]),
                    "{name}"
                );
                assert_eq!(
                    launch(&["--extract-to", "a.zip", name], macos),
                    request(Command::ExtractTo, &["a.zip", name]),
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn a_process_serial_number_is_dropped_only_on_a_mac_and_only_among_the_options() {
        assert_eq!(launch(&["-psn_0_1"], true), request(Command::Open, &[]));
        assert_eq!(
            launch(&["-psn_0_1", "--extract-here", "-psn_0_2", "a.zip"], true),
            request(Command::ExtractHere, &["a.zip"])
        );
        assert_eq!(
            launch(&["-psn_1.zip"], false),
            request(Command::Open, &["-psn_1.zip"])
        );
        assert_eq!(
            launch(&["a.zip", "-psn_1.zip"], true),
            request(Command::Open, &["a.zip", "-psn_1.zip"])
        );
        assert_eq!(
            launch(&["--", "-psn_1.zip"], true),
            request(Command::Open, &["-psn_1.zip"])
        );
    }

    #[test]
    fn integrate_counts_only_first_and_with_one_word() {
        let word = |w: &str| Launch::Integrate(Some(w.into()));
        for macos in [false, true] {
            assert_eq!(launch(&["--integrate", "none"], macos), word("none"));
            assert_eq!(launch(&["--integrate", "--"], macos), word("--"));
            assert_eq!(launch(&["--integrate"], macos), Launch::Integrate(None));
            assert_eq!(
                launch(&["--integrate", "none", "a.zip"], macos),
                Launch::Integrate(None)
            );
            // After `--` or a file it is two files and no switch.
            assert_eq!(
                launch(&["--", "--integrate", "none"], macos),
                request(Command::Open, &["--integrate", "none"])
            );
            assert_eq!(
                launch(&["a.zip", "--integrate", "none"], macos),
                request(Command::Open, &["a.zip", "--integrate", "none"])
            );
            assert_eq!(
                launch(&["--extract-here", "--integrate", "none"], macos),
                request(Command::ExtractHere, &["--integrate", "none"])
            );
        }
    }
}
