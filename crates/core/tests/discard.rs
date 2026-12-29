//! `discard` deletes files, so these are mostly about what it must leave.
//! Continuing a job with the same journal is here too.

mod common;

use std::fs::{self, FileTimes, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use common::formats::{KINDS, items};
use common::*;
use engine::{
    CancelToken, Destination, Discarded, EntryEvent, JobContext, Journal, KeptReason, Limits,
    Observer, Outcome, Overwrite, Selection,
};
use tinker_archive_testkit::sevenz::{Coding, SevenZ};
use tinker_archive_testkit::zip::Zip;

/// Extracts `path` into `destination` with `journal`.
fn extract(
    path: &Path,
    destination: &Destination,
    journal: &Arc<Journal>,
    change: impl FnOnce(&mut engine::SinkOptions),
) -> Outcome {
    let job = JobContext::new().with_threads(1);
    let mut archive = engine::open(path, &job).unwrap();
    let mut options = engine::SinkOptions::for_archive(archive.as_ref());
    options.journal = Some(journal.clone());
    change(&mut options);
    engine::extract(
        archive.as_mut(),
        destination,
        &Selection::All,
        options,
        &job,
    )
}

/// Into `out/`, which is there already, merging with what is in it.
fn into_out(fixture: &Fixture, path: &Path, overwrite: Overwrite) -> Arc<Journal> {
    fs::create_dir_all(fixture.out()).unwrap();
    let journal = Journal::new();
    let outcome = extract(path, &Destination::Folder(fixture.out()), &journal, |o| {
        o.overwrite = overwrite;
    });
    assert!(outcome.is_success(), "{outcome:?}");
    journal
}

fn discard(journal: &Journal) -> Discarded {
    journal.discard(&CancelToken::new()).unwrap()
}

/// What was kept, by path under `out/` with `/`, and why.
fn kept(fixture: &Fixture, discarded: &Discarded) -> Vec<(String, &'static str)> {
    let out = fs::canonicalize(fixture.out()).unwrap();
    let mut kept: Vec<_> = discarded
        .kept
        .iter()
        .map(|kept| {
            let path = kept.path.to_string_lossy().replace('\\', "/");
            let out = out.to_string_lossy().replace('\\', "/");
            let out = out.trim_start_matches("//?/");
            let path = path.trim_start_matches("//?/");
            let relative = path.strip_prefix(out).unwrap_or(path);
            let reason = match kept.reason {
                KeptReason::Changed => "changed",
                KeptReason::Replaced => "replaced",
                KeptReason::NotEmpty => "not empty",
                KeptReason::Failed(_) => "failed",
                _ => "?",
            };
            (relative.trim_start_matches('/').to_owned(), reason)
        })
        .collect();
    kept.sort();
    kept
}

fn owned(list: &[(&str, &'static str)]) -> Vec<(String, &'static str)> {
    list.iter().map(|&(p, r)| (p.to_owned(), r)).collect()
}

/// Writes other contents of the same length and puts the time back, as a
/// careless editor or a sync client might.
fn edit_keeping_size_and_time(path: &Path) {
    let before = fs::metadata(path).unwrap();
    let data = vec![b'!'; before.len() as usize];
    fs::write(path, data).unwrap();
    let file = OpenOptions::new().write(true).open(path).unwrap();
    file.set_times(FileTimes::new().set_modified(before.modified().unwrap()))
        .unwrap();
}

#[test]
fn everything_the_job_made_goes_and_nothing_else() {
    let packed = items(&["top.txt", "d/new", "d/sub/deeper", "e/f/g", "empty/"]);
    for kind in &KINDS {
        let fixture = Fixture::new();
        fixture.existing("d/mine", "mine");
        fixture.existing("e/mine", "mine");
        fixture.existing("other", "other");
        fs::create_dir(fixture.out().join("vacant")).unwrap();
        let before = fixture.tree();
        let path = fixture.archive(&format!("a{}", kind.extension), &(kind.build)(&packed));
        let journal = into_out(&fixture, &path, Overwrite::Fail);
        assert!(journal.has_created());
        assert_eq!(journal.created(), (4, 3), "{}", kind.name);

        let done = discard(&journal);
        assert!(done.kept.is_empty(), "{:?}", done.kept);
        assert_eq!((done.files, done.folders), (4, 3));
        assert_eq!(fixture.tree(), before, "{}", kind.name);
        assert!(!journal.has_created());
        // And there is nothing left to do.
        let again = discard(&journal);
        assert_eq!((again.files, again.folders), (0, 0));
        fixture.assert_contained();
    }
}

#[test]
fn a_destination_the_job_made_goes_too() {
    let fixture = Fixture::new();
    let path = fixture.archive("a.tar", &Tar::new().file("a/b", "b").finish());
    let journal = Journal::new();
    let destination = Destination::Folder(fixture.out().join("new/deeper"));
    let outcome = extract(&path, &destination, &journal, |_| {});
    assert!(outcome.is_success(), "{outcome:?}");
    let done = discard(&journal);
    assert!(done.kept.is_empty(), "{:?}", done.kept);
    assert!(!fixture.out().exists());
}

#[test]
fn what_the_job_wrote_over_stays() {
    let fixture = Fixture::new();
    fixture.existing("a", "old");
    fixture.existing("d/b", "old");
    let tar = Tar::new()
        .file("a", "new")
        .file("d/b", "new")
        .file("c", "c");
    let path = fixture.archive("a.tar", &tar.finish());
    let journal = into_out(&fixture, &path, Overwrite::Replace);
    let done = discard(&journal);
    assert_eq!(done.files, 1);
    assert_eq!(
        kept(&fixture, &done),
        owned(&[("a", "replaced"), ("d/b", "replaced")])
    );
    assert_eq!(fixture.read("a"), "new");
    assert_eq!(fixture.names(), ["a", "d", "d/b"]);
}

#[test]
fn what_the_job_wrote_twice_is_still_its_own() {
    let fixture = Fixture::new();
    let tar = Tar::new().file("a", "first").file("a", "second");
    let path = fixture.archive("a.tar", &tar.finish());
    let journal = into_out(&fixture, &path, Overwrite::Replace);
    assert_eq!(fixture.read("a"), "second");
    let done = discard(&journal);
    assert!(done.kept.is_empty(), "{:?}", done.kept);
    assert!(fixture.names().is_empty());
}

#[test]
fn a_file_changed_since_stays() {
    let tar = Tar::new()
        .file("edited", "12345")
        .file("sneaky", "12345")
        .file("swapped", "12345")
        .file("d/longer", "12345")
        .file("d/untouched", "12345");
    let fixture = Fixture::new();
    let path = fixture.archive("a.tar", &tar.finish());
    let journal = into_out(&fixture, &path, Overwrite::Fail);

    fs::write(fixture.out().join("edited"), "54321").unwrap();
    edit_keeping_size_and_time(&fixture.out().join("sneaky"));
    // Another file under the name, with the same contents and time.
    let swapped = fixture.out().join("swapped");
    let modified = fs::metadata(&swapped).unwrap().modified().unwrap();
    fs::rename(&swapped, fixture.out().join("aside")).unwrap();
    fs::write(&swapped, "12345").unwrap();
    let file = OpenOptions::new().write(true).open(&swapped).unwrap();
    file.set_times(FileTimes::new().set_modified(modified))
        .unwrap();
    drop(file);
    let mut longer = fs::read(fixture.out().join("d/longer")).unwrap();
    longer.push(b'6');
    fs::write(fixture.out().join("d/longer"), longer).unwrap();

    let done = discard(&journal);
    assert_eq!(done.files, 1);
    assert_eq!(
        kept(&fixture, &done),
        owned(&[
            ("d", "not empty"),
            ("d/longer", "changed"),
            ("edited", "changed"),
            ("sneaky", "changed"),
            ("swapped", "changed"),
        ])
    );
    assert_eq!(
        fixture.names(),
        ["aside", "d", "d/longer", "edited", "sneaky", "swapped"]
    );
    // Still recorded, so asking again keeps them again.
    assert_eq!(discard(&journal).kept.len(), 5);
}

#[test]
fn added_and_renamed_files_stay_with_their_folders() {
    let tar = Tar::new()
        .file("d/a", "a")
        .file("d/e/b", "b")
        .file("c", "c");
    let fixture = Fixture::new();
    let path = fixture.archive("a.tar", &tar.finish());
    let journal = into_out(&fixture, &path, Overwrite::Fail);
    fs::write(fixture.out().join("d/added"), "added").unwrap();
    fs::rename(
        fixture.out().join("d/e/b"),
        fixture.out().join("d/e/renamed"),
    )
    .unwrap();

    let done = discard(&journal);
    assert_eq!((done.files, done.folders), (2, 0));
    assert_eq!(
        kept(&fixture, &done),
        owned(&[("d", "not empty"), ("d/e", "not empty")])
    );
    assert_eq!(fixture.names(), ["d", "d/added", "d/e", "d/e/renamed"]);
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_file_renamed_only_in_case_stays() {
    let fixture = Fixture::new();
    let tar = Tar::new().file("name.txt", "n").file("d/x", "x");
    let path = fixture.archive("a.tar", &tar.finish());
    let journal = into_out(&fixture, &path, Overwrite::Fail);
    fs::rename(
        fixture.out().join("name.txt"),
        fixture.out().join("Name.txt"),
    )
    .unwrap();
    fs::rename(fixture.out().join("d"), fixture.out().join("D")).unwrap();
    let done = discard(&journal);
    // The file in the renamed folder has its own name still, and goes.
    assert_eq!(done.files, 1, "{:?}", done.kept);
    assert_eq!(fixture.names(), ["D", "Name.txt"]);
}

#[test]
fn two_spellings_of_one_name_are_each_accounted_for() {
    let fixture = Fixture::new();
    let tar = Tar::new().file("Same", "first").file("same", "second");
    let path = fixture.archive("a.tar", &tar.finish());
    let journal = into_out(&fixture, &path, Overwrite::Replace);
    let done = discard(&journal);
    assert!(done.kept.is_empty(), "{:?}", done.kept);
    assert!(fixture.names().is_empty());
}

/// Makes `folder` tell upper from lower case, where one folder can be made to.
/// Elsewhere it stays as its disk is.
fn tell_case_apart(folder: &Path) -> bool {
    fs::create_dir_all(folder).unwrap();
    cfg!(windows)
        && std::process::Command::new("fsutil.exe")
            .args(["file", "setCaseSensitiveInfo"])
            .arg(folder)
            .arg("enable")
            .output()
            .is_ok_and(|output| output.status.success())
}

/// Two entries whose names differ in case only, the second a new file, a hard
/// link to the first, or each a symbolic link. On a disk that tells case apart
/// there are two names, and elsewhere one. Continuing the job writes nothing,
/// and discarding it leaves nothing.
#[test]
fn every_name_made_under_two_spellings_is_known() {
    let files = Tar::new().file("Same", "first").file("same", "second");
    let hard = Tar::new().file("Same", "first").hardlink("same", "Same");
    let mut cases = vec![("files", files, 0), ("hard link", hard, 0)];
    if symlinks_work() {
        let soft = Tar::new()
            .file("a", "a")
            .file("b", "b")
            .symlink("Same", "a")
            .symlink("same", "b");
        cases.push(("symbolic links", soft, 2));
    } else {
        skip("symbolic links cannot be made here");
    }
    for (what, tar, others) in cases {
        for apart in [false, true] {
            let fixture = Fixture::new();
            if apart && !tell_case_apart(&fixture.out()) {
                continue;
            }
            let path = fixture.archive("a.tar", &tar.clone().finish());
            let journal = into_out(&fixture, &path, Overwrite::Replace);
            let names = fixture.names();
            let made = names.len() as u64;
            if apart {
                assert_eq!(made, others + 2, "{what}: {names:?}");
            }
            assert_eq!(journal.created(), (made, 0), "{what} {apart}: {names:?}");

            let destination = Destination::Folder(fixture.out());
            let again = extract(&path, &destination, &journal, |o| {
                o.overwrite = Overwrite::Replace;
            });
            assert!(again.is_success(), "{what} {apart}: {again:?}");
            assert_eq!(
                again.report.resumed,
                others + 2,
                "{what} {apart}: {again:?}"
            );
            assert_eq!(journal.created(), (made, 0), "{what} {apart}");

            let done = discard(&journal);
            assert!(done.kept.is_empty(), "{what} {apart}: {:?}", done.kept);
            assert_eq!(done.files, made, "{what} {apart}");
            assert!(fixture.names().is_empty(), "{what} {apart}");
        }
    }
}

/// A folder of the job's that has since become a link to one of the user's,
/// holding files of the same names.
#[test]
fn nothing_is_deleted_through_a_link_that_took_a_folders_place() {
    let tar = Tar::new().file("d/a", "a").file("d/e/b", "b");
    let fixture = Fixture::new();
    let path = fixture.archive("a.tar", &tar.finish());
    let journal = into_out(&fixture, &path, Overwrite::Fail);
    // The very files, moved, so that only the way to them differs.
    let elsewhere = fixture.root().join("elsewhere");
    fs::rename(fixture.out().join("d"), &elsewhere).unwrap();
    link_dir(&elsewhere, &fixture.out().join("d")).unwrap();

    let done = discard(&journal);
    assert_eq!((done.files, done.folders), (0, 0));
    assert_eq!(fs::read(elsewhere.join("a")).unwrap(), b"a");
    assert_eq!(fs::read(elsewhere.join("e/b")).unwrap(), b"b");
    assert!(fs::symlink_metadata(fixture.out().join("d")).is_ok());
}

#[test]
fn a_folder_of_the_users_in_place_of_the_jobs_stays() {
    let tar = Tar::new().dir("d").dir("d/e");
    let fixture = Fixture::new();
    let path = fixture.archive("a.tar", &tar.finish());
    let journal = into_out(&fixture, &path, Overwrite::Fail);
    fs::remove_dir(fixture.out().join("d/e")).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(30));
    // Made after the job's own is gone, under its name.
    fs::write(fixture.out().join("placeholder"), "").unwrap();
    fs::create_dir(fixture.out().join("d/e")).unwrap();
    let done = discard(&journal);
    assert_eq!(done.folders, 0);
    assert!(fixture.out().join("d/e").is_dir());
}

#[test]
fn what_went_into_the_folder_late_is_still_known() {
    for kind in &KINDS {
        for unused in [false, true] {
            let fixture = Fixture::new();
            fixture.existing("mine", "mine");
            let before = fixture.tree();
            let packed = items(&["src/a", "src/b/c", "LICENSE"]);
            let path = fixture.archive(&format!("p{}", kind.extension), &(kind.build)(&packed));
            let journal = Journal::new();
            let (base, folder) = (fixture.out(), "p".into());
            let destination = if unused {
                Destination::Unused {
                    base,
                    folder,
                    always_folder: false,
                }
            } else {
                Destination::Auto { base, folder }
            };
            let outcome = extract(&path, &destination, &journal, |_| {});
            assert!(outcome.is_success(), "{outcome:?}");
            assert!(fixture.out().join("p/src/b/c").is_file());

            let done = discard(&journal);
            assert!(done.kept.is_empty(), "{}: {:?}", kind.name, done.kept);
            assert_eq!(fixture.tree(), before, "{} {unused}", kind.name);
        }
    }
}

#[test]
fn an_item_under_another_name_is_discarded_and_the_one_in_the_way_is_not() {
    for kind in &KINDS {
        for packed in [items(&["a"]), items(&["a/", "a/b"])] {
            let fixture = Fixture::new();
            fixture.existing(if packed.len() == 1 { "a" } else { "a/b" }, "mine");
            let before = fixture.tree();
            let path = fixture.archive(&format!("p{}", kind.extension), &(kind.build)(&packed));
            let journal = Journal::new();
            let destination = Destination::Unused {
                base: fixture.out(),
                folder: "p".into(),
                always_folder: false,
            };
            let outcome = extract(&path, &destination, &journal, |_| {});
            assert!(outcome.is_success(), "{outcome:?}");
            assert_ne!(fixture.tree(), before);
            let done = discard(&journal);
            assert!(done.kept.is_empty(), "{:?}", done.kept);
            assert_eq!(fixture.tree(), before, "{}", kind.name);
        }
    }
}

#[test]
fn links_go_and_what_they_point_at_stays() {
    let symlinks = symlinks_work();
    let mut tar = Tar::new().file("a", "a").hardlink("h", "a");
    if symlinks {
        tar = tar.symlink("s", "a").symlink("out", "kept");
    } else {
        skip("symbolic links cannot be made here; hard links only");
    }
    let fixture = Fixture::new();
    fixture.existing("kept", "kept");
    let path = fixture.archive("l.tar", &tar.finish());
    let journal = into_out(&fixture, &path, Overwrite::Fail);
    let done = discard(&journal);
    assert!(done.kept.is_empty(), "{:?}", done.kept);
    assert_eq!(done.files, if symlinks { 4 } else { 2 });
    assert_eq!(fixture.names(), ["kept"]);
}

#[test]
fn a_link_pointed_elsewhere_stays() {
    if !symlinks_work() {
        skip("symbolic links cannot be made here");
        return;
    }
    let fixture = Fixture::new();
    let tar = Tar::new().file("a", "a").file("b", "b").symlink("s", "a");
    let path = fixture.archive("l.tar", &tar.finish());
    let journal = into_out(&fixture, &path, Overwrite::Fail);
    let link = fixture.out().join("s");
    fs::remove_file(&link).unwrap();
    make_file_link("b", &link);
    let done = discard(&journal);
    assert_eq!(kept(&fixture, &done), owned(&[("s", "changed")]));
    assert_eq!(fixture.names(), ["s"]);
}

fn make_file_link(target: &str, at: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, at).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(target, at).unwrap();
}

#[cfg(unix)]
#[test]
fn what_the_archive_made_unwritable_can_still_be_discarded() {
    use common::tar::{DIRECTORY, FILE};
    let tar = Tar::new()
        .member(Member::new(DIRECTORY, "ro").mode(0o555))
        .member(Member::new(FILE, "ro/none").data("x").mode(0o000))
        .member(Member::new(FILE, "ro/read").data("y").mode(0o444));
    let fixture = Fixture::new();
    let path = fixture.archive("a.tar", &tar.finish());
    let journal = into_out(&fixture, &path, Overwrite::Fail);
    let done = discard(&journal);
    assert!(done.kept.is_empty(), "{:?}", done.kept);
    assert!(fixture.names().is_empty());
}

#[cfg(windows)]
#[test]
fn read_only_and_hidden_files_are_discarded_but_not_ones_in_use() {
    use std::os::windows::fs::OpenOptionsExt;

    let fixture = Fixture::new();
    let with = |attributes| move |e: &mut engine::Entry| e.dos_attributes = Some(attributes);
    let mut fake = common::fake::Fake::new()
        .entry("r", engine::EntryKind::File, "r", with(1))
        .entry("h", engine::EntryKind::File, "h", with(2))
        .entry("both", engine::EntryKind::File, "b", with(3))
        .file("open", "o");
    let journal = Journal::new();
    let job = JobContext::new();
    let options = engine::SinkOptions {
        journal: Some(journal.clone()),
        ..Default::default()
    };
    fs::create_dir(fixture.out()).unwrap();
    let destination = Destination::Folder(fixture.out());
    let outcome = engine::extract(&mut fake, &destination, &Selection::All, options, &job);
    assert!(outcome.is_success(), "{outcome:?}");

    // Open for writing by someone else.
    let held = OpenOptions::new()
        .write(true)
        .share_mode(7)
        .open(fixture.out().join("open"))
        .unwrap();
    let done = discard(&journal);
    assert_eq!(done.files, 3);
    assert_eq!(kept(&fixture, &done), owned(&[("open", "failed")]));
    drop(held);
    assert_eq!(discard(&journal).files, 1);
    assert!(fixture.names().is_empty());
}

/// Cancels the job once `after` files are done.
struct CancelAfter {
    after: Mutex<u32>,
    cancel: CancelToken,
}

impl Observer for CancelAfter {
    fn entry(&self, _: &EntryEvent<'_>) {
        let mut after = self.after.lock().unwrap();
        *after = after.saturating_sub(1);
        if *after == 0 {
            self.cancel.cancel();
        }
    }

    fn wants_all(&self) -> bool {
        true
    }
}

/// Extracts, cancelling after `after` entries.
fn extract_partly(
    path: &Path,
    destination: &Destination,
    journal: &Arc<Journal>,
    after: u32,
) -> Outcome {
    let cancel = CancelToken::new();
    let job = JobContext::new()
        .with_threads(1)
        .with_cancel(cancel.clone());
    let mut archive = engine::open(path, &job).unwrap();
    let mut options = engine::SinkOptions::for_archive(archive.as_ref());
    options.journal = Some(journal.clone());
    options.observer = Some(Arc::new(CancelAfter {
        after: Mutex::new(after),
        cancel,
    }));
    engine::extract(
        archive.as_mut(),
        destination,
        &Selection::All,
        options,
        &job,
    )
}

/// What tells whether a file has been written again.
fn written_at(path: &Path) -> (std::time::SystemTime, u64) {
    let metadata = fs::metadata(path).unwrap();
    let created = metadata.created().unwrap_or(metadata.modified().unwrap());
    #[cfg(unix)]
    let id = std::os::unix::fs::MetadataExt::ino(&metadata);
    #[cfg(not(unix))]
    let id = 0;
    (created, id)
}

#[test]
fn a_cancelled_job_is_continued_without_writing_twice() {
    let packed = items(&["d/a", "d/b", "d/c", "d/e/f", "d/g"]);
    for kind in &KINDS {
        for unused in [false, true] {
            let fixture = Fixture::new();
            // In the way of an unused destination.
            if unused {
                fixture.existing("d/mine", "mine");
            }
            let before = fixture.tree();
            let path = fixture.archive(&format!("p{}", kind.extension), &(kind.build)(&packed));
            let destination = if unused {
                Destination::Unused {
                    base: fixture.out(),
                    folder: "p".into(),
                    always_folder: false,
                }
            } else {
                Destination::Folder(fixture.out())
            };
            let journal = Journal::new();
            let first = extract_partly(&path, &destination, &journal, 2);
            assert!(first.error.is_some(), "{first:?}");
            let top = if unused { "d (1)" } else { "d" };
            let done_first = written_at(&fixture.out().join(top).join("a"));

            // The destination given the second time does not matter.
            let elsewhere = Destination::Folder(fixture.root().join("in/elsewhere"));
            let second = extract(&path, &elsewhere, &journal, |_| {});
            assert!(second.is_success(), "{} {unused}: {second:?}", kind.name);
            assert_eq!(second.report.files, 5);
            assert!(second.report.resumed >= 1 && second.report.resumed < 5);
            assert_eq!(written_at(&fixture.out().join(top).join("a")), done_first);
            for name in ["a", "b", "c", "e/f", "g"] {
                assert_eq!(fixture.read(&format!("{top}/{name}")), format!("d/{name}"));
            }
            assert!(!fixture.out().join("d (2)").exists());
            assert!(!fixture.root().join("in/elsewhere").exists());
            assert_eq!(second.report.renamed, 0);

            // A third run has nothing to write.
            let third = extract(&path, &destination, &journal, |_| {});
            assert_eq!(third.report.resumed, 5, "{third:?}");

            let done = discard(&journal);
            assert!(done.kept.is_empty(), "{:?}", done.kept);
            assert_eq!(fixture.tree(), before, "{} {unused}", kind.name);
        }
    }
}

#[test]
fn a_job_stopped_before_the_late_move_is_continued() {
    for kind in &KINDS {
        for unused in [false, true] {
            let fixture = Fixture::new();
            let packed = items(&["src/a", "src/b", "src/c", "LICENSE", "README"]);
            let path = fixture.archive(&format!("p{}", kind.extension), &(kind.build)(&packed));
            let (base, folder) = (fixture.out(), "p".into());
            let destination = if unused {
                Destination::Unused {
                    base,
                    folder,
                    always_folder: false,
                }
            } else {
                Destination::Auto { base, folder }
            };
            for after in [1, 4] {
                let journal = Journal::new();
                extract_partly(&path, &destination, &journal, after);
                let second = extract(&path, &destination, &journal, |_| {});
                assert!(second.is_success(), "{} {after}: {second:?}", kind.name);
                assert_eq!(second.report.files, 5);
                assert_eq!(
                    fixture.names(),
                    [
                        "p",
                        "p/LICENSE",
                        "p/README",
                        "p/src",
                        "p/src/a",
                        "p/src/b",
                        "p/src/c"
                    ],
                    "{} {unused} {after}",
                    kind.name
                );
                let done = discard(&journal);
                assert!(done.kept.is_empty(), "{:?}", done.kept);
                assert!(fixture.names().is_empty());
            }
        }
    }
}

#[test]
fn a_finished_file_the_user_then_changed_is_not_overwritten() {
    let fixture = Fixture::new();
    let tar = Tar::new().file("a", "a").file("b", "b");
    let path = fixture.archive("p.tar", &tar.finish());
    fs::create_dir(fixture.out()).unwrap();
    let destination = Destination::Folder(fixture.out());
    let journal = Journal::new();
    assert!(extract(&path, &destination, &journal, |_| {}).is_success());
    fs::write(fixture.out().join("a"), "edited").unwrap();

    let again = extract(&path, &destination, &journal, |_| {});
    assert_eq!(failures(&again).len(), 1, "{again:?}");
    assert_eq!(again.report.resumed, 1);
    assert_eq!(fixture.read("a"), "edited");
    let done = discard(&journal);
    assert_eq!(kept(&fixture, &done), owned(&[("a", "changed")]));
}

#[test]
fn a_job_stopped_by_a_limit_goes_on_when_it_is_lifted() {
    let fixture = Fixture::new();
    let tar = Tar::new().file("a", [0; 600]).file("b", [0; 600]);
    let path = fixture.archive("p.tar", &tar.finish());
    let destination = Destination::Folder(fixture.out());
    let journal = Journal::new();
    let limits = Limits {
        max_total_bytes: Some(1000),
        ..Limits::default()
    };
    let first = extract(&path, &destination, &journal, |o| o.limits = limits);
    let Some(engine::Error::LimitExceeded(hit)) = first.error else {
        panic!("{first:?}");
    };
    let second = extract(&path, &destination, &journal, |o| {
        o.limits = limits.lifted(&hit);
    });
    assert!(second.is_success(), "{second:?}");
    assert_eq!((second.report.files, second.report.resumed), (2, 1));
}

#[test]
fn another_archive_in_the_same_journal_is_written_in_full() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.out()).unwrap();
    let first = fixture.archive("first.tar", &Tar::new().file("a", "1").finish());
    let second = fixture.archive("second.tar", &Tar::new().file("a", "2").finish());
    let destination = Destination::Folder(fixture.out());
    let journal = Journal::new();
    assert!(extract(&first, &destination, &journal, |_| {}).is_success());
    let outcome = extract(&second, &destination, &journal, |o| {
        o.overwrite = Overwrite::Replace;
    });
    assert_eq!(outcome.report.resumed, 0, "{outcome:?}");
    assert_eq!(fixture.read("a"), "2");
    // Both wrote it, and nothing was there before.
    assert_eq!(discard(&journal).files, 1);
    assert!(fixture.names().is_empty());
}

#[test]
fn an_archive_replaced_between_runs_is_written_in_full() {
    let packed = |data: &str| Tar::new().file("d/a", data).file("d/b", data).finish();
    // Written again in place, and another file of the same size and time put
    // there.
    for renamed_over in [false, true] {
        let fixture = Fixture::new();
        fs::create_dir(fixture.out()).unwrap();
        let path = fixture.archive("p.tar", &packed("1"));
        let destination = Destination::Unused {
            base: fixture.out(),
            folder: "p".into(),
            always_folder: false,
        };
        let journal = Journal::new();
        assert!(extract(&path, &destination, &journal, |_| {}).is_success());

        let before = fs::metadata(&path).unwrap().modified().unwrap();
        let time = if renamed_over {
            let other = fixture.archive("other.tar", &packed("2"));
            fs::rename(other, &path).unwrap();
            before
        } else {
            fs::write(&path, packed("2")).unwrap();
            before + std::time::Duration::from_secs(10)
        };
        let file = OpenOptions::new().write(true).open(&path).unwrap();
        file.set_times(FileTimes::new().set_modified(time)).unwrap();
        drop(file);

        let second = extract(&path, &destination, &journal, |_| {});
        assert!(second.is_success(), "{renamed_over}: {second:?}");
        assert_eq!(second.report.resumed, 0, "{renamed_over}: {second:?}");
        assert_eq!(fixture.read("d/a"), "1");
        assert_eq!(fixture.read("d (1)/a"), "2");
        assert_eq!(fixture.read("d (1)/b"), "2");
        // What both runs made is still the job's.
        assert_eq!(journal.created(), (4, 2));
        assert_eq!(discard(&journal).files, 4);
    }
}

/// Tries to discard while the job is writing.
struct Early(Arc<Journal>, AtomicBool);

impl Observer for Early {
    fn entry(&self, _: &EntryEvent<'_>) {
        if self.0.discard(&CancelToken::new()).is_none() {
            self.1.store(true, Ordering::Relaxed);
        }
    }

    fn wants_all(&self) -> bool {
        true
    }
}

#[test]
fn nothing_is_discarded_while_a_job_is_writing() {
    let fixture = Fixture::new();
    let path = fixture.archive("p.tar", &Tar::new().file("a", "a").finish());
    let journal = Journal::new();
    let early = Arc::new(Early(journal.clone(), AtomicBool::new(false)));
    let destination = Destination::Folder(fixture.out());
    let observer = early.clone();
    let outcome = extract(&path, &destination, &journal, |o| {
        o.observer = Some(observer);
    });
    assert!(outcome.is_success());
    assert!(early.1.load(Ordering::Relaxed));
    assert_eq!(fixture.read("a"), "a");
}

#[test]
fn discarding_can_be_cancelled_and_taken_up_again() {
    let fixture = Fixture::new();
    let path = fixture.archive("p.tar", &Tar::new().file("a", "a").finish());
    let journal = into_out(&fixture, &path, Overwrite::Fail);
    let cancelled = CancelToken::new();
    cancelled.cancel();
    let done = journal.discard(&cancelled).unwrap();
    assert!(done.cancelled);
    assert_eq!(done.files, 0);
    assert!(journal.has_created());
    assert_eq!(discard(&journal).files, 1);
}

/// Only what is written is recorded.
#[test]
fn a_test_run_records_nothing() {
    let fixture = Fixture::new();
    let path = fixture.archive("p.tar", &Tar::new().file("a", "a").finish());
    let journal = Journal::new();
    let job = JobContext::new();
    let mut archive = engine::open(&path, &job).unwrap();
    let mut options = engine::SinkOptions::for_archive(archive.as_ref());
    options.journal = Some(journal.clone());
    let outcome = engine::test(archive.as_mut(), &Selection::All, options, &job);
    assert!(outcome.is_success());
    assert!(!journal.has_created());
}

/// Archives of the same many files, whole and in parts, and the one to open.
fn many_files(fixture: &Fixture, files: &[(String, Vec<u8>)]) -> Vec<(&'static str, PathBuf)> {
    let zip = files
        .iter()
        .fold(Zip::new(), |zip, (name, data)| zip.deflated(name, data));
    let sevenz = files.iter().fold(SevenZ::new(), |packed, (name, data)| {
        packed.file(&[Coding::Lzma2], name, data)
    });
    let tar = files
        .iter()
        .fold(Tar::new(), |tar, (name, data)| tar.file(name, data));
    let (whole, sevenz) = (zip.finish(), sevenz.build());
    let split = |name: &str, bytes: &[u8]| {
        let parts = bytes.chunks(bytes.len() / 5 + 1).enumerate();
        let paths: Vec<PathBuf> = parts
            .map(|(i, part)| fixture.archive(&format!("{name}.{:03}", i + 1), part))
            .collect();
        assert!(paths.len() > 3);
        paths[0].clone()
    };
    let spanned = {
        let mut parts = zip.spanned(whole.len() as u64 / 5);
        assert!(parts.len() > 3);
        let last = parts.pop().unwrap();
        for (i, part) in parts.iter().enumerate() {
            fixture.archive(&format!("s.z{:02}", i + 1), part);
        }
        fixture.archive("s.zip", &last)
    };
    vec![
        ("zip", fixture.archive("w.zip", &whole)),
        ("zip in numbered parts", split("n.zip", &whole)),
        ("spanned zip", spanned),
        ("7z", fixture.archive("w.7z", &sevenz)),
        ("7z in parts", split("n.7z", &sevenz)),
        ("tar.gz", fixture.archive("w.tar.gz", &tar.gz())),
    ]
}

/// The same as above with several threads writing at once, and with archives in
/// parts.
#[test]
fn a_job_on_several_threads_is_continued_and_discarded() {
    const FILES: usize = 120;
    let files: Vec<(String, Vec<u8>)> = (0..FILES)
        .map(|i| {
            let data = (0..2000 + i * 17)
                .map(|at| ((at * (i + 3)) ^ (at >> 7)) as u8)
                .collect();
            (format!("d/{}/{i}", i % 5), data)
        })
        .collect();
    let job = |cancel: &CancelToken| {
        JobContext::new()
            .with_threads(8)
            .with_cancel(cancel.clone())
    };
    let run = |path: &Path,
               destination: &Destination,
               journal: &Arc<Journal>,
               stop_after: Option<u32>| {
        let cancel = CancelToken::new();
        let job = job(&cancel);
        let mut archive = engine::open(path, &job).unwrap();
        let mut options = engine::SinkOptions::for_archive(archive.as_ref());
        options.journal = Some(journal.clone());
        options.observer = stop_after.map(|after| {
            Arc::new(CancelAfter {
                after: Mutex::new(after),
                cancel,
            }) as Arc<dyn Observer>
        });
        engine::extract(
            archive.as_mut(),
            destination,
            &Selection::All,
            options,
            &job,
        )
    };
    let sources = Fixture::new();
    for (name, path) in many_files(&sources, &files) {
        for resume in [true, false] {
            let fixture = Fixture::new();
            // In the way, so the job's folder is `d (1)`.
            fixture.existing("d/mine", "mine");
            let before = fixture.tree();
            let destination = Destination::Unused {
                base: fixture.out(),
                folder: "p".into(),
                always_folder: false,
            };
            let journal = Journal::new();
            let first = run(&path, &destination, &journal, Some(40));
            assert!(first.error.is_some(), "{name}: {first:?}");
            assert!(first.report.files < FILES as u64, "{name}: {first:?}");

            if resume {
                let second = run(&path, &destination, &journal, None);
                assert!(second.is_success(), "{name}: {second:?}");
                assert_eq!(second.report.files, FILES as u64, "{name}");
                assert!(second.report.resumed >= 1, "{name}: {second:?}");
                assert_eq!(second.report.renamed, 0, "{name}: {second:?}");
                for (file, data) in &files {
                    let file = file.replacen('d', "d (1)", 1);
                    let found = fs::read(fixture.out().join(&file)).unwrap();
                    assert!(found == *data, "{name}: {file} differs");
                }
                assert_eq!(fs::read_dir(fixture.out()).unwrap().count(), 2, "{name}");
            }

            let done = discard(&journal);
            assert!(done.kept.is_empty(), "{name} {resume}: {:?}", done.kept);
            assert_eq!(fixture.tree(), before, "{name} {resume}");
        }
    }
}
