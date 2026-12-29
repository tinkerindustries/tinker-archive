//! Hostile archives against each safety rule in `docs/PLAN.md`.

mod common;

use std::fs;
use std::io::{self, Read};

use common::*;
use engine::{
    CancelToken, ErrorKind, JobContext, Limits, Overwrite, Selection, SinkOptions, UnsafeReason,
};

/// Symbolic links are the subject of the test, and this machine cannot make
/// them.
fn without_symlinks() -> bool {
    let without = !symlinks_work();
    if without {
        skip("symbolic links to files cannot be made here");
    }
    without
}

// Rule 1: no output outside the destination.

#[test]
fn rule1_paths_leaving_the_destination_are_refused() {
    let fixture = Fixture::new();
    let absolute = fixture
        .root()
        .join("absolute")
        .to_string_lossy()
        .into_owned();
    let tar = Tar::new()
        .file("../parent", "x")
        .file("a/../../nested", "x")
        .file("ok/../also-refused", "x")
        .file(&absolute, "x")
        .file("/rooted", "x")
        .file("ok.txt", "fine");
    let outcome = fixture.run(&fixture.archive("a.tar", &tar.finish()));

    assert!(outcome.error.is_none(), "{:?}", outcome.error);
    assert_eq!(fixture.names(), ["ok.txt"]);
    fixture.assert_contained();
    assert_eq!(outcome.report.failed, 5);
    assert_eq!(
        reason(&outcome, "../parent"),
        Some(UnsafeReason::ParentComponent)
    );
    assert_eq!(
        reason(&outcome, "a/../../nested"),
        Some(UnsafeReason::ParentComponent)
    );
    assert_eq!(
        reason(&outcome, "/rooted"),
        Some(UnsafeReason::AbsolutePath)
    );
    assert!(!std::path::Path::new("/rooted").exists());
}

#[cfg(windows)]
#[test]
fn rule1_drives_and_device_paths_are_refused() {
    let fixture = Fixture::new();
    let names = [
        r"C:\tka-must-not-exist",
        "C:tka-must-not-exist",
        r"\\?\C:\tka-must-not-exist",
        r"\\.\PhysicalDrive0",
    ];
    let mut tar = Tar::new();
    for name in names {
        tar = tar.file(name, "x");
    }
    tar = tar.file(r"\\server\share\x", "x").file(r"a\..\..\b", "x");
    let outcome = fixture.run(&fixture.archive("a.tar", &tar.finish()));

    assert_eq!(fixture.names(), Vec::<String>::new());
    fixture.assert_contained();
    for name in names {
        assert_eq!(
            reason(&outcome, name),
            Some(UnsafeReason::DriveOrDevice),
            "{name}"
        );
    }
    assert_eq!(
        reason(&outcome, r"\\server\share\x"),
        Some(UnsafeReason::AbsolutePath)
    );
    assert_eq!(
        reason(&outcome, r"a\..\..\b"),
        Some(UnsafeReason::ParentComponent)
    );
}

#[test]
fn rule1_a_name_hidden_in_a_pax_record_is_checked() {
    let fixture = Fixture::new();
    let long = format!("../{}", "a".repeat(120));
    let tar = Tar::new()
        .file(&long, "x")
        .file("nul\0byte-in-a-long-name".repeat(6), "x")
        .file("ok", "fine");
    let outcome = fixture.run(&fixture.archive("a.tar", &tar.finish()));
    assert_eq!(fixture.names(), ["ok"]);
    fixture.assert_contained();
    assert_eq!(outcome.report.failed, 2);
}

// Rule 2: names Windows reads as something else.

#[cfg(windows)]
#[test]
fn rule2_windows_names_are_refused() {
    let fixture = Fixture::new();
    let cases = [
        ("file.txt:stream", UnsafeReason::ColonInName),
        ("d/file::$DATA", UnsafeReason::ColonInName),
        ("CON", UnsafeReason::ReservedName),
        ("nul.txt", UnsafeReason::ReservedName),
        ("d/COM1/x", UnsafeReason::ReservedName),
        ("trailing.", UnsafeReason::TrailingDotOrSpace),
        ("trailing ", UnsafeReason::TrailingDotOrSpace),
        ("dir./x", UnsafeReason::TrailingDotOrSpace),
        ("a<b", UnsafeReason::InvalidCharacter),
        ("a|b", UnsafeReason::InvalidCharacter),
        ("a?b", UnsafeReason::InvalidCharacter),
        ("a*b", UnsafeReason::InvalidCharacter),
        ("a\"b", UnsafeReason::InvalidCharacter),
        ("a\u{1}b", UnsafeReason::InvalidCharacter),
    ];
    let mut tar = Tar::new().file("file.txt", "fine");
    for (name, _) in cases {
        tar = tar.file(name, "x");
    }
    let outcome = fixture.run(&fixture.archive("a.tar", &tar.finish()));

    assert_eq!(fixture.names(), ["file.txt"]);
    assert_eq!(fixture.read("file.txt"), "fine");
    for (name, expected) in cases {
        assert_eq!(reason(&outcome, name), Some(expected), "{name:?}");
    }
}

#[cfg(unix)]
#[test]
fn rule2_those_names_are_ordinary_elsewhere() {
    let fixture = Fixture::new();
    let tar = Tar::new()
        .file("file.txt:stream", "a")
        .file("CON", "b")
        .file("trailing.", "c")
        .file("a*?b", "d");
    let outcome = fixture.run(&fixture.archive("a.tar", &tar.finish()));
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(
        fixture.names(),
        ["CON", "a*?b", "file.txt:stream", "trailing."]
    );
}

// Rule 3: never write through a link; links that leave are refused.

#[test]
fn rule3_link_targets_leaving_the_destination_are_refused() {
    let fixture = Fixture::new();
    let tar = Tar::new()
        .symlink("up", "..")
        .symlink("root", "/etc")
        .symlink("d/further", "../../x")
        .symlink("empty", "")
        .file("ok", "fine");
    let outcome = fixture.run(&fixture.archive("a.tar", &tar.finish()));

    assert_eq!(fixture.names(), ["ok"]);
    fixture.assert_contained();
    assert_eq!(outcome.report.failed, 4);
    assert_eq!(
        reason(&outcome, "up"),
        Some(UnsafeReason::LinkOutsideDestination)
    );
    assert_eq!(
        reason(&outcome, "root"),
        Some(UnsafeReason::AbsoluteLinkTarget)
    );
    assert_eq!(
        reason(&outcome, "d/further"),
        Some(UnsafeReason::LinkOutsideDestination)
    );
}

#[test]
fn rule3_a_link_to_a_link_cannot_leave() {
    if without_symlinks() {
        return;
    }
    // Each target looks harmless; only following `b` shows that `..` after it
    // goes above the destination. Both orders.
    for order in [["a/b", "c"], ["c", "a/b"]] {
        let fixture = Fixture::new();
        let mut tar = Tar::new().dir("a");
        for name in order {
            tar = tar.symlink(name, if name == "c" { "a/b/.." } else { ".." });
        }
        let outcome = fixture.run(&fixture.archive("a.tar", &tar.finish()));
        assert_eq!(
            reason(&outcome, "c"),
            Some(UnsafeReason::LinkOutsideDestination),
            "{outcome:?}"
        );
        assert!(!fixture.tree().contains_key("c"));
    }
}

#[test]
fn rule3_links_that_loop_are_refused() {
    if without_symlinks() {
        return;
    }
    let fixture = Fixture::new();
    let tar = Tar::new().symlink("a", "b").symlink("b", "a");
    let outcome = fixture.run(&fixture.archive("a.tar", &tar.finish()));
    assert!(!outcome.report.failures.is_empty());
    // Whatever remains does not loop.
    for name in fixture.names() {
        assert!(fs::metadata(fixture.out().join(name)).is_err());
    }
}

#[test]
fn rule3_links_that_stay_inside_are_made() {
    if without_symlinks() {
        return;
    }
    let fixture = Fixture::new();
    let tar = Tar::new()
        .symlink("d/up", "../e/f")
        .symlink("to-dir", "e")
        .symlink("dangling", "nothing")
        .file("e/f", "data");
    let outcome = fixture.run(&fixture.archive("a.tar", &tar.finish()));
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(outcome.report.symlinks, 3);
    assert_eq!(fixture.read("d/up"), "data");
    assert_eq!(fixture.read("to-dir/f"), "data");
    assert_eq!(fixture.tree()["dangling"], Node::Link("nothing".into()));
}

#[test]
fn rule3_nothing_is_written_through_a_link_in_the_archive() {
    // Links are made last, so a file "through" one lands in a real directory
    // and the link then finds its place taken.
    let fixture = Fixture::new();
    fs::create_dir(fixture.root().join("in/outside")).unwrap();
    let outside = fixture.root().join("in/outside");
    let tar = Tar::new()
        .symlink("abs", outside.to_string_lossy().as_bytes())
        .file("abs/f", "one")
        .symlink("up", "..")
        .file("up/g", "two")
        .symlink("here", ".")
        .file("here/h", "three");
    let outcome = fixture.run(&fixture.archive("a.tar", &tar.finish()));

    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    fixture.assert_contained();
    assert_eq!(fixture.tree()["abs"], Node::Dir);
    assert_eq!(fixture.read("up/g"), "two");
    assert_eq!(fixture.read("here/h"), "three");
    assert_eq!(outcome.report.symlinks, 0);
}

#[test]
fn rule3_a_directory_is_not_replaced_by_a_link() {
    let fixture = Fixture::new();
    let tar = Tar::new()
        .dir("d")
        .file("d/kept", "x")
        .symlink("d", ".")
        .file("d/after", "y");
    let outcome = fixture.overwriting(&fixture.archive("a.tar", &tar.finish()), Overwrite::Replace);
    assert_eq!(fixture.tree()["d"], Node::Dir);
    assert_eq!(fixture.names(), ["d", "d/after", "d/kept"]);
    // Without the right to make links that is what is reported instead.
    let kind = outcome.report.failures[0].error.kind();
    assert!(
        matches!(kind, ErrorKind::Exists | ErrorKind::LinkNotPermitted),
        "{kind:?}"
    );
}

#[test]
fn rule3_a_link_already_in_the_destination_is_not_written_through() {
    for overwrite in [
        Overwrite::Fail,
        Overwrite::Skip,
        Overwrite::Replace,
        Overwrite::Rename,
    ] {
        let fixture = Fixture::new();
        let elsewhere = fixture.root().join("in/elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        fs::write(elsewhere.join("f"), "theirs").unwrap();
        fs::create_dir(fixture.out()).unwrap();
        link_dir(&elsewhere, &fixture.out().join("link")).unwrap();

        let tar = Tar::new()
            .file("link/f", "mine")
            .file("link/new", "mine")
            .dir("link/sub")
            .file("ok", "fine");
        let outcome =
            fixture.overwriting(&fixture.archive("a.tar", &tar.finish()), overwrite.clone());

        assert_eq!(tree(&elsewhere).len(), 1, "{overwrite:?}");
        assert_eq!(fs::read_to_string(elsewhere.join("f")).unwrap(), "theirs");
        assert_eq!(fixture.read("ok"), "fine");
        assert_eq!(
            reason(&outcome, "link/f"),
            Some(UnsafeReason::ThroughLink),
            "{overwrite:?}: {outcome:?}"
        );
        assert_eq!(outcome.report.failed, 3, "{overwrite:?}");
    }
}

#[test]
fn rule3_replacing_a_link_leaves_its_target_alone() {
    let fixture = Fixture::new();
    let elsewhere = fixture.root().join("in/elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join("f"), "theirs").unwrap();
    fs::create_dir(fixture.out()).unwrap();
    link_dir(&elsewhere, &fixture.out().join("name")).unwrap();
    let archive = fixture.archive("a.tar", &Tar::new().file("name", "mine").finish());

    let outcome = fixture.run(&archive);
    assert_eq!(failures(&outcome), [("name", ErrorKind::Exists)]);

    let outcome = fixture.overwriting(&archive, Overwrite::Replace);
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(fixture.tree()["name"], file("mine"));
    assert_eq!(fs::read_to_string(elsewhere.join("f")).unwrap(), "theirs");
}

#[test]
fn rule3_replacing_a_file_does_not_write_into_its_hard_links() {
    let fixture = Fixture::new();
    fixture.existing("name", "theirs");
    let other = fixture.root().join("in/other");
    fs::hard_link(fixture.out().join("name"), &other).unwrap();
    let archive = fixture.archive("a.tar", &Tar::new().file("name", "mine").finish());
    let outcome = fixture.overwriting(&archive, Overwrite::Replace);
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(fixture.read("name"), "mine");
    assert_eq!(fs::read_to_string(other).unwrap(), "theirs");
}

#[test]
fn rule3_hard_links_reach_only_files_this_archive_made() {
    let fixture = Fixture::new();
    fixture.existing("users", "theirs");
    fs::write(fixture.root().join("in/secret"), "secret").unwrap();
    let tar = Tar::new()
        .file("a", "data")
        .hardlink("b", "a")
        .hardlink("c", "b")
        .hardlink("parent", "../in/secret")
        .hardlink("rooted", "/etc/passwd")
        .hardlink("existing", "users")
        .hardlink("missing", "nothing")
        .dir("d")
        .hardlink("to-dir", "d");
    let outcome = fixture.run(&fixture.archive("a.tar", &tar.finish()));

    assert_eq!(outcome.report.hardlinks, 2, "{outcome:?}");
    assert_eq!(fixture.read("b"), "data");
    assert_eq!(fixture.read("c"), "data");
    assert_eq!(fixture.names(), ["a", "b", "c", "d", "users"]);
    assert_eq!(outcome.report.failed, 5);
    assert_eq!(
        reason(&outcome, "parent"),
        Some(UnsafeReason::LinkOutsideDestination)
    );
}

// Rule 4: limits on actual output.

fn limited(limits: Limits, tar: Tar) -> (Fixture, engine::Outcome) {
    let fixture = Fixture::new();
    let archive = fixture.archive("a.tar.gz", &tar.gz());
    let outcome = fixture.run_with(&archive, &JobContext::new(), |o| o.limits = limits);
    (fixture, outcome)
}

#[test]
fn rule4_total_size_stops_the_archive_leaving_no_partial_file() {
    let tar = Tar::new()
        .file("a", "1234")
        .file("b", "5678901234")
        .file("c", "x");
    let limits = Limits {
        max_total_bytes: Some(8),
        ..Limits::default()
    };
    let (fixture, outcome) = limited(limits, tar);
    assert_eq!(error_kind(&outcome), Some(ErrorKind::LimitExceeded));
    assert_eq!(fixture.names(), ["a"]);
}

#[test]
fn rule4_entry_count_stops_the_archive() {
    let tar = Tar::new().file("a", "").file("b", "").file("c", "");
    let limits = Limits {
        max_entries: Some(2),
        ..Limits::default()
    };
    let (fixture, outcome) = limited(limits, tar);
    assert_eq!(error_kind(&outcome), Some(ErrorKind::LimitExceeded));
    assert!(!fixture.names().contains(&"c".into()));
}

#[test]
fn rule4_a_bomb_is_stopped_by_its_ratio() {
    let fixture = Fixture::new();
    let archive = fixture.archive("zeros.gz", &gzip::zeros(8_000_000));
    let strict = |o: &mut SinkOptions| {
        o.limits.max_ratio = Some(100);
        o.limits.ratio_grace_bytes = 1_000_000;
    };
    let outcome = fixture.run_with(&archive, &JobContext::new(), strict);
    assert_eq!(error_kind(&outcome), Some(ErrorKind::LimitExceeded));
    assert_eq!(fixture.names(), Vec::<String>::new());

    // The same is fine while small, and with no limit.
    let outcome = fixture.run_with(&archive, &JobContext::new(), |o| {
        o.limits.max_ratio = Some(100);
    });
    assert!(outcome.is_success(), "{outcome:?}");
}

#[test]
fn rule4_the_limit_is_on_real_output_not_declared_sizes() {
    // A gzip file declares nothing that could be trusted.
    let fixture = Fixture::new();
    let archive = fixture.archive("a.gz", &gzip::compress(&[b'x'; 1000]));
    let outcome = fixture.run_with(&archive, &JobContext::new(), |o| {
        o.limits.max_total_bytes = Some(999);
    });
    assert_eq!(error_kind(&outcome), Some(ErrorKind::LimitExceeded));
    assert_eq!(fixture.names(), Vec::<String>::new());
}

#[test]
fn rule4_huge_claims_allocate_nothing() {
    for kind in [tar::FILE, b'x', b'L', b'g'] {
        let fixture = Fixture::new();
        let tar = Tar::new().member(Member::new(kind, "a").claimed_size(0o77777777777));
        let outcome = fixture.run_with(
            &fixture.archive("a.tar", &tar.finish()),
            &JobContext::new(),
            |o| o.limits = Limits::unlimited(),
        );
        assert!(outcome.error.is_some(), "{kind}");
        assert_eq!(fixture.names(), Vec::<String>::new(), "{kind}");
    }
}

// Rule 5: two entries on one path follow the policy and never race.

/// Whether this file system takes `a` and `A` for one name.
fn folds_case() -> bool {
    cfg!(any(windows, target_os = "macos"))
}

fn clashing_pairs() -> Tar {
    let mut tar = Tar::new();
    for i in 0..200 {
        tar = tar
            .file(format!("d{i}/name"), format!("first {i} ").repeat(i))
            .file(format!("D{i}/NAME"), format!("second {i}"));
    }
    tar
}

#[test]
fn rule5_names_differing_in_case_follow_the_policy() {
    let bytes = clashing_pairs().finish();
    for threads in [1, 16] {
        let job = JobContext::new().with_threads(threads);
        for overwrite in [
            Overwrite::Fail,
            Overwrite::Skip,
            Overwrite::Replace,
            Overwrite::Rename,
        ] {
            let fixture = Fixture::new();
            let archive = fixture.archive("a.tar", &bytes);
            let outcome = fixture.run_with(&archive, &job, |o| o.overwrite = overwrite.clone());
            assert!(outcome.error.is_none(), "{:?}", outcome.error);
            if !folds_case() {
                assert_eq!(outcome.report.files, 400);
                continue;
            }
            for i in [0, 1, 57, 199] {
                let first = format!("first {i} ").repeat(i);
                let second = format!("second {i}");
                let kept = fixture.read(&format!("d{i}/name"));
                match overwrite {
                    Overwrite::Replace => assert_eq!(kept, second),
                    _ => assert_eq!(kept, first),
                }
                if matches!(overwrite, Overwrite::Rename) {
                    assert_eq!(fixture.read(&format!("d{i}/NAME (1)")), second);
                }
            }
            let failed = if matches!(overwrite, Overwrite::Fail) {
                200
            } else {
                0
            };
            assert_eq!(outcome.report.failed, failed, "{overwrite:?}");
        }
    }
}

#[test]
fn rule5_one_path_twice_and_file_against_folder() {
    let tar = Tar::new()
        .file("a", "first")
        .file("a", "second")
        .file("x", "file")
        .file("x/y", "under a file")
        .dir("z")
        .file("z", "over a folder")
        .finish();
    let fixture = Fixture::new();
    let archive = fixture.archive("a.tar", &tar);
    let outcome = fixture.run(&archive);
    assert_eq!(fixture.read("a"), "first");
    assert_eq!(
        failures(&outcome),
        [
            ("a", ErrorKind::Exists),
            ("x/y", ErrorKind::Exists),
            ("z", ErrorKind::Exists),
        ]
    );

    let fixture = Fixture::new();
    let outcome = fixture.overwriting(&fixture.archive("a.tar", &tar), Overwrite::Replace);
    assert_eq!(fixture.read("a"), "second");
    assert_eq!(fixture.read("x"), "file");
    assert_eq!(fixture.tree()["z"], Node::Dir);
    assert_eq!(outcome.report.failed, 2);
}

// Rule 6: no setuid, setgid or sticky bits.

#[cfg(unix)]
#[test]
fn rule6_special_mode_bits_are_stripped() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new();
    let tar = Tar::new()
        .member(Member::new(tar::FILE, "suid").mode(0o6755))
        .member(Member::new(tar::DIRECTORY, "sticky").mode(0o3777))
        .member(Member::new(tar::FILE, "private").mode(0o400));
    let outcome = fixture.run(&fixture.archive("a.tar", &tar.finish()));
    assert!(outcome.is_success(), "{outcome:?}");
    for name in ["suid", "sticky", "private"] {
        let mode = fs::metadata(fixture.out().join(name))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o7000, 0, "{name}: {mode:o}");
    }
}

// Rule 7: the download mark is carried across.

#[cfg(windows)]
#[test]
fn rule7_zone_identifier_is_copied_to_what_is_extracted() {
    let fixture = Fixture::new();
    let tar = Tar::new().file("d/f", "data").file("empty", "").gz();
    let archive = fixture.archive("a.tar.gz", &tar);
    let stream = |path: &std::path::Path| {
        let mut name = path.as_os_str().to_owned();
        name.push(":Zone.Identifier");
        std::path::PathBuf::from(name)
    };
    let zone = "[ZoneTransfer]\r\nZoneId=3\r\n";
    if fs::write(stream(&archive), zone).is_err() {
        return skip("this file system has no alternate data streams");
    }
    let outcome = fixture.run(&archive);
    assert!(outcome.is_success(), "{outcome:?}");
    for name in ["d/f", "empty"] {
        let mark = fs::read_to_string(stream(&fixture.out().join(name)));
        assert_eq!(mark.unwrap(), zone, "{name}");
    }

    // Also after the files are moved into a folder named after the archive.
    let job = JobContext::new();
    let mut opened = engine::open(&archive, &job).unwrap();
    let options = SinkOptions::for_archive(opened.as_ref());
    let base = fixture.root().join("in/base");
    let destination = engine::Destination::Auto {
        base: base.clone(),
        folder: "a".into(),
    };
    let outcome = engine::extract(
        opened.as_mut(),
        &destination,
        &Selection::All,
        options,
        &job,
    );
    assert!(outcome.is_success(), "{outcome:?}");
    for name in ["a/d/f", "a/empty"] {
        let mark = fs::read_to_string(stream(&base.join(name)));
        assert_eq!(mark.ok().as_deref(), Some(zone), "{name}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn rule7_quarantine_is_copied_to_what_is_extracted() {
    const NAME: &str = "com.apple.quarantine";
    let mark = b"0081;65000000;Safari;";
    let fixture = Fixture::new();
    let tar = Tar::new()
        .file("d/f", "data")
        .member(Member::new(tar::FILE, "readonly").mode(0o444))
        .gz();
    let archive = fixture.archive("a.tar.gz", &tar);
    xattr::set(&archive, NAME, mark).unwrap();
    let outcome = fixture.run(&archive);
    assert!(outcome.is_success(), "{outcome:?}");
    for name in ["d/f", "readonly"] {
        let found = xattr::get(fixture.out().join(name), NAME).unwrap();
        assert_eq!(found.as_deref(), Some(&mark[..]), "{name}");
    }
    // Write permission is lent to set the mark, and taken back.
    let mode = fs::metadata(fixture.out().join("readonly"))
        .unwrap()
        .permissions();
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&mode) & 0o777,
        0o444
    );
}

#[cfg(target_os = "macos")]
#[test]
fn rule7_folders_made_by_the_late_move_are_quarantined() {
    const NAME: &str = "com.apple.quarantine";
    let mark = b"0081;65000000;Safari;";
    let fixture = Fixture::new();
    let tar = Tar::new().file("d/f", "data").file("other", "x").gz();
    let archive = fixture.archive("a.tar.gz", &tar);
    xattr::set(&archive, NAME, mark).unwrap();
    let job = JobContext::new();
    let mut opened = engine::open(&archive, &job).unwrap();
    let options = SinkOptions::for_archive(opened.as_ref());
    let destination = engine::Destination::Auto {
        base: fixture.out(),
        folder: "a".into(),
    };
    let outcome = engine::extract(
        opened.as_mut(),
        &destination,
        &Selection::All,
        options,
        &job,
    );
    assert!(outcome.is_success(), "{outcome:?}");
    for name in ["a", "a/d", "a/d/f", "a/other"] {
        let found = xattr::get(fixture.out().join(name), NAME).unwrap();
        assert_eq!(found.as_deref(), Some(&mark[..]), "{name}");
    }
}

// Rule 8: a failed or cancelled entry leaves no partial file.

/// Cancels the job after some bytes have been read.
struct CancelAfter {
    data: io::Cursor<Vec<u8>>,
    after: u64,
    token: CancelToken,
}

impl Read for CancelAfter {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.data.position() >= self.after {
            self.token.cancel();
        }
        let few = buffer.len().min(1000);
        self.data.read(&mut buffer[..few])
    }
}

#[test]
fn rule8_cancelling_keeps_finished_files_only() {
    for threads in [1, 8] {
        let fixture = Fixture::new();
        let big = vec![b'x'; 3_000_000];
        let data = Tar::new().file("done", "yes").file("big", &big).finish();
        let token = CancelToken::new();
        let job = JobContext::new()
            .with_threads(threads)
            .with_cancel(token.clone());
        let reader = CancelAfter {
            data: io::Cursor::new(data),
            after: 1_500_000,
            token,
        };
        let mut archive = engine::open_stream(Box::new(reader), &job).unwrap();
        let destination = engine::Destination::Folder(fixture.out());
        let options = SinkOptions::for_archive(archive.as_ref());
        let outcome = engine::extract(
            archive.as_mut(),
            &destination,
            &Selection::All,
            options,
            &job,
        );
        assert_eq!(error_kind(&outcome), Some(ErrorKind::Cancelled));
        // A file still waiting for a writer thread is not started.
        let names = fixture.names();
        if threads == 1 || !names.is_empty() {
            assert_eq!(names, ["done"], "{threads} threads");
            assert_eq!(fixture.read("done"), "yes");
        }
    }
}

#[test]
fn rule8_damage_removes_the_file_being_written() {
    let whole = Tar::new()
        .file("done", "yes")
        .file("big", vec![b'x'; 100_000])
        .finish();
    let mut wrong_sum = gzip::compress(&[b'y'; 100_000]);
    let at = wrong_sum.len() - 6;
    wrong_sum[at] ^= 1;
    for (name, bytes, kind, left) in [
        (
            "cut.tar",
            &whole[..50_000],
            ErrorKind::Truncated,
            &["done"][..],
        ),
        ("sum.gz", &wrong_sum[..], ErrorKind::Corrupt, &[]),
    ] {
        let fixture = Fixture::new();
        let outcome = fixture.run(&fixture.archive(name, bytes));
        assert_eq!(error_kind(&outcome), Some(kind), "{name}: {outcome:?}");
        assert_eq!(fixture.names(), left, "{name}");
    }
}

#[test]
fn rule8_a_failed_replacement_keeps_the_old_file() {
    let fixture = Fixture::new();
    fixture.existing("big", "the old one");
    let whole = Tar::new().file("big", vec![b'x'; 100_000]).finish();
    let outcome = fixture.overwriting(
        &fixture.archive("cut.tar", &whole[..50_000]),
        Overwrite::Replace,
    );
    assert_eq!(error_kind(&outcome), Some(ErrorKind::Truncated));
    assert_eq!(fixture.read("big"), "the old one");
    assert_eq!(fixture.names(), ["big"]);
}

#[test]
fn an_archive_is_never_replaced_by_its_own_contents() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.out()).unwrap();
    let path = fixture.out().join("a.tar");
    let bytes = Tar::new().file("a.tar", "other").file("b", "x").finish();
    fs::write(&path, &bytes).unwrap();
    let outcome = fixture.overwriting(&path, Overwrite::Replace);
    assert_eq!(failures(&outcome), [("a.tar", ErrorKind::Exists)]);
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_eq!(fixture.read("b"), "x");
}

#[test]
fn devices_and_pipes_are_not_created() {
    let fixture = Fixture::new();
    let tar = Tar::new()
        .member(Member::new(tar::CHARACTER_DEVICE, "null"))
        .member(Member::new(tar::FIFO, "pipe"))
        .file("ok", "x");
    let outcome = fixture.run(&fixture.archive("a.tar", &tar.finish()));
    assert_eq!(fixture.names(), ["ok"]);
    assert_eq!(
        failures(&outcome),
        [
            ("null", ErrorKind::UnsupportedEntry),
            ("pipe", ErrorKind::UnsupportedEntry),
        ]
    );
}

#[test]
fn listing_gives_the_sinks_verdict() {
    let fixture = Fixture::new();
    let tar = Tar::new()
        .file("fine", "")
        .file("../bad", "")
        .symlink("out", "/etc");
    let archive = fixture.archive("a.tar", &tar.finish());
    let job = JobContext::new();
    let mut archive = engine::open(&archive, &job).unwrap();
    let mut verdicts = Vec::new();
    archive
        .list(&job, &mut |entry| {
            verdicts.push(entry.unsafe_reason());
            std::ops::ControlFlow::Continue(())
        })
        .unwrap();
    assert_eq!(
        verdicts,
        [
            None,
            Some(UnsafeReason::ParentComponent),
            Some(UnsafeReason::AbsoluteLinkTarget),
        ]
    );
}
