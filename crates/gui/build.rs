//! Compiles the interface, and writes the licence notices that the About sheet opens.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

include!("../../packaging/windows/resources.rs");

fn main() {
    let release = env::var("PROFILE").is_ok_and(|p| p == "release");
    println!("cargo:rerun-if-changed=ui");
    println!("cargo:rerun-if-changed=app-icon.svg");
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent".into())
        // The tests look elements up by type and by id.
        .with_debug_info(!release)
        .embed_resources(slint_build::EmbedResourcesKind::EmbedFiles);
    slint_build::compile_with_config("ui/app-window.slint", config).expect("Slint compile failed");
    notices();
    // 1 is the app's own, and 11 to 15 are the file types'. `integrate` names them by these numbers.
    windows_resources(
        "tinker-archive",
        "Tinker Archive",
        &[
            ("1", "tinker-archive.ico"),
            ("11", "file-zip.ico"),
            ("12", "file-7z.ico"),
            ("13", "file-rar.ico"),
            ("14", "file-tar.ico"),
            ("15", "file-gz.ico"),
        ],
    );
}

/// The licences of everything a binary ships: the crates, the fonts and icons, and UnRAR's when RAR is built in.
fn notices() {
    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("set by cargo"));
    let rar = env::var_os("CARGO_FEATURE_RAR").is_some();
    println!("cargo:rerun-if-changed=../../Cargo.lock");
    println!("cargo:rerun-if-changed=../../LICENSE");
    println!("cargo:rerun-if-changed=../unrar/LICENSE.md");

    let metadata = metadata(&manifest_dir);
    let packages: HashMap<&str, &Value> = list(&metadata["packages"])
        .iter()
        .filter_map(|p| Some((p["id"].as_str()?, p)))
        .collect();
    let nodes: HashMap<&str, &Value> = list(&metadata["resolve"]["nodes"])
        .iter()
        .filter_map(|n| Some((n["id"].as_str()?, n)))
        .collect();
    let root = packages
        .iter()
        .find(|(_, p)| p["name"] == env!("CARGO_PKG_NAME"))
        .map(|(id, _)| *id)
        .expect("this package is in its own metadata");

    // Everything the binary links: normal dependencies, not those of tests or build scripts.
    let mut seen = HashSet::new();
    let mut queue = vec![root];
    while let Some(id) = queue.pop() {
        let Some(node) = nodes.get(id) else { continue };
        for dep in list(&node["deps"]) {
            let normal = list(&dep["dep_kinds"]).iter().any(|k| k["kind"].is_null());
            let Some(next) = dep["pkg"].as_str() else {
                continue;
            };
            let name = packages
                .get(next)
                .and_then(|p| p["name"].as_str())
                .unwrap_or("");
            if !normal || (!rar && name == "tinker-archive-unrar") {
                continue;
            }
            if seen.insert(next) {
                queue.push(next);
            }
        }
    }

    let mut crates = BTreeSet::new();
    let mut texts: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for id in seen {
        let Some(package) = packages.get(id) else {
            continue;
        };
        let name = package["name"].as_str().unwrap_or("?");
        if name.starts_with("tinker-archive") {
            continue;
        }
        let version = package["version"].as_str().unwrap_or("?");
        let expression = package["license"]
            .as_str()
            .unwrap_or("see its licence file");
        let title = format!("{name} {version}");
        crates.insert(format!("{title}  ({expression})"));
        let Some(dir) = package["manifest_path"]
            .as_str()
            .and_then(|p| Path::new(p).parent().map(Path::to_path_buf))
        else {
            continue;
        };
        let mut files = licence_files(&dir);
        // A crate that carries C sources keeps their licence beside them.
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            if entry.path().is_dir() {
                files.extend(licence_files(&entry.path()));
            }
        }
        if let Some(named) = package["license_file"].as_str() {
            files.push(dir.join(named));
        }
        for file in files {
            if let Ok(text) = fs::read_to_string(&file) {
                let text = text.replace("\r\n", "\n").trim().to_owned();
                if !text.is_empty() {
                    texts.entry(text).or_default().insert(title.clone());
                }
            }
        }
    }

    let read = |path: &str| {
        fs::read_to_string(manifest_dir.join(path))
            .unwrap_or_else(|e| panic!("{path}: {e}"))
            .replace("\r\n", "\n")
    };
    let mut notices = String::new();
    let rule = "\n\n----------------------------------------------------------------------\n\n";
    let _ = write!(notices, "Tinker Archive\n\n{}", read("../../LICENSE"));
    if rar {
        let _ = write!(
            notices,
            "{rule}RAR support is built from the official UnRAR source. It is not under the MIT licence.\n\n{}",
            read("../unrar/LICENSE.md")
        );
    }
    let _ = write!(
        notices,
        "{rule}Slint is used under the Slint Royalty-free Licence 2.0: https://slint.dev"
    );
    let _ = write!(
        notices,
        "{rule}Atkinson Hyperlegible Next, the font\n\n{}",
        read("ui/fonts/OFL.txt")
    );
    let _ = write!(
        notices,
        "{rule}Phosphor Icons\n\n{}",
        read("ui/icons/LICENSE-phosphor.txt")
    );
    let _ = write!(
        notices,
        "{rule}Rust crates in this program\n\n{}",
        crates.into_iter().collect::<Vec<_>>().join("\n")
    );
    for (text, users) in texts {
        let users: Vec<_> = users.into_iter().collect();
        let _ = write!(notices, "{rule}{}\n\n{text}", users.join(", "));
    }
    notices.push('\n');
    fs::write(out_dir.join("notices.txt"), notices).expect("OUT_DIR is writable");
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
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
                && ["LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE"]
                    .iter()
                    .any(|start| name.starts_with(start))
        })
        .collect();
    files.sort();
    files
}

fn metadata(manifest_dir: &Path) -> Value {
    let cargo = env::var_os("CARGO").expect("set by cargo");
    let target = env::var("TARGET").expect("set by cargo");
    let run = |offline: bool| {
        let mut command = Command::new(&cargo);
        command
            .args(["metadata", "--format-version", "1", "--filter-platform"])
            .arg(&target)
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
        "cargo metadata, for the licence notices: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("cargo metadata writes JSON")
}
