//! What the integration tests share.

#![allow(dead_code, unused_imports)]

pub mod fake;
pub mod formats;

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub use tinker_archive_core as engine;
pub use tinker_archive_testkit::tar::{self, Member, Tar};
pub use tinker_archive_testkit::{Node, gzip, link_dir, skip, symlinks_work, tree};

use engine::{ErrorKind, JobContext, Outcome, Overwrite, Selection, SinkOptions, UnsafeReason};

/// A scratch directory holding the archives in `in/` and the output in `out/`,
/// so that anything that escapes `out/` can be seen.
pub struct Fixture {
    root: tempfile::TempDir,
}

impl Fixture {
    pub fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("in")).unwrap();
        Self { root }
    }

    pub fn root(&self) -> &Path {
        self.root.path()
    }

    pub fn out(&self) -> PathBuf {
        self.root().join("out")
    }

    pub fn archive(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.root().join("in").join(name);
        fs::write(&path, bytes).unwrap();
        path
    }

    /// Puts a file under `out/`, as something that was there before.
    pub fn existing(&self, name: &str, data: &str) {
        let path = self.out().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }

    pub fn run(&self, archive: &Path) -> Outcome {
        self.run_with(archive, &JobContext::new(), |_| {})
    }

    pub fn overwriting(&self, archive: &Path, overwrite: Overwrite) -> Outcome {
        self.run_with(archive, &JobContext::new(), |o| o.overwrite = overwrite)
    }

    /// Extracts straight into `out/`.
    pub fn run_with(
        &self,
        archive: &Path,
        job: &JobContext,
        change: impl FnOnce(&mut SinkOptions),
    ) -> Outcome {
        let mut archive = engine::open(archive, job).unwrap();
        let mut options = SinkOptions::for_archive(archive.as_ref());
        change(&mut options);
        let destination = engine::Destination::Folder(self.out());
        engine::extract(
            archive.as_mut(),
            &destination,
            &Selection::All,
            options,
            job,
        )
    }

    /// What is in `out/`.
    pub fn tree(&self) -> BTreeMap<String, Node> {
        if self.out().exists() {
            tree(&self.out())
        } else {
            BTreeMap::new()
        }
    }

    pub fn names(&self) -> Vec<String> {
        self.tree().into_keys().collect()
    }

    /// Checks that nothing was created beside `in/` and `out/`.
    pub fn assert_contained(&self) {
        for entry in fs::read_dir(self.root()).unwrap() {
            let name = entry.unwrap().file_name();
            assert!(name == "in" || name == "out", "escaped: {name:?}");
        }
    }

    pub fn read(&self, name: &str) -> String {
        fs::read_to_string(self.out().join(name)).unwrap()
    }
}

/// Runs `command` with `input` arriving on its stdin through a pipe.
pub fn pipe_into(command: &mut Command, input: &[u8]) {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    assert!(child.wait().unwrap().success(), "{command:?}");
}

/// Makes `folder` tell upper from lower case, where one folder can be made to.
/// Elsewhere it stays as its disk is.
pub fn tell_case_apart(folder: &Path) -> bool {
    fs::create_dir_all(folder).unwrap();
    cfg!(windows)
        && Command::new("fsutil.exe")
            .args(["file", "setCaseSensitiveInfo"])
            .arg(folder)
            .arg("enable")
            .output()
            .is_ok_and(|output| output.status.success())
}

/// Whether the disk takes two cases of a name in `folder` for one, going by
/// what it does rather than by the platform. The folder is left as it was.
pub fn ignores_case(folder: &Path) -> bool {
    fs::create_dir_all(folder).unwrap();
    let probe = folder.join("case-probe");
    fs::write(&probe, "").unwrap();
    let ignores = folder.join("CASE-PROBE").exists();
    fs::remove_file(probe).unwrap();
    ignores
}

/// Runs `check` with `out/` as the disk has it, and again with `out/` telling
/// case apart, where that can be arranged. It is told whether case is ignored.
pub fn on_each_disk(check: impl Fn(&Fixture, bool)) {
    let fixture = Fixture::new();
    let folds = ignores_case(&fixture.out());
    check(&fixture, folds);
    let fixture = Fixture::new();
    if tell_case_apart(&fixture.out()) {
        check(&fixture, false);
    }
}

pub fn file(data: &str) -> Node {
    Node::File(data.as_bytes().to_vec())
}

/// The entries that failed, with what kind of failure.
pub fn failures(outcome: &Outcome) -> Vec<(&str, ErrorKind)> {
    outcome
        .report
        .failures
        .iter()
        .map(|f| (f.path.as_str(), f.error.kind()))
        .collect()
}

/// The reason an entry was refused as unsafe.
pub fn reason(outcome: &Outcome, path: &str) -> Option<UnsafeReason> {
    let failure = outcome.report.failures.iter().find(|f| f.path == path)?;
    match &failure.error {
        engine::Error::Unsafe(reason) | engine::Error::UnsafeLink { reason, .. } => Some(*reason),
        _ => None,
    }
}

pub fn error_kind(outcome: &Outcome) -> Option<ErrorKind> {
    outcome.error.as_ref().map(engine::Error::kind)
}
