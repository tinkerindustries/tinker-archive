//! RAR, against samples made elsewhere. No tool here can create one: see
//! `tests/data/rar/README.md`.
//!
//! What comes out of every sample is recorded in `tests/data/rar/expected.txt`.
//! After a change that is meant to alter it, run with `TKA_BLESS=1` and read
//! the difference.

#![cfg(feature = "rar")]

mod rar_corpus;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, UNIX_EPOCH};

use rar_corpus::{archives, data, describe, extract, hex, job, list, options, password};
use tinker_archive_core as engine;
use tinker_archive_testkit::rar::{Damage, claim_dictionary, self_extracting};
use tinker_archive_testkit::{Node, seven_zip, skip, symlinks_work, tree};

use engine::{Destination, EntryKind, Error, ErrorKind, Limit, Outcome, Selection};

fn sample(name: &str) -> PathBuf {
    data().join(name)
}

fn read(name: &str) -> Vec<u8> {
    fs::read(sample(name)).unwrap()
}

/// The regular files under `root` and their contents.
fn files(root: &Path) -> BTreeMap<String, Vec<u8>> {
    tree(root)
        .into_iter()
        .filter_map(|(name, node)| match node {
            Node::File(content) => Some((name, content)),
            _ => None,
        })
        .collect()
}

/// Extracts `path`, which must work, and returns the files.
fn extracted(path: &Path, password: Option<&str>) -> BTreeMap<String, Vec<u8>> {
    let out = tempfile::tempdir().unwrap();
    let outcome = extract(path, &job(password), out.path()).unwrap();
    // Whether symbolic links can be made is up to the machine.
    let failures: Vec<_> = outcome
        .report
        .failures
        .iter()
        .filter(|failure| !matches!(failure.error, Error::LinkNotPermitted))
        .collect();
    assert!(
        outcome.error.is_none() && failures.is_empty(),
        "{}: {:?} {failures:?}",
        path.display(),
        outcome.error,
    );
    files(out.path())
}

/// The kind of the first thing that went wrong, opening included.
fn first_error(
    path: &Path,
    job: &engine::JobContext,
    out: &Path,
) -> Option<(ErrorKind, Option<String>)> {
    match extract(path, job, out) {
        Err(error) => Some((error.kind(), None)),
        Ok(Outcome { report, error, .. }) => report
            .failures
            .first()
            .map(|failure| (failure.error.kind(), Some(failure.path.clone())))
            .or_else(|| error.map(|error| (error.kind(), None))),
    }
}

/// A line of the record as this system can find it: Windows keeps times to
/// 100 ns, and drops what is finer.
fn as_kept_here(line: &str) -> String {
    if cfg!(windows)
        && let Some(at) = line.find(" time=").map(|at| at + 1)
    {
        let end = line[at..]
            .find(' ')
            .map_or(line.len(), |length| at + length);
        let time = &line[at..end];
        if time.ends_with('Z') && time.contains('.') {
            return format!("{}00Z{}", &line[..end - 3], &line[end..]);
        }
    }
    line.to_owned()
}

#[test]
fn every_sample_gives_what_is_recorded() {
    let record = data().join("expected.txt");
    let found: String = archives().iter().map(|name| describe(name)).collect();
    let expected = fs::read_to_string(&record).unwrap();
    if std::env::var_os("TKA_BLESS").is_some() {
        // A line that only lacks what this system drops is left as it was.
        // Times in new samples are best recorded on Linux or macOS.
        let finer: BTreeMap<String, &str> = expected
            .lines()
            .map(|line| (as_kept_here(line), line))
            .collect();
        let blessed: String = found
            .lines()
            .map(|line| format!("{}\n", finer.get(line).unwrap_or(&line)))
            .collect();
        fs::write(&record, blessed).unwrap();
        return;
    }
    // Sample by sample, so that a failure says which.
    let split = |text: &str| -> Vec<String> {
        text.split("== ")
            .skip(1)
            .map(|part| part.lines().map(|line| as_kept_here(line) + "\n").collect())
            .collect()
    };
    let (expected, found) = (split(&expected), split(&found));
    for (expected, found) in expected.iter().zip(&found) {
        assert_eq!(expected, found);
    }
    assert_eq!(expected.len(), found.len(), "samples added or removed");
}

/// 7-Zip has its own RAR decoder, written without UnRAR's.
#[test]
fn seven_zip_decodes_the_same_bytes() {
    let Some(seven) = seven_zip() else {
        return skip("there is no 7-Zip on this machine to compare with");
    };
    let mut compared = 0;
    let mut differences = Vec::new();
    for name in archives() {
        let theirs = tempfile::tempdir().unwrap();
        let mut command = Command::new(&seven);
        command
            .arg("x")
            .arg("-y")
            // Never left to ask.
            .arg(format!("-p{}", password(&name).unwrap_or("-")))
            .arg(format!("-o{}", theirs.path().display()))
            .arg(sample(&name));
        command.output().unwrap();
        // By content: the two differ in how they spell some names.
        let theirs: BTreeSet<String> = files(theirs.path()).values().map(|d| hex(d)).collect();

        let ours = tempfile::tempdir().unwrap();
        let entries = list(&sample(&name), &job(password(&name))).unwrap_or_default();
        let _ = extract(&sample(&name), &job(password(&name)), ours.path());
        let ours = files(ours.path());
        for entry in entries {
            if entry.kind != EntryKind::File {
                continue;
            }
            let Some(content) = ours.get(entry.path.as_str()) else {
                continue;
            };
            compared += 1;
            if !theirs.contains(&hex(content)) {
                differences.push(format!("{name}: {}", entry.path));
            }
        }
    }
    assert!(differences.is_empty(), "{differences:#?}");
    assert!(compared > 100, "only {compared} files compared");
}

#[test]
fn encryption_needs_the_right_password() {
    // (sample, whether the format can tell that a password is wrong)
    let cases = [
        ("libarchive/test_read_format_rar4_encrypted.rar", false),
        (
            "libarchive/test_read_format_rar4_encrypted_filenames.rar",
            false,
        ),
        ("libarchive/test_read_format_rar5_solid_encrypted.rar", true),
        (
            "libarchive/test_read_format_rar5_solid_encrypted_filenames.rar",
            true,
        ),
        ("rarfile/rar5-psw.rar", true),
        ("rarfile/rar5-hpsw.rar", true),
        ("sharpcompress/Rar.encrypted_japanese_password.rar", false),
    ];
    for (name, certain) in cases {
        let out = tempfile::tempdir().unwrap();
        let (kind, _) = first_error(&sample(name), &job(None), out.path()).expect(name);
        assert_eq!(kind, ErrorKind::PasswordRequired, "{name}");

        let wrong = "correct horse battery staple";
        let out = tempfile::tempdir().unwrap();
        let job = job(Some(wrong));
        match extract(&sample(name), &job, out.path()) {
            Err(Error::WrongPassword { certain: said }) => assert_eq!(said, certain, "{name}"),
            Ok(outcome) => {
                let failure = outcome.report.failures.first().expect(name);
                assert!(
                    matches!(failure.error, Error::WrongPassword { certain: said } if said == certain),
                    "{name}: {:?}",
                    failure.error
                );
                assert!(!format!("{outcome:?}").contains(wrong), "{name}");
            }
            Err(other) => panic!("{name}: {other:?}"),
        }
        // Nothing that needed the password was left behind.
        let encrypted: BTreeSet<String> = list(&sample(name), &rar_corpus::job(password(name)))
            .unwrap()
            .into_iter()
            .filter(|entry| entry.encrypted)
            .map(|entry| entry.path.as_str().to_owned())
            .collect();
        for file in files(out.path()).keys() {
            assert!(!encrypted.contains(file), "{name}: {file} was written");
        }
    }
}

#[test]
fn encrypted_headers_hide_the_list_until_a_password_is_given() {
    let name = "rarfile/rar5-hpsw.rar";
    let error = list(&sample(name), &job(None)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::PasswordRequired);
    assert_eq!(
        list(&sample(name), &job(Some("password"))).unwrap().len(),
        2
    );
}

/// Answers from a list and counts the questions.
struct Answers {
    passwords: Vec<&'static str>,
    asked: AtomicUsize,
}

impl engine::PasswordProvider for Answers {
    fn password(&self, _request: &engine::PasswordRequest<'_>) -> engine::PasswordReply {
        match self
            .passwords
            .get(self.asked.fetch_add(1, Ordering::Relaxed))
        {
            Some(&password) => engine::PasswordReply::Password(engine::Password::new(password)),
            None => engine::PasswordReply::GiveUp,
        }
    }
}

// Extraction reads the headers more than once, and choosing a folder once more.
#[test]
fn a_password_for_the_headers_is_asked_for_once() {
    for name in [
        "rarfile/rar5-hpsw.rar",
        "libarchive/test_read_format_rar_encryption_header.rar",
    ] {
        let right = password(name).unwrap();
        for auto in [false, true] {
            for (passwords, questions) in [(vec![right], 1), (vec!["wrong", right], 2)] {
                let answers = Arc::new(Answers {
                    passwords,
                    asked: AtomicUsize::new(0),
                });
                let job = engine::JobContext::new().with_password_provider(answers.clone());
                let out = tempfile::tempdir().unwrap();
                let destination = if auto {
                    Destination::Auto {
                        base: out.path().to_owned(),
                        folder: "folder".into(),
                    }
                } else {
                    Destination::Folder(out.path().to_owned())
                };
                let mut archive = engine::open(&sample(name), &job).unwrap();
                let options = options(archive.as_ref());
                let outcome = engine::extract(
                    archive.as_mut(),
                    &destination,
                    &Selection::All,
                    options,
                    &job,
                );
                assert!(outcome.error.is_none(), "{name}: {:?}", outcome.error);
                assert!(outcome.report.files > 0, "{name}");
                assert_eq!(outcome.report.failed, 0, "{name}");
                assert_eq!(
                    answers.asked.load(Ordering::Relaxed),
                    questions,
                    "{name}, choosing a folder: {auto}"
                );
            }
        }
    }
}

// The size pass leaves out where links point, and nothing else.
#[test]
fn the_size_pass_sees_what_listing_sees() {
    let mut compared = 0;
    for name in archives() {
        let job = job(password(&name));
        let Ok(mut archive) = engine::open(&sample(&name), &job) else {
            continue;
        };
        let seen = |result: Result<(), Error>, entries: Vec<_>| {
            (entries, result.err().map(|error| error.kind()))
        };
        let brief = |entry: &engine::Entry| {
            (
                entry.index,
                entry.path.as_str().to_owned(),
                std::mem::discriminant(&entry.kind),
                entry.size,
            )
        };
        let mut listed = Vec::new();
        let result = archive.list(&job, &mut |entry| {
            listed.push(brief(entry));
            ControlFlow::Continue(())
        });
        let listed = seen(result, listed);
        let mut sized = Vec::new();
        let result = archive.list_sizes(&job, &mut |entry| {
            sized.push(brief(entry));
            ControlFlow::Continue(())
        });
        assert_eq!(seen(result, sized), listed, "{name}");
        compared += 1;
    }
    assert!(compared > 40, "{compared}");
}

fn copy_to(directory: &Path, names: &[&str]) {
    for name in names {
        let file = Path::new(name).file_name().unwrap();
        fs::copy(sample(name), directory.join(file)).unwrap();
    }
}

#[test]
fn volumes_open_from_any_part() {
    let sets: [&[&str]; 4] = [
        &[
            "rarfile/rar5-vols.part1.rar",
            "rarfile/rar5-vols.part2.rar",
            "rarfile/rar5-vols.part3.rar",
        ],
        // The old naming.
        &[
            "rarfile/rar3-old.rar",
            "rarfile/rar3-old.r00",
            "rarfile/rar3-old.r01",
        ],
        &[
            "libarchive/test_read_format_rar_multivolume.part0001.rar",
            "libarchive/test_read_format_rar_multivolume.part0002.rar",
            "libarchive/test_read_format_rar_multivolume.part0003.rar",
            "libarchive/test_read_format_rar_multivolume.part0004.rar",
        ],
        // Solid as well.
        &[
            "libarchive/test_read_format_rar5_multiarchive_solid.part01.rar",
            "libarchive/test_read_format_rar5_multiarchive_solid.part02.rar",
            "libarchive/test_read_format_rar5_multiarchive_solid.part03.rar",
            "libarchive/test_read_format_rar5_multiarchive_solid.part04.rar",
        ],
    ];
    for set in sets {
        let whole = extracted(&sample(set[0]), None);
        assert!(!whole.is_empty());
        // The smallest set is opened from every part; the large one from one.
        let parts = if set[0].contains("multivolume") {
            &set[2..3]
        } else {
            &set[1..]
        };
        for part in parts {
            let job = job(None);
            let archive = engine::open(&sample(part), &job).unwrap();
            let volumes: Vec<PathBuf> = set.iter().map(|name| sample(name)).collect();
            assert_eq!(archive.volumes(), volumes, "{part}");
            assert_eq!(archive.path(), Some(volumes[0].as_path()), "{part}");
            assert_eq!(extracted(&sample(part), None), whole, "{part}");
        }
    }
}

#[test]
fn a_missing_volume_is_named() {
    // (present, opened, missing)
    let cases: [(&[&str], &str, &str); 4] = [
        (
            &["rarfile/rar5-vols.part1.rar", "rarfile/rar5-vols.part3.rar"],
            "rar5-vols.part3.rar",
            "rar5-vols.part2.rar",
        ),
        (
            &["rarfile/rar5-vols.part2.rar", "rarfile/rar5-vols.part3.rar"],
            "rar5-vols.part2.rar",
            "rar5-vols.part1.rar",
        ),
        (
            &["rarfile/rar3-old.rar", "rarfile/rar3-old.r01"],
            "rar3-old.rar",
            "rar3-old.r00",
        ),
        (
            &["rarfile/rar3-old.r00", "rarfile/rar3-old.r01"],
            "rar3-old.r01",
            "rar3-old.rar",
        ),
    ];
    for (present, opened, missing) in cases {
        let directory = tempfile::tempdir().unwrap();
        copy_to(directory.path(), present);
        let out = tempfile::tempdir().unwrap();
        let job = job(None);
        let error = match extract(&directory.path().join(opened), &job, out.path()) {
            Err(error) => error,
            Ok(outcome) => outcome.error.expect(missing),
        };
        match error {
            Error::MissingVolume { volume } => assert_eq!(volume, missing, "{opened}"),
            other => panic!("{opened}: {other:?}"),
        }
        // Whatever was left is complete.
        let whole = extracted(&sample("rarfile/rar5-vols.part1.rar"), None);
        for (name, content) in files(out.path()) {
            assert_eq!(content.len(), whole[&name].len(), "{opened}: {name}");
        }
    }
}

#[test]
fn self_extracting_files_open_and_the_name_does_not_matter() {
    for name in [
        "rarfile/rar3-subdirs.rar",
        "rarfile/rar5-subdirs.rar",
        "rarfile/rar5-hpsw.rar",
    ] {
        let expected = extracted(&sample(name), password(name));
        let directory = tempfile::tempdir().unwrap();
        for (file, content) in [
            ("setup.exe", self_extracting(&read(name), 300_000)),
            ("archive.zip", read(name)),
            ("no-extension", read(name)),
        ] {
            let path = directory.path().join(file);
            fs::write(&path, content).unwrap();
            assert_eq!(
                extracted(&path, password(name)),
                expected,
                "{name} as {file}"
            );
        }
    }
}

#[test]
fn a_program_without_an_archive_is_not_taken_for_one() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("tool.exe");
    let mut content = self_extracting(b"Rar!\x1a\x07\x01\x00 is only the signature", 4096);
    content.resize(100_000, 0);
    fs::write(&path, content).unwrap();
    let error = list(&path, &job(None)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotAnArchive, "{error:?}");
}

#[test]
fn hard_links_file_copies_and_symbolic_links_reach_the_disk() {
    for name in ["rarfile/rar5-hlink.rar", "rarfile/rar5-dups.rar"] {
        let found = extracted(&sample(name), None);
        assert!(found.len() > 1, "{name}");
        let first = found["stest1.txt"].clone();
        assert!(found.values().all(|content| *content == first), "{name}");
    }

    if !symlinks_work() {
        return skip("symbolic links cannot be made here");
    }
    for name in [
        "rarfile/rar3-symlink-unix.rar",
        "rarfile/rar5-symlink-unix.rar",
    ] {
        let out = tempfile::tempdir().unwrap();
        extract(&sample(name), &job(None), out.path()).unwrap();
        let found = tree(out.path());
        assert_eq!(found["data_link"], Node::Link("data.txt".into()), "{name}");
        // It points outside the destination.
        assert!(!found.contains_key("random_link"), "{name}");
    }
}

#[test]
fn links_that_leave_the_destination_are_refused() {
    let around = tempfile::tempdir().unwrap();
    let out = around.path().join("out");
    let outcome = extract(
        &sample("rarfile/rar5-evil-symlink-traversal.rar"),
        &job(None),
        &out,
    )
    .unwrap();
    assert_eq!(outcome.report.failures[0].path, "up");
    assert!(!around.path().join("pwned.txt").exists());

    // The targets of junctions are absolute Windows paths.
    let out = around.path().join("junction");
    let outcome = extract(&sample("rarfile/rar5-symlink-win.rar"), &job(None), &out).unwrap();
    let failed: BTreeSet<&str> = outcome
        .report
        .failures
        .iter()
        .map(|failure| failure.path.as_str())
        .collect();
    assert!(failed.contains("links/dir_junction"), "{failed:?}");
    assert!(failed.contains("links/bad_link"), "{failed:?}");
}

#[test]
fn times_keep_their_precision() {
    let out = tempfile::tempdir().unwrap();
    extract(&sample("rarfile/rar5-times2.rar"), &job(None), out.path()).unwrap();
    let modified = fs::metadata(out.path().join("afile.txt"))
        .unwrap()
        .modified()
        .unwrap();
    let stored = UNIX_EPOCH + Duration::new(1_305_052_127, 899_345_100);
    let off = modified
        .duration_since(stored)
        .unwrap_or_else(|early| early.duration());
    // The coarsest of the file systems here keeps 100 ns.
    assert!(off < Duration::from_micros(1), "{off:?}");

    // RAR 4 stores local time, and an odd second in an extra field.
    let entries = list(
        &sample("libarchive/test_read_format_rar_compress_best.rar"),
        &job(None),
    )
    .unwrap();
    let time = entries[0].civil_modified.unwrap();
    assert_eq!((time.hour, time.minute, time.second), (22, 25, 45));
}

#[test]
fn part_of_a_solid_archive_can_be_taken() {
    for (name, wanted) in [
        ("libarchive/test_read_format_rar5_solid.rar", "test3.bin"),
        ("rarfile/rar3-solid.rar", "stest2.txt"),
        ("sharpcompress/Rar4.mixed.ppm_solid.rar", "noise.bin"),
        (
            "libarchive/test_read_format_rar4_solid_encrypted.rar",
            "c.txt",
        ),
        (
            "libarchive/test_read_format_rar5_multiarchive_solid.part01.rar",
            "test6.bin",
        ),
    ] {
        let whole = extracted(&sample(name), password(name));
        let out = tempfile::tempdir().unwrap();
        let job = job(password(name));
        let mut archive = engine::open(&sample(name), &job).unwrap();
        let options = options(archive.as_ref());
        let outcome = engine::extract(
            archive.as_mut(),
            &Destination::Folder(out.path().to_owned()),
            &Selection::Filter(std::sync::Arc::new(move |entry| {
                entry.path.as_str() == wanted
            })),
            options,
            &job,
        );
        assert!(outcome.error.is_none(), "{name}: {:?}", outcome.error);
        assert!(outcome.report.is_clean(), "{name}");
        assert_eq!(
            files(out.path()),
            BTreeMap::from([(wanted.to_owned(), whole[wanted].clone())]),
            "{name}"
        );
    }
}

#[test]
fn a_dictionary_past_the_budget_is_refused_before_it_is_allocated() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("claims.rar");
    let claims = claim_dictionary(&read("libarchive/test_read_format_rar5_compressed.rar"), 23);
    fs::write(&path, claims.unwrap()).unwrap();

    let job = job(None).with_memory_budget(1 << 30);
    let out = tempfile::tempdir().unwrap();
    let outcome = extract(&path, &job, out.path()).unwrap();
    match outcome.error {
        Some(Error::LimitExceeded(Limit::Memory { needed, max })) => {
            assert!(needed >= 1 << 40, "{needed}");
            assert_eq!(max, 1 << 30);
        }
        other => panic!("{other:?}"),
    }
    assert!(files(out.path()).is_empty());

    // An honest dictionary that does not fit is refused the same way.
    let job = rar_corpus::job(None).with_memory_budget(1 << 20);
    let out = tempfile::tempdir().unwrap();
    let outcome = extract(
        &sample("libarchive/test_read_format_rar5_compressed.rar"),
        &job,
        out.path(),
    )
    .unwrap();
    assert!(
        matches!(
            outcome.error,
            Some(Error::LimitExceeded(Limit::Memory { .. }))
        ),
        "{:?}",
        outcome.error
    );
}

#[test]
fn damaged_data_is_reported_and_not_left_behind() {
    // Stored files, checked by CRC-32 and by BLAKE2.
    for (name, file) in [
        (
            "libarchive/test_read_format_rar5_stored.rar",
            "helloworld.txt",
        ),
        ("rarfile/rar5-blake.rar", "stest2.txt"),
        ("rarfile/rar3-subdirs.rar", "sub/dir1/file1.txt"),
    ] {
        let whole = extracted(&sample(name), None);
        let content = &whole[file];
        let mut damaged = read(name);
        let at = damaged
            .windows(content.len().min(16))
            .position(|window| content.starts_with(window))
            .unwrap_or_else(|| panic!("{name}: the data is not stored as it is"));
        damaged[at + 1] ^= 1;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("damaged.rar");
        fs::write(&path, damaged).unwrap();
        let out = tempfile::tempdir().unwrap();
        let (kind, _) = first_error(&path, &job(None), out.path()).expect(name);
        assert_eq!(kind, ErrorKind::Corrupt, "{name}");
        let left = files(out.path());
        assert!(!left.contains_key(file), "{name}");
        for (other, content) in left {
            assert_eq!(content, whole[&other], "{name}: {other}");
        }
    }
}

/// Samples small enough to damage thousands of times.
fn small_samples() -> Vec<String> {
    archives()
        .into_iter()
        .filter(|name| fs::metadata(sample(name)).unwrap().len() < 20_000)
        .collect()
}

#[test]
fn a_cut_off_archive_leaves_only_whole_files() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("cut.rar");
    for name in small_samples() {
        let Some(whole) = whole_contents(&name) else {
            continue;
        };
        let bytes = read(&name);
        for eighth in 1..8 {
            for length in [bytes.len() * eighth / 8, bytes.len() * eighth / 8 + 3] {
                fs::write(&path, &bytes[..length.min(bytes.len())]).unwrap();
                let out = tempfile::tempdir().unwrap();
                let _ = extract(&path, &job(password(&name)), out.path());
                for content in files(out.path()).values() {
                    assert!(whole.contains(&hex(content)), "{name} cut to {length}");
                }
            }
        }
    }
}

/// The hashes of the files a sample holds, or `None` if it has none.
fn whole_contents(name: &str) -> Option<BTreeSet<String>> {
    let out = tempfile::tempdir().unwrap();
    extract(&sample(name), &job(password(name)), out.path()).ok()?;
    let found: BTreeSet<String> = files(out.path()).values().map(|d| hex(d)).collect();
    (!found.is_empty()).then_some(found)
}

/// A bounded run by default. For a longer one set `TKA_FUZZ_CASES` to the
/// number of cases for each sample, and `TKA_FUZZ_FIRST` to start elsewhere.
#[test]
fn damaged_archives_do_no_harm() {
    let number = |name: &str| {
        std::env::var(name)
            .ok()
            .and_then(|value| value.parse().ok())
    };
    let cases: u64 = number("TKA_FUZZ_CASES").unwrap_or(30);
    let first: u64 = number("TKA_FUZZ_FIRST").unwrap_or(0);

    let around = tempfile::tempdir().unwrap();
    let path = around.path().join("damaged.rar");
    let out = around.path().join("out");
    for (which, name) in small_samples().iter().enumerate() {
        let bytes = read(name);
        for case in first..first + cases {
            let mut damage = Damage::new((which as u64) << 32 | case);
            fs::write(&path, damage.apply(&bytes)).unwrap();
            // Said before, so that a crash can be traced to its case.
            if std::env::var_os("TKA_FUZZ_TRACE").is_some() {
                eprintln!("{name} case {case}");
            }
            let job = job(password(name)).with_memory_budget(600 << 20);
            if let Ok(mut archive) = engine::open(&path, &job) {
                let mut options = options(archive.as_ref());
                options.limits.max_total_bytes = Some(4 << 20);
                engine::extract(
                    archive.as_mut(),
                    &Destination::Folder(out.clone()),
                    &Selection::All,
                    options,
                    &job,
                );
            }
            // Nothing appears beside the destination.
            for entry in fs::read_dir(around.path()).unwrap() {
                let found = entry.unwrap().file_name();
                assert!(
                    found == "damaged.rar" || found == "out",
                    "{name} case {case} wrote {found:?}"
                );
            }
            remove(&out);
        }
    }
}

/// Removes what an extraction made, read-only files included.
fn remove(directory: &Path) {
    if fs::remove_dir_all(directory).is_ok() || !directory.exists() {
        return;
    }
    let mut pending = vec![directory.to_owned()];
    while let Some(next) = pending.pop() {
        for entry in fs::read_dir(&next).into_iter().flatten().flatten() {
            let path = entry.path();
            if let Ok(metadata) = fs::symlink_metadata(&path) {
                let mut permissions = metadata.permissions();
                #[cfg(unix)]
                std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o700);
                #[cfg(windows)]
                #[allow(clippy::permissions_set_readonly_false)]
                permissions.set_readonly(false);
                if !metadata.is_symlink() {
                    let _ = fs::set_permissions(&path, permissions);
                }
                if metadata.is_dir() {
                    pending.push(path);
                }
            }
        }
    }
    fs::remove_dir_all(directory).expect("removing extracted files");
}

#[test]
fn cancelling_stops_in_the_middle_of_a_file_and_removes_it() {
    // 230 MiB from four volumes, so there is time to stop it.
    let name = "libarchive/test_read_format_rar_multivolume.part0001.rar";
    let out = tempfile::tempdir().unwrap();
    let job = job(None);
    let mut archive = engine::open(&sample(name), &job).unwrap();
    let options = options(archive.as_ref());
    let done = AtomicBool::new(false);
    let outcome = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                if job.progress().snapshot().output_done > 1 << 20 {
                    job.cancel_token().cancel();
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        let outcome = engine::extract(
            archive.as_mut(),
            &Destination::Folder(out.path().to_owned()),
            &Selection::All,
            options,
            &job,
        );
        done.store(true, Ordering::Relaxed);
        outcome
    });
    assert!(
        matches!(outcome.error, Some(Error::Cancelled)),
        "{:?}",
        outcome.error
    );
    assert!(!out.path().join("ppmd_lzss_conversion_test.txt").exists());
}

#[test]
fn what_is_decoded_to_get_past_counts_against_the_limits() {
    // Eleven thousand bytes and more stand before test4.bin in its solid stream.
    let name = "libarchive/test_read_format_rar5_solid.rar";
    for (max_total_bytes, max_entries, expected) in [
        (
            Some(10_000),
            None,
            Some(Limit::TotalBytes {
                max: 10_000,
                output: 0,
            }),
        ),
        (None, Some(3), Some(Limit::Entries { max: 3 })),
        (Some(100_000), Some(100), None),
    ] {
        let out = tempfile::tempdir().unwrap();
        let job = job(None);
        let mut archive = engine::open(&sample(name), &job).unwrap();
        let mut options = options(archive.as_ref());
        options.limits.max_total_bytes = max_total_bytes;
        options.limits.max_entries = max_entries;
        let outcome = engine::extract(
            archive.as_mut(),
            &Destination::Folder(out.path().to_owned()),
            &Selection::Filter(std::sync::Arc::new(|entry| {
                entry.path.as_str() == "test4.bin"
            })),
            options,
            &job,
        );
        match (&outcome.error, expected) {
            (None, None) => assert_eq!(files(out.path()).len(), 1),
            (Some(Error::LimitExceeded(limit)), Some(expected)) => {
                match (*limit, expected) {
                    // The output it names is however far it had got.
                    (Limit::TotalBytes { max, output }, Limit::TotalBytes { max: wanted, .. }) => {
                        assert!(max == wanted && output > max, "{limit:?}")
                    }
                    (limit, expected) => assert_eq!(limit, expected),
                }
                assert!(files(out.path()).is_empty());
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn an_archive_that_stops_early_is_not_taken_for_a_whole_one() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("cut.rar");
    for name in [
        "rarfile/rar3-subdirs.rar",
        "rarfile/rar5-subdirs.rar",
        "libarchive/test_read_format_rar5_solid.rar",
    ] {
        let bytes = read(name);
        // In the middle, between two entries or not, and after a bare
        // signature.
        for length in [12, bytes.len() / 3, bytes.len() / 2, bytes.len() * 3 / 4] {
            fs::write(&path, &bytes[..length]).unwrap();
            let out = tempfile::tempdir().unwrap();
            let found = first_error(&path, &job(None), out.path());
            assert!(found.is_some(), "{name} cut to {length}");
        }
    }
}

/// RAR 1.5 to 4 archives with comments inside file headers, and with old service
/// blocks, make UnRAR report damage that is not there (`every_sample...` reads
/// them). Damage that is there must still be reported.
#[test]
fn a_damaged_old_header_is_reported_with_or_without_a_comment_in_it() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("damaged.rar");
    for (sample, name) in [
        ("rarfile/rar15-comment.rar", "FILE1.TXT"),
        ("rarfile/rar15-comment.rar", "FILE2.TXT"),
        ("rarfile/rar202-comment-nopsw.rar", "FILE2.TXT"),
        ("sharpcompress/Rar.old_blocks.rar", "second.txt"),
        ("rarfile/rar3-subdirs.rar", "file1.txt"),
    ] {
        let mut bytes = read(sample);
        let at = bytes
            .windows(name.len())
            .position(|window| window == name.as_bytes())
            .unwrap_or_else(|| panic!("{sample} has no {name}"));
        bytes[at] ^= 1;
        fs::write(&path, &bytes).unwrap();
        let error = list(&path, &job(None)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Corrupt, "{sample} {name}: {error}");
    }
    // And in the main header, at a field nothing depends on.
    for sample in ["rarfile/rar15-comment.rar", "rarfile/rar3-subdirs.rar"] {
        let mut bytes = read(sample);
        bytes[14] ^= 1;
        fs::write(&path, &bytes).unwrap();
        let error = list(&path, &job(None)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Corrupt, "{sample}: {error}");
    }
}

/// A question nobody has answered yet: tells `asked`, then waits for `answer`.
struct Stuck {
    asked: mpsc::Sender<()>,
    answer: Mutex<mpsc::Receiver<()>>,
}

impl Stuck {
    fn new() -> (Arc<Self>, mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (asked, was_asked) = mpsc::channel();
        let (answer, answered) = mpsc::channel();
        let answered = Mutex::new(answered);
        let stuck = Self {
            asked,
            answer: answered,
        };
        (Arc::new(stuck), was_asked, answer)
    }

    fn wait(&self) {
        let _ = self.asked.send(());
        // Also returns if the test gives up and drops its end.
        let _ = self.answer.lock().unwrap().recv_timeout(PATIENCE);
    }
}

impl engine::ConflictResolver for Stuck {
    fn resolve(&self, _conflict: &engine::Conflict<'_>) -> engine::Resolution {
        self.wait();
        engine::Resolution::Replace
    }
}

impl engine::PasswordProvider for Stuck {
    fn password(&self, _request: &engine::PasswordRequest<'_>) -> engine::PasswordReply {
        self.wait();
        engine::PasswordReply::GiveUp
    }
}

const PATIENCE: Duration = Duration::from_secs(60);

/// Lists and extracts another archive, on a thread of its own so that being
/// blocked fails the test rather than hanging it.
fn another_job_runs() {
    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || {
        let name = "rarfile/rar5-subdirs.rar";
        let listed = list(&sample(name), &job(None)).unwrap().len();
        let written = extracted(&sample(name), None).len();
        done.send((listed, written)).unwrap();
    });
    let found = finished
        .recv_timeout(PATIENCE / 2)
        .expect("another RAR job was held up by one waiting for a person");
    assert_eq!(found, (10, 4));
}

#[test]
fn a_job_waiting_for_an_overwrite_answer_holds_up_no_other() {
    // The file in the way is the first of 230 MiB, far more than the writers
    // buffer, so the decoder cannot run ahead of the question.
    let name = "libarchive/test_read_format_rar_multivolume.part0001.rar";
    let out = tempfile::tempdir().unwrap();
    let existing = out.path().join("ppmd_lzss_conversion_test.txt");
    fs::write(&existing, "old").unwrap();
    let (stuck, was_asked, answer) = Stuck::new();

    let path = sample(name);
    let destination = out.path().to_owned();
    let waiting = std::thread::spawn(move || {
        let job = job(None).with_threads(4);
        let mut archive = engine::open(&path, &job).unwrap();
        let mut options = options(archive.as_ref());
        options.overwrite = engine::Overwrite::Ask(stuck);
        engine::extract(
            archive.as_mut(),
            &Destination::Folder(destination),
            &Selection::All,
            options,
            &job,
        )
    });
    was_asked.recv_timeout(PATIENCE).expect("no question");
    another_job_runs();
    answer.send(()).unwrap();

    let outcome = waiting.join().unwrap();
    assert!(outcome.error.is_none(), "{:?}", outcome.error);
    assert_eq!(fs::metadata(existing).unwrap().len(), 241_647_978);
}

#[test]
fn a_job_waiting_for_a_password_holds_up_no_other() {
    for name in [
        // For the headers, and for an entry.
        "rarfile/rar5-hpsw.rar",
        "rarfile/rar5-psw.rar",
        "libarchive/test_read_format_rar4_encrypted.rar",
    ] {
        let (stuck, was_asked, answer) = Stuck::new();
        let path = sample(name);
        let job = engine::JobContext::new().with_password_provider(stuck);
        let memory = job.memory().clone();
        let waiting = std::thread::spawn(move || {
            let out = tempfile::tempdir().unwrap();
            extract(&path, &job, out.path()).map(drop)
        });
        was_asked.recv_timeout(PATIENCE).expect("no question");
        // Nothing is reserved while the question is open.
        assert_eq!(memory.available(), memory.total(), "{name}");
        another_job_runs();
        answer.send(()).unwrap();
        let _ = waiting.join().unwrap();
    }
}
