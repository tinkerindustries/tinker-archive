//! Entries of one archive that replace one another, under `Overwrite::Replace`:
//! what the report counts, and what is said when the two were spelled
//! differently. Each test goes by what the disk does with case, and on Windows
//! runs again in a folder that keeps it apart.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use engine::{
    Destination, JobContext, Merged, Observer, Outcome, Overwrite, Selection, SinkOptions,
};

/// The warnings: the later entry's path and the earlier one, if it was given.
#[derive(Default)]
struct Heard(Mutex<Vec<(String, Option<String>)>>);

impl Observer for Heard {
    fn entry(&self, _: &engine::EntryEvent<'_>) {}

    fn merged(&self, merged: &Merged<'_>) {
        let earlier = merged.earlier.map(|path| {
            let names: Vec<_> = path.iter().map(|name| name.to_string_lossy()).collect();
            names.join("/")
        });
        self.0
            .lock()
            .unwrap()
            .push((merged.path.to_owned(), earlier));
    }
}

fn extract(fixture: &Fixture, bytes: &[u8]) -> (Outcome, Vec<(String, Option<String>)>) {
    let path = fixture.archive("a.tar", bytes);
    let job = JobContext::new();
    let mut archive = engine::open(&path, &job).unwrap();
    let heard = Arc::new(Heard::default());
    let mut options = SinkOptions::for_archive(archive.as_ref());
    options.overwrite = Overwrite::Replace;
    options.observer = Some(heard.clone());
    let destination = Destination::Folder(fixture.out());
    let outcome = engine::extract(
        archive.as_mut(),
        &destination,
        &Selection::All,
        options,
        &job,
    );
    assert!(outcome.is_success(), "{outcome:?}");
    let heard = heard.0.lock().unwrap().clone();
    (outcome, heard)
}

fn pair(later: &str, earlier: &str) -> (String, Option<String>) {
    (later.to_owned(), Some(earlier.to_owned()))
}

/// Runs `check` with `out/` as the disk has it, and again with `out/` telling
/// case apart, where that can be arranged.
fn on_each_disk(check: impl Fn(&Fixture, bool)) {
    let fixture = Fixture::new();
    let folds = ignores_case(&fixture.out());
    check(&fixture, folds);
    let fixture = Fixture::new();
    if tell_case_apart(&fixture.out()) {
        check(&fixture, false);
    }
}

#[test]
fn two_spellings_become_one_file_and_are_named() {
    let tar = Tar::new()
        .file("Name.txt", "first")
        .file("name.txt", "two")
        .finish();
    on_each_disk(|fixture, folds| {
        let (outcome, heard) = extract(fixture, &tar);
        let report = &outcome.report;
        if folds {
            assert_eq!(heard, [pair("name.txt", "Name.txt")]);
            assert_eq!((report.files, report.bytes, report.merged), (1, 3, 1));
            assert_eq!(fixture.tree().len(), 1);
        } else {
            assert!(heard.is_empty(), "{heard:?}");
            assert_eq!((report.files, report.bytes, report.merged), (2, 8, 0));
        }
    });
}

#[test]
fn an_exact_repeat_is_counted_once_and_not_remarked_on() {
    let tar = Tar::new()
        .file("log", "first")
        .file("log", "two")
        .file("log", "third!")
        .finish();
    on_each_disk(|fixture, _| {
        let (outcome, heard) = extract(fixture, &tar);
        let report = &outcome.report;
        assert!(heard.is_empty(), "{heard:?}");
        assert_eq!((report.files, report.bytes, report.merged), (1, 6, 0));
        assert_eq!(fixture.read("log"), "third!");
    });
}

/// The folder cannot be made where the file is, and the file stays one file.
#[test]
fn a_folder_that_fails_between_two_repeats_changes_nothing() {
    let tar = Tar::new()
        .file("a", "first")
        .dir("a")
        .file("a", "two")
        .finish();
    let fixture = Fixture::new();
    let path = fixture.archive("a.tar", &tar);
    let outcome = fixture.overwriting(&path, Overwrite::Replace);
    let report = &outcome.report;
    assert_eq!((report.files, report.bytes, report.failed), (1, 3, 1));
}

#[test]
fn each_change_of_spelling_is_named() {
    let tar = Tar::new()
        .file("A", "1")
        .file("a", "22")
        .file("a", "333")
        .file("A", "4444")
        .finish();
    on_each_disk(|fixture, folds| {
        let (outcome, heard) = extract(fixture, &tar);
        let report = &outcome.report;
        if folds {
            assert_eq!(heard, [pair("a", "A"), pair("A", "a")]);
            assert_eq!((report.files, report.bytes, report.merged), (1, 4, 2));
        } else {
            assert!(heard.is_empty(), "{heard:?}");
            assert_eq!((report.files, report.bytes, report.merged), (2, 7, 0));
        }
    });
}

#[test]
fn folders_spelled_differently_merge_their_files() {
    let tar = Tar::new()
        .file("Dir/a", "1")
        .file("dir/a", "22")
        .file("dir/b", "333")
        .finish();
    on_each_disk(|fixture, folds| {
        let (outcome, heard) = extract(fixture, &tar);
        let report = &outcome.report;
        if folds {
            assert_eq!(heard, [pair("dir/a", "Dir/a")]);
            assert_eq!((report.files, report.bytes, report.merged), (2, 5, 1));
        } else {
            assert_eq!((report.files, report.merged), (3, 0));
        }
    });
}

#[test]
fn what_was_there_before_is_no_entry_of_the_archive() {
    let tar = Tar::new().file("keep", "new").finish();
    on_each_disk(|fixture, folds| {
        fixture.existing("Keep", "old");
        let (outcome, heard) = extract(fixture, &tar);
        assert!(heard.is_empty(), "{heard:?}");
        assert_eq!((outcome.report.files, outcome.report.merged), (1, 0));
        assert_eq!(fixture.tree().len(), if folds { 1 } else { 2 });
    });
    // Both names are there already, and the archive has both.
    let both = Tar::new().file("x", "1").file("X", "2").finish();
    on_each_disk(|fixture, folds| {
        fixture.existing("x", "old");
        if !folds {
            fixture.existing("X", "old");
        }
        let (outcome, heard) = extract(fixture, &both);
        let report = &outcome.report;
        if folds {
            assert_eq!((report.files, report.merged), (1, 1), "{heard:?}");
        } else {
            assert_eq!((report.files, report.merged), (2, 0), "{heard:?}");
        }
    });
}

#[test]
fn a_hard_link_under_another_spelling_of_its_target_is_one_name() {
    let tar = Tar::new().file("A", "data").hardlink("a", "A").finish();
    on_each_disk(|fixture, folds| {
        let (outcome, heard) = extract(fixture, &tar);
        let report = &outcome.report;
        let counts = (report.files, report.hardlinks, report.merged);
        if folds {
            assert_eq!(counts, (0, 1, 1));
            assert_eq!(heard, [pair("a", "A")]);
        } else {
            assert_eq!(counts, (1, 1, 0));
        }
        assert_eq!(fixture.tree().len() as u64, report.files + report.hardlinks);
    });
}

/// Links are made after the files, and must not undo a later file.
#[test]
fn symbolic_links_take_the_order_of_the_archive() {
    if !symlinks_work() {
        return skip("symbolic links cannot be made here");
    }
    let tar = Tar::new()
        .file("target", "t")
        .symlink("Early", "target")
        .file("early", "file")
        .file("late", "file")
        .symlink("Late", "target")
        .symlink("Twice", "target")
        .symlink("twice", "target")
        .finish();
    on_each_disk(|fixture, folds| {
        let (outcome, mut heard) = extract(fixture, &tar);
        let report = &outcome.report;
        let counts = (report.files, report.symlinks, report.skipped, report.merged);
        if folds {
            heard.sort();
            assert_eq!(
                heard,
                [
                    pair("Late", "late"),
                    pair("early", "Early"),
                    pair("twice", "Twice")
                ]
            );
            // target and early; Late and twice.
            assert_eq!(counts, (2, 2, 1, 3));
            assert_eq!(fixture.read("early"), "file");
        } else {
            assert!(heard.is_empty(), "{heard:?}");
            assert_eq!(counts, (3, 4, 0, 0));
        }
        assert_eq!(fixture.tree().len() as u64, report.files + report.symlinks);
    });
}

/// Past a number of them the folders are no longer listed, and the earlier name
/// may go unsaid, but the counts stay right.
#[test]
fn many_pairs_are_all_counted() {
    let mut tar = Tar::new();
    for i in 0..150 {
        tar = tar
            .file(format!("N{i}"), "first")
            .file(format!("n{i}"), "second");
    }
    let tar = tar.finish();
    on_each_disk(|fixture, folds| {
        let (outcome, heard) = extract(fixture, &tar);
        let report = &outcome.report;
        let files = if folds { 150 } else { 300 };
        assert_eq!(report.files, files);
        assert_eq!(fixture.tree().len() as u64, files);
        assert_eq!(report.merged, 300 - files);
        assert_eq!(heard.len() as u64, 300 - files);
    });
}
