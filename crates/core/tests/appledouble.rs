//! The AppleDouble files that macOS puts into a tar or a ZIP are left out, and
//! nothing else that only looks like one.

mod common;

use std::fs;
use std::ops::ControlFlow;
use std::path::Path;

use common::*;
use engine::{
    Destination, Entry, ErrorKind, JobContext, Outcome, Password, Selection, SinkOptions,
};
use tinker_archive_testkit::zip::{Member as ZipMember, Zip};

/// What macOS writes: the magic number and version 2, then its own things.
fn apple(length: usize) -> Vec<u8> {
    let mut data = vec![0x00, 0x05, 0x16, 0x07, 0x00, 0x02, 0x00, 0x00];
    data.extend((data.len()..length).map(|at| (at % 251) as u8));
    data
}

/// Larger than what is read whole to see what follows.
const LARGE: usize = (4 << 20) + 1;

fn entries(path: &Path) -> Vec<Entry> {
    let job = JobContext::new();
    let mut archive = engine::open(path, &job).unwrap();
    let mut entries = Vec::new();
    archive
        .list(&job, &mut |entry| {
            entries.push(entry.clone());
            ControlFlow::Continue(())
        })
        .unwrap();
    entries
}

fn extract(fixture: &Fixture, name: &str, bytes: &[u8], keep: bool) -> Outcome {
    let path = fixture.archive(name, bytes);
    let job = JobContext::new();
    let mut archive = engine::open(&path, &job).unwrap();
    let mut options = SinkOptions::for_archive(archive.as_ref());
    if keep {
        options.skip_macos_metadata = false;
    }
    let destination = Destination::Auto {
        base: fixture.out(),
        folder: "made".into(),
    };
    engine::extract(
        archive.as_mut(),
        &destination,
        &Selection::All,
        options,
        &job,
    )
}

/// The same tar, plain and compressed.
fn both(tar: Tar) -> [(&'static str, Vec<u8>); 2] {
    [("a.tar", tar.clone().finish()), ("a.tar.gz", tar.gz())]
}

#[test]
fn companions_are_left_out_whichever_side_they_are_on() {
    // macOS writes `._name` just before `name`. Others may write it after.
    let tar = Tar::new()
        .file("./._photos", apple(100))
        .dir("./photos/")
        .file("./photos/._.", apple(50))
        .file("./photos/._a.jpg", apple(200))
        .file("./photos/a.jpg", "a")
        .file("./photos/b.jpg", "b")
        .file("./photos/._b.jpg", apple(26))
        .file("./photos/._big", apple(70_000))
        .file("./photos/big", "big");
    for (name, bytes) in both(tar) {
        let fixture = Fixture::new();
        let outcome = extract(&fixture, name, &bytes, false);
        assert!(outcome.is_success(), "{name}: {outcome:?}");
        // One item at the top, so no folder of its own.
        assert_eq!(
            fixture.names(),
            ["photos", "photos/a.jpg", "photos/b.jpg", "photos/big"],
            "{name}"
        );
        assert_eq!(outcome.report.metadata_skipped, 5, "{name}");
        assert_eq!(outcome.report.files, 3, "{name}");
        assert_eq!(fixture.read("photos/big"), "big");

        // Asked for, they are all there, whole.
        let fixture = Fixture::new();
        let outcome = extract(&fixture, name, &bytes, true);
        // Windows has no name that ends in a dot, which `._.` does.
        let refused = u64::from(cfg!(windows));
        assert_eq!(outcome.report.failed, refused, "{name}: {outcome:?}");
        assert_eq!(outcome.report.metadata_skipped, 0, "{name}");
        assert_eq!(outcome.report.files, 8 - refused, "{name}");
        let out = fixture.out().join("made");
        assert_eq!(fs::read(out.join("._photos")).unwrap(), apple(100));
        assert_eq!(fs::read(out.join("photos/._b.jpg")).unwrap(), apple(26));
        assert_eq!(fs::read(out.join("photos/._big")).unwrap(), apple(70_000));

        // Listing shows them, marked.
        let marked: Vec<bool> = entries(&fixture.archive(name, &bytes))
            .iter()
            .map(|entry| entry.macos_metadata)
            .collect();
        assert_eq!(
            marked,
            [true, false, true, true, false, false, true, true, false],
            "{name}"
        );
    }
}

#[test]
fn a_file_that_only_looks_like_one_is_extracted_whole() {
    let mut not_apple = apple(100);
    not_apple[3] = 0;
    let cases: [(&str, Vec<u8>); 7] = [
        // Not what an AppleDouble file holds.
        (
            "._text",
            b"notes of my own, long enough to be a header".to_vec(),
        ),
        ("._nearly", not_apple),
        // Too short to be one.
        ("._short", apple(8)),
        // No companion: nothing called `alone` is beside it.
        ("._alone", apple(100)),
        ("._large", apple(LARGE)),
        // Just the prefix.
        ("._", apple(100)),
        // Nothing to do with it.
        ("plain", b"p".to_vec()),
    ];
    let mut tar = Tar::new()
        .file("text", "t")
        .file("nearly", "n")
        .file("short", "s");
    for (name, data) in &cases {
        tar = tar.file(name, data);
    }
    // A folder of that name, and a companion in another folder.
    tar = tar
        .dir("._folder/")
        .file("folder", "f")
        .file("one/._x", apple(100))
        .file("two/x", "x");
    for (name, bytes) in both(tar) {
        let fixture = Fixture::new();
        let outcome = extract(&fixture, name, &bytes, false);
        assert!(outcome.is_success(), "{name}: {outcome:?}");
        assert_eq!(outcome.report.metadata_skipped, 0, "{name}");
        let out = fixture.out().join("made");
        for (file, data) in &cases {
            assert!(
                fs::read(out.join(file)).unwrap() == *data,
                "{name}: {file} differs"
            );
        }
        assert!(out.join("._folder").is_dir(), "{name}");
        assert!(out.join("one/._x").is_file(), "{name}");
        assert!(
            entries(&fixture.archive(name, &bytes))
                .iter()
                .all(|entry| !entry.macos_metadata)
        );
    }
}

#[test]
fn a_large_one_is_known_only_after_its_companion() {
    let tar = Tar::new()
        .file("f", "f")
        .file("._f", apple(LARGE))
        .file("g", "g");
    for (name, bytes) in both(tar) {
        let fixture = Fixture::new();
        let outcome = extract(&fixture, name, &bytes, false);
        assert!(outcome.is_success(), "{name}: {outcome:?}");
        assert_eq!(outcome.report.metadata_skipped, 1, "{name}");
        assert_eq!(fixture.names(), ["made", "made/f", "made/g"], "{name}");
    }
}

#[test]
fn a_tar_that_ends_inside_one_is_reported() {
    let tar = Tar::new()
        .file("before", "b")
        .file("._f", apple(3000))
        .file("f", "f")
        .finish();
    // In the data of `._f`: two headers and a block of data come first.
    for length in [1536 + 4, 1536 + 100, 1536 + 3000] {
        for keep in [false, true] {
            let fixture = Fixture::new();
            let outcome = extract(&fixture, "cut.tar", &tar[..length], keep);
            assert!(!outcome.is_success(), "{length}: {outcome:?}");
            let kind = outcome.error.as_ref().map(|error| error.kind());
            let failed = failures(&outcome);
            assert!(
                kind == Some(ErrorKind::Truncated)
                    || failed.iter().any(|f| f.1 == ErrorKind::Truncated),
                "{length}: {outcome:?}"
            );
            assert_eq!(fixture.read("made/before"), "b", "{length}");
            assert!(!fixture.out().join("made/f").exists());
        }
    }
}

/// A ZIP of these files, deflated or not, in this order.
fn zip(files: &[(&str, Vec<u8>)], deflate: bool) -> Vec<u8> {
    let zip = files.iter().fold(Zip::new(), |zip, (name, data)| {
        if let Some(folder) = name.strip_suffix('/') {
            zip.dir(folder)
        } else if deflate {
            zip.deflated(name, data)
        } else {
            zip.file(name, data)
        }
    });
    zip.finish()
}

#[test]
fn companions_in_a_zip_are_left_out_wherever_their_partners_are() {
    let files = [
        ("photos/", Vec::new()),
        // Before its partner, and after.
        ("photos/._a.jpg", apple(200)),
        ("photos/a.jpg", b"a".to_vec()),
        ("photos/b.jpg", b"b".to_vec()),
        ("photos/._b.jpg", apple(26)),
        // Far from it, and far larger than what is read of it.
        ("photos/._big", apple(70_000)),
        ("photos/c", b"c".to_vec()),
        ("photos/big", b"big".to_vec()),
        ("._photos", apple(100)),
    ];
    for deflate in [false, true] {
        let bytes = zip(&files, deflate);
        let fixture = Fixture::new();
        let outcome = extract(&fixture, "a.zip", &bytes, false);
        assert!(outcome.is_success(), "{outcome:?}");
        assert_eq!(
            fixture.names(),
            [
                "photos",
                "photos/a.jpg",
                "photos/b.jpg",
                "photos/big",
                "photos/c"
            ]
        );
        assert_eq!(outcome.report.metadata_skipped, 4);
        assert_eq!(outcome.report.files, 4);

        let fixture = Fixture::new();
        let outcome = extract(&fixture, "a.zip", &bytes, true);
        assert!(outcome.is_success(), "{outcome:?}");
        assert_eq!(outcome.report.files, 8);
        let out = fixture.out().join("made");
        assert_eq!(fs::read(out.join("photos/._big")).unwrap(), apple(70_000));
    }
}

#[test]
fn a_file_in_a_zip_that_only_looks_like_one_is_extracted() {
    let files = [
        // An ordinary file, beside what would be its partner.
        ("text", b"t".to_vec()),
        (
            "._text",
            b"notes of my own, long enough to be a header".to_vec(),
        ),
        ("short", b"s".to_vec()),
        ("._short", apple(8)),
        // No partner, or one in another folder.
        ("._alone", apple(100)),
        ("one/._x", apple(100)),
        ("two/x", b"x".to_vec()),
    ];
    let fixture = Fixture::new();
    let outcome = extract(&fixture, "a.zip", &zip(&files, true), false);
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(outcome.report.metadata_skipped, 0);
    assert_eq!(outcome.report.files, files.len() as u64);
    for (name, data) in &files {
        let found = fs::read(fixture.out().join("made").join(name)).unwrap();
        assert!(found == *data, "{name} differs");
    }
}

#[test]
fn telling_asks_for_no_password_and_fails_on_no_damage() {
    let zip = Zip::new()
        .file("f", "f")
        .member(ZipMember::new("._f").data(apple(100)).zipcrypto("pw"))
        .file("g", "g")
        .member(ZipMember::new("._g").data(apple(100)).method(98))
        .finish();
    let fixture = Fixture::new();
    let path = fixture.archive("a.zip", &zip);
    // Listing has nobody to ask, and needs nobody.
    let marked = entries(&path).iter().any(|entry| entry.macos_metadata);
    assert!(!marked);

    let job = JobContext::new().with_password_provider(std::sync::Arc::new(Password::new("pw")));
    let outcome = fixture.run_with(&path, &job, |_| {});
    assert_eq!(outcome.report.metadata_skipped, 0, "{outcome:?}");
    assert_eq!(outcome.report.files, 3, "{outcome:?}");
    assert_eq!(failures(&outcome), [("._g", ErrorKind::UnsupportedMethod)]);
}
