//! The registry entries of Windows: the table of docs/design/packaging.md, section 2, all under one key that stands for
//! `HKEY_CURRENT_USER`. Tests have it stand for a key of their own.

// The system has no safe interface for these. Each block says why it is sound.
#![allow(unsafe_code)]

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::{Mutex, PoisonError};

use windows_sys::Win32::UI::Shell::{
    SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SW_SHOWNORMAL, SendMessageTimeoutW, WM_SETTINGCHANGE,
};

use super::{Integration, Note, Status, Switch};

mod registry;
use registry::{Key, REG_EXPAND_SZ, REG_SZ, Text};

/// An extension the app is offered for, with the id of its file type, what the type is called, and the icon's id in
/// the program.
struct Kind {
    extension: &'static str,
    prog_id: &'static str,
    description: &'static str,
    icon: u32,
}

const KINDS: [Kind; 6] = [
    Kind {
        extension: ".zip",
        prog_id: "TinkerArchive.Zip.1",
        description: "ZIP archive",
        icon: 11,
    },
    Kind {
        extension: ".7z",
        prog_id: "TinkerArchive.SevenZip.1",
        description: "7z archive",
        icon: 12,
    },
    Kind {
        extension: ".rar",
        prog_id: "TinkerArchive.Rar.1",
        description: "RAR archive",
        icon: 13,
    },
    Kind {
        extension: ".tar",
        prog_id: "TinkerArchive.Tar.1",
        description: "tar archive",
        icon: 14,
    },
    Kind {
        extension: ".tgz",
        prog_id: "TinkerArchive.Tar.1",
        description: "tar archive",
        icon: 14,
    },
    Kind {
        extension: ".gz",
        prog_id: "TinkerArchive.Gzip.1",
        description: "gzip file",
        icon: 15,
    },
];

/// The extensions with the two commands. `.001` only for the first parts of a 7z or ZIP set.
const MENU: [&str; 7] = [".zip", ".7z", ".rar", ".tar", ".tgz", ".gz", ".001"];
const FIRST_PARTS: &str = "System.FileName:~\"*.7z.001\" OR System.FileName:~\"*.zip.001\"";

const CLASSES: &str = "Software\\Classes";
const CAPABILITIES: &str = "Software\\TinkerArchive\\Capabilities";
const ASSOCIATIONS: &str = "Software\\TinkerArchive\\Capabilities\\FileAssociations";
const REGISTERED: &str = "Software\\RegisteredApplications";
const NAME: &str = "Tinker Archive";
const DESCRIPTION: &str = "Opens and extracts ZIP, 7z, RAR, tar and gzip archives";
const ENVIRONMENT: &str = "Environment";
const PATH: &str = "Path";

/// Keys that are not removed, however empty.
const KEPT: [&str; 3] = ["Classes", "SystemFileAssociations", "Software"];

/// Whose an entry is, by the program its command names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Owner {
    /// This program.
    Mine,
    /// A program that no longer exists.
    Gone,
    /// Another program that is there, or a command this module did not write.
    Theirs,
    /// No command at all.
    Nobody,
}

impl Owner {
    fn removable(self) -> bool {
        self != Self::Theirs
    }
}

/// The two menu commands: the switch, the key's name, the words and the option.
fn menu(switch: Switch) -> Option<(&'static str, &'static str, &'static str)> {
    match switch {
        Switch::Here => Some((
            "TinkerArchive.ExtractHere",
            "Extract here",
            "--extract-here",
        )),
        Switch::Folder => Some((
            "TinkerArchive.ExtractToFolder",
            "Extract to folder",
            "--extract-to",
        )),
        Switch::Open | Switch::Path => None,
    }
}

fn menu_key(extension: &str, name: &str) -> String {
    format!("{CLASSES}\\SystemFileAssociations\\{extension}\\shell\\{name}")
}

/// The program a command of ours names: the first thing in it, in quotes.
fn program_of(command: &OsStr) -> Option<PathBuf> {
    let units: Vec<u16> = command.encode_wide().collect();
    let rest = units.strip_prefix(&[u16::from(b'"')])?;
    let end = rest.iter().position(|&u| u == u16::from(b'"'))?;
    Some(PathBuf::from(OsString::from_wide(&rest[..end])))
}

/// Two ways of writing the same folder or file, as far as case and a final `\` go.
fn same(a: &OsStr, b: &OsStr) -> bool {
    let plain = |s: &OsStr| {
        let text = s.to_string_lossy().replace('/', "\\");
        text.strip_suffix('\\').unwrap_or(&text).to_lowercase()
    };
    plain(a) == plain(b)
}

/// `"program" <rest>`
fn line(program: &Path, rest: &str) -> OsString {
    let mut line = OsString::from("\"");
    line.push(program);
    line.push("\"");
    line.push(rest);
    line
}

/// The entries under one key.
pub(crate) struct Windows {
    /// The key that stands for `HKEY_CURRENT_USER`: empty for that key itself.
    root: String,
    program: PathBuf,
    /// Whether to tell the system of changes. Not for a key of a test's.
    notify: bool,
    windows11: bool,
    /// One change at a time.
    changing: Mutex<()>,
}

impl Windows {
    /// The entries of the person running the program.
    pub(super) fn system() -> Option<Self> {
        Some(Self {
            root: String::new(),
            program: std::env::current_exe().ok()?,
            notify: true,
            windows11: registry::windows_build().is_some_and(|build| build >= 22_000),
            changing: Mutex::new(()),
        })
    }

    fn path(&self, key: &str) -> String {
        match (self.root.as_str(), key) {
            ("", key) => key.to_owned(),
            (root, "") => root.to_owned(),
            (root, key) => format!("{root}\\{key}"),
        }
    }

    fn open_key(&self, key: &str) -> io::Result<Option<Key>> {
        Key::open(&self.path(key))
    }

    fn create_key(&self, key: &str) -> io::Result<Key> {
        Key::create(&self.path(key))
    }

    /// The text of a value. `None` if the key or the value is not there, or it is not text.
    fn text(&self, key: &str, name: &str) -> Option<Text> {
        self.open_key(key).ok()??.text(name).ok()?
    }

    fn exists(&self, key: &str) -> bool {
        matches!(self.open_key(key), Ok(Some(_)))
    }

    /// Writes a text value, if it is not there already.
    fn write(
        &self,
        key: &str,
        name: &str,
        value: impl AsRef<OsStr>,
        changed: &mut bool,
    ) -> io::Result<()> {
        let value = Text::new(value.as_ref(), REG_SZ);
        if self.text(key, name).as_ref() == Some(&value) {
            return Ok(());
        }
        self.create_key(key)?.set_text(name, &value)?;
        *changed = true;
        Ok(())
    }

    /// Removes values from a key, and then the key and those above it if that left them empty. A key that nothing was
    /// taken from is left alone, empty or not: it is not this program's doing.
    fn remove(&self, key: &str, names: &[&str], changed: &mut bool) -> io::Result<()> {
        let Some(open) = self.open_key(key)? else {
            return Ok(());
        };
        let mut removed = false;
        for name in names {
            removed |= open.delete_value(name)?;
        }
        drop(open);
        if removed {
            *changed = true;
            self.prune(key)?;
        }
        Ok(())
    }

    /// Removes `key` and the keys above it while they hold nothing, as far as those that are kept.
    fn prune(&self, key: &str) -> io::Result<()> {
        let mut key = key;
        while let Some((above, name)) = key.rsplit_once('\\') {
            if KEPT.contains(&name) {
                break;
            }
            let Some(open) = self.open_key(key)? else {
                break;
            };
            if !open.is_empty()? {
                break;
            }
            drop(open);
            registry::delete_empty_key(&self.path(key))?;
            key = above;
        }
        Ok(())
    }

    /// Whose the command in the default value of `key` is.
    fn owner(&self, key: &str) -> Owner {
        match self.text(key, "") {
            None => Owner::Nobody,
            Some(command) => self.owner_of(&command.to_os_string()),
        }
    }

    fn owner_of(&self, command: &OsStr) -> Owner {
        match program_of(command) {
            Some(program) if same(program.as_os_str(), self.program.as_os_str()) => Owner::Mine,
            // Only a program that is certainly not there counts as gone.
            Some(program) if program.is_absolute() && matches!(program.try_exists(), Ok(false)) => {
                Owner::Gone
            }
            _ => Owner::Theirs,
        }
    }

    fn command_key(prog_id: &str) -> String {
        format!("{CLASSES}\\{prog_id}\\shell\\open\\command")
    }

    /// The owners of the file types, by extension.
    fn types(&self) -> impl Iterator<Item = (&'static Kind, Owner)> {
        KINDS
            .iter()
            .map(|kind| (kind, self.owner(&Self::command_key(kind.prog_id))))
    }

    /// Writes the file types for which `wanted` says so, and the app's list of them.
    fn write_open(&self, wanted: impl Fn(Owner) -> bool, changed: &mut bool) -> io::Result<()> {
        // Asked first: writing one extension of a type that two share changes its owner.
        let kinds: Vec<&Kind> = self
            .types()
            .filter(|&(_, owner)| wanted(owner))
            .map(|(kind, _)| kind)
            .collect();
        if kinds.is_empty() {
            return Ok(());
        }
        for kind in kinds {
            let key = format!("{CLASSES}\\{}", kind.prog_id);
            // The command first, so that the entry always says whose it is.
            self.write(
                &Self::command_key(kind.prog_id),
                "",
                line(&self.program, " -- \"%1\""),
                changed,
            )?;
            self.write(&key, "", kind.description, changed)?;
            self.write(
                &format!("{key}\\DefaultIcon"),
                "",
                line(&self.program, &format!(",-{}", kind.icon)),
                changed,
            )?;
            self.write(
                &format!("{CLASSES}\\{}\\OpenWithProgids", kind.extension),
                kind.prog_id,
                "",
                changed,
            )?;
            self.write(ASSOCIATIONS, kind.extension, kind.prog_id, changed)?;
        }
        self.write(CAPABILITIES, "ApplicationName", NAME, changed)?;
        self.write(CAPABILITIES, "ApplicationDescription", DESCRIPTION, changed)?;
        self.write(
            CAPABILITIES,
            "ApplicationIcon",
            line(&self.program, ",-1"),
            changed,
        )?;
        self.write(REGISTERED, NAME, CAPABILITIES, changed)
    }

    fn remove_open(&self, changed: &mut bool) -> io::Result<()> {
        let removable: Vec<&Kind> = self
            .types()
            .filter(|&(_, owner)| owner.removable())
            .map(|(kind, _)| kind)
            .collect();
        for kind in removable {
            let key = format!("{CLASSES}\\{}", kind.prog_id);
            let with = format!("{CLASSES}\\{}\\OpenWithProgids", kind.extension);
            self.remove(&with, &[kind.prog_id], changed)?;
            self.remove(ASSOCIATIONS, &[kind.extension], changed)?;
            self.remove(&format!("{key}\\DefaultIcon"), &[""], changed)?;
            self.remove(&key, &[""], changed)?;
            // The command last, so that the entry says whose it is for as long as there is anything of it.
            self.remove(&Self::command_key(kind.prog_id), &[""], changed)?;
        }
        // The list of types stays while another copy has one.
        let others = KINDS
            .iter()
            .any(|kind| self.exists(&Self::command_key(kind.prog_id)));
        let icon = self.text(CAPABILITIES, "ApplicationIcon");
        let theirs = icon.is_some_and(|icon| self.owner_of(&icon.to_os_string()) == Owner::Theirs);
        if !others && !theirs {
            let names = [
                "ApplicationName",
                "ApplicationDescription",
                "ApplicationIcon",
            ];
            self.remove(CAPABILITIES, &names, changed)?;
            self.remove(REGISTERED, &[NAME], changed)?;
        }
        Ok(())
    }

    fn menu_owners(&self, name: &'static str) -> impl Iterator<Item = (&'static str, Owner)> {
        MENU.iter().map(move |&extension| {
            let command = format!("{}\\command", menu_key(extension, name));
            (extension, self.owner(&command))
        })
    }

    fn write_menu(
        &self,
        switch: Switch,
        wanted: impl Fn(Owner) -> bool,
        changed: &mut bool,
    ) -> io::Result<()> {
        let Some((name, words, option)) = menu(switch) else {
            return Ok(());
        };
        for (extension, owner) in self.menu_owners(name) {
            if !wanted(owner) {
                continue;
            }
            let key = menu_key(extension, name);
            self.write(
                &format!("{key}\\command"),
                "",
                line(&self.program, &format!(" {option} -- \"%1\"")),
                changed,
            )?;
            self.write(&key, "MUIVerb", words, changed)?;
            self.write(&key, "Icon", line(&self.program, ",-1"), changed)?;
            // Explorer starts the program once for each file, up to 100 of them; without this, up to 15.
            self.write(&key, "MultiSelectModel", "Player", changed)?;
            if extension == ".001" {
                self.write(&key, "AppliesTo", FIRST_PARTS, changed)?;
            }
        }
        Ok(())
    }

    fn remove_menu(&self, switch: Switch, changed: &mut bool) -> io::Result<()> {
        let Some((name, ..)) = menu(switch) else {
            return Ok(());
        };
        for (extension, owner) in self.menu_owners(name) {
            if !owner.removable() {
                continue;
            }
            let key = menu_key(extension, name);
            let values = ["MUIVerb", "Icon", "MultiSelectModel", "AppliesTo"];
            self.remove(&key, &values, changed)?;
            self.remove(&format!("{key}\\command"), &[""], changed)?;
        }
        Ok(())
    }

    /// The folder that goes on `PATH`: it holds `tka.exe` alone.
    fn bin(&self) -> io::Result<OsString> {
        let folder = self
            .program
            .parent()
            .ok_or_else(|| io::Error::other("the program is in no folder"))?;
        let bin = folder.join("bin").into_os_string();
        // `;` separates the folders of Path.
        if bin.to_string_lossy().contains(';') {
            return Err(io::Error::other(
                "a folder with a semicolon in its name cannot be on PATH",
            ));
        }
        Ok(bin)
    }

    /// The user's own `Path`, unexpanded. An error if it is there and cannot be read.
    fn read_path(&self) -> io::Result<Option<Text>> {
        match self.open_key(ENVIRONMENT)? {
            Some(key) => key.text(PATH),
            None => Ok(None),
        }
    }

    fn set_path(&self, on: bool) -> io::Result<()> {
        const SEPARATOR: u16 = b';' as u16;
        let bin = self.bin()?;
        let value = self.read_path()?;
        let segments: Vec<&[u16]> = match &value {
            Some(value) => value.units.split(|&u| u == SEPARATOR).collect(),
            None => Vec::new(),
        };
        let is_ours = |segment: &[u16]| same(&OsString::from_wide(segment), &bin);
        let there = segments.iter().any(|&s| is_ours(s));
        if there == on {
            return Ok(());
        }
        let units = if on {
            let mut units = value.as_ref().map_or_else(Vec::new, |v| v.units.clone());
            // A final `;` stays final, so that taking the folder out again gives back what was there.
            let ends = units.last() == Some(&SEPARATOR);
            if !units.is_empty() && !ends {
                units.push(SEPARATOR);
            }
            units.extend(bin.encode_wide());
            if ends {
                units.push(SEPARATOR);
            }
            units
        } else {
            let kept: Vec<&[u16]> = segments.into_iter().filter(|&s| !is_ours(s)).collect();
            kept.join(&SEPARATOR)
        };
        let key = self.create_key(ENVIRONMENT)?;
        if units.is_empty() {
            key.delete_value(PATH)?;
        } else {
            let kind = value.map_or(REG_EXPAND_SZ, |v| v.kind);
            key.set_text(PATH, &Text { units, kind })?;
        }
        self.environment_changed();
        Ok(())
    }

    fn environment_changed(&self) {
        if !self.notify {
            return;
        }
        let what = registry::wide("Environment");
        let mut answer = 0;
        // SAFETY: the message's string is null-terminated and outlives the call, which waits at most five seconds
        // for each window.
        unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                what.as_ptr() as isize,
                SMTO_ABORTIFHUNG,
                5000,
                &mut answer,
            );
        }
    }

    fn associations_changed(&self, changed: bool) {
        if changed && self.notify {
            // SAFETY: this event takes no items.
            unsafe {
                SHChangeNotify(
                    SHCNE_ASSOCCHANGED as i32,
                    SHCNF_IDLIST,
                    ptr::null(),
                    ptr::null(),
                );
            }
        }
    }

    /// Runs `change`, one at a time, and tells Windows if anything changed, also when a later part failed.
    fn change(&self, change: impl FnOnce(&mut bool) -> io::Result<()>) -> io::Result<()> {
        let _one = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        let mut changed = false;
        let done = change(&mut changed);
        self.associations_changed(changed);
        done
    }
}

impl Integration for Windows {
    fn has(&self, _: Switch) -> bool {
        true
    }

    fn status(&self) -> Status {
        let open = self.types().any(|(_, owner)| owner == Owner::Mine);
        let command = |switch| {
            menu(switch).is_some_and(|(name, ..)| {
                self.menu_owners(name)
                    .any(|(_, owner)| owner == Owner::Mine)
            })
        };
        let (here, folder) = (command(Switch::Here), command(Switch::Folder));
        Status {
            open: Some(open),
            here: Some(here),
            folder: Some(folder),
            default_apps: true,
            explorer: true,
            note: if self.windows11 && (here || folder) {
                Note::Windows11
            } else {
                Note::Nothing
            },
        }
    }

    fn set(&self, switch: Switch, on: bool) -> io::Result<()> {
        match switch {
            Switch::Open if on => self.change(|changed| self.write_open(|_| true, changed)),
            Switch::Open => self.change(|changed| self.remove_open(changed)),
            Switch::Here | Switch::Folder if on => {
                self.change(|changed| self.write_menu(switch, |_| true, changed))
            }
            Switch::Here | Switch::Folder => {
                self.change(|changed| self.remove_menu(switch, changed))
            }
            Switch::Path => self.change(|_| self.set_path(on)),
        }
    }

    fn refresh(&self) -> io::Result<()> {
        // A switch is on if something of it is this program's, or was of a program that has gone. `Path` names no
        // program, so there is nothing to tell its folder by but where this one is.
        let ours = |owner| matches!(owner, Owner::Mine | Owner::Gone);
        let keep = |owner| owner != Owner::Theirs;
        self.change(|changed| {
            if self.types().any(|(_, owner)| ours(owner)) {
                self.write_open(keep, changed)?;
            }
            for switch in [Switch::Here, Switch::Folder] {
                let Some((name, ..)) = menu(switch) else {
                    continue;
                };
                if self.menu_owners(name).any(|(_, owner)| ours(owner)) {
                    self.write_menu(switch, keep, changed)?;
                }
            }
            Ok(())
        })
    }

    fn stale(&self) -> bool {
        self.types().any(|(_, owner)| owner == Owner::Gone)
            || [Switch::Here, Switch::Folder]
                .into_iter()
                .filter_map(menu)
                .any(|(name, ..)| {
                    self.menu_owners(name)
                        .any(|(_, owner)| owner == Owner::Gone)
                })
    }

    fn open_default_apps(&self) {
        // Windows 11 opens the app's own page; Windows 10 has only the list.
        let page = if self.windows11 {
            "ms-settings:defaultapps?registeredAppUser=Tinker%20Archive"
        } else {
            "ms-settings:defaultapps"
        };
        let (open, page) = (registry::wide("open"), registry::wide(page));
        // SAFETY: both strings are null-terminated, and no window or folder is named.
        unsafe {
            ShellExecuteW(
                ptr::null_mut(),
                open.as_ptr(),
                page.as_ptr(),
                ptr::null(),
                ptr::null(),
                SW_SHOWNORMAL,
            );
        }
    }
}

#[cfg(test)]
mod tests;
