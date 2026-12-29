//! Looking at, and preparing, directories.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

/// Something found on disk.
#[derive(Debug, PartialEq, Eq)]
pub enum Node {
    Dir,
    File(Vec<u8>),
    /// A symbolic link or junction, with its target using `/`.
    Link(String),
}

/// Everything under `root`, by path with `/` separators, without following
/// links.
pub fn tree(root: &Path) -> BTreeMap<String, Node> {
    let mut found = BTreeMap::new();
    walk(root, "", &mut found);
    found
}

fn walk(directory: &Path, prefix: &str, found: &mut BTreeMap<String, Node>) {
    let entries = fs::read_dir(directory).expect("reading a test directory");
    for entry in entries {
        let entry = entry.expect("reading a test directory");
        let path = entry.path();
        let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
        let kind = entry.file_type().expect("reading a file type");
        let node = if kind.is_symlink() {
            let target = fs::read_link(&path).expect("reading a link");
            Node::Link(target.to_string_lossy().replace('\\', "/"))
        } else if kind.is_dir() {
            walk(&path, &format!("{name}/"), found);
            Node::Dir
        } else {
            Node::File(fs::read(&path).expect("reading a test file"))
        };
        found.insert(name, node);
    }
}

/// Makes `at` a link to the directory `target`. On Windows this is a junction,
/// which needs no special right.
pub fn link_dir(target: &Path, at: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, at)
    }
    #[cfg(windows)]
    {
        // cmd reads a `/` as the start of a switch.
        let native = |path: &Path| path.components().collect::<std::path::PathBuf>();
        let done = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(native(at))
            .arg(native(target))
            .output()?;
        if done.status.success() {
            Ok(())
        } else {
            Err(io::Error::other(
                String::from_utf8_lossy(&done.stderr).into_owned(),
            ))
        }
    }
}

/// Whether symbolic links to files can be made. Windows needs Developer Mode or
/// administrator rights.
pub fn symlinks_work() -> bool {
    let Ok(directory) = tempfile::tempdir() else {
        return false;
    };
    let at = directory.path().join("link");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("target", at).is_ok()
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file("target", at).is_ok()
    }
}
