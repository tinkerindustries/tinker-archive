//! What the engine does for an application, on RAR. Nothing may create a RAR
//! archive, so these use the samples in `tests/data/rar`, and what `app.rs`,
//! `discard.rs` and `jobs.rs` try on generated content is tried here on what the
//! samples happen to hold.

#![cfg(feature = "rar")]

mod common;
mod rar_corpus;

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::Arc;

use common::*;
use engine::{
    Archive, CancelToken, Destination, Entry, EntryKind, ErrorKind, JobContext, Journal, Limits,
    Outcome, Selection, TopItems,
};
use rar_corpus::{archives, data, job, options, password};

/// Seven files in one solid stream.
const SOLID: &str = "libarchive/test_read_format_rar5_solid.rar";
/// Nine files over four parts, the last file running into the last part.
const PARTS: &str = "libarchive/test_read_format_rar5_multiarchive_solid";

fn sample(name: &str) -> PathBuf {
    data().join(name)
}

fn open(name: &str, job: &JobContext) -> Box<dyn Archive> {
    engine::open(&sample(name), job).unwrap()
}

fn listing(archive: &mut dyn Archive, job: &JobContext) -> engine::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    engine::list(archive, job, &Limits::default(), &mut |entry| {
        entries.push(entry.clone());
        ControlFlow::Continue(())
    })?;
    Ok(entries)
}

fn extract(
    archive: &mut dyn Archive,
    destination: &Destination,
    selection: &Selection,
    journal: Option<&Arc<Journal>>,
    job: &JobContext,
) -> Outcome {
    let mut options = options(archive);
    options.journal = journal.cloned();
    engine::extract(archive, destination, selection, options, job)
}

/// Every sample that is small and comes out whole: the preview of where it goes
/// against where it went, into an empty folder and past a name that is taken,
/// and then that `discard` takes back exactly that.
#[test]
fn placement_is_as_previewed_and_discard_takes_it_back() {
    let mut compared = 0;
    for name in archives() {
        let password = password(&name);
        for taken in [false, true] {
            let job = job(password);
            let Ok(mut archive) = engine::open(&sample(&name), &job) else {
                continue;
            };
            let Ok(entries) = listing(archive.as_mut(), &job) else {
                continue;
            };
            // One sample unpacks to hundreds of megabytes.
            let total: u64 = entries.iter().filter_map(|e| e.size).sum();
            if total > 5_000_000 {
                continue;
            }
            let fixture = Fixture::new();
            fs::create_dir_all(fixture.out()).unwrap();
            let options_used = options(archive.as_ref());
            let mut top = TopItems::new();
            for entry in &entries {
                top.add(&options_used, entry);
            }
            if taken && let Some(first) = top.single() {
                fixture.existing(&first.name.to_string_lossy(), "mine");
            } else if taken {
                fixture.existing("pack", "mine");
            }
            let before = fixture.tree();
            let preview = top.placement(&fixture.out(), OsStr::new("pack"), false, true);

            let journal = Journal::new();
            let destination = Destination::Unused {
                base: fixture.out(),
                folder: "pack".into(),
                always_folder: false,
            };
            let outcome = extract(
                archive.as_mut(),
                &destination,
                &Selection::All,
                Some(&journal),
                &job,
            );
            // What does not come out whole, for want of a password or of the
            // right to make links, may leave the folder unmade.
            if outcome.is_success() {
                let after = fixture.tree();
                let new: BTreeSet<&str> = after
                    .keys()
                    .filter(|path| !before.contains_key(*path))
                    .map(|path| path.split('/').next().unwrap())
                    .collect();
                match preview {
                    Some(preview) => {
                        let name_wanted = preview.name.to_str().unwrap();
                        assert_eq!(new, BTreeSet::from([name_wanted]), "{name} {taken}");
                        compared += 1;
                    }
                    None => assert!(new.is_empty(), "{name}: {new:?}"),
                }
            }
            let discarded = journal.discard(&CancelToken::new()).unwrap();
            assert!(discarded.kept.is_empty(), "{name}: {:?}", discarded.kept);
            assert_eq!(fixture.tree(), before, "{name} {taken}");
        }
    }
    assert!(compared > 80, "only {compared} cases were compared");
}

#[test]
fn a_listing_can_be_stopped_and_the_same_archive_extracted() {
    let listing_job = job(None);
    let mut archive = open(SOLID, &listing_job);
    let cancel = listing_job.cancel_token().clone();
    let stopped = engine::list(
        archive.as_mut(),
        &listing_job,
        &Limits::default(),
        &mut |_| {
            cancel.cancel();
            ControlFlow::Continue(())
        },
    );
    if let Err(error) = stopped {
        assert_eq!(error.kind(), ErrorKind::Cancelled);
    }
    let fixture = Fixture::new();
    let outcome = extract(
        archive.as_mut(),
        &Destination::Folder(fixture.out()),
        &Selection::All,
        None,
        &listing_job.again(),
    );
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(outcome.report.files, 7);
}

#[test]
fn entries_are_selected_by_index_and_clashes_counted() {
    let job = job(None);
    let mut archive = open(SOLID, &job);
    let fixture = Fixture::new();
    fixture.existing("test1.bin", "old");
    let entries = listing(archive.as_mut(), &job).unwrap();
    let clashes = engine::clashes(&fixture.out(), &entries, &options(archive.as_ref()));
    assert_eq!((clashes.existing, clashes.blocked), (1, 0));
    assert_eq!(clashes.first, Some(fixture.out().join("test1.bin")));

    let outcome = extract(
        archive.as_mut(),
        &Destination::Folder(fixture.out()),
        &Selection::Indices(BTreeSet::from([2, 5])),
        None,
        &job,
    );
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(fixture.names(), ["test1.bin", "test2.bin", "test5.bin"]);
    assert_eq!(fixture.read("test1.bin"), "old");
}

#[test]
fn paths_are_taken_relative_to_a_folder_in_the_archive() {
    let job = job(None);
    let mut archive = open("rarfile/rar5-subdirs.rar", &job);
    let entries = listing(archive.as_mut(), &job).unwrap();
    let base = entries
        .iter()
        .find(|entry| entry.path.as_str() == "sub/with space/long fn.txt")
        .unwrap();
    let folder = engine::EntryPath::from("sub/with space");
    assert!(base.path.as_str().starts_with(folder.as_str()));

    let fixture = Fixture::new();
    let mut chosen = options(archive.as_ref());
    chosen.relative_to = Some(folder);
    let outcome = engine::extract(
        archive.as_mut(),
        &Destination::Folder(fixture.out()),
        &Selection::All,
        chosen,
        &job,
    );
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(fixture.names(), ["long fn.txt"]);
    let progress = job.progress().snapshot();
    assert_eq!((progress.output_done, progress.output_total), (8, 8));
}

/// A job stopped because a part of the set is missing goes on once the part is
/// there, without writing again what it had finished.
#[test]
fn a_job_that_missed_a_volume_goes_on_when_it_turns_up() {
    let fixture = Fixture::new();
    let part = |number: u32| format!("set.part{number:02}.rar");
    let original = |number: u32| sample(&format!("{PARTS}.part{number:02}.rar"));
    for number in 1..=3 {
        fs::copy(
            original(number),
            fixture.root().join("in").join(part(number)),
        )
        .unwrap();
    }
    let first = fixture.root().join("in").join(part(1));
    let destination = Destination::Unused {
        base: fixture.out(),
        folder: "set".into(),
        always_folder: false,
    };
    let journal = Journal::new();
    let run = || {
        let job = job(None);
        let mut archive = engine::open(&first, &job).unwrap();
        extract(
            archive.as_mut(),
            &destination,
            &Selection::All,
            Some(&journal),
            &job,
        )
    };
    let stopped = run();
    assert!(!stopped.is_success(), "{stopped:?}");
    let written = stopped.report.files;
    assert!(written >= 5, "{stopped:?}");

    fs::copy(original(4), fixture.root().join("in").join(part(4))).unwrap();
    let resumed = run();
    assert!(resumed.is_success(), "{resumed:?}");
    assert_eq!(resumed.report.files, 9);
    assert_eq!(resumed.report.resumed, written, "{resumed:?}");
    // The same folder, not a second one beside it.
    assert_eq!(resumed.report.destination, Some(fixture.out().join("set")));
    assert_eq!(fs::read_dir(fixture.out()).unwrap().count(), 1);

    let discarded = journal.discard(&CancelToken::new()).unwrap();
    assert!(discarded.kept.is_empty(), "{:?}", discarded.kept);
    assert_eq!(discarded.files, 9);
    assert!(!fixture.out().join("set").exists());
}

#[test]
fn attributes_are_given_for_what_windows_packed_and_not_for_unix() {
    let entries = |name: &str| {
        let job = job(None);
        listing(open(name, &job).as_mut(), &job).unwrap()
    };
    for entry in entries("libarchive/test_read_format_rar5_win32.rar") {
        let attributes = entry.dos_attributes.unwrap();
        let is_folder = entry.kind == EntryKind::Directory;
        assert_eq!(attributes & 0x10 != 0, is_folder, "{entry:?}");
        assert_eq!(entry.unix_mode, None);
    }
    for entry in entries("rarfile/rar3-readonly-unix.rar") {
        assert_eq!(entry.dos_attributes, None, "{entry:?}");
    }
}
