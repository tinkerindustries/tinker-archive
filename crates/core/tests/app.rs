//! What the engine does for an application (section 20 of the GUI design), run
//! through every format in `common::formats::KINDS`.

mod common;

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::io::Cursor;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use common::formats::{Item, KINDS, Kind, items};
use common::*;
use engine::{
    Archive, Destination, Entry, EntryPath, ErrorKind, JobContext, Limit, Limits, Outcome,
    Selection, SinkOptions, TopItems,
};

fn open(path: &Path, job: &JobContext) -> Box<dyn Archive> {
    engine::open(path, job).unwrap()
}

fn built(fixture: &Fixture, kind: &Kind, name: &str, items: &[Item]) -> PathBuf {
    fixture.archive(&format!("{name}{}", kind.extension), &(kind.build)(items))
}

fn listing(archive: &mut dyn Archive, job: &JobContext) -> (Vec<Entry>, engine::Result<()>) {
    let mut entries = Vec::new();
    let limits = Limits::default();
    let result = engine::list(archive, job, &limits, &mut |entry| {
        entries.push(entry.clone());
        ControlFlow::Continue(())
    });
    (entries, result)
}

fn extract(
    archive: &mut dyn Archive,
    destination: &Destination,
    selection: &Selection,
    change: impl FnOnce(&mut SinkOptions),
) -> Outcome {
    let mut options = SinkOptions::for_archive(archive);
    change(&mut options);
    engine::extract(archive, destination, selection, options, &JobContext::new())
}

fn unused(fixture: &Fixture, folder: &str, always_folder: bool) -> Destination {
    Destination::Unused {
        base: fixture.out(),
        folder: folder.into(),
        always_folder,
    }
}

/// Bytes that do not compress, so that cutting an archive short cuts entries.
fn noise(seed: u64, length: usize) -> Vec<u8> {
    let mut random = Random(seed | 1);
    (0..length).map(|_| random.below(256) as u8).collect()
}

#[test]
fn a_listing_that_fails_part_way_keeps_what_was_read() {
    let many: Vec<Item> = (0..50)
        .map(|n| (format!("f{n}"), Some(noise(n, 3000))))
        .collect();
    // The others have their index at the end: cut short, they do not open.
    for kind in KINDS.iter().filter(|kind| kind.forward_only) {
        let fixture = Fixture::new();
        let mut bytes = (kind.build)(&many);
        bytes.truncate(bytes.len() / 2);
        let path = fixture.archive(&format!("cut{}", kind.extension), &bytes);
        let job = JobContext::new();
        let (entries, result) = listing(open(&path, &job).as_mut(), &job);
        assert!(result.is_err(), "{}", kind.name);
        assert!(entries.len() > 5 && entries.len() < 50, "{}", kind.name);
        assert_eq!(entries[0].path.as_str(), "f0");
    }
}

#[test]
fn a_listing_can_be_stopped_and_the_same_archive_extracted() {
    let many: Vec<Item> = (0..200)
        .map(|n| (format!("d/f{n}"), Some(noise(n, 1000))))
        .collect();
    for kind in &KINDS {
        let fixture = Fixture::new();
        let path = built(&fixture, kind, "many", &many);
        let listing_job = JobContext::new();
        let mut archive = open(&path, &listing_job);
        let cancel = listing_job.cancel_token().clone();
        let mut seen = 0;
        let stopped = engine::list(
            archive.as_mut(),
            &listing_job,
            &Limits::default(),
            &mut |_| {
                seen += 1;
                if seen == 10 {
                    cancel.cancel();
                }
                ControlFlow::Continue(())
            },
        );
        // A small index may be read before the cancellation is seen.
        if let Err(e) = stopped {
            assert_eq!(e.kind(), ErrorKind::Cancelled, "{}", kind.name);
        }

        let job = listing_job.again();
        let options = SinkOptions::for_archive(archive.as_ref());
        let destination = Destination::Folder(fixture.out());
        let outcome = engine::extract(
            archive.as_mut(),
            &destination,
            &Selection::All,
            options,
            &job,
        );
        assert!(outcome.is_success(), "{}: {outcome:?}", kind.name);
        assert_eq!(outcome.report.files, 200, "{}", kind.name);
    }
}

#[test]
fn entries_are_selected_by_index_a_hundred_thousand_at_once() {
    let many: Vec<Item> = (0..100_002)
        .map(|n| (format!("f{n}"), Some(Vec::new())))
        .collect();
    let wanted: BTreeSet<u64> = (1..100_001).collect();
    for kind in &KINDS {
        let fixture = Fixture::new();
        let path = built(&fixture, kind, "many", &many);
        let job = JobContext::new();
        let mut archive = open(&path, &job);
        let options = SinkOptions::for_archive(archive.as_ref());
        let selection = Selection::Indices(wanted.clone());
        let outcome = engine::test(archive.as_mut(), &selection, options, &job);
        assert!(outcome.is_success(), "{}: {outcome:?}", kind.name);
        assert_eq!(outcome.report.files, 100_000, "{}", kind.name);
    }
}

#[test]
fn paths_are_taken_relative_to_a_folder_in_the_archive() {
    let packed = items(&[
        "top/a/b/",
        "top/a/b/one",
        "top/a/b/c/two",
        "top/a/bee",
        "top/other",
        "elsewhere/a/b/three",
    ]);
    for kind in &KINDS {
        let fixture = Fixture::new();
        let path = built(&fixture, kind, "nested", &packed);
        let job = JobContext::new();
        let outcome = fixture.run_with(&path, &job, |o| {
            o.relative_to = Some(EntryPath::from("top/a/b"));
        });
        assert!(outcome.is_success(), "{}: {outcome:?}", kind.name);
        assert_eq!(fixture.names(), ["c", "c/two", "one"], "{}", kind.name);
        assert_eq!(outcome.report.left_out, 3, "{}", kind.name);
        // What is outside is no part of what is to come.
        let progress = job.progress().snapshot();
        let total = progress.output_total;
        assert!(
            total == 0 || total == progress.output_done,
            "{}: {progress:?}",
            kind.name
        );

        // And the layout is that of what is taken.
        let fixture = Fixture::new();
        let path = built(&fixture, kind, "nested", &packed);
        let outcome = extract(
            open(&path, &JobContext::new()).as_mut(),
            &unused(&fixture, "nested", false),
            &Selection::All,
            |o| o.relative_to = Some(EntryPath::from("top/a")),
        );
        assert!(outcome.is_success(), "{}: {outcome:?}", kind.name);
        assert_eq!(
            fixture.names(),
            [
                "nested",
                "nested/b",
                "nested/b/c",
                "nested/b/c/two",
                "nested/b/one",
                "nested/bee"
            ],
            "{}",
            kind.name
        );
    }
}

#[test]
fn a_single_item_takes_the_next_free_name() {
    for kind in &KINDS {
        for (packed, taken, expected) in [
            (
                items(&["report.pdf"]),
                "report.pdf",
                vec!["report (1).pdf", "report.pdf"],
            ),
            (
                items(&["v1.2/", "v1.2/a"]),
                "v1.2/old",
                vec!["v1.2", "v1.2 (1)", "v1.2 (1)/a", "v1.2/old"],
            ),
        ] {
            let fixture = Fixture::new();
            fixture.existing(taken, "old");
            let path = built(&fixture, kind, "one", &packed);
            let outcome = extract(
                open(&path, &JobContext::new()).as_mut(),
                &unused(&fixture, "one", false),
                &Selection::All,
                |_| {},
            );
            assert!(outcome.is_success(), "{}: {outcome:?}", kind.name);
            assert_eq!(fixture.names(), expected, "{}", kind.name);
            assert_eq!(fixture.read(taken), "old");
            let top = outcome.report.top_level.unwrap();
            assert!(top.name.to_string_lossy().contains("(1)"));
            assert_eq!(outcome.report.destination, Some(fixture.out()));
            assert_eq!(outcome.report.renamed, 0);
        }
    }
}

/// The folder chosen late, after the first item has already been written under
/// another name.
#[test]
fn a_second_item_moves_the_first_into_a_free_folder_under_its_own_name() {
    for kind in &KINDS {
        let fixture = Fixture::new();
        fixture.existing("src/mine", "mine");
        fixture.existing("pack", "a file");
        let path = built(&fixture, kind, "pack", &items(&["src/a", "src/b", "notes"]));
        let outcome = extract(
            open(&path, &JobContext::new()).as_mut(),
            &unused(&fixture, "pack", false),
            &Selection::All,
            |_| {},
        );
        assert!(outcome.is_success(), "{}: {outcome:?}", kind.name);
        assert_eq!(
            fixture.names(),
            [
                "pack",
                "pack (1)",
                "pack (1)/notes",
                "pack (1)/src",
                "pack (1)/src/a",
                "pack (1)/src/b",
                "src",
                "src/mine"
            ],
            "{}",
            kind.name
        );
        assert_eq!(
            outcome.report.destination,
            Some(fixture.out().join("pack (1)"))
        );
        assert_eq!(outcome.report.top_level, None);
    }
}

#[test]
fn everything_goes_in_one_folder_when_asked_and_not_in_two() {
    for kind in &KINDS {
        for (packed, expected) in [
            (items(&["a"]), vec!["pack", "pack/a"]),
            (items(&["pack/", "pack/a"]), vec!["pack", "pack/a"]),
            (items(&["a", "b"]), vec!["pack", "pack/a", "pack/b"]),
        ] {
            let fixture = Fixture::new();
            let path = built(&fixture, kind, "pack", &packed);
            let outcome = extract(
                open(&path, &JobContext::new()).as_mut(),
                &unused(&fixture, "pack", true),
                &Selection::All,
                |_| {},
            );
            assert!(outcome.is_success(), "{}: {outcome:?}", kind.name);
            assert_eq!(fixture.names(), expected, "{}", kind.name);
        }
    }
}

#[test]
fn a_stream_goes_into_a_free_folder() {
    let fixture = Fixture::new();
    fixture.existing("pack/old", "old");
    let bytes = Tar::new().file("a", "a").gz();
    let job = JobContext::new();
    let mut archive = engine::open_stream(Box::new(Cursor::new(bytes)), &job).unwrap();
    let outcome = extract(
        archive.as_mut(),
        &unused(&fixture, "pack", false),
        &Selection::All,
        |_| {},
    );
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(
        fixture.names(),
        ["pack", "pack (1)", "pack (1)/a", "pack/old"]
    );
}

#[test]
fn links_in_a_renamed_item_stay_inside_it() {
    if !symlinks_work() {
        skip("symbolic links cannot be made here");
        return;
    }
    let fixture = Fixture::new();
    fixture.existing("top/secret", "secret");
    let tar = Tar::new()
        .file("top/a", "a")
        .symlink("top/good", "a")
        .symlink("top/sub/up", "../a")
        .symlink("top/out", "../top/secret");
    let path = fixture.archive("top.tar", &tar.finish());
    let outcome = extract(
        open(&path, &JobContext::new()).as_mut(),
        &unused(&fixture, "top", false),
        &Selection::All,
        |_| {},
    );
    assert_eq!(failures(&outcome), [("top/out", ErrorKind::UnsafeLink)]);
    assert_eq!(fixture.read("top (1)/good"), "a");
    assert_eq!(fixture.read("top (1)/sub/up"), "a");
    assert!(fs::symlink_metadata(fixture.out().join("top (1)/out")).is_err());
}

/// Small and even enough for generating layouts, and the same every run.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % limit
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len() as u64) as usize]
    }
}

/// Whether one path needs a folder where another has a file.
fn contradictory(paths: &[&str]) -> bool {
    let folded: Vec<String> = paths.iter().map(|p| p.to_lowercase()).collect();
    folded
        .iter()
        .filter(|path| !path.ends_with('/'))
        .any(|file| {
            folded.iter().any(|other| {
                other
                    .strip_prefix(file.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
            })
        })
}

/// The preview a front end shows and what the sink then does, over many
/// archives and many states of the folder they go into.
#[test]
fn the_preview_and_the_sink_agree() {
    const ENTRIES: [&str; 12] = [
        "pack", "pack/", "pack/f", "a", "A", "a/x", "a/y/z", "a/", "b.txt", "v1.2/f", ".env", "./",
    ];
    const THERE: [&str; 10] = [
        "pack",
        "pack/",
        "pack (1)",
        "a",
        "a/",
        "a (1)",
        "b.txt",
        "b (1).txt",
        "v1.2/",
        ".env",
    ];
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    let mut cases = 0;
    while cases < 250 {
        let mut paths: Vec<&str> = Vec::new();
        for _ in 0..random.below(4) + 1 {
            paths.push(random.pick(&ENTRIES));
        }
        if contradictory(&paths) {
            continue;
        }
        let there: Vec<&str> = (0..random.below(5)).map(|_| random.pick(&THERE)).collect();
        let always_folder = random.below(3) == 0;
        cases += 1;

        for kind in &KINDS {
            let fixture = Fixture::new();
            fs::create_dir_all(fixture.out()).unwrap();
            for name in &there {
                let path = fixture.out().join(name.trim_end_matches('/'));
                // Whichever came first stays.
                if name.ends_with('/') {
                    let _ = fs::create_dir(path);
                } else if !path.exists() {
                    fs::write(path, "old").unwrap();
                }
            }
            let before = fixture.tree();
            let packed: Vec<Item> = items(&paths);
            let path = built(&fixture, kind, "pack", &packed);
            let case = format!(
                "{} {paths:?} into {there:?}, always {always_folder}",
                kind.name
            );

            let job = JobContext::new();
            let mut archive = open(&path, &job);
            let options = SinkOptions::for_archive(archive.as_ref());
            let (entries, result) = listing(archive.as_mut(), &job);
            result.unwrap();
            let mut top = TopItems::new();
            for entry in &entries {
                top.add(&options, entry);
            }
            let preview = top.placement(&fixture.out(), OsStr::new("pack"), always_folder, true);

            let destination = unused(&fixture, "pack", always_folder);
            let outcome = extract(archive.as_mut(), &destination, &Selection::All, |_| {});
            let after = fixture.tree();
            // Nothing that was there has changed.
            for (name, node) in &before {
                assert_eq!(after.get(name), Some(node), "{case}: {name}");
            }
            let new: BTreeSet<&str> = after
                .keys()
                .filter(|name| !before.contains_key(*name))
                .map(|name| name.split('/').next().unwrap())
                .collect();

            let Some(preview) = preview else {
                assert!(new.is_empty(), "{case}: {new:?}");
                continue;
            };
            let name = preview.name.to_str().unwrap();
            // Two entries of one name leave one of them failed, and no more.
            assert!(
                outcome.error.is_none(),
                "{case}: {:?} {outcome:?}",
                outcome.error
            );
            assert_eq!(new, BTreeSet::from([name]), "{case}");
            assert_eq!(
                fixture.out().join(name).is_dir(),
                preview.is_directory,
                "{case}"
            );
            let destination = outcome.report.destination.clone().unwrap();
            if preview.in_folder {
                assert_eq!(destination, fixture.out().join(name), "{case}");
            } else {
                assert_eq!(destination, fixture.out(), "{case}");
                let top = outcome.report.top_level.as_ref().unwrap();
                assert_eq!(top.name, preview.name, "{case}");
            }
        }
    }
}

#[test]
fn a_preview_of_an_incomplete_listing_names_the_folder() {
    let base = tempfile::tempdir().unwrap();
    fs::create_dir(base.path().join("pack")).unwrap();
    let mut top = TopItems::new();
    let preview = top
        .placement(base.path(), OsStr::new("pack"), false, false)
        .unwrap();
    assert_eq!(preview.name, "pack (1)");
    assert_eq!(preview.taken.as_deref(), Some(OsStr::new("pack")));
    assert!(preview.in_folder);
    assert_eq!(
        top.placement(base.path(), OsStr::new("pack"), false, true),
        None
    );

    let entry = Entry::new(0, EntryPath::from("only"), engine::EntryKind::File);
    top.add(&SinkOptions::default(), &entry);
    let preview = top
        .placement(base.path(), OsStr::new("pack"), false, true)
        .unwrap();
    assert_eq!((preview.name.to_str(), preview.taken), (Some("only"), None));
    assert!(!preview.in_folder && !preview.is_directory);
}

#[test]
fn what_is_in_the_way_is_counted_without_touching_it() {
    let packed = items(&["a", "d/b", "d/c", "d/new", "file/x", "folder", "e/", "a"]);
    for kind in &KINDS {
        let fixture = Fixture::new();
        fixture.existing("a", "old");
        fixture.existing("d/b", "old");
        fixture.existing("d/c", "old");
        fixture.existing("file", "old");
        fixture.existing("folder/y", "old");
        let before = fixture.tree();
        let path = built(&fixture, kind, "clash", &packed);
        let job = JobContext::new();
        let mut archive = open(&path, &job);
        let (entries, result) = listing(archive.as_mut(), &job);
        result.unwrap();
        let options = SinkOptions::for_archive(archive.as_ref());

        let clashes = engine::clashes(&fixture.out(), &entries, &options);
        assert_eq!((clashes.existing, clashes.blocked), (3, 2), "{}", kind.name);
        assert_eq!(clashes.first, Some(fixture.out().join("a")));
        assert_eq!(fixture.tree(), before);

        let nowhere = engine::clashes(&fixture.out().join("new"), &entries, &options);
        assert_eq!(nowhere, engine::Clashes::default());
    }
}

#[test]
fn a_destination_says_whether_it_will_do() {
    let root = tempfile::tempdir().unwrap();
    let info = engine::check_destination(&root.path().join("not/yet/there"));
    assert!(info.writable);
    assert!(info.free.unwrap() > 0);
    assert!(!info.volume.unwrap().is_empty());
    assert!(info.file_system.is_some());
    assert_eq!(
        info.file_system,
        engine::check_destination(root.path()).file_system
    );
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);

    let file = root.path().join("file");
    fs::write(&file, "").unwrap();
    assert!(!engine::check_destination(&file).writable);
    assert!(!engine::check_destination(&file.join("below")).writable);
}

#[test]
fn a_limit_says_what_it_was_and_can_be_lifted() {
    let packed: Vec<Item> = (0..5)
        .map(|n| (format!("f{n}"), Some(vec![0; 1000])))
        .collect();
    for kind in &KINDS {
        for limits in [
            Limits {
                max_total_bytes: Some(2500),
                ..Limits::default()
            },
            Limits {
                max_entries: Some(2),
                ..Limits::default()
            },
        ] {
            let fixture = Fixture::new();
            let path = built(&fixture, kind, "big", &packed);
            let stopped = fixture.run_with(&path, &JobContext::new(), |o| o.limits = limits);
            let Some(engine::Error::LimitExceeded(hit)) = stopped.error else {
                panic!("{}: {stopped:?}", kind.name);
            };
            match hit {
                Limit::TotalBytes { max, output } => {
                    assert_eq!(max, 2500);
                    assert!(output > max);
                }
                Limit::Entries { max } => assert_eq!(max, 2),
                other => panic!("{other:?}"),
            }

            let lifted = limits.lifted(&hit);
            let outcome = fixture.run_with(&path, &JobContext::new(), |o| {
                o.limits = lifted;
                o.overwrite = engine::Overwrite::Replace;
            });
            assert!(outcome.is_success(), "{}: {outcome:?}", kind.name);
            assert_eq!(outcome.report.files, 5);
        }
    }
}

#[test]
fn staged_files_keep_the_download_mark_and_go_when_removed() {
    for kind in &KINDS {
        let fixture = Fixture::new();
        let path = built(&fixture, kind, "s", &items(&["d/a", "b"]));
        #[cfg(windows)]
        fs::write(
            format!("{}:Zone.Identifier", path.display()),
            "[ZoneTransfer]\r\nZoneId=3\r\n",
        )
        .unwrap();
        let staging = engine::Staging::new().unwrap();
        let outcome = extract(
            open(&path, &JobContext::new()).as_mut(),
            &Destination::Folder(staging.path().to_owned()),
            &Selection::All,
            |_| {},
        );
        assert!(outcome.is_success(), "{}: {outcome:?}", kind.name);
        let names: Vec<_> = staging
            .items()
            .unwrap()
            .iter()
            .map(|p| p.file_name().unwrap().to_owned())
            .collect();
        assert_eq!(names, ["b", "d"]);
        #[cfg(windows)]
        assert!(
            fs::read_to_string(format!(
                "{}:Zone.Identifier",
                staging.path().join("d/a").display()
            ))
            .unwrap()
            .contains("ZoneId=3")
        );
        let folder = staging.path().to_owned();
        staging.remove().unwrap();
        assert!(!folder.exists());
    }
}

#[test]
fn links_get_the_time_the_archive_gives_them() {
    if !symlinks_work() {
        skip("symbolic links cannot be made here");
        return;
    }
    let fixture = Fixture::new();
    let tar = Tar::new()
        .member(Member::new(tar::FILE, "a").data("a").mtime(1_000_000_000))
        .member(
            Member::new(tar::SYMLINK, "l")
                .link("a")
                .mtime(1_200_000_000),
        );
    let path = fixture.archive("l.tar", &tar.finish());
    let outcome = fixture.run(&path);
    assert!(outcome.is_success(), "{outcome:?}");
    let seconds = |metadata: fs::Metadata| {
        metadata
            .modified()
            .unwrap()
            .duration_since(std::time::SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    };
    let link = fixture.out().join("l");
    assert_eq!(seconds(fs::symlink_metadata(&link).unwrap()), 1_200_000_000);
    // And not through it.
    assert_eq!(seconds(fs::metadata(&link).unwrap()), 1_000_000_000);
}

/// The attributes each format gives, by what made the archive.
#[test]
fn attributes_are_taken_from_zip_and_7z_made_on_windows_only() {
    use tinker_archive_testkit::sevenz::{Coding, SevenZ};
    use tinker_archive_testkit::zip::{self, Member, Zip};

    let given = |name: &str, bytes: &[u8]| {
        let fixture = Fixture::new();
        let path = fixture.archive(name, bytes);
        let job = JobContext::new();
        let (entries, result) = listing(open(&path, &job).as_mut(), &job);
        result.unwrap();
        entries
            .iter()
            .map(|entry| entry.dos_attributes)
            .collect::<Vec<_>>()
    };
    let member = |made_by, external| {
        Member::new(format!("{made_by}-{external}"))
            .data("x")
            .made_by(made_by)
            .external(external)
    };
    let ntfs = 10 << 8 | 63;
    let archive = Zip::new()
        .member(member(zip::DOS, 0x01))
        .member(member(ntfs, 0x22))
        // A Unix mode, which is not to be read as attributes.
        .member(member(zip::UNIX, 0o100_444 << 16 | 0x01))
        .finish();
    assert_eq!(given("a.zip", &archive), [Some(0x01), Some(0x22), None]);

    let archive = SevenZ::new()
        .file(&[Coding::Copy], "windows", "x")
        .attributes(0x23)
        // What p7zip writes: a Unix mode in the upper half.
        .file(&[Coding::Copy], "unix", "x")
        .attributes(0o100_444 << 16 | 0x8021)
        .file(&[Coding::Copy], "none", "x")
        .build();
    assert_eq!(given("a.7z", &archive), [Some(0x23), None, None]);
}

#[test]
fn a_name_the_disk_refuses_says_it_is_the_name() {
    let fixture = Fixture::new();
    let long = "n".repeat(300);
    let tar = Tar::new().file(&long, "x").file("ok", "y");
    let path = fixture.archive("long.tar", &tar.finish());
    let outcome = fixture.run(&path);
    let [failure] = outcome.report.failures.as_slice() else {
        panic!("{outcome:?}");
    };
    let engine::Error::Io { source, .. } = &failure.error else {
        panic!("{:?}", failure.error);
    };
    assert_eq!(source.kind(), std::io::ErrorKind::InvalidFilename);
    assert_eq!(fixture.read("ok"), "y");
}

#[cfg(windows)]
#[test]
fn read_only_and_hidden_are_restored_and_do_not_get_in_the_way() {
    use std::os::windows::fs::MetadataExt;

    const READ_ONLY: u32 = 0x1;
    const HIDDEN: u32 = 0x2;
    const SYSTEM: u32 = 0x4;
    let fixture = Fixture::new();
    let with = |attributes| move |e: &mut Entry| e.dos_attributes = Some(attributes);
    let archive = |data: &str| {
        common::fake::Fake::new()
            .entry(
                "d",
                engine::EntryKind::Directory,
                "",
                with(HIDDEN | READ_ONLY),
            )
            .entry("d/r", engine::EntryKind::File, data, with(READ_ONLY))
            .entry("d/h", engine::EntryKind::File, data, with(HIDDEN | SYSTEM))
    };
    let attributes = |name: &str| {
        fs::metadata(fixture.out().join(name))
            .unwrap()
            .file_attributes()
            & (READ_ONLY | HIDDEN | SYSTEM)
    };
    let run = |data: &str, overwrite| {
        let outcome = extract(
            &mut archive(data),
            &Destination::Folder(fixture.out()),
            &Selection::All,
            |o| o.overwrite = overwrite,
        );
        assert!(outcome.is_success(), "{outcome:?}");
    };
    run("first", engine::Overwrite::Fail);
    assert_eq!(attributes("d"), HIDDEN);
    assert_eq!(attributes("d/r"), READ_ONLY);
    assert_eq!(attributes("d/h"), HIDDEN);
    // Replacing them.
    run("second", engine::Overwrite::Replace);
    assert_eq!(fixture.read("d/r"), "second");
    assert_eq!(attributes("d/r"), READ_ONLY);
    assert_eq!(attributes("d/h"), HIDDEN);
    let left = fixture.tree();
    assert_eq!(left.len(), 3, "no temporary files: {left:?}");

    // A late move takes them along.
    let fixture = Fixture::new();
    let mut fake = common::fake::Fake::new()
        .entry("r", engine::EntryKind::File, "r", with(READ_ONLY | HIDDEN))
        .file("s", "s");
    let destination = Destination::Unused {
        base: fixture.out(),
        folder: "pack".into(),
        always_folder: false,
    };
    let outcome = extract(&mut fake, &destination, &Selection::All, |_| {});
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(fixture.names(), ["pack", "pack/r", "pack/s"]);
}
