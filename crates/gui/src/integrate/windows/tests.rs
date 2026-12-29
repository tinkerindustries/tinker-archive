//! Checks 6, 7, 8 and 33 of docs/design/packaging.md, each in a key of its own under
//! `HKCU\Software\TinkerArchive-Test-<pid>`, which it removes. Nothing here makes the entries of the running user:
//! `Windows::system` is never called.

// The system has no safe interface for `CommandLineToArgvW`.
#![allow(unsafe_code)]

use std::ffi::OsString;
use std::fs;
use std::os::windows::ffi::OsStringExt;
use std::sync::atomic::{AtomicU32, Ordering};

use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::System::Registry::{REG_DWORD, REG_MULTI_SZ};
use windows_sys::Win32::UI::Shell::CommandLineToArgvW;

use super::registry::testing::{PREFIX, delete_tree, dump};
use super::*;
use crate::integrate::command;
use crate::launch::{self, Launch};
use crate::single::Command;

/// A key and a folder of a test's own. Both go when it ends, also if it fails.
struct Sandbox {
    root: String,
    folder: tempfile::TempDir,
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        delete_tree(&self.root);
    }
}

impl Sandbox {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = format!(
            "{PREFIX}{}\\{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        // Left by a run that was cut off, with the same process id.
        delete_tree(&root);
        Self {
            root,
            folder: tempfile::tempdir().expect("a temporary folder"),
        }
    }

    /// A copy of the app in a folder of this name, which is there.
    fn copy(&self, name: &str) -> PathBuf {
        let folder = self.folder.path().join(name);
        fs::create_dir_all(&folder).expect("a folder");
        let program = folder.join("tinker-archive.exe");
        fs::write(&program, "").expect("a file");
        program
    }

    fn entries(&self, program: &Path) -> Windows {
        assert!(self.root.starts_with(PREFIX));
        Windows {
            root: self.root.clone(),
            program: program.to_owned(),
            notify: false,
            windows11: true,
            changing: Mutex::new(()),
        }
    }

    fn key(&self, path: &str) -> Key {
        Key::create(&format!("{}\\{path}", self.root)).expect("a key")
    }

    fn set(&self, path: &str, name: &str, value: &str) {
        self.key(path)
            .set_text(name, &Text::new(OsStr::new(value), REG_SZ))
            .expect("written");
    }

    fn dump(&self) -> Vec<String> {
        dump(&self.root)
    }

    /// The values alone.
    fn values(&self) -> Vec<String> {
        let mut lines = self.dump();
        lines.retain(|line| !line.ends_with('\\'));
        lines
    }
}

fn switch_on(entries: &Windows, switches: &[Switch]) {
    for &switch in switches {
        entries.set(switch, true).expect("turned on");
    }
}

fn switch_off(entries: &Windows) {
    command(Some(entries), Some(OsStr::new("none"))).expect("all off");
}

fn sorted(mut lines: Vec<String>) -> Vec<String> {
    lines.sort();
    lines
}

fn open_values(exe: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for (prog_id, description, icon) in [
        ("TinkerArchive.Zip.1", "ZIP archive", 11),
        ("TinkerArchive.SevenZip.1", "7z archive", 12),
        ("TinkerArchive.Rar.1", "RAR archive", 13),
        ("TinkerArchive.Tar.1", "tar archive", 14),
        ("TinkerArchive.Gzip.1", "gzip file", 15),
    ] {
        let key = format!("Software\\Classes\\{prog_id}");
        lines.push(format!("{key} [] {description}"));
        lines.push(format!("{key}\\DefaultIcon [] \"{exe}\",-{icon}"));
        lines.push(format!(
            "{key}\\shell\\open\\command [] \"{exe}\" -- \"%1\""
        ));
    }
    for (extension, prog_id) in [
        (".zip", "TinkerArchive.Zip.1"),
        (".7z", "TinkerArchive.SevenZip.1"),
        (".rar", "TinkerArchive.Rar.1"),
        (".tar", "TinkerArchive.Tar.1"),
        (".tgz", "TinkerArchive.Tar.1"),
        (".gz", "TinkerArchive.Gzip.1"),
    ] {
        lines.push(format!(
            "Software\\Classes\\{extension}\\OpenWithProgids [{prog_id}] "
        ));
        lines.push(format!(
            "Software\\TinkerArchive\\Capabilities\\FileAssociations [{extension}] {prog_id}"
        ));
    }
    let capabilities = "Software\\TinkerArchive\\Capabilities";
    lines.push(format!("{capabilities} [ApplicationName] Tinker Archive"));
    lines.push(format!(
        "{capabilities} [ApplicationDescription] Opens and extracts ZIP, 7z, RAR, tar and gzip archives"
    ));
    lines.push(format!("{capabilities} [ApplicationIcon] \"{exe}\",-1"));
    lines.push(format!(
        "Software\\RegisteredApplications [Tinker Archive] {capabilities}"
    ));
    lines
}

fn menu_values(exe: &str, name: &str, words: &str, option: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for extension in [".zip", ".7z", ".rar", ".tar", ".tgz", ".gz", ".001"] {
        let key = format!("Software\\Classes\\SystemFileAssociations\\{extension}\\shell\\{name}");
        lines.push(format!("{key} [MUIVerb] {words}"));
        lines.push(format!("{key} [Icon] \"{exe}\",-1"));
        lines.push(format!("{key} [MultiSelectModel] Player"));
        lines.push(format!("{key}\\command [] \"{exe}\" {option} -- \"%1\""));
        if extension == ".001" {
            lines.push(format!(
                "{key} [AppliesTo] System.FileName:~\"*.7z.001\" OR System.FileName:~\"*.zip.001\""
            ));
        }
    }
    lines
}

fn here_values(exe: &str) -> Vec<String> {
    menu_values(
        exe,
        "TinkerArchive.ExtractHere",
        "Extract here",
        "--extract-here",
    )
}

fn folder_values(exe: &str) -> Vec<String> {
    menu_values(
        exe,
        "TinkerArchive.ExtractToFolder",
        "Extract to folder",
        "--extract-to",
    )
}

/// The keys that stay after everything of ours has gone: those that are never removed.
fn only_kept_keys(lines: &[String]) -> bool {
    lines.iter().all(|line| {
        [
            "Software\\",
            "Software\\Classes\\",
            "Software\\Classes\\SystemFileAssociations\\",
            "Environment\\",
        ]
        .contains(&line.as_str())
    })
}

#[test]
fn each_switch_writes_exactly_its_rows_and_none_removes_exactly_them() {
    let sandbox = Sandbox::new();
    let program = sandbox.copy("Tinker Archive");
    let exe = program.display().to_string();
    let entries = sandbox.entries(&program);

    for (switch, expected) in [
        (Switch::Open, open_values(&exe)),
        (Switch::Here, here_values(&exe)),
        (Switch::Folder, folder_values(&exe)),
        (
            Switch::Path,
            vec![format!(
                "Environment [Path] expand:{}",
                program.parent().expect("a folder").join("bin").display()
            )],
        ),
    ] {
        switch_on(&entries, &[switch]);
        assert_eq!(sandbox.values(), sorted(expected), "{switch:?}");
        switch_off(&entries);
        let left = sandbox.dump();
        assert!(only_kept_keys(&left), "{switch:?} left {left:#?}");
    }

    // And all of them at once, twice, which changes nothing the second time.
    let word = OsStr::new("open,here,folder,path");
    command(Some(&entries), Some(word)).expect("on");
    let all = sandbox.dump();
    command(Some(&entries), Some(word)).expect("on again");
    assert_eq!(sandbox.dump(), all);
    switch_off(&entries);
    assert!(only_kept_keys(&sandbox.dump()), "{:#?}", sandbox.dump());
}

#[test]
fn the_status_says_what_is_on() {
    let sandbox = Sandbox::new();
    let entries = sandbox.entries(&sandbox.copy("app"));
    let off = Status {
        open: Some(false),
        here: Some(false),
        folder: Some(false),
        default_apps: true,
        explorer: true,
        note: Note::Nothing,
    };
    assert_eq!(entries.status(), off);
    switch_on(&entries, &[Switch::Open]);
    assert_eq!(
        entries.status(),
        Status {
            open: Some(true),
            ..off.clone()
        }
    );
    switch_on(&entries, &[Switch::Folder]);
    assert_eq!(
        entries.status(),
        Status {
            open: Some(true),
            folder: Some(true),
            note: Note::Windows11,
            ..off.clone()
        }
    );
    switch_off(&entries);
    assert_eq!(entries.status(), off);
}

#[test]
fn what_others_have_written_stays() {
    let sandbox = Sandbox::new();
    let entries = sandbox.entries(&sandbox.copy("app"));
    sandbox.set("Software\\Classes\\.zip", "", "CompressedFolder");
    sandbox.set("Software\\Classes\\.zip\\OpenWithProgids", "7-Zip.zip", "");
    sandbox.set(
        "Software\\Classes\\SystemFileAssociations\\.7z\\shell\\Other\\command",
        "",
        "other.exe",
    );
    sandbox.set(
        "Software\\RegisteredApplications",
        "Other",
        "Software\\Other",
    );
    // Empty keys that were there before are not this program's to remove.
    sandbox.key("Software\\Classes\\.rar\\OpenWithProgids");
    sandbox.key("Software\\TinkerArchive");
    let before = sandbox.dump();

    switch_off(&entries);
    assert_eq!(sandbox.dump(), before, "removing what is not there");

    switch_on(&entries, &[Switch::Open, Switch::Here, Switch::Folder]);
    switch_off(&entries);
    // `.rar`'s empty key held our value, and then held nothing.
    let mut expected = before;
    expected.retain(|line| {
        !line.starts_with("Software\\Classes\\.rar\\") && line != "Software\\TinkerArchive\\"
    });
    assert_eq!(sandbox.dump(), expected);
}

#[test]
fn an_extension_that_names_our_type_is_not_made_the_default() {
    let sandbox = Sandbox::new();
    let entries = sandbox.entries(&sandbox.copy("app"));
    switch_on(&entries, &[Switch::Open]);
    for line in sandbox.values() {
        for extension in [".zip", ".7z", ".rar", ".tar", ".tgz", ".gz"] {
            assert!(
                !line.starts_with(&format!("Software\\Classes\\{extension} [")),
                "{line}"
            );
        }
        assert!(!line.contains("UserChoice"), "{line}");
    }
}

// Check 7: `Path`.

fn path_of(sandbox: &Sandbox) -> Option<String> {
    sandbox
        .values()
        .into_iter()
        .find_map(|line| line.strip_prefix("Environment [Path] ").map(str::to_owned))
}

fn set_path(sandbox: &Sandbox, value: &str, kind: u32) {
    sandbox
        .key("Environment")
        .set_text("Path", &Text::new(OsStr::new(value), kind))
        .expect("written");
}

/// Turns `path` on and off and gives what `Path` was in between and after.
fn on_and_off(sandbox: &Sandbox, entries: &Windows) -> (Option<String>, Option<String>) {
    entries.set(Switch::Path, true).expect("on");
    let on = path_of(sandbox);
    entries.set(Switch::Path, false).expect("off");
    (on, path_of(sandbox))
}

#[test]
fn path_keeps_its_type_and_its_variables_and_ours_goes_last() {
    let sandbox = Sandbox::new();
    let program = sandbox.copy("app");
    let bin = program.parent().expect("a folder").join("bin");
    let bin = bin.display();
    let entries = sandbox.entries(&program);
    for (kind, shown) in [(REG_SZ, ""), (REG_EXPAND_SZ, "expand:")] {
        let value = "%USERPROFILE%\\tools;C:\\other";
        set_path(&sandbox, value, kind);
        let (on, off) = on_and_off(&sandbox, &entries);
        assert_eq!(on, Some(format!("{shown}{value};{bin}")));
        assert_eq!(off, Some(format!("{shown}{value}")));
    }
}

#[test]
fn path_is_given_back_as_it_was_also_with_a_final_semicolon_and_empty_parts() {
    let sandbox = Sandbox::new();
    let program = sandbox.copy("app");
    let bin = program.parent().expect("a folder").join("bin");
    let bin = bin.display();
    let entries = sandbox.entries(&program);
    for value in ["C:\\a;", "C:\\a;;C:\\b", ";C:\\a"] {
        set_path(&sandbox, value, REG_EXPAND_SZ);
        let (on, off) = on_and_off(&sandbox, &entries);
        assert!(
            on.is_some_and(|on| on.contains(&bin.to_string())),
            "{value}"
        );
        assert_eq!(off, Some(format!("expand:{value}")), "{value}");
    }
}

#[test]
fn a_folder_that_is_on_path_already_is_not_added_again() {
    let sandbox = Sandbox::new();
    let program = sandbox.copy("app");
    let bin = program.parent().expect("a folder").join("bin");
    let entries = sandbox.entries(&program);
    // Other case, and a final backslash.
    let value = format!("C:\\a;{}\\;C:\\b", bin.display().to_string().to_uppercase());
    set_path(&sandbox, &value, REG_SZ);
    entries.set(Switch::Path, true).expect("on");
    assert_eq!(path_of(&sandbox), Some(value));
    entries.set(Switch::Path, false).expect("off");
    assert_eq!(path_of(&sandbox), Some("C:\\a;C:\\b".to_owned()));
}

#[test]
fn path_that_is_missing_is_made_and_ours_alone_takes_it_away_again() {
    let sandbox = Sandbox::new();
    let program = sandbox.copy("app");
    let bin = program.parent().expect("a folder").join("bin");
    let entries = sandbox.entries(&program);
    // Neither the key nor the value, and then the key alone.
    for _ in 0..2 {
        let (on, off) = on_and_off(&sandbox, &entries);
        assert_eq!(on, Some(format!("expand:{}", bin.display())));
        assert_eq!(off, None);
    }
    // Turning off what is off writes nothing.
    sandbox.set("Environment", "Path", "C:\\a");
    let before = sandbox.dump();
    entries.set(Switch::Path, false).expect("off");
    assert_eq!(sandbox.dump(), before);
}

#[test]
fn path_that_cannot_be_read_is_not_touched() {
    let sandbox = Sandbox::new();
    let entries = sandbox.entries(&sandbox.copy("app"));
    for (kind, data) in [
        (REG_DWORD, &[1u8, 0, 0, 0][..]),
        (REG_MULTI_SZ, &[b'a', 0, 0, 0, 0, 0][..]),
    ] {
        sandbox
            .key("Environment")
            .set_raw("Path", kind, data)
            .expect("written");
        let before = sandbox.dump();
        for on in [true, false] {
            let result = entries.set(Switch::Path, on);
            // Off has nothing to take from a value it cannot read, and says so too.
            assert!(result.is_err(), "{on}");
            assert_eq!(sandbox.dump(), before);
        }
        assert!(command(Some(&entries), Some(OsStr::new("path"))).is_err());
        assert_eq!(sandbox.dump(), before);
    }
}

// Check 8: two copies.

#[test]
fn the_entries_of_another_copy_are_kept() {
    let sandbox = Sandbox::new();
    let installed = sandbox.copy("installed");
    let zipped = sandbox.copy("zipped");
    let first = sandbox.entries(&installed);
    let second = sandbox.entries(&zipped);
    let exe = zipped.display().to_string();

    switch_on(&second, &[Switch::Open, Switch::Here, Switch::Folder]);
    let theirs = sandbox.dump();
    // Off for the first, which removes nothing of the second's.
    assert_eq!(first.status().open, Some(false));
    assert_eq!(first.status().here, Some(false));
    switch_off(&first);
    assert_eq!(sandbox.dump(), theirs);
    first.refresh().expect("nothing to do");
    assert_eq!(sandbox.dump(), theirs);
    assert!(!first.stale());

    // Turning one on takes it over; the rest stays the other's.
    switch_on(&first, &[Switch::Here]);
    assert_eq!(first.status().here, Some(true));
    assert_eq!(second.status().here, Some(false));
    assert_eq!(second.status().folder, Some(true));
    switch_off(&second);
    let mine = here_values(&installed.display().to_string());
    assert_eq!(
        sandbox.values(),
        sorted(mine),
        "only the first's commands are left, not {exe}'s"
    );
}

#[test]
fn the_entries_of_a_copy_that_has_gone_are_repaired() {
    let sandbox = Sandbox::new();
    let moved = sandbox.copy("moved");
    let old = sandbox.entries(&moved);
    switch_on(&old, &[Switch::Open, Switch::Folder]);

    let program = sandbox.copy("here now");
    fs::remove_dir_all(moved.parent().expect("a folder")).expect("gone");
    let entries = sandbox.entries(&program);
    assert!(entries.stale());
    crate::integrate::repair(&entries);
    assert!(!entries.stale());
    let exe = program.display().to_string();
    let mut expected = open_values(&exe);
    expected.extend(folder_values(&exe));
    assert_eq!(sandbox.values(), sorted(expected));
}

#[test]
fn the_entries_of_a_copy_that_has_gone_can_be_removed() {
    let sandbox = Sandbox::new();
    let moved = sandbox.copy("moved");
    switch_on(
        &sandbox.entries(&moved),
        &[Switch::Open, Switch::Here, Switch::Folder],
    );
    fs::remove_dir_all(moved.parent().expect("a folder")).expect("gone");
    switch_off(&sandbox.entries(&sandbox.copy("other")));
    assert!(only_kept_keys(&sandbox.dump()), "{:#?}", sandbox.dump());
}

// Check 33: names that look like options, through the lines that are written.

/// Splits a command line as the program that is started with it does.
fn split(line: &str) -> Vec<OsString> {
    let line = registry::wide(line);
    let mut count = 0;
    // SAFETY: the line is null-terminated; `count` receives the number of strings returned.
    let list = unsafe { CommandLineToArgvW(line.as_ptr(), &mut count) };
    assert!(!list.is_null());
    // SAFETY: the call returned `count` null-terminated strings, in memory that is freed once, here.
    unsafe {
        let arguments = (0..count as usize)
            .map(|at| {
                let start = *list.add(at);
                let length = (0..).take_while(|&i| *start.add(i) != 0).count();
                OsString::from_wide(std::slice::from_raw_parts(start, length))
            })
            .collect();
        LocalFree(list.cast());
        arguments
    }
}

#[test]
fn every_line_written_passes_a_file_of_any_name_as_a_file() {
    let sandbox = Sandbox::new();
    let program = sandbox.copy("a folder $x %y% 'z' --integrate");
    let entries = sandbox.entries(&program);
    switch_on(&entries, &[Switch::Open, Switch::Here, Switch::Folder]);
    let names = [
        "--integrate",
        "none",
        "--extract-here",
        "--extract-to",
        "--",
        "-psn_1.zip",
        "--appimage-help",
        "with space.zip",
        "$HOME %1 %F.zip",
    ];
    let mut lines = 0;
    for value in sandbox.values() {
        let Some((key, line)) = value.split_once(" [] ") else {
            continue;
        };
        if !key.ends_with("\\command") {
            continue;
        }
        lines += 1;
        let wanted = if key.ends_with("ExtractHere\\command") {
            Command::ExtractHere
        } else if key.ends_with("ExtractToFolder\\command") {
            Command::ExtractTo
        } else {
            Command::Open
        };
        assert!(line.contains(" -- \"%1\""), "no `--` in {line}");
        // Explorer gives full paths. The names alone are harder.
        for name in names {
            for file in [name.to_owned(), format!("C:\\dir\\{name}")] {
                let mut arguments = split(&line.replace("%1", &file));
                assert_eq!(arguments.remove(0), program.as_os_str(), "{line}");
                let Launch::Request(request) = launch::read(arguments, false) else {
                    panic!("{file} changed what {line} asks for");
                };
                assert_eq!(request.command, wanted, "{file} in {line}");
                let expected = std::path::absolute(&file).expect("a path");
                assert_eq!(request.paths, [expected], "{file} in {line}");
            }
        }
    }
    assert_eq!(lines, 5 + 7 + 7);
}

#[test]
fn a_bad_integrate_command_changes_nothing() {
    let sandbox = Sandbox::new();
    let entries = sandbox.entries(&sandbox.copy("app"));
    switch_on(&entries, &[Switch::Here]);
    let before = sandbox.dump();
    for arguments in [
        &["--integrate"][..],
        &["--integrate", "everything"],
        &["--integrate", "none", "file.zip"],
    ] {
        let Launch::Integrate(word) = launch::read(arguments.iter().map(OsString::from), false)
        else {
            panic!("{arguments:?} is the switch");
        };
        assert!(command(Some(&entries), word.as_deref()).is_err());
        assert_eq!(sandbox.dump(), before, "{arguments:?}");
    }
}
