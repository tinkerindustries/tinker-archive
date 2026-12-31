//! The licence notices of everything the programs ship, for the build script: the crates that the app and `tka` link,
//! Rust's standard library, the fonts and icons, Slint, and UnRAR when RAR is built in. One text serves both programs.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const RULE: &str = "\n\n----------------------------------------------------------------------\n\n";

/// The one of Slint's licences that it is used under.
const SLINT: &str = "LicenseRef-Slint-Royalty-free-2.0";

/// The licences whose standard text is in `packaging/licences`, for a crate whose package has none. Where a crate
/// offers a choice, the first of these that it offers is taken.
const STANDARD: [&str; 4] = ["MIT", "Apache-2.0", "BSD-3-Clause", "BSL-1.0"];

/// What the notices say of KDE's blur protocol, on Linux.
const KDE_BLUR: &str = "\
The app for Linux contains code generated from KDE's blur protocol for Wayland (blur.xml, in the crate
wayland-protocols-plasma, by way of winit).

SPDX-FileCopyrightText: 2015 Martin Gräßlin
SPDX-FileCopyrightText: 2015 Marco Martin
SPDX-License-Identifier: LGPL-2.1-or-later

The GNU Lesser General Public License, version 2.1, is given below with that crate's licence texts. The source of this
program is complete and available, so that it can be changed and linked again.";

pub fn write() {
    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("set by cargo"));
    let rar = env::var_os("CARGO_FEATURE_RAR").is_some();
    println!("cargo:rerun-if-changed=../../Cargo.lock");
    println!("cargo:rerun-if-changed=../../LICENSE");
    println!("cargo:rerun-if-changed=../unrar/LICENSE.md");
    println!("cargo:rerun-if-changed=../../packaging/licences");

    let read = |path: &str| {
        fs::read_to_string(manifest_dir.join(path))
            .unwrap_or_else(|e| panic!("{path}: {e}"))
            .replace("\r\n", "\n")
    };
    let mut notices = String::new();
    let _ = write!(notices, "Tinker Archive\n\n{}", read("../../LICENSE"));
    if rar {
        let _ = write!(
            notices,
            "{RULE}RAR support is built from the official UnRAR source. It is not under the MIT licence.\n\n{}",
            read("../unrar/LICENSE.md")
        );
    }
    let _ = write!(
        notices,
        "{RULE}Slint is used under the Slint Royalty-free Licence 2.0: https://slint.dev"
    );
    let _ = write!(
        notices,
        "{RULE}Atkinson Hyperlegible Next, the font\n\n{}",
        read("ui/fonts/OFL.txt")
    );
    let _ = write!(
        notices,
        "{RULE}Phosphor Icons\n\n{}",
        read("ui/icons/LICENSE-phosphor.txt")
    );
    crates(&mut notices, &manifest_dir, rar);
    standard_library(&mut notices);
    notices.push('\n');
    fs::write(out_dir.join("notices.txt"), notices).expect("OUT_DIR is writable");
}

/// The crates that are linked into either program, and their licence texts. A crate without one stops the build.
fn crates(notices: &mut String, manifest_dir: &Path, rar: bool) {
    let target = env::var("TARGET").expect("set by cargo");
    let metadata = cargo(
        manifest_dir,
        &[
            "metadata",
            "--format-version",
            "1",
            "--filter-platform",
            &target,
        ],
    );
    let metadata: Value = serde_json::from_str(&metadata).expect("cargo metadata writes JSON");
    let packages: HashMap<(&str, &str), &Value> = metadata["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| Some(((p["name"].as_str()?, p["version"].as_str()?), p)))
        .collect();

    // What the linker sees: not the dependencies of tests or build scripts, and not macros, which run in the compiler.
    let mut arguments = vec![
        "tree",
        "--package",
        "tinker-archive-gui",
        "--package",
        "tinker-archive-cli",
        "--edges",
        "normal,no-proc-macro",
        "--prefix",
        "none",
        "--format",
        "{p}",
        "--target",
        &target,
    ];
    if !rar {
        arguments.push("--no-default-features");
    }
    let tree = cargo(manifest_dir, &arguments);
    let linked: BTreeSet<(&str, &str)> = tree
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            Some((words.next()?, words.next()?.trim_start_matches('v')))
        })
        // `smithay-clipboard` is this project's, under the name that Slint asks for.
        .filter(|(name, _)| !name.starts_with("tinker-archive") && *name != "smithay-clipboard")
        .collect();

    let mut list = Vec::new();
    let mut texts: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut without: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for &key in &linked {
        let package = packages
            .get(&key)
            .unwrap_or_else(|| panic!("cargo metadata does not know {key:?}"));
        let title = format!("{} {}", key.0, key.1);
        let expression = package["license"]
            .as_str()
            .unwrap_or("see its licence file");
        list.push(format!("{title}  ({expression})"));
        let own = own_texts(package, expression);
        if own.is_empty() {
            let id = standard(expression).unwrap_or_else(|| {
                panic!(
                    "{title} ({expression}) has no licence text in its package, and packaging/licences has none for it"
                )
            });
            without
                .entry(id)
                .or_default()
                .push(format!("{title}: {}", holders(package)));
        }
        for text in own {
            texts.entry(text).or_default().insert(title.clone());
        }
    }

    // The one file of another licence that a crate brings in without saying so: the crate calls itself MIT. winit
    // builds its bindings into every Wayland program. CLAUDE.md names it as an exception.
    if linked
        .iter()
        .any(|(name, _)| *name == "wayland-protocols-plasma")
    {
        assert!(
            texts
                .keys()
                .any(|text| text.contains("GNU LESSER GENERAL PUBLIC LICENSE")),
            "wayland-protocols-plasma no longer brings the LGPL's text, which the notices must have"
        );
        let _ = write!(notices, "{RULE}{KDE_BLUR}");
    }
    let _ = write!(
        notices,
        "{RULE}Rust crates in these programs\n\n{}",
        list.join("\n")
    );
    for (text, users) in texts {
        let users: Vec<_> = users.into_iter().collect();
        let _ = write!(notices, "{RULE}{}\n\n{text}", users.join(", "));
    }
    for (id, users) in without {
        let path = manifest_dir.join(format!("../../packaging/licences/{id}.txt"));
        let text = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
            .replace("\r\n", "\n")
            .replace("<year> <copyright holders>", "the holders named above");
        let _ = write!(
            notices,
            "{RULE}The packages below carry no licence text of their own. Each is used under the {id} licence, and \
             its copyright is held by those named beside it.\n\n{}\n\n{}",
            users.join("\n"),
            text.trim()
        );
    }
}

/// The licence texts that come with a crate.
fn own_texts(package: &Value, expression: &str) -> Vec<String> {
    let Some(dir) = package["manifest_path"]
        .as_str()
        .and_then(|p| Path::new(p).parent())
    else {
        return Vec::new();
    };
    let mut files = licence_files(dir);
    // A crate that carries C sources keeps their licence beside them.
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        // `LICENSES` holds every licence a crate is offered under. Which of them counts is said below.
        if entry.path().is_dir() && entry.file_name() != "LICENSES" {
            files.extend(licence_files(&entry.path()));
        }
    }
    if let Some(named) = package["license_file"].as_str() {
        files.push(dir.join(named));
    }
    // zstd offers its C source under BSD, in `zstd/LICENSE`, or under the GPL, in `zstd/COPYING`. It is used under BSD.
    if package["name"] == "zstd-sys" {
        files.retain(|file| !file.ends_with("zstd/COPYING"));
    }
    if expression.contains(SLINT) {
        files.push(dir.join(format!("LICENSES/{SLINT}.md")));
    }
    files
        .iter()
        .filter_map(|file| fs::read_to_string(file).ok())
        .map(|text| text.replace("\r\n", "\n").trim().to_owned())
        .filter(|text| !text.is_empty())
        .collect()
}

fn licence_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|path| {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_uppercase())
                .unwrap_or_default();
            path.is_file()
                // Source code with such a name, as `copying.rs`, is not a licence.
                && !name.ends_with(".RS")
                && ["LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE"]
                    .iter()
                    .any(|start| name.starts_with(start))
        })
        .collect();
    files.sort();
    files
}

/// Which standard text serves for a crate under `expression`. `None` if it asks for more than one licence at once, or
/// for none that is here: someone has to look at that crate.
fn standard(expression: &str) -> Option<&'static str> {
    if expression.contains(" AND ") {
        return None;
    }
    let offered: Vec<&str> = expression
        .split(['/', '(', ')'])
        .flat_map(|part| part.split(" OR "))
        .map(str::trim)
        .collect();
    STANDARD.into_iter().find(|id| offered.contains(id))
}

/// Whom cargo names for a crate.
fn holders(package: &Value) -> String {
    let authors: Vec<&str> = package["authors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if !authors.is_empty() {
        return authors.join(", ");
    }
    match package["repository"].as_str() {
        Some(repository) => format!("the authors of {repository}"),
        None => format!(
            "the authors of the {} crate",
            package["name"].as_str().unwrap_or("same")
        ),
    }
}

/// Rust's standard library is linked into every program and is not in cargo's list. The toolchain says what is in it.
fn standard_library(notices: &mut String) {
    let rustc = env::var_os("RUSTC").expect("set by cargo");
    let output = Command::new(rustc)
        .args(["--print", "sysroot"])
        .output()
        .expect("rustc runs");
    let sysroot = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    let path = sysroot.join("share/doc/rust/COPYRIGHT-library.html");
    match fs::read_to_string(&path) {
        Ok(html) => {
            println!("cargo:rerun-if-changed={}", path.display());
            let _ = write!(notices, "{RULE}{}", text_of(&html.replace("\r\n", "\n")));
        }
        // A release must not go out without it. Some distributions' toolchains do not have it, and someone building
        // for themselves can do without.
        Err(e) => {
            assert!(
                env::var("PROFILE").is_ok_and(|p| p != "release"),
                "{}: {e}. A release needs the standard library's notices; rustup's toolchains have them.",
                path.display()
            );
            println!(
                "cargo:warning=no notices for the Rust standard library: {}",
                path.display()
            );
        }
    }
}

/// The toolchain's page as plain text. It gives the same licence texts over and over: each is written out once.
fn text_of(html: &str) -> String {
    let mut out = String::new();
    let mut written: HashMap<String, String> = HashMap::new();
    let (mut package, mut file) = (String::new(), String::new());
    let mut rest = html;
    loop {
        let (prose, after) = match rest.split_once("<pre>") {
            Some((prose, after)) => (prose, Some(after)),
            None => (rest, None),
        };
        plain(prose, &mut out);
        let Some(after) = after else { break };
        let Some((body, tail)) = after.split_once("</pre>") else {
            plain(after, &mut out);
            break;
        };
        for (name, tag) in [(&mut package, "h3"), (&mut file, "summary")] {
            if let Some((_, last)) = prose.rsplit_once(&format!("<{tag}>"))
                && let Some((inside, _)) = last.split_once(&format!("</{tag}>"))
            {
                *name = without_tags(inside).trim().to_owned();
            }
        }
        let text = unescaped(body).trim().to_owned();
        match written.get(&text) {
            Some(first) => {
                let _ = writeln!(out, "(The same text as above, under {first}.)");
            }
            None => {
                let _ = writeln!(out, "{text}");
                written.insert(text, format!("{package}, {file}"));
            }
        }
        rest = tail;
    }
    out.trim().to_owned()
}

/// Appends the text of a piece of the page, a line of it to a line, with no more than one empty line at a time.
fn plain(html: &str, out: &mut String) {
    for line in without_tags(html).lines() {
        let line = line.trim();
        if !line.is_empty() {
            let _ = writeln!(out, "{line}");
        } else if !out.ends_with("\n\n") {
            out.push('\n');
        }
    }
}

/// A `<` of the text itself is written `&#60;`, so every `<` starts a tag.
fn without_tags(html: &str) -> String {
    let mut inside = false;
    let text: String = html
        .chars()
        .filter(|&c| {
            let tag = inside || c == '<';
            inside = tag && c != '>';
            !tag
        })
        .collect();
    unescaped(&text)
}

fn unescaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let named = rest.split_once(';').and_then(|(name, after)| {
            let c = match name {
                "&amp" => '&',
                "&lt" => '<',
                "&gt" => '>',
                "&quot" => '"',
                _ => char::from_u32(name.strip_prefix("&#")?.parse().ok()?)?,
            };
            Some((c, after))
        });
        let (c, after) = named.unwrap_or(('&', &rest[1..]));
        out.push(c);
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Runs cargo in the workspace and returns what it prints.
fn cargo(manifest_dir: &Path, arguments: &[&str]) -> String {
    let cargo = env::var_os("CARGO").expect("set by cargo");
    let run = |offline: bool| {
        let mut command = Command::new(&cargo);
        command
            .args(arguments)
            .arg("--manifest-path")
            .arg(manifest_dir.join("Cargo.toml"));
        if offline {
            command.arg("--offline");
        }
        command.output().expect("cargo runs")
    };
    // Offline first: everything a build needs is here already. Online only for a crate that the build itself did not.
    let mut output = run(true);
    if !output.status.success() {
        output = run(false);
    }
    assert!(
        output.status.success(),
        "cargo {}, for the licence notices: {}",
        arguments[0],
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("cargo writes UTF-8")
}
