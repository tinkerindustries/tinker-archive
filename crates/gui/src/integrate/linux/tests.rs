//! Checks 8, 25 and 33 of docs/design/packaging.md for the file managers, in folders of a test's own.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[cfg(unix)]
use super::text::xml_meaning;
use super::text::{desktop_program, desktop_text};
use super::*;
use crate::integrate::{command, repair};
use crate::launch::{self, Launch};
use crate::single::Command;

/// A desktop's folders, with the file managers that are on its `PATH`.
struct Desktop {
    folder: tempfile::TempDir,
}

impl Desktop {
    fn new(managers: &[&str]) -> Self {
        let folder = tempfile::tempdir().expect("a temporary folder");
        let bin = folder.path().join("bin");
        fs::create_dir(&bin).expect("a folder");
        for manager in managers {
            fs::write(bin.join(manager), "").expect("a file");
        }
        Self { folder }
    }

    fn all() -> Self {
        Self::new(&["nautilus", "dolphin", "nemo", "thunar"])
    }

    fn path(&self, path: &str) -> PathBuf {
        self.folder.path().join(path)
    }

    fn entries(&self, program: impl Into<PathBuf>) -> Linux {
        Linux {
            program: program.into(),
            data: self.path("data"),
            config: self.path("config"),
            system_data: vec![self.path("usr")],
            system_thunar: self.path("etc/uca.xml"),
            search: vec![self.path("bin")],
            changing: Mutex::new(()),
        }
    }

    /// A copy of the app that is there.
    fn copy(&self, name: &str) -> PathBuf {
        let program = self.path(name).join("tinker-archive");
        fs::create_dir_all(program.parent().expect("a folder")).expect("a folder");
        fs::write(&program, "").expect("a file");
        program
    }

    fn put(&self, path: &str, content: &str) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().expect("a folder")).expect("a folder");
        fs::write(path, content).expect("written");
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.path(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
    }

    fn there(&self, path: &str) -> bool {
        self.path(path).exists()
    }

    /// Every file under the data and configuration folders, with what is in it.
    fn files(&self) -> Vec<(PathBuf, Vec<u8>)> {
        fn walk(folder: &Path, files: &mut Vec<(PathBuf, Vec<u8>)>) {
            for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, files);
                } else {
                    let content = fs::read(&path).expect("read");
                    files.push((path, content));
                }
            }
        }
        let mut files = Vec::new();
        walk(&self.path("data"), &mut files);
        walk(&self.path("config"), &mut files);
        files.sort();
        files
    }
}

/// A program that need not be there, to compare files to the letter on every system.
const PROGRAM: &str = "/opt/Tinker Archive/tinker-archive";

const DOLPHIN: &str = "data/kio/servicemenus/tinker-archive.desktop";
const NEMO_HERE: &str = "data/nemo/actions/tinker-archive-extract-here.nemo_action";
const NEMO_TO: &str = "data/nemo/actions/tinker-archive-extract-to.nemo_action";
const SCRIPT_HERE: &str = "data/nautilus/scripts/Extract here";
const SCRIPT_TO: &str = "data/nautilus/scripts/Extract to folder";
const THUNAR: &str = "config/Thunar/uca.xml";
const DESKTOP: &str = "data/applications/tinker-archive.desktop";

const NOTHING_YET: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<actions>\n</actions>\n";

/// A user's own list, with what a hand or an old Thunar may leave in it.
const OWN: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\r\n<actions>\n  <action>\n\
\t<name>Open Terminal Here &amp; wait</name>\n\t<unique-id>1234-1</unique-id>\n\
\t<command>exo-open --working-directory %f</command>\n  </action>\n<!-- </action> -->\n\n  </actions>  \n";

fn on(entries: &Linux, switches: &[Switch]) {
    for &switch in switches {
        entries.set(switch, true).expect("turned on");
    }
}

fn off(entries: &Linux) {
    command(Some(entries), Some(&OsString::from("none"))).expect("all off");
}

#[test]
fn the_files_are_as_specified() {
    let desktop = Desktop::all();
    desktop.put("etc/uca.xml", NOTHING_YET);
    let entries = desktop.entries(PROGRAM);
    on(&entries, &[Switch::Open, Switch::Here, Switch::Folder]);

    assert_eq!(
        desktop.read(DOLPHIN),
        "[Desktop Entry]\n\
         Type=Service\n\
         MimeType=application/zip;application/x-7z-compressed;application/vnd.rar;application/x-tar;application/gzip;application/x-compressed-tar;\n\
         Actions=extractHere;extractTo;\n\
         X-KDE-Priority=TopLevel\n\
         \n\
         [Desktop Action extractHere]\n\
         Name=Extract here\n\
         Icon=tinker-archive\n\
         Exec=\"/opt/Tinker Archive/tinker-archive\" --extract-here -- %F\n\
         \n\
         [Desktop Action extractTo]\n\
         Name=Extract to folder\n\
         Icon=tinker-archive\n\
         Exec=\"/opt/Tinker Archive/tinker-archive\" --extract-to -- %F\n"
    );
    assert_eq!(
        desktop.read(NEMO_HERE),
        "[Nemo Action]\n\
         Name=Extract here\n\
         Exec=\"/opt/Tinker Archive/tinker-archive\" --extract-here -- %F\n\
         Icon-Name=tinker-archive\n\
         Selection=notnone\n\
         Extensions=zip;7z;rar;tar;gz;tgz;001;\n\
         Dependencies=/opt/Tinker Archive/tinker-archive;\n"
    );
    assert!(desktop.read(NEMO_TO).contains("Name=Extract to folder\n"));
    assert_eq!(
        desktop.read(SCRIPT_HERE),
        "#!/bin/sh\nexec \"/opt/Tinker Archive/tinker-archive\" --extract-here -- \"$@\"\n"
    );
    assert_eq!(
        desktop.read(SCRIPT_TO),
        "#!/bin/sh\nexec \"/opt/Tinker Archive/tinker-archive\" --extract-to -- \"$@\"\n"
    );
    let action = |words: &str, id: &str, option: &str| {
        format!(
            "<action>\n\
             \t<icon>tinker-archive</icon>\n\
             \t<name>{words}</name>\n\
             \t<unique-id>tinker-archive-{id}</unique-id>\n\
             \t<command>\"/opt/Tinker Archive/tinker-archive\" {option} -- %F</command>\n\
             \t<description>Extract with Tinker Archive</description>\n\
             \t<patterns>*.zip;*.7z;*.rar;*.tar;*.gz;*.tgz;*.001</patterns>\n\
             \t<other-files/>\n\
             </action>\n"
        )
    };
    assert_eq!(
        desktop.read(THUNAR),
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<actions>\n{}{}</actions>\n",
            action("Extract here", "extract-here", "--extract-here"),
            action("Extract to folder", "extract-to", "--extract-to"),
        )
    );
    assert_eq!(
        desktop.read(DESKTOP),
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Tinker Archive\n\
         GenericName=Archive extractor\n\
         Comment=Open and extract ZIP, 7z, RAR, tar and gzip archives\n\
         Exec=\"/opt/Tinker Archive/tinker-archive\" -- %F\n\
         TryExec=/opt/Tinker Archive/tinker-archive\n\
         Icon=tinker-archive\n\
         Terminal=false\n\
         Categories=Utility;Archiving;Compression;\n\
         MimeType=application/zip;application/x-7z-compressed;application/vnd.rar;application/x-tar;application/gzip;application/x-compressed-tar;\n\
         StartupWMClass=tinker-archive\n"
    );
    #[cfg(unix)]
    for path in [DOLPHIN, SCRIPT_HERE, SCRIPT_TO] {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = fs::metadata(desktop.path(path))
            .expect("there")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755, "{path}");
    }
    for size in [
        "16x16", "24x24", "32x32", "48x48", "64x64", "128x128", "256x256",
    ] {
        assert!(desktop.there(&format!(
            "data/icons/hicolor/{size}/apps/tinker-archive.png"
        )));
    }
    assert!(desktop.there("data/icons/hicolor/scalable/apps/tinker-archive.svg"));
}

#[test]
fn switches_go_off_one_by_one_and_none_leaves_no_file() {
    let desktop = Desktop::all();
    desktop.put("etc/uca.xml", NOTHING_YET);
    let entries = desktop.entries(PROGRAM);
    on(&entries, &[Switch::Open, Switch::Here, Switch::Folder]);

    entries.set(Switch::Here, false).expect("off");
    let dolphin = desktop.read(DOLPHIN);
    assert!(dolphin.contains("Actions=extractTo;\n"), "{dolphin}");
    assert!(!dolphin.contains("--extract-here"), "{dolphin}");
    assert!(!desktop.there(NEMO_HERE) && desktop.there(NEMO_TO));
    assert!(!desktop.there(SCRIPT_HERE) && desktop.there(SCRIPT_TO));
    assert!(!desktop.read(THUNAR).contains("extract-here"));
    assert!(desktop.there(DESKTOP));
    assert_eq!(entries.status().here, Some(false));
    assert_eq!(entries.status().folder, Some(true));
    assert_eq!(entries.status().open, Some(true));

    off(&entries);
    // Thunar's file is the user's: it stays, without our blocks.
    assert_eq!(
        desktop.files(),
        [(desktop.path(THUNAR), NOTHING_YET.as_bytes().to_vec())]
    );
}

#[test]
fn what_is_in_thunars_file_stays_byte_for_byte() {
    let desktop = Desktop::all();
    desktop.put(THUNAR, OWN);
    let entries = desktop.entries(PROGRAM);
    for order in [
        [Switch::Here, Switch::Folder],
        [Switch::Folder, Switch::Here],
    ] {
        on(&entries, &order);
        let with = desktop.read(THUNAR);
        assert!(with.contains("tinker-archive-extract-here"));
        assert!(with.contains("tinker-archive-extract-to"));
        // Written again, one command at a time, it is the same to the byte: nothing changes places.
        for switch in order {
            on(&entries, &[switch]);
            assert_eq!(desktop.read(THUNAR), with);
        }
        entries.set(order[0], false).expect("off");
        entries.set(order[1], false).expect("off");
        assert_eq!(desktop.read(THUNAR), OWN);
    }
    // A list on one line.
    desktop.put(THUNAR, "<actions></actions>");
    on(&entries, &[Switch::Here]);
    off(&entries);
    assert_eq!(desktop.read(THUNAR), "<actions></actions>");
}

#[test]
fn thunar_starts_from_the_systems_list_and_a_list_without_an_end_is_left_alone() {
    let desktop = Desktop::new(&["thunar"]);
    let entries = desktop.entries(PROGRAM);
    // Neither file.
    let why = entries
        .set(Switch::Here, true)
        .expect_err("nothing to add to");
    assert_eq!(
        why.to_string(),
        "Thunar has no list of actions yet: there is no uca.xml to add to"
    );
    assert!(!desktop.there(THUNAR));
    // Turning off what is not there makes no file either.
    desktop.put("etc/uca.xml", OWN);
    off(&entries);
    assert!(!desktop.there(THUNAR));

    on(&entries, &[Switch::Here]);
    let made = desktop.read(THUNAR);
    assert!(made.contains("Open Terminal Here") && made.contains("tinker-archive-extract-here"));

    for broken in ["", "<actions>\n<action>\n</action>\n"] {
        desktop.put(THUNAR, broken);
        assert!(entries.set(Switch::Here, true).is_err());
        assert_eq!(desktop.read(THUNAR), broken);
    }
}

#[test]
fn only_the_file_managers_that_are_there_get_entries() {
    let desktop = Desktop::new(&["dolphin"]);
    let entries = desktop.entries(PROGRAM);
    on(&entries, &[Switch::Here]);
    assert!(desktop.there(DOLPHIN));
    assert!(!desktop.there(NEMO_HERE) && !desktop.there(SCRIPT_HERE) && !desktop.there(THUNAR));
    assert_eq!(
        entries.status().note,
        Note::Added(vec![FileManager::Dolphin])
    );

    let none = Desktop::new(&[]);
    let entries = none.entries(PROGRAM);
    let status = entries.status();
    assert_eq!((status.here, status.folder), (None, None));
    assert_eq!(status.open, Some(false));
    on(&entries, &[Switch::Here, Switch::Folder]);
    assert!(none.files().is_empty());
}

#[test]
fn an_app_from_a_package_is_not_offered_again_and_has_its_icons() {
    let desktop = Desktop::all();
    desktop.put("etc/uca.xml", NOTHING_YET);
    desktop.put(
        "usr/applications/tinker-archive.desktop",
        "[Desktop Entry]\n",
    );
    let entries = desktop.entries(PROGRAM);
    assert_eq!(entries.status().open, None);
    on(&entries, &[Switch::Open, Switch::Here]);
    assert!(!desktop.there(DESKTOP));
    assert!(desktop.there(NEMO_HERE));
    assert!(!desktop.there("data/icons"));
}

#[test]
fn a_script_of_the_users_own_is_neither_replaced_nor_removed() {
    let desktop = Desktop::all();
    desktop.put("etc/uca.xml", NOTHING_YET);
    desktop.put(SCRIPT_HERE, "#!/bin/sh\nunzip \"$1\"\n");
    let entries = desktop.entries(PROGRAM);
    let failed = entries.set(Switch::Here, true).expect_err("in the way");
    assert!(failed.to_string().contains("Extract here"), "{failed}");
    // The other file managers have the command all the same.
    assert!(desktop.there(NEMO_HERE) && desktop.there(DOLPHIN));
    off(&entries);
    assert_eq!(desktop.read(SCRIPT_HERE), "#!/bin/sh\nunzip \"$1\"\n");
}

#[test]
fn the_entries_of_another_copy_are_kept_and_taken_over() {
    let desktop = Desktop::all();
    desktop.put("etc/uca.xml", NOTHING_YET);
    let first = desktop.entries(desktop.copy("first"));
    let second = desktop.entries(desktop.copy("second"));
    on(&second, &[Switch::Open, Switch::Here, Switch::Folder]);
    let theirs = desktop.files();

    assert_eq!(first.status().here, Some(false));
    assert_eq!(first.status().open, Some(false));
    off(&first);
    first.refresh().expect("nothing to do");
    assert!(!first.stale());
    assert_eq!(desktop.files(), theirs);

    on(&first, &[Switch::Here]);
    assert_eq!(first.status().here, Some(true));
    assert_eq!(second.status().here, Some(false));
    assert_eq!(second.status().folder, Some(true));
    let dolphin = desktop.read(DOLPHIN);
    assert!(dolphin.contains("--extract-here") && dolphin.contains("--extract-to"));
    off(&second);
    let dolphin = desktop.read(DOLPHIN);
    assert!(dolphin.contains("--extract-here") && !dolphin.contains("--extract-to"));
    assert!(desktop.there(NEMO_HERE) && !desktop.there(NEMO_TO));
    assert!(!desktop.there(DESKTOP));
}

#[test]
fn the_entries_of_a_copy_that_has_gone_are_repaired() {
    let desktop = Desktop::all();
    desktop.put("etc/uca.xml", NOTHING_YET);
    let moved = desktop.copy("moved");
    on(&desktop.entries(&moved), &[Switch::Open, Switch::Folder]);

    let program = desktop.copy("here now");
    fs::remove_dir_all(moved.parent().expect("a folder")).expect("gone");
    let entries = desktop.entries(&program);
    assert!(entries.stale());
    repair(&entries);
    assert!(!entries.stale());
    assert_eq!(entries.status().open, Some(true));
    assert_eq!(entries.status().folder, Some(true));
    assert_eq!(entries.status().here, Some(false));
    for path in [DESKTOP, DOLPHIN, NEMO_TO, SCRIPT_TO, THUNAR] {
        let file = desktop.read(path);
        assert!(file.contains("here now"), "{path}: {file}");
        assert!(!file.contains("moved"), "{path}: {file}");
    }
    assert!(!desktop.there(NEMO_HERE) && !desktop.there(SCRIPT_HERE));
}

#[test]
fn an_appimage_names_the_image_only_when_it_runs_from_it() {
    let here = |p: &str| std::env::temp_dir().join(p);
    let (current, image, mount) = (here("mount/usr/bin/tka"), here("a.AppImage"), here("mount"));
    assert_eq!(
        appimage(&current, Some(image.clone()), Some(mount.clone())),
        Some(image.clone())
    );
    // Started by another program's AppImage, whose variables are still set.
    let installed = here("usr/bin/tinker-archive");
    assert_eq!(appimage(&installed, Some(image.clone()), Some(mount)), None);
    assert_eq!(appimage(&current, Some(image), None), None);
    assert_eq!(appimage(&current, None, None), None);
}

// Check 33: names that look like options, through the lines that are written.

const NAMES: [&str; 12] = [
    "--integrate",
    "none",
    "--extract-here",
    "--extract-to",
    "--",
    "-psn_1.zip",
    "--appimage-help",
    "--extract-to.zip",
    "with space.zip",
    "it's \"quoted\".zip",
    "$HOME `id` \\.zip",
    "100% %F %%.zip",
];

/// A folder name that the lines have to quote: a `"` cannot be in a name on Windows.
#[cfg(unix)]
const AWKWARD: &str = "a $x `y` %F %% \"z\" 'w' \\v & <u>; --integrate";
#[cfg(not(unix))]
const AWKWARD: &str = "a $x `y` %F %% 'w' & ; --integrate";

fn asks(arguments: Vec<String>, command: Command, files: &[&str], line: &str) {
    let arguments = arguments.into_iter().map(OsString::from);
    let Launch::Request(request) = launch::read(arguments, false) else {
        panic!("{files:?} changed what {line} asks for");
    };
    assert_eq!(request.command, command, "{line}");
    let expected: Vec<_> = files
        .iter()
        .map(|f| std::path::absolute(f).expect("a path"))
        .collect();
    assert_eq!(request.paths, expected, "{line}");
}

/// The words of a line as GLib and KDE take them apart: the quoting of a shell, and nothing else of one.
fn words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = None::<String>;
    let mut characters = line.chars();
    while let Some(c) = characters.next() {
        match c {
            ' ' => words.extend(word.take()),
            '\'' => {
                let word = word.get_or_insert_default();
                word.extend(characters.by_ref().take_while(|&c| c != '\''));
            }
            '"' => {
                let word = word.get_or_insert_default();
                while let Some(c) = characters.next() {
                    match c {
                        '"' => break,
                        '\\' => match characters.next() {
                            Some(c @ ('"' | '\\' | '$' | '`')) => word.push(c),
                            other => word.extend(std::iter::once('\\').chain(other)),
                        },
                        c => word.push(c),
                    }
                }
            }
            '\\' => word.get_or_insert_default().extend(characters.next()),
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

/// An `Exec` line as the desktop entry rules run it: the value unescaped, split, and then the field codes, `%F` as one
/// argument for each file.
fn desktop_arguments(exec: &str, files: &[&str]) -> Vec<String> {
    let mut arguments = Vec::new();
    for word in words(&desktop_text(exec)) {
        if word == "%F" {
            arguments.extend(files.iter().map(|&f| f.to_owned()));
        } else {
            arguments.push(word.replace("%%", "%"));
        }
    }
    arguments
}

/// Nemo puts the quoted names into the line and then splits it, with `%%` for a percent.
fn nemo_arguments(exec: &str, files: &[&str]) -> Vec<String> {
    let exec = desktop_text(exec);
    let escaped = |file: &str| {
        let mut word = String::new();
        for c in file.chars() {
            if !c.is_ascii_alphanumeric() && c.is_ascii() {
                word.push('\\');
            }
            word.push(c);
        }
        word
    };
    let names: Vec<String> = files.iter().map(|f| escaped(f)).collect();
    let mut line = String::new();
    let mut characters = exec.chars();
    while let Some(c) = characters.next() {
        if c != '%' {
            line.push(c);
            continue;
        }
        match characters.next() {
            Some('%') => line.push('%'),
            Some('F') => line.push_str(&names.join(" ")),
            other => line.extend(std::iter::once('%').chain(other)),
        }
    }
    words(&line)
}

fn line_of<'a>(file: &'a str, start: &str) -> &'a str {
    file.lines()
        .find_map(|line| line.strip_prefix(start))
        .unwrap_or_else(|| panic!("no {start} in {file}"))
}

#[test]
fn every_desktop_line_passes_a_file_of_any_name_as_a_file() {
    let desktop = Desktop::all();
    desktop.put("etc/uca.xml", NOTHING_YET);
    let program = desktop.copy(AWKWARD);
    let named = program.to_str().expect("UTF-8").to_owned();
    let entries = desktop.entries(&program);
    on(&entries, &[Switch::Open, Switch::Here, Switch::Folder]);
    let dolphin = desktop.read(DOLPHIN);
    let dolphin_exec = |action: &str| {
        let (_, after) = dolphin
            .split_once(&format!("[Desktop Action {action}]"))
            .expect("the action");
        line_of(after, "Exec=").to_owned()
    };
    let lines = [
        (
            Command::Open,
            line_of(&desktop.read(DESKTOP), "Exec=").to_owned(),
        ),
        (Command::ExtractHere, dolphin_exec("extractHere")),
        (Command::ExtractTo, dolphin_exec("extractTo")),
    ];
    let nemo = [
        (
            Command::ExtractHere,
            line_of(&desktop.read(NEMO_HERE), "Exec=").to_owned(),
        ),
        (
            Command::ExtractTo,
            line_of(&desktop.read(NEMO_TO), "Exec=").to_owned(),
        ),
    ];
    let single = NAMES.iter().map(|&n| vec![n]);
    for files in single.chain([NAMES.to_vec()]) {
        for (command, exec) in &lines {
            assert!(exec.contains(" -- %F"), "{exec}");
            let mut arguments = desktop_arguments(exec, &files);
            assert_eq!(arguments.remove(0), named, "{exec}");
            asks(arguments, *command, &files, exec);
        }
        for (command, exec) in &nemo {
            assert!(exec.contains(" -- %F"), "{exec}");
            let mut arguments = nemo_arguments(exec, &files);
            assert_eq!(arguments.remove(0), named, "{exec}");
            asks(arguments, *command, &files, exec);
        }
    }
    // And the program is read back from each.
    for (_, exec) in lines.iter().chain(&nemo) {
        assert_eq!(desktop_program(exec).as_deref(), Some(named.as_str()));
    }
}

/// A program that says what it was given, each argument ended by a null.
#[cfg(unix)]
fn stand_in(desktop: &Desktop) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let program = desktop.copy(AWKWARD);
    fs::write(
        &program,
        "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\0' \"$a\"; done\n",
    )
    .expect("written");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("runnable");
    program
}

#[cfg(unix)]
fn printed(command: &mut std::process::Command) -> Vec<String> {
    let run = command.output().expect("the shell runs");
    assert!(run.status.success(), "{run:?}");
    let out = String::from_utf8(run.stdout).expect("UTF-8");
    out.split_terminator('\0').map(str::to_owned).collect()
}

/// Nautilus runs the script in the folder shown, with the names alone, and Thunar gives its line to `/bin/sh`.
#[cfg(unix)]
#[test]
fn the_scripts_and_thunars_lines_pass_a_file_of_any_name_as_a_file() {
    let desktop = Desktop::all();
    desktop.put("etc/uca.xml", NOTHING_YET);
    let entries = desktop.entries(stand_in(&desktop));
    on(&entries, &[Switch::Here, Switch::Folder]);
    let thunar = desktop.read(THUNAR);
    let commands: Vec<String> = thunar
        .split("<command>")
        .skip(1)
        .map(|rest| xml_meaning(rest.split_once("</command>").expect("its end").0))
        .collect();
    assert_eq!(commands.len(), 2);
    let single = NAMES.iter().map(|&n| vec![n]);
    for files in single.chain([NAMES.to_vec()]) {
        for (command, script, thunars) in [
            (Command::ExtractHere, SCRIPT_HERE, &commands[0]),
            (Command::ExtractTo, SCRIPT_TO, &commands[1]),
        ] {
            let mut run = std::process::Command::new(desktop.path(script));
            run.args(&files);
            asks(printed(&mut run), command, &files, script);

            // Thunar quotes the names it puts in place of `%F`, and reads `%%` as a percent.
            let quoted: Vec<String> = files
                .iter()
                .map(|f| format!("'{}'", f.replace('\'', "'\\''")))
                .collect();
            let mut line = String::new();
            let mut characters = thunars.chars();
            while let Some(c) = characters.next() {
                if c != '%' {
                    line.push(c);
                    continue;
                }
                match characters.next() {
                    Some('F') => line.push_str(&quoted.join(" ")),
                    other => line.extend(other),
                }
            }
            assert!(thunars.contains(" -- %F"), "{thunars}");
            let mut run = std::process::Command::new("/bin/sh");
            run.arg("-c").arg(&line);
            asks(printed(&mut run), command, &files, &line);
        }
    }
}
