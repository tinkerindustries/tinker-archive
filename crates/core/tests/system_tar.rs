//! Extraction matches the system's `tar`, on archives that it wrote.

mod common;

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::UNIX_EPOCH;

use common::*;
use engine::{Destination, JobContext, Selection, SinkOptions};

fn tar_is_missing() -> bool {
    let missing = Command::new("tar").arg("--version").output().is_err();
    if missing {
        skip("there is no tar on this machine");
    }
    missing
}

/// Runs the system's tar, with names as they are and no macOS `._` files.
/// Returns what it complained about, if it failed.
fn system_tar(args: &[&std::ffi::OsStr]) -> Result<String, String> {
    let done = Command::new("tar")
        .args(args)
        .env("COPYFILE_DISABLE", "1")
        .output()
        .map_err(|e| e.to_string())?;
    let complaints = String::from_utf8_lossy(&done.stderr).trim().to_owned();
    if done.status.success() {
        Ok(complaints)
    } else {
        Err(complaints)
    }
}

/// Longer than a ustar header can hold.
fn long_name() -> String {
    "f".repeat(120)
}

/// Things tars handle specially.
fn odd_tree(root: &Path) {
    let long = "a-rather-long-directory-name/".repeat(5);
    fs::create_dir_all(root.join("odd").join(&long)).unwrap();
    fs::write(root.join("odd").join(&long).join(long_name()), "long").unwrap();
    fs::create_dir(root.join("odd/empty-folder")).unwrap();
    fs::write(root.join("odd/empty-file"), "").unwrap();
    fs::write(root.join("odd/with space"), "x").unwrap();
    for (name, size) in [("block", 512), ("block+1", 513), ("large", 3_000_000)] {
        let data: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
        fs::write(root.join("odd").join(name), data).unwrap();
    }
    #[cfg(unix)]
    for (name, mode) in [("run", 0o755), ("secret", 0o600), ("fixed", 0o444)] {
        use std::os::unix::fs::PermissionsExt;
        let path = root.join("odd").join(name);
        fs::write(&path, name).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }
    fs::write(root.join("odd/linked"), "same").unwrap();
    fs::hard_link(root.join("odd/linked"), root.join("odd/linked-too")).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("linked", root.join("odd/symbolic")).unwrap();
        std::os::unix::fs::symlink("empty-folder", root.join("odd/to-folder")).unwrap();
    }
}

/// Modification times of everything under `root`, in whole seconds.
fn times(root: &Path) -> Vec<(String, u64)> {
    tree(root)
        .into_iter()
        .filter(|(_, node)| !matches!(node, Node::Link(_)))
        .map(|(name, _)| {
            let modified = fs::metadata(root.join(&name)).unwrap().modified().unwrap();
            (name, modified.duration_since(UNIX_EPOCH).unwrap().as_secs())
        })
        .collect()
}

#[cfg(unix)]
fn modes(root: &Path) -> Vec<(String, u32)> {
    use std::os::unix::fs::PermissionsExt;

    tree(root)
        .into_iter()
        .filter(|(_, node)| !matches!(node, Node::Link(_)))
        .map(|(name, _)| {
            let mode = fs::metadata(root.join(&name)).unwrap().permissions().mode();
            (name, mode & 0o777)
        })
        .collect()
}

fn compare(source: &Path, members: &[&str]) {
    if tar_is_missing() {
        return;
    }
    let mut compared = 0;
    for format in [None, Some("ustar"), Some("pax"), Some("gnu")] {
        for compressed in [false, true] {
            let work = tempfile::tempdir().unwrap();
            let archive = work
                .path()
                .join(if compressed { "a.tar.gz" } else { "a.tar" });
            let create = |format: Option<&str>, without: Option<&str>| {
                let flag = format.map(|f| format!("--format={f}"));
                let exclude = without.map(|name| format!("--exclude={name}"));
                let mut args: Vec<&std::ffi::OsStr> = Vec::new();
                args.extend(flag.as_deref().map(std::ffi::OsStr::new));
                args.extend(exclude.as_deref().map(std::ffi::OsStr::new));
                args.push(if compressed { "-czf" } else { "-cf" }.as_ref());
                args.extend([archive.as_os_str(), "-C".as_ref(), source.as_os_str()]);
                args.extend(members.iter().map(std::ffi::OsStr::new));
                // bsdtar leaves a file it cannot store out of the archive, says
                // so, and still exits successfully.
                match system_tar(&args) {
                    Ok(complaints) if complaints.is_empty() => Ok(()),
                    Ok(complaints) | Err(complaints) => Err(complaints),
                }
            };
            // libarchive and GNU tar name the GNU format differently.
            let mut created = create(format, None).or_else(|e| match format {
                Some("gnu") => create(Some("gnutar"), None),
                _ => Err(e),
            });
            let label = format!("{} {compressed}", format.unwrap_or("default"));
            if let (Err(why), Some("ustar")) = (&created, format) {
                // ustar cannot hold a name this long: compare all the rest.
                skip(&format!("{label}: without the long name, tar said: {why}"));
                created = create(format, Some(&long_name()));
            }
            if let Err(why) = created {
                skip(&format!("tar cannot write {label}: {why}"));
                continue;
            }

            let theirs = work.path().join("theirs");
            fs::create_dir(&theirs).unwrap();
            system_tar(&[
                // Run as root, tar would ignore the umask, which we do not.
                "--no-same-permissions".as_ref(),
                "-xf".as_ref(),
                archive.as_os_str(),
                "-C".as_ref(),
                theirs.as_os_str(),
            ])
            .unwrap();

            let ours = work.path().join("ours");
            let job = JobContext::new();
            let mut opened = engine::open(&archive, &job).unwrap();
            let options = SinkOptions::for_archive(opened.as_ref());
            let destination = Destination::Folder(ours.clone());
            let outcome = engine::extract(
                opened.as_mut(),
                &destination,
                &Selection::All,
                options,
                &job,
            );
            assert!(outcome.is_success(), "{label}: {outcome:?}");

            let (mine, system) = (tree(&ours), tree(&theirs));
            assert_eq!(
                mine.keys().collect::<Vec<_>>(),
                system.keys().collect::<Vec<_>>(),
                "{label}"
            );
            for (name, node) in &system {
                assert!(mine[name] == *node, "{label}: {name} differs");
            }
            assert_eq!(times(&ours), times(&theirs), "{label}");
            #[cfg(unix)]
            assert_eq!(modes(&ours), modes(&theirs), "{label}");
            compared += 1;
        }
    }
    assert!(compared >= 4, "only {compared} archives could be compared");
}

#[test]
fn this_source_tree_matches_system_tar() {
    // Where cargo says it is when the test runs, if it says.
    let package =
        std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_else(|| env!("CARGO_MANIFEST_DIR").into());
    let workspace = Path::new(&package).join("../..");
    compare(&workspace, &["crates", "docs", "Cargo.toml", "Cargo.lock"]);
}

#[test]
fn awkward_files_match_system_tar() {
    let source = tempfile::tempdir().unwrap();
    odd_tree(source.path());
    compare(source.path(), &["odd"]);
}
