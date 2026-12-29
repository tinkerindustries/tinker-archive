//! The sample archives in `tests/data/rar`: where they are, what opens them,
//! and a description of what comes out of one.

#![allow(dead_code)]

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use sha2::{Digest, Sha256};
use tinker_archive_core as engine;

use engine::{
    Destination, Entry, EntryKind, JobContext, Limits, Outcome, Overwrite, Password, Selection,
    SinkOptions,
};
use tinker_archive_testkit::{Node, tree};

pub fn data() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/rar")
}

/// Every archive to open, as `folder/name`: each file of the corpus but the
/// later volumes of a set.
pub fn archives() -> Vec<String> {
    let mut names = Vec::new();
    for folder in ["libarchive", "rarfile", "sharpcompress"] {
        for file in std::fs::read_dir(data().join(folder)).unwrap() {
            let name = file.unwrap().file_name().into_string().unwrap();
            if !later_volume(&name) {
                names.push(format!("{folder}/{name}"));
            }
        }
    }
    names.sort();
    names
}

fn later_volume(name: &str) -> bool {
    let Some((stem, extension)) = name.rsplit_once('.') else {
        return true;
    };
    if extension != "rar" {
        return true;
    }
    stem.rsplit_once(".part")
        .is_some_and(|(_, number)| number.parse::<u32>().is_ok_and(|n| n > 1))
}

/// The password of an encrypted sample, as its source gives it.
pub fn password(name: &str) -> Option<&'static str> {
    let file = name.rsplit('/').next().unwrap();
    Some(match file {
        "Rar.encrypted_long_password.rar" => "Abcdefghij0123456789KLMNOPQRS",
        "Rar.encrypted_japanese_password.rar" => "パスワード",
        "Rar5.solid.encrypted_headers.rar" => "test",
        "test_read_format_rar_encryption_data.rar"
        | "test_read_format_rar_encryption_header.rar"
        | "test_read_format_rar_encryption_partially.rar" => "12345678",
        _ if name.starts_with("libarchive/") && file.contains("encrypted") => "password",
        _ if name.starts_with("rarfile/") && file.contains("psw") => "password",
        _ => return None,
    })
}

pub fn job(password: Option<&str>) -> JobContext {
    let job = JobContext::new();
    match password {
        Some(password) => job.with_password_provider(Arc::new(Password::new(password))),
        None => job,
    }
}

pub fn options(archive: &dyn engine::Archive) -> SinkOptions {
    let mut options = SinkOptions::for_archive(archive);
    options.overwrite = Overwrite::Replace;
    // Some samples are mostly zeros.
    options.limits = Limits {
        max_ratio: None,
        ..Limits::default()
    };
    options
}

/// Extracts `path` into `out`.
pub fn extract(path: &Path, job: &JobContext, out: &Path) -> Result<Outcome, engine::Error> {
    let mut archive = engine::open(path, job)?;
    let options = options(archive.as_ref());
    Ok(engine::extract(
        archive.as_mut(),
        &Destination::Folder(out.to_owned()),
        &Selection::All,
        options,
        job,
    ))
}

pub fn list(path: &Path, job: &JobContext) -> Result<Vec<Entry>, engine::Error> {
    let mut entries = Vec::new();
    engine::open(path, job)?.list(job, &mut |entry| {
        entries.push(entry.clone());
        ControlFlow::Continue(())
    })?;
    Ok(entries)
}

pub fn hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .fold(String::new(), |mut text, byte| {
            write!(text, "{byte:02x}").unwrap();
            text
        })
}

fn when(entry: &Entry) -> String {
    // A time with no zone is shown as stored, so that the result does not
    // depend on the zone of whoever runs the test.
    if let Some(t) = entry.civil_modified {
        return format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            t.year, t.month, t.day, t.hour, t.minute, t.second
        );
    }
    match entry.modified.map(|t| t.duration_since(UNIX_EPOCH)) {
        Some(Ok(t)) => format!("{}.{:09}Z", t.as_secs(), t.subsec_nanos()),
        Some(Err(_)) => "before-1970".to_owned(),
        None => "-".to_owned(),
    }
}

fn entry_line(entry: &Entry) -> String {
    let mut line = format!("{} {:?}", entry.kind.as_str(), entry.path.as_str());
    if let EntryKind::Symlink(target) | EntryKind::Hardlink(target) = &entry.kind {
        write!(line, " -> {:?}", target.as_str()).unwrap();
    }
    if let Some(size) = entry.size {
        write!(line, " size={size}").unwrap();
    }
    write!(line, " time={}", when(entry)).unwrap();
    if let Some(mode) = entry.unix_mode {
        write!(line, " mode={mode:04o}").unwrap();
    }
    if let Some(method) = &entry.method {
        write!(line, " {method}").unwrap();
    }
    if let Some(crc) = entry.crc32 {
        write!(line, " crc={crc:08x}").unwrap();
    }
    line
}

/// Lists and extracts one sample, and writes down what came of it, leaving out
/// whatever differs between platforms.
pub fn describe(name: &str) -> String {
    let path = data().join(name);
    let password = password(name);
    let mut text = format!("== {name}\n");

    let mut links = BTreeSet::new();
    match list(&path, &job(password)) {
        Ok(entries) => {
            for entry in entries {
                if matches!(entry.kind, EntryKind::Symlink(_) | EntryKind::Hardlink(_)) {
                    links.insert(entry.path.as_str().to_owned());
                }
                writeln!(text, "{}", entry_line(&entry)).unwrap();
            }
        }
        Err(error) => writeln!(text, "list error: {}", error.kind().as_str()).unwrap(),
    }

    let out = tempfile::tempdir().unwrap();
    match extract(&path, &job(password), out.path()) {
        Ok(outcome) => {
            // Whether links can be made at all depends on the machine.
            for failure in &outcome.report.failures {
                if !links.contains(&failure.path) {
                    writeln!(
                        text,
                        "failed {:?}: {}",
                        failure.path,
                        failure.error.kind().as_str()
                    )
                    .unwrap();
                }
            }
            if let Some(error) = &outcome.error {
                writeln!(text, "stopped: {}", error.kind().as_str()).unwrap();
            }
        }
        Err(error) => writeln!(text, "open error: {}", error.kind().as_str()).unwrap(),
    }
    for (name, node) in tree(out.path()) {
        if let Node::File(content) = node
            && !links.contains(&name)
        {
            writeln!(text, "data {:?} {} {}", name, content.len(), hex(&content)).unwrap();
        }
    }
    text
}
