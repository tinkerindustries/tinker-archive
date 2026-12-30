//! The files that the file managers of Linux read: docs/design/packaging.md, section 4, under the folders of the XDG
//! rules. It is only files and text, so it is built and tested on every system.
//!
//! Nautilus, Dolphin, Nemo and Thunar each split a command line in their own way, so the program's path is quoted for
//! each.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use super::{FileManager, Integration, Note, Status, Switch};

mod text;
use text::{desktop_command, desktop_value, quoted_word, shell_quoted, xml_text};
mod thunar;

/// The icons of the app, as the package installs them: the folder under `icons/hicolor`, the extension and the file.
const ICONS: [(&str, &str, &[u8]); 8] = [
    (
        "16x16",
        "png",
        include_bytes!("../../../../packaging/icons/app-16.png"),
    ),
    (
        "24x24",
        "png",
        include_bytes!("../../../../packaging/icons/app-24.png"),
    ),
    (
        "32x32",
        "png",
        include_bytes!("../../../../packaging/icons/app-32.png"),
    ),
    (
        "48x48",
        "png",
        include_bytes!("../../../../packaging/icons/app-48.png"),
    ),
    (
        "64x64",
        "png",
        include_bytes!("../../../../packaging/icons/app-64.png"),
    ),
    (
        "128x128",
        "png",
        include_bytes!("../../../../packaging/icons/app-128.png"),
    ),
    (
        "256x256",
        "png",
        include_bytes!("../../../../packaging/icons/app-256.png"),
    ),
    ("scalable", "svg", include_bytes!("../../app-icon.svg")),
];

/// The app's id, which names its desktop file and its icon.
const APP: &str = "tinker-archive";
const MIME_TYPES: &str = "application/zip;application/x-7z-compressed;application/vnd.rar;application/x-tar;\
application/gzip;application/x-compressed-tar;";

/// One of the two commands.
struct Verb {
    switch: Switch,
    words: &'static str,
    option: &'static str,
    /// Dolphin's name for the action.
    action: &'static str,
    /// The end of Nemo's file name and of Thunar's id.
    id: &'static str,
}

const VERBS: [Verb; 2] = [
    Verb {
        switch: Switch::Here,
        words: "Extract here",
        option: "--extract-here",
        action: "extractHere",
        id: "extract-here",
    },
    Verb {
        switch: Switch::Folder,
        words: "Extract to folder",
        option: "--extract-to",
        action: "extractTo",
        id: "extract-to",
    },
];

/// Whose an entry is, by the program its command names.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Owner {
    Mine,
    /// A program that no longer exists.
    Gone,
    /// Another program that is there, or something this module did not write.
    Theirs,
    /// There is no entry.
    Nobody,
}

impl Owner {
    fn removable(&self) -> bool {
        matches!(self, Self::Mine | Self::Gone)
    }
}

/// Where the files go, and what is looked for.
pub(crate) struct Linux {
    /// This program's full path: in an AppImage the image, not what runs inside it.
    program: PathBuf,
    /// `$XDG_DATA_HOME`
    data: PathBuf,
    /// `$XDG_CONFIG_HOME`
    config: PathBuf,
    /// `$XDG_DATA_DIRS`, where a package puts the desktop file.
    system_data: Vec<PathBuf>,
    /// Thunar's actions for everyone, which a user's file replaces.
    system_thunar: PathBuf,
    /// `$PATH`, where the file managers are looked for.
    search: Vec<PathBuf>,
    changing: Mutex<()>,
}

/// An AppImage runs from a mount that goes away, so what is named is the image. Only for a program that runs from
/// that mount: another program's AppImage may have started this one, and left its variables behind.
fn appimage(current: &Path, image: Option<PathBuf>, mount: Option<PathBuf>) -> Option<PathBuf> {
    let (image, mount) = (image?, mount?);
    (image.is_absolute() && mount.is_absolute() && current.starts_with(mount)).then_some(image)
}

/// Writes `content` to a second file and renames it over `path`, if it is not there already.
fn write_file(path: &Path, content: &[u8], executable: bool) -> io::Result<()> {
    if fs::read(path).is_ok_and(|there| there == content) && mode_is(path, executable) {
        return Ok(());
    }
    let folder = path
        .parent()
        .ok_or_else(|| io::Error::other("the file is in no folder"))?;
    fs::create_dir_all(folder)?;
    let mut second = path.as_os_str().to_owned();
    second.push(format!(".{}.tmp", std::process::id()));
    let second = PathBuf::from(second);
    let written = (|| {
        let mut file = fs::File::create(&second)?;
        file.write_all(content)?;
        set_mode(&file, path, executable)?;
        drop(file);
        fs::rename(&second, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&second);
    }
    written
}

#[cfg(unix)]
fn mode_is(path: &Path, executable: bool) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    !executable || fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o777 == 0o755)
}

#[cfg(not(unix))]
fn mode_is(_: &Path, _: bool) -> bool {
    true
}

/// A menu entry that is run has mode 755. A file that was there keeps its own otherwise.
#[cfg(unix)]
fn set_mode(file: &fs::File, path: &Path, executable: bool) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = if executable {
        Some(fs::Permissions::from_mode(0o755))
    } else {
        fs::metadata(path).ok().map(|m| m.permissions())
    };
    mode.map_or(Ok(()), |mode| file.set_permissions(mode))
}

#[cfg(not(unix))]
fn set_mode(_: &fs::File, _: &Path, _: bool) -> io::Result<()> {
    Ok(())
}

fn remove_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// The text of a file, or nothing if it is not there.
fn read(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// The value of `key` in the group `[group]` of a desktop file.
fn value_of<'a>(file: &'a str, group: &str, key: &str) -> Option<&'a str> {
    let mut inside = false;
    for line in file.lines() {
        if let Some(name) = line.strip_prefix('[') {
            inside = name.strip_suffix(']') == Some(group);
        } else if inside
            && let Some(value) = line.strip_prefix(key).and_then(|l| l.strip_prefix('='))
        {
            return Some(value);
        }
    }
    None
}

impl Linux {
    /// Not compiled where only the tests see this file: nothing there may reach the real folders.
    #[cfg(all(unix, not(target_os = "macos")))]
    pub(super) fn system() -> Option<Self> {
        let folder = |variable: &str, fallback: &str| {
            std::env::var_os(variable)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .or_else(|| std::env::home_dir().map(|home| home.join(fallback)))
        };
        let list = |variable: &str, fallback: &str| {
            let value = std::env::var_os(variable)
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| fallback.into());
            std::env::split_paths(&value)
                .filter(|p| p.is_absolute())
                .collect()
        };
        let current = std::env::current_exe().ok()?;
        let variable = |name| std::env::var_os(name).map(PathBuf::from);
        Some(Self {
            program: appimage(&current, variable("APPIMAGE"), variable("APPDIR"))
                .unwrap_or(current),
            data: folder("XDG_DATA_HOME", ".local/share")?,
            config: folder("XDG_CONFIG_HOME", ".config")?,
            system_data: list("XDG_DATA_DIRS", "/usr/local/share:/usr/share"),
            system_thunar: PathBuf::from("/etc/xdg/Thunar/uca.xml"),
            search: list("PATH", ""),
            changing: Mutex::new(()),
        })
    }

    /// The path as the files can hold it.
    fn named(&self) -> io::Result<&str> {
        self.program
            .to_str()
            .filter(|p| !p.chars().any(char::is_control))
            .ok_or_else(|| io::Error::other("the program's path cannot be written in a menu entry"))
    }

    fn owner_of(&self, program: Option<String>) -> Owner {
        match program.map(PathBuf::from) {
            Some(program) if program == self.program => Owner::Mine,
            Some(program) if program.is_absolute() && matches!(program.try_exists(), Ok(false)) => {
                Owner::Gone
            }
            _ => Owner::Theirs,
        }
    }

    /// A package installed the desktop file, and with it the icons.
    fn packaged(&self) -> bool {
        let name = format!("applications/{APP}.desktop");
        self.system_data.iter().any(|d| d.join(&name).is_file())
    }

    fn found(&self) -> Vec<FileManager> {
        let there = |name: &str| self.search.iter().any(|d| d.join(name).is_file());
        [
            (FileManager::Files, &["nautilus"][..]),
            (FileManager::Dolphin, &["dolphin"][..]),
            (FileManager::Nemo, &["nemo"][..]),
            (FileManager::Thunar, &["thunar", "Thunar"][..]),
        ]
        .into_iter()
        .filter(|(_, names)| names.iter().any(|n| there(n)))
        .map(|(manager, _)| manager)
        .collect()
    }

    // The desktop file, which puts the app in `Open with`.

    fn desktop(&self) -> PathBuf {
        self.data.join(format!("applications/{APP}.desktop"))
    }

    fn desktop_owner(&self) -> io::Result<Owner> {
        Ok(match read(&self.desktop())? {
            None => Owner::Nobody,
            Some(file) => self
                .owner_of(value_of(&file, "Desktop Entry", "Exec").and_then(text::desktop_program)),
        })
    }

    fn write_desktop(&self) -> io::Result<()> {
        let program = self.named()?;
        let file = format!(
            "[Desktop Entry]\n\
             Type=Application\n\
             Name=Tinker Archive\n\
             GenericName=Archive extractor\n\
             Comment=Open and extract ZIP, 7z, RAR, tar and gzip archives\n\
             Exec={} -- %F\n\
             TryExec={}\n\
             Icon={APP}\n\
             Terminal=false\n\
             Categories=Utility;Archiving;Compression;\n\
             MimeType={MIME_TYPES}\n\
             StartupWMClass={APP}\n",
            desktop_command(program),
            desktop_value(program),
        );
        write_file(&self.desktop(), file.as_bytes(), false)
    }

    // Dolphin: one file with an action for each command that is on.

    fn dolphin(&self) -> PathBuf {
        self.data.join(format!("kio/servicemenus/{APP}.desktop"))
    }

    fn dolphin_action(file: &str, verb: &Verb) -> Option<String> {
        let group = format!("Desktop Action {}", verb.action);
        value_of(file, &group, "Exec").map(str::to_owned)
    }

    fn dolphin_owner(&self, verb: &Verb) -> io::Result<Owner> {
        let file = read(&self.dolphin())?;
        Ok(match file.and_then(|f| Self::dolphin_action(&f, verb)) {
            None => Owner::Nobody,
            Some(exec) => self.owner_of(text::desktop_program(&exec)),
        })
    }

    /// Writes the file with the given `Exec` line for each command, or removes it if there is none.
    fn write_dolphin(&self, execs: [Option<String>; 2]) -> io::Result<()> {
        if execs.iter().all(Option::is_none) {
            return remove_file(&self.dolphin());
        }
        let actions: String = VERBS
            .iter()
            .zip(&execs)
            .filter(|(_, exec)| exec.is_some())
            .map(|(verb, _)| format!("{};", verb.action))
            .collect();
        let mut file = format!(
            "[Desktop Entry]\n\
             Type=Service\n\
             MimeType={MIME_TYPES}\n\
             Actions={actions}\n\
             X-KDE-Priority=TopLevel\n"
        );
        for (verb, exec) in VERBS.iter().zip(execs) {
            if let Some(exec) = exec {
                file.push_str(&format!(
                    "\n[Desktop Action {}]\nName={}\nIcon={APP}\nExec={exec}\n",
                    verb.action, verb.words
                ));
            }
        }
        write_file(&self.dolphin(), file.as_bytes(), true)
    }

    /// Rewrites Dolphin's file, making our action for each command that `ours` answers `true` for, dropping the one
    /// it answers `false` for, and keeping what it has no answer for.
    fn change_dolphin(&self, ours: impl Fn(&Verb, &Owner) -> Option<bool>) -> io::Result<()> {
        let file = read(&self.dolphin())?.unwrap_or_default();
        let mut execs = [None, None];
        let mut changed = false;
        for (verb, exec) in VERBS.iter().zip(&mut execs) {
            let there = Self::dolphin_action(&file, verb);
            let owner = self.dolphin_owner(verb)?;
            *exec = match ours(verb, &owner) {
                Some(true) => Some(format!(
                    "{} {} -- %F",
                    desktop_command(self.named()?),
                    verb.option
                )),
                Some(false) => None,
                None => there.clone(),
            };
            changed |= *exec != there;
        }
        if changed {
            self.write_dolphin(execs)?;
        }
        Ok(())
    }

    // Nemo: a file for each command.

    fn nemo(&self, verb: &Verb) -> PathBuf {
        self.data
            .join(format!("nemo/actions/{APP}-{}.nemo_action", verb.id))
    }

    fn nemo_owner(&self, verb: &Verb) -> io::Result<Owner> {
        Ok(match read(&self.nemo(verb))? {
            None => Owner::Nobody,
            Some(file) => self
                .owner_of(value_of(&file, "Nemo Action", "Exec").and_then(text::desktop_program)),
        })
    }

    fn write_nemo(&self, verb: &Verb) -> io::Result<()> {
        let program = self.named()?;
        let file = format!(
            "[Nemo Action]\n\
             Name={}\n\
             Exec={} {} -- %F\n\
             Icon-Name={APP}\n\
             Selection=notnone\n\
             Extensions=zip;7z;rar;tar;gz;tgz;001;\n\
             Dependencies={};\n",
            verb.words,
            desktop_command(program),
            verb.option,
            desktop_value(program).replace(';', "\\;"),
        );
        write_file(&self.nemo(verb), file.as_bytes(), false)
    }

    // Nautilus: a script for each command, named as the menu shows it.

    fn script(&self, verb: &Verb) -> PathBuf {
        self.data.join("nautilus/scripts").join(verb.words)
    }

    /// The program that the script of this name runs, if it is a script of our making, by any copy. One that is not
    /// is the user's own. `None` if there is no such file.
    fn script_program(&self, verb: &Verb) -> io::Result<Option<Option<String>>> {
        let file = match fs::read(self.script(verb)) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let end = format!(" {} -- \"$@\"\n", verb.option);
        Ok(Some(
            std::str::from_utf8(&file)
                .ok()
                .and_then(|f| f.strip_prefix("#!/bin/sh\nexec "))
                .and_then(|f| f.strip_suffix(&end))
                .and_then(quoted_word)
                .filter(|(_, rest)| rest.is_empty())
                .map(|(program, _)| program),
        ))
    }

    fn script_owner(&self, verb: &Verb) -> io::Result<Owner> {
        Ok(match self.script_program(verb)? {
            None => Owner::Nobody,
            Some(program) => self.owner_of(program),
        })
    }

    fn write_script(&self, verb: &Verb) -> io::Result<()> {
        // The name is one that a person might have given a script of their own.
        if self.script_program(verb)? == Some(None) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("a script called “{}” is already there", verb.words),
            ));
        }
        let file = format!(
            "#!/bin/sh\nexec {} {} -- \"$@\"\n",
            shell_quoted(self.named()?),
            verb.option
        );
        write_file(&self.script(verb), file.as_bytes(), true)
    }

    // Thunar: two actions among the user's own, in one file.

    fn actions(&self) -> PathBuf {
        self.config.join("Thunar/uca.xml")
    }

    fn thunar_owner(&self, verb: &Verb) -> io::Result<Owner> {
        let Some(file) = read(&self.actions())? else {
            return Ok(Owner::Nobody);
        };
        Ok(match thunar::command(&file, verb.id) {
            None => Owner::Nobody,
            Some(command) => self.owner_of(command.and_then(|c| {
                let command = c.replace("%%", "%");
                quoted_word(&command).map(|(program, _)| program)
            })),
        })
    }

    /// Takes out the actions of the commands that `ours` answers for, and puts ours in for those it answers `true`.
    fn change_thunar(&self, ours: impl Fn(&Verb, &Owner) -> Option<bool>) -> io::Result<()> {
        let mut changes = Vec::new();
        for verb in &VERBS {
            if let Some(on) = ours(verb, &self.thunar_owner(verb)?) {
                changes.push((verb, on));
            }
        }
        if changes.is_empty() {
            return Ok(());
        }
        // A link, as a set of dotfiles may make it, is followed: the file it leads to is what changes.
        let path = fs::canonicalize(self.actions()).unwrap_or_else(|_| self.actions());
        let own = read(&path)?;
        let adding = changes.iter().any(|&(_, on)| on);
        let before = match &own {
            Some(text) => text.clone(),
            // Without a file of the user's there is nothing to take out of.
            None if !adding => return Ok(()),
            None => read(&self.system_thunar)?.ok_or_else(|| {
                io::Error::other("Thunar has no list of actions yet: there is no uca.xml to add to")
            })?,
        };
        let mut after = before.clone();
        for (verb, on) in changes {
            if !on {
                after = thunar::without(&after, verb.id);
            } else {
                let command = format!(
                    "{} {} -- %F",
                    shell_quoted(self.named()?).replace('%', "%%"),
                    verb.option
                );
                after = thunar::with(&after, verb.words, verb.id, &xml_text(&command)).ok_or_else(
                    || io::Error::other("Thunar’s list of actions has no closing </actions>"),
                )?;
            }
        }
        if after == before && own.is_some() {
            return Ok(());
        }
        write_file(&path, after.as_bytes(), false)
    }

    // The icons, which only an app that no package installed puts in place.

    fn icon(&self, size: &str, extension: &str) -> PathBuf {
        self.data
            .join(format!("icons/hicolor/{size}/apps/{APP}.{extension}"))
    }

    /// Icons for as long as there is an entry that names them.
    fn keep_icons(&self) -> io::Result<()> {
        if self.packaged() {
            return Ok(());
        }
        let mut wanted = self.desktop().exists() || self.dolphin().exists();
        for verb in &VERBS {
            wanted |= self.nemo(verb).exists()
                || matches!(self.script_program(verb)?, Some(Some(_)))
                || self.thunar_owner(verb)? != Owner::Nobody;
        }
        for (size, extension, icon) in ICONS {
            let path = self.icon(size, extension);
            if wanted {
                write_file(&path, icon, false)?;
            } else {
                remove_file(&path)?;
            }
        }
        Ok(())
    }

    /// Every entry of a command there is, and whose.
    fn owners(&self, verb: &Verb) -> io::Result<[Owner; 4]> {
        Ok([
            self.dolphin_owner(verb)?,
            self.nemo_owner(verb)?,
            self.script_owner(verb)?,
            self.thunar_owner(verb)?,
        ])
    }

    fn any_entry(&self, wanted: impl Fn(&Owner) -> bool) -> bool {
        self.desktop_owner().is_ok_and(|o| wanted(&o))
            || VERBS
                .iter()
                .any(|v| self.owners(v).is_ok_and(|o| o.iter().any(&wanted)))
    }

    fn set_command(&self, verb: &Verb, on: bool) -> io::Result<()> {
        let managers = self.found();
        let has = |manager| managers.contains(&manager);
        // Each file manager is tried, so that one that fails does not keep the others from being done.
        let mut results = Vec::new();
        // What is turned on goes to the file managers that are here; what is turned off goes from all.
        let answer = |manager: FileManager, owner: &Owner| match on {
            true => has(manager).then_some(true),
            false => owner.removable().then_some(false),
        };
        results.push(self.change_dolphin(|v, owner| {
            (v.switch == verb.switch)
                .then(|| answer(FileManager::Dolphin, owner))
                .flatten()
        }));
        results.push(self.nemo_owner(verb).and_then(|owner| {
            match answer(FileManager::Nemo, &owner) {
                Some(true) => self.write_nemo(verb),
                Some(false) => remove_file(&self.nemo(verb)),
                None => Ok(()),
            }
        }));
        results.push(self.script_owner(verb).and_then(|owner| {
            match answer(FileManager::Files, &owner) {
                Some(true) => self.write_script(verb),
                Some(false) => remove_file(&self.script(verb)),
                None => Ok(()),
            }
        }));
        results.push(self.change_thunar(|v, owner| {
            (v.switch == verb.switch)
                .then(|| answer(FileManager::Thunar, owner))
                .flatten()
        }));
        results.into_iter().collect()
    }
}

impl Integration for Linux {
    fn has(&self, switch: Switch) -> bool {
        switch != Switch::Path
    }

    fn status(&self) -> Status {
        let managers = self.found();
        let command = |verb: &Verb| {
            self.owners(verb)
                .is_ok_and(|owners| owners.contains(&Owner::Mine))
        };
        let [here, folder] = [command(&VERBS[0]), command(&VERBS[1])];
        let commands = !managers.is_empty();
        Status {
            open: (!self.packaged()).then(|| self.desktop_owner().is_ok_and(|o| o == Owner::Mine)),
            here: commands.then_some(here),
            folder: commands.then_some(folder),
            default_apps: false,
            explorer: false,
            note: if commands && (here || folder) {
                Note::Added(managers)
            } else {
                Note::Nothing
            },
        }
    }

    fn set(&self, switch: Switch, on: bool) -> io::Result<()> {
        let _one = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        let done = match VERBS.iter().find(|v| v.switch == switch) {
            Some(verb) => self.set_command(verb, on),
            None if switch == Switch::Path => {
                return Err(io::Error::other("PATH is not switched here"));
            }
            // A package's desktop file does this already.
            None if on && self.packaged() => Ok(()),
            None if on => self.write_desktop(),
            None => self.desktop_owner().and_then(|owner| {
                if owner.removable() {
                    remove_file(&self.desktop())
                } else {
                    Ok(())
                }
            }),
        };
        done.and(self.keep_icons())
    }

    fn refresh(&self) -> io::Result<()> {
        let _one = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        let ours = |owner: &Owner| owner.removable();
        let keep = |owner: &Owner| *owner != Owner::Theirs;
        let mut results = Vec::new();
        if ours(&self.desktop_owner()?) && !self.packaged() {
            results.push(self.write_desktop());
        }
        let managers = self.found();
        let has = |manager| managers.contains(&manager);
        for verb in &VERBS {
            if !self.owners(verb)?.iter().any(ours) {
                continue;
            }
            results.push(self.change_dolphin(|v, owner| {
                (v.switch == verb.switch && has(FileManager::Dolphin) && keep(owner))
                    .then_some(true)
            }));
            if has(FileManager::Nemo) && keep(&self.nemo_owner(verb)?) {
                results.push(self.write_nemo(verb));
            }
            if has(FileManager::Files) && keep(&self.script_owner(verb)?) {
                results.push(self.write_script(verb));
            }
            results.push(self.change_thunar(|v, owner| {
                (v.switch == verb.switch && has(FileManager::Thunar) && keep(owner)).then_some(true)
            }));
        }
        results.push(self.keep_icons());
        results.into_iter().collect()
    }

    fn stale(&self) -> bool {
        self.any_entry(|owner| *owner == Owner::Gone)
    }
}

#[cfg(test)]
mod tests;
