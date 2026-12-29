//! Running `tka` in a folder of its own and looking at what happened.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::Value;
pub use tinker_archive_testkit::tar::Tar;
pub use tinker_archive_testkit::{gzip, skip, tree};

pub const TKA: &str = env!("CARGO_BIN_EXE_tka");

/// One finished run, with the times replaced by `T`.
#[derive(Debug)]
pub struct Run {
    pub code: i32,
    pub out: String,
    pub err: String,
    /// Stdout as it came, for `-O`.
    pub bytes: Vec<u8>,
}

impl Run {
    pub fn new(output: Output) -> Self {
        Self {
            code: output.status.code().unwrap_or(-1),
            out: mask(&String::from_utf8_lossy(&output.stdout)),
            err: mask(&String::from_utf8_lossy(&output.stderr)),
            bytes: output.stdout,
        }
    }

    /// Exit code, stdout and stderr all as given.
    #[track_caller]
    pub fn is(&self, code: i32, out: &str, err: &str) {
        assert_eq!(
            (self.code, self.out.as_str(), self.err.as_str()),
            (code, out, err)
        );
    }
}

/// Replaces the `0.1 s` of result lines with `T`.
fn mask(text: &str) -> String {
    let mut masked = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(", ") {
        let (before, after) = rest.split_at(at + 2);
        masked.push_str(before);
        let number = after
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(after.len());
        let is_time = number > 0
            && after[..number].contains('.')
            && [" s)", " s;"]
                .iter()
                .any(|end| after[number..].starts_with(end));
        rest = if is_time {
            masked.push('T');
            &after[number + 2..]
        } else {
            after
        };
    }
    masked.push_str(rest);
    masked
}

/// `a/b` with the platform's separator, as `tka` names places.
pub fn native(path: &str) -> String {
    path.replace('/', std::path::MAIN_SEPARATOR_STR)
}

/// A current folder for `tka`, and the archives put into it.
pub struct Work {
    dir: tempfile::TempDir,
    archives: BTreeSet<String>,
}

impl Work {
    pub fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            archives: BTreeSet::new(),
        }
    }

    pub fn root(&self) -> &Path {
        self.dir.path()
    }

    pub fn path(&self, relative: &str) -> PathBuf {
        self.dir.path().join(relative)
    }

    pub fn write(&self, relative: &str, contents: impl AsRef<[u8]>) {
        let path = self.path(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    /// Writes a file that [`made`](Self::made) leaves out.
    pub fn archive(&mut self, name: &str, bytes: impl AsRef<[u8]>) {
        self.write(name, bytes);
        self.archives.insert(name.to_owned());
    }

    pub fn read(&self, relative: &str) -> String {
        fs::read_to_string(self.path(relative)).unwrap()
    }

    /// Everything in the folder but the archives.
    pub fn made(&self) -> Vec<String> {
        tree(self.root())
            .into_keys()
            .filter(|name| !self.archives.contains(name))
            .collect()
    }

    pub fn command(&self, args: &[impl AsRef<OsStr>]) -> Command {
        // Where cargo says the binary is when the test runs, if it says.
        let binary = std::env::var_os("CARGO_BIN_EXE_tka").unwrap_or_else(|| TKA.into());
        let mut command = Command::new(binary);
        command
            .args(args)
            .current_dir(self.root())
            .env("TZ", "UTC")
            .env_remove("NO_COLOR")
            .stdin(Stdio::null());
        command
    }

    pub fn tka(&self, args: &[impl AsRef<OsStr>]) -> Run {
        Run::new(self.command(args).output().unwrap())
    }

    /// Runs with the words of `line` as arguments.
    pub fn run(&self, line: &str) -> Run {
        self.tka(&line.split_whitespace().collect::<Vec<_>>())
    }

    /// Runs with `input` arriving on stdin through a pipe.
    pub fn piped(&self, line: &str, input: &[u8]) -> Run {
        let args: Vec<_> = line.split_whitespace().collect();
        let mut child = self
            .command(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let input = input.to_vec();
        // `tka` may stop reading before the end.
        let feed = std::thread::spawn(move || drop(stdin.write_all(&input)));
        let output = child.wait_with_output().unwrap();
        feed.join().unwrap();
        Run::new(output)
    }

    /// Runs with `--json` and checks the shape of what comes out (row 45).
    pub fn json(&self, line: &str) -> (Run, Vec<Value>) {
        let run = self.run(&format!("{line} --json"));
        let lines = json_lines(&run);
        (run, lines)
    }
}

const KEYS: [(&str, &str); 8] = [
    ("start", "type schema version command"),
    ("archive", "type archive path format volumes"),
    (
        "entry",
        "type archive index path path_base64 kind link_target size packed_size modified mode \
         encrypted method crc32 unsafe",
    ),
    ("result", "type archive index path status output"),
    ("error", "type archive index path kind message hint"),
    ("warning", "type archive index path kind message hint"),
    (
        "done",
        "type archive status destination top_level files dirs links bytes skipped renamed failed \
         metadata_skipped verified duration_ms",
    ),
    (
        "summary",
        "type status exit_code archives archives_with_problems files bytes duration_ms",
    ),
];

/// Row 45: every line parses, is ASCII and has exactly its keys, in order;
/// `start` first, `summary` last with the exit code; stderr empty.
#[track_caller]
pub fn json_lines(run: &Run) -> Vec<Value> {
    assert_eq!(run.err, "", "stderr with --json");
    let mut lines = Vec::new();
    for line in run.out.lines() {
        assert!(line.is_ascii(), "{line}");
        let value: Value = serde_json::from_str(line).unwrap_or_else(|e| panic!("{e}: {line}"));
        let kind = value["type"].as_str().unwrap().to_owned();
        let (_, keys) = KEYS.iter().find(|(k, _)| *k == kind).expect(line);
        let keys: Vec<&str> = keys.split_whitespace().collect();
        assert_eq!(value.as_object().unwrap().len(), keys.len(), "{line}");
        let places: Vec<usize> = keys
            .iter()
            .map(|key| {
                line.find(&format!("\"{key}\":"))
                    .unwrap_or_else(|| panic!("{key} is missing: {line}"))
            })
            .collect();
        assert!(places.is_sorted(), "{line}");
        lines.push(value);
    }
    assert_eq!(lines.first().unwrap()["type"], "start", "{}", run.out);
    let last = lines.last().unwrap();
    assert_eq!(last["type"], "summary", "{}", run.out);
    assert_eq!(last["exit_code"], run.code, "{}", run.out);
    lines
}

/// The lines of one type.
pub fn of<'a>(lines: &'a [Value], kind: &str) -> Vec<&'a Value> {
    lines.iter().filter(|line| line["type"] == kind).collect()
}

/// `root/` with two files.
pub fn one_root() -> Tar {
    Tar::new()
        .dir("root")
        .file("root/a", "a")
        .file("root/b", "b")
}

/// Two items at the top.
pub fn many_roots() -> Tar {
    Tar::new().file("dir/a", "a").file("loose", "b")
}

/// Bytes that do not compress, the same each time.
pub fn noise(length: usize) -> Vec<u8> {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    (0..length)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect()
}
