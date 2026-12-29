//! Layout, policies, selection, streams and the sink's interface for backends.

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Cursor, Write};
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use common::*;
use engine::{
    Conflict, ConflictResolver, Destination, Entry, EntryEvent, EntryKind, EntryPath, EntryStatus,
    ErrorKind, Format, Guess, JobContext, Observer, Outcome, Overwrite, Resolution, Selection,
    Sink, SinkOptions, Warning,
};

/// Extracts `name` with the automatic layout into `out/`.
fn auto(fixture: &Fixture, name: &str, bytes: &[u8]) -> Outcome {
    auto_with(fixture, name, bytes, |_| {})
}

fn auto_with(
    fixture: &Fixture,
    name: &str,
    bytes: &[u8],
    change: impl FnOnce(&mut SinkOptions),
) -> Outcome {
    let path = fixture.archive(name, bytes);
    let job = JobContext::new();
    let mut archive = engine::open(&path, &job).unwrap();
    let mut options = SinkOptions::for_archive(archive.as_ref());
    change(&mut options);
    let destination = Destination::Auto {
        base: fixture.out(),
        folder: engine::folder_name(&path, &fixture.out()),
    };
    engine::extract(
        archive.as_mut(),
        &destination,
        &Selection::All,
        options,
        &job,
    )
}

/// The same tar, plain and compressed: the two read paths.
fn both(tar: Tar) -> [(&'static str, Vec<u8>); 2] {
    [
        ("many.tar", tar.clone().finish()),
        ("many.tar.gz", tar.gz()),
    ]
}

#[test]
fn one_top_level_item_is_extracted_in_place() {
    let tar = Tar::new()
        .dir("./root/")
        .file("./root/a", "a")
        .file("root/b/c", "c");
    for (name, bytes) in both(tar) {
        let fixture = Fixture::new();
        let outcome = auto(&fixture, name, &bytes);
        assert!(outcome.is_success(), "{outcome:?}");
        assert_eq!(fixture.names(), ["root", "root/a", "root/b", "root/b/c"]);
        assert_eq!(outcome.report.destination, Some(fixture.out()));
        let top = outcome.report.top_level.unwrap();
        assert_eq!((top.name.to_str(), top.is_directory), (Some("root"), true));
    }
}

#[test]
fn several_top_level_items_get_a_folder_however_late_the_second_is() {
    let mut tar = Tar::new().dir("src/");
    for i in 0..100 {
        tar = tar.file(format!("src/{i}"), "x");
    }
    tar = tar.file("LICENSE", "l");
    for (name, bytes) in both(tar) {
        let fixture = Fixture::new();
        let outcome = auto(&fixture, name, &bytes);
        assert!(outcome.is_success(), "{outcome:?}");
        let names = fixture.names();
        assert_eq!(names.len(), 103, "{names:?}");
        assert!(names.iter().all(|n| n == "many" || n.starts_with("many/")));
        assert_eq!(fixture.read("many/src/99"), "x");
        assert_eq!(fixture.read("many/LICENSE"), "l");
        assert_eq!(outcome.report.destination, Some(fixture.out().join("many")));
        assert_eq!(outcome.report.top_level, None);
        assert_eq!(outcome.report.files, 101);
    }
}

#[test]
fn an_item_already_there_is_neither_moved_nor_touched() {
    let tar = Tar::new().file("src/new", "new").file("LICENSE", "l");
    let fixture = Fixture::new();
    fixture.existing("src/users", "theirs");
    let outcome = auto(&fixture, "many.tar", &tar.finish());
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(
        fixture.names(),
        [
            "many",
            "many/LICENSE",
            "many/src",
            "many/src/new",
            "src",
            "src/users"
        ]
    );
}

#[test]
fn a_file_in_the_way_in_the_folder_is_a_conflict_where_it_really_is() {
    let tar = Tar::new()
        .file("src/a.txt", "new")
        .file("LICENSE", "l")
        .finish();
    let fixture = Fixture::new();
    fixture.existing("many/src/a.txt", "theirs");
    let outcome = auto(&fixture, "many.tar", &tar);
    assert_eq!(failures(&outcome), [("src/a.txt", ErrorKind::Exists)]);
    assert_eq!(fixture.read("many/src/a.txt"), "theirs");
    assert_eq!(fixture.read("many/LICENSE"), "l");
    assert!(!fixture.out().join("src").exists());

    let outcome = auto_with(&fixture, "many.tar", &tar, |o| {
        o.overwrite = Overwrite::Replace;
    });
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(fixture.read("many/src/a.txt"), "new");
}

#[test]
fn a_folder_named_like_its_one_item_still_gets_that_item() {
    let tops: &[&str] = if cfg!(any(windows, target_os = "macos")) {
        &["photos", "Photos"]
    } else {
        &["photos"]
    };
    for top in tops {
        let tar = Tar::new()
            .file(format!("{top}/a.jpg"), "a")
            .file("LICENSE", "l");
        let fixture = Fixture::new();
        let outcome = auto(&fixture, "photos.tar", &tar.finish());
        assert!(outcome.is_success(), "{outcome:?}");
        assert_eq!(
            fixture.names(),
            [
                "photos".to_owned(),
                "photos/LICENSE".to_owned(),
                format!("photos/{top}"),
                format!("photos/{top}/a.jpg"),
            ]
        );
    }
}

#[test]
fn layout_counts_names_after_stripping_and_refusing() {
    let tar = Tar::new()
        .file("root/a", "a")
        .file("root/b", "b")
        .file("../refused", "x");
    let fixture = Fixture::new();
    let outcome = auto(&fixture, "a.tar", &tar.clone().finish());
    assert_eq!(fixture.names(), ["root", "root/a", "root/b"]);
    assert_eq!(outcome.report.failed, 1);

    let fixture = Fixture::new();
    let outcome = auto_with(&fixture, "a.tar", &tar.finish(), |o| o.strip_components = 1);
    assert_eq!(fixture.names(), ["a", "a/a", "a/b"]);
    assert_eq!(outcome.report.failed, 1);
}

#[test]
fn nothing_to_write_creates_nothing() {
    for bytes in [
        Tar::new().finish(),
        Tar::new().dir(".").finish(),
        Tar::new().file("../only", "x").finish(),
    ] {
        let fixture = Fixture::new();
        let outcome = auto(&fixture, "empty.tar", &bytes);
        assert!(outcome.error.is_none(), "{outcome:?}");
        assert!(!fixture.out().exists());
    }
}

#[test]
fn a_link_where_the_folder_would_go_is_not_followed() {
    let fixture = Fixture::new();
    let elsewhere = fixture.root().join("in/elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::create_dir(fixture.out()).unwrap();
    link_dir(&elsewhere, &fixture.out().join("many")).unwrap();
    let tar = Tar::new().file("a", "a").file("b", "b");
    for (name, bytes) in both(tar) {
        auto(&fixture, name, &bytes);
        assert_eq!(tree(&elsewhere).len(), 0, "{name}");
    }
}

/// Answers every conflict the same way and keeps what it was asked.
struct Answer {
    resolution: Resolution,
    asked: Mutex<Vec<(String, u64, Option<u64>)>>,
    paths: Mutex<Vec<std::path::PathBuf>>,
}

impl ConflictResolver for Answer {
    fn resolve(&self, conflict: &Conflict<'_>) -> Resolution {
        self.asked.lock().unwrap().push((
            conflict.entry_path.to_owned(),
            conflict.existing_size,
            conflict.entry_size,
        ));
        self.paths.lock().unwrap().push(conflict.path.to_owned());
        self.resolution
    }
}

#[test]
fn a_resolver_is_asked_about_each_file_in_the_way() {
    let tar = Tar::new()
        .file("a", "new")
        .file("b", "new")
        .dir("c")
        .file("d", "new");
    let bytes = tar.finish();
    for (resolution, expected, renamed, skipped) in [
        (Resolution::Skip, "old", 0, 1),
        (Resolution::Replace, "new", 0, 0),
        (Resolution::Rename, "old", 1, 0),
    ] {
        let fixture = Fixture::new();
        fixture.existing("a", "old");
        fixture.existing("c", "a file where a folder goes");
        fs::create_dir(fixture.out().join("d")).unwrap();
        let answer = Arc::new(Answer {
            resolution,
            asked: Mutex::default(),
            paths: Mutex::default(),
        });
        let archive = fixture.archive("a.tar", &bytes);
        let outcome = fixture.overwriting(&archive, Overwrite::Ask(answer.clone()));

        // Folders are never asked about.
        assert_eq!(*answer.asked.lock().unwrap(), [("a".into(), 3, Some(3))]);
        // The destination as it was given, not as the file system resolves it.
        assert_eq!(*answer.paths.lock().unwrap(), [fixture.out().join("a")]);
        assert_eq!(fixture.read("a"), expected);
        assert_eq!(outcome.report.renamed, renamed);
        assert_eq!(outcome.report.skipped, skipped);
        let failed = failures(&outcome);
        assert!(failed.contains(&("c", ErrorKind::Exists)), "{failed:?}");
        assert!(failed.contains(&("d", ErrorKind::Exists)), "{failed:?}");
    }
}

#[test]
fn cancel_from_the_resolver_stops_the_job() {
    let fixture = Fixture::new();
    fixture.existing("a", "old");
    let answer = Arc::new(Answer {
        resolution: Resolution::Cancel,
        asked: Mutex::default(),
        paths: Mutex::default(),
    });
    let bytes = Tar::new().file("a", "new").file("b", "new").finish();
    let outcome = fixture.overwriting(&fixture.archive("a.tar", &bytes), Overwrite::Ask(answer));
    assert_eq!(error_kind(&outcome), Some(ErrorKind::Cancelled));
    assert_eq!(fixture.read("a"), "old");
    assert_eq!(failures(&outcome), []);
    assert_eq!(outcome.report.failed, 0);
}

#[test]
fn rename_takes_the_first_free_number() {
    let fixture = Fixture::new();
    fixture.existing("a.txt", "old");
    fixture.existing("a (1).txt", "old");
    let bytes = Tar::new().file("a.txt", "new").finish();
    let outcome = fixture.overwriting(&fixture.archive("a.tar", &bytes), Overwrite::Rename);
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(fixture.read("a (2).txt"), "new");
    let top = outcome.report.top_level.unwrap();
    assert_eq!(top.name.to_str(), Some("a (2).txt"));
}

#[test]
fn selection_by_index_and_by_predicate() {
    let tar = Tar::new()
        .file("a", "a")
        .file("b", "b")
        .file("c", "c")
        .finish();
    let by_name: Selection =
        Selection::Filter(Arc::new(|entry: &Entry| entry.path.as_str() != "b"));
    for (selection, names) in [
        (Selection::Indices(BTreeSet::from([1])), vec!["b"]),
        (by_name, vec!["a", "c"]),
    ] {
        let fixture = Fixture::new();
        let path = fixture.archive("a.tar", &tar);
        let job = JobContext::new();
        let mut archive = engine::open(&path, &job).unwrap();
        let options = SinkOptions::for_archive(archive.as_ref());
        let destination = Destination::Folder(fixture.out());
        let outcome = engine::extract(archive.as_mut(), &destination, &selection, options, &job);
        assert!(outcome.is_success(), "{outcome:?}");
        assert_eq!(fixture.names(), names);
    }
}

#[derive(Default)]
struct Events {
    all: bool,
    seen: Mutex<Vec<String>>,
}

impl Observer for Events {
    fn entry(&self, event: &EntryEvent<'_>) {
        let status = match event.status {
            EntryStatus::Done { output } => format!("done {}", output.is_some()),
            EntryStatus::Renamed { .. } => "renamed".into(),
            EntryStatus::Skipped => "skipped".into(),
            EntryStatus::Failed(error) => format!("failed {}", error.kind().as_str()),
        };
        self.seen
            .lock()
            .unwrap()
            .push(format!("{} {} {status}", event.index, event.path));
    }

    fn wants_all(&self) -> bool {
        self.all
    }
}

#[test]
fn successes_are_reported_only_on_request() {
    let tar = Tar::new().file("a", "a").file("../b", "b").finish();
    for (all, expected) in [
        (false, vec!["1 ../b failed unsafe_name"]),
        (true, vec!["0 a done true", "1 ../b failed unsafe_name"]),
    ] {
        let fixture = Fixture::new();
        let events = Arc::new(Events {
            all,
            ..Events::default()
        });
        fixture.run_with(
            &fixture.archive("a.tar", &tar),
            &JobContext::new().with_threads(1),
            |o| o.observer = Some(events.clone()),
        );
        assert_eq!(*events.seen.lock().unwrap(), expected);
    }
}

#[test]
fn testing_decodes_everything_and_writes_nothing() {
    let tar = Tar::new()
        .file("a", "data")
        .file("../unsafe", "x")
        .symlink("l", "a")
        .gz();
    let fixture = Fixture::new();
    let path = fixture.archive("a.tar.gz", &tar);
    let job = JobContext::new();
    let mut archive = engine::open(&path, &job).unwrap();
    assert!(archive.verifies_content());
    let options = SinkOptions::for_archive(archive.as_ref());
    let outcome = engine::test(archive.as_mut(), &Selection::All, options, &job);
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(outcome.report.files, 2);
    assert_eq!(outcome.report.unsafe_entries, 1);
    assert_eq!(outcome.report.bytes, 5);
    assert!(!fixture.out().exists());

    let mut damaged = tar.clone();
    let at = damaged.len() - 6;
    damaged[at] ^= 1;
    let path = fixture.archive("b.tar.gz", &damaged);
    let mut archive = engine::open(&path, &job).unwrap();
    let options = SinkOptions::for_archive(archive.as_ref());
    let outcome = engine::test(archive.as_mut(), &Selection::All, options, &job);
    assert_eq!(error_kind(&outcome), Some(ErrorKind::Corrupt));
}

/// Writes into a buffer the test can look at afterwards.
#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Vec<u8>>>);

impl Write for Shared {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_stream_sink_gets_file_contents_in_archive_order() {
    let mut tar = Tar::new().dir("d").symlink("d/l", "x");
    let mut expected = Vec::new();
    for i in 0..200 {
        let data = format!("{i},").repeat(i % 13);
        expected.extend_from_slice(data.as_bytes());
        tar = tar.file(format!("d/{}", i % 7), data);
    }
    let fixture = Fixture::new();
    let path = fixture.archive("a.tar", &tar.finish());
    let job = JobContext::new().with_threads(8);
    let mut archive = engine::open(&path, &job).unwrap();
    let output = Shared::default();
    let options = SinkOptions::for_archive(archive.as_ref());
    let sink = Sink::stream(Box::new(output.clone()), options, &job);
    let outcome = engine::run(archive.as_mut(), &job, &Selection::All, sink);
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(*output.0.lock().unwrap(), expected);
}

#[test]
fn tar_tar_gz_and_gzip_can_be_read_from_a_stream() {
    let tar = Tar::new().file("d/a", "data");
    for (bytes, format, names) in [
        (tar.clone().finish(), Format::Tar, vec!["d", "d/a"]),
        (tar.gz(), Format::TarGz, vec!["d", "d/a"]),
        (gzip::compress(b"data"), Format::Gzip, vec!["data"]),
        (
            gzip::compress_named("../../etc/y", b"data"),
            Format::Gzip,
            vec!["y"],
        ),
    ] {
        let fixture = Fixture::new();
        let job = JobContext::new();
        let mut archive = engine::open_stream(Box::new(Cursor::new(bytes)), &job).unwrap();
        assert_eq!(archive.format(), format);
        assert_eq!(archive.path(), None);
        let options = SinkOptions::for_archive(archive.as_ref());
        let destination = Destination::Folder(fixture.out());
        let outcome = engine::extract(
            archive.as_mut(),
            &destination,
            &Selection::All,
            options,
            &job,
        );
        assert!(outcome.is_success(), "{outcome:?}");
        assert_eq!(fixture.names(), names);
    }
    let zip = b"PK\x03\x04 and so on".to_vec();
    let error = engine::open_stream(Box::new(Cursor::new(zip)), &JobContext::new()).err();
    assert_eq!(error.unwrap().kind(), ErrorKind::NeedsSeek);
}

#[test]
fn content_decides_the_format() {
    let fixture = Fixture::new();
    let tar = Tar::new().file("a", "a");
    let detect = |name: &str, bytes: &[u8]| engine::detect(&fixture.archive(name, bytes));
    assert_eq!(detect("a.zip", &tar.clone().finish()).unwrap(), Format::Tar);
    assert_eq!(detect("b.zip", &tar.gz()).unwrap(), Format::TarGz);
    assert_eq!(detect("c", &gzip::compress(b"x")).unwrap(), Format::Gzip);
    assert_eq!(detect("e.tar", &[0; 10240]).unwrap(), Format::Tar);
    for (name, bytes, format) in [
        ("a.zip", &b"PK\x03\x04"[..], Format::Zip),
        ("a.bin", b"7z\xbc\xaf\x27\x1c", Format::SevenZ),
        ("a.zip", b"Rar!\x1a\x07\x01\x00", Format::Rar),
    ] {
        assert_eq!(detect(name, bytes).unwrap(), format);
    }
    for (bytes, guess) in [
        (&b"<!doctype html>"[..], Some(Guess::WebPage)),
        (b"", Some(Guess::Empty)),
        (b"\x01\x02", None),
    ] {
        match detect("page.zip", bytes) {
            Err(engine::Error::NotAnArchive { looks_like }) => assert_eq!(looks_like, guess),
            other => panic!("{other:?}"),
        }
    }
    let mut iso = vec![0; 0x9000];
    iso[0x8001..0x8006].copy_from_slice(b"CD001");
    for (bytes, name) in [(&b"\xfd7zXZ\0"[..], "xz"), (&iso, "ISO")] {
        match detect("a.tar", bytes) {
            Err(engine::Error::UnsupportedFormat { format }) => assert_eq!(format, name),
            other => panic!("{other:?}"),
        }
    }
    let kind = |path: &Path| engine::detect(path).unwrap_err().kind();
    assert_eq!(kind(&fixture.root().join("none")), ErrorKind::NotFound);
    assert_eq!(kind(fixture.root()), ErrorKind::IsDirectory);
}

#[test]
fn formats_without_a_backend_say_so() {
    for (bytes, name) in [
        (&b"PK\x03\x04"[..], "zip"),
        (b"7z\xbc\xaf\x27\x1c", "7z"),
        (b"Rar!\x1a\x07\x00", "rar"),
    ] {
        if name == "rar" && cfg!(feature = "rar") {
            continue;
        }
        let fixture = Fixture::new();
        let job = JobContext::new();
        match engine::open(&fixture.archive("a", bytes), &job) {
            Err(engine::Error::UnsupportedFormat { format }) => assert_eq!(format, name),
            other => panic!("{:?}", other.err()),
        }
    }
}

#[test]
fn trailing_data_after_gzip_is_a_warning() {
    for bytes in [
        [gzip::compress(b"data"), b"junk".to_vec()].concat(),
        [Tar::new().file("a", "data").gz(), b"junk".to_vec()].concat(),
    ] {
        let fixture = Fixture::new();
        let job = JobContext::new();
        let outcome = fixture.run_with(&fixture.archive("a.gz", &bytes), &job, |_| {});
        assert!(outcome.is_success(), "{outcome:?}");
        assert_eq!(job.take_warnings(), [Warning::TrailingData]);
    }
}

#[test]
fn listing_stops_at_a_limit_and_can_be_stopped() {
    let tar = Tar::new()
        .file("a", "a")
        .file("b", "b")
        .file("c", "c")
        .finish();
    let fixture = Fixture::new();
    let path = fixture.archive("a.tar", &tar);
    let job = JobContext::new();
    let mut archive = engine::open(&path, &job).unwrap();
    let limits = engine::Limits {
        max_entries: Some(2),
        ..engine::Limits::default()
    };
    let mut seen = 0;
    let error = engine::list(archive.as_mut(), &job, &limits, &mut |_| {
        seen += 1;
        ControlFlow::Continue(())
    });
    assert_eq!(error.unwrap_err().kind(), ErrorKind::LimitExceeded);
    assert_eq!(seen, 2);

    // And the same open archive can then be extracted.
    let mut first = None;
    archive
        .list(&job, &mut |entry| {
            first = Some(entry.path.as_str().to_owned());
            ControlFlow::Break(())
        })
        .unwrap();
    assert_eq!(first.as_deref(), Some("a"));
}

#[test]
fn declared_sizes_over_a_limit_write_nothing() {
    let tar = Tar::new().file("a", "1234").file("b", "5678");
    for (name, bytes) in both(tar) {
        let fixture = Fixture::new();
        // Something with the folder's name makes the layout be read first.
        fixture.existing("many/x", "old");
        let outcome = auto_with(&fixture, name, &bytes, |o| {
            o.limits.max_total_bytes = Some(6);
        });
        assert_eq!(
            error_kind(&outcome),
            Some(ErrorKind::LimitExceeded),
            "{name}"
        );
        assert_eq!(fixture.names(), ["many", "many/x"], "{name}");
    }

    // A single entry that declares too much is stopped before it is created.
    let fixture = Fixture::new();
    let tar = Tar::new().file("big", "12345678").finish();
    let job = JobContext::new();
    let outcome = fixture.run_with(&fixture.archive("a.tar", &tar), &job, |o| {
        o.limits.max_total_bytes = Some(6);
    });
    assert_eq!(error_kind(&outcome), Some(ErrorKind::LimitExceeded));
    assert!(fixture.names().is_empty());
}

#[test]
fn modification_times_are_restored() {
    let tar = Tar::new()
        .member(Member::new(tar::FILE, "d/f").mtime(1_000_000_000))
        .member(Member::new(tar::DIRECTORY, "d").mtime(1_100_000_000));
    let fixture = Fixture::new();
    fixture.run(&fixture.archive("a.tar", &tar.finish()));
    for (name, seconds) in [("d/f", 1_000_000_000), ("d", 1_100_000_000)] {
        let modified = fs::metadata(fixture.out().join(name))
            .unwrap()
            .modified()
            .unwrap();
        let since = modified.duration_since(std::time::UNIX_EPOCH).unwrap();
        assert_eq!(since.as_secs(), seconds, "{name}");
    }
}

/// Several workers, each writing whole files, as a ZIP backend does.
#[test]
fn many_workers_can_each_write_whole_files() {
    for threads in [1, 16] {
        let fixture = Fixture::new();
        let job = JobContext::new().with_threads(threads);
        let sink = Sink::extract(&fixture.out(), SinkOptions::default(), &job).unwrap();
        let count = 500;
        let done = AtomicU32::new(0);
        let tickets: Vec<_> = (0..count)
            .filter_map(|i| {
                // Every tenth path repeats, so that workers have to wait.
                let name = format!("d{}/f{}", i % 9, if i % 10 == 0 { 0 } else { i });
                let entry = Entry::new(i, EntryPath::from(name.as_str()), EntryKind::File);
                let ticket = sink.claim(&entry).unwrap()?;
                Some((i, ticket))
            })
            .collect();
        engine::schedule::run_ordered(threads, tickets, |(i, ticket)| {
            let mut writer = sink.open(ticket)?;
            writer.write_all(format!("{i}").as_bytes()).unwrap();
            done.fetch_add(1, Ordering::Relaxed);
            writer.finish()
        })
        .unwrap();
        let outcome = sink.finish(Ok(()));
        assert!(outcome.error.is_none());
        assert_eq!(done.into_inner(), 500);
        assert_eq!(outcome.report.files + outcome.report.failed, 500);
        // The first of each repeated path wins, whatever the timing.
        for d in 0..9 {
            let first = (0..count).find(|i| i % 10 == 0 && i % 9 == d).unwrap();
            assert_eq!(fixture.read(&format!("d{d}/f0")), first.to_string());
        }
    }
}

/// One decoder feeding many files through the pipeline.
#[test]
fn one_producer_can_feed_many_files() {
    for (threads, budget) in [(1, 1 << 20), (8, 1 << 20), (16, 1 << 30)] {
        let mut tar = Tar::new();
        let mut files = Vec::new();
        for i in 0..300usize {
            let data: Vec<u8> = (0..(i * 7919) % 700_000 / (1 + i % 5))
                .map(|n| (n * 31 + i) as u8)
                .collect();
            tar = tar.file(format!("{}/{i}", i % 4), &data);
            files.push(data);
        }
        let fixture = Fixture::new();
        let job = JobContext::new()
            .with_threads(threads)
            .with_memory_budget(budget);
        let outcome = fixture.run_with(&fixture.archive("a.tar.gz", &tar.gz()), &job, |_| {});
        assert!(outcome.is_success(), "{outcome:?}");
        for (i, data) in files.iter().enumerate() {
            let found = fs::read(fixture.out().join(format!("{}/{i}", i % 4))).unwrap();
            assert!(found == *data, "file {i} with {threads} threads");
        }
        assert_eq!(job.memory().available(), job.memory().total());
    }
}

/// Holds the first extracted file open, without letting it be moved or deleted,
/// for as long as `release` says.
#[cfg(windows)]
struct Hold {
    release: Option<std::time::Duration>,
    held: Mutex<Option<fs::File>>,
}

#[cfg(windows)]
struct Holder(Arc<Hold>, std::path::PathBuf);

#[cfg(windows)]
impl Observer for Holder {
    fn entry(&self, event: &EntryEvent<'_>) {
        use std::os::windows::fs::OpenOptionsExt;

        let EntryStatus::Done {
            output: Some(output),
        } = event.status
        else {
            return;
        };
        if event.index != 0 {
            return;
        }
        // Shared for reading and writing, not for deleting.
        let file = fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(self.1.join(output))
            .unwrap();
        *self.0.held.lock().unwrap() = Some(file);
        if let Some(after) = self.0.release {
            let hold = self.0.clone();
            std::thread::spawn(move || {
                std::thread::sleep(after);
                hold.held.lock().unwrap().take();
            });
        }
    }

    fn wants_all(&self) -> bool {
        true
    }
}

#[cfg(windows)]
#[test]
fn row73_a_move_waits_for_a_file_held_open_and_gives_up_in_time() {
    let mut tar = Tar::new().file("src/held", "h").file("src/other", "o");
    tar = tar.file("LICENSE", "l");
    let run = |release| {
        let fixture = Fixture::new();
        let hold = Arc::new(Hold {
            release,
            held: Mutex::default(),
        });
        let outcome = auto_with(&fixture, "many.tar", &tar.clone().finish(), |o| {
            o.observer = Some(Arc::new(Holder(hold.clone(), fixture.out())));
        });
        (fixture, outcome, hold)
    };

    let (fixture, outcome, _hold) = run(Some(std::time::Duration::from_millis(500)));
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(
        fixture.names(),
        [
            "many",
            "many/LICENSE",
            "many/src",
            "many/src/held",
            "many/src/other"
        ]
    );

    let (fixture, outcome, hold) = run(None);
    match &outcome.error {
        Some(engine::Error::Io { op, path, .. }) => {
            assert_eq!(*op, engine::IoOp::Remove);
            assert_eq!(*path, fixture.out().join("src").join("held"));
        }
        other => panic!("{other:?}"),
    }
    // Everything that could be removed was.
    assert_eq!(fixture.names(), ["src", "src/held"]);
    hold.held.lock().unwrap().take();
}

#[test]
fn a_rejected_entry_touches_nothing() {
    let fixture = Fixture::new();
    fixture.existing("locked", "old");
    let job = JobContext::new();
    let options = SinkOptions {
        overwrite: Overwrite::Replace,
        ..SinkOptions::default()
    };
    let sink = Sink::extract(&fixture.out(), options, &job).unwrap();
    let entry = Entry::new(0, EntryPath::from("locked"), EntryKind::File);
    let ticket = sink.claim(&entry).unwrap().unwrap();
    sink.reject(ticket, engine::Error::PasswordRequired);
    // The next entry of the same name does not wait for the rejected one.
    let entry = Entry::new(1, EntryPath::from("LOCKED"), EntryKind::Directory);
    let ticket = sink.claim(&entry).unwrap().unwrap();
    sink.reject(ticket, engine::Error::PasswordRequired);
    let outcome = sink.finish(Ok(()));
    assert_eq!(outcome.report.failed, 2);
    assert_eq!(fixture.read("locked"), "old");
}

/// A big entry of zeros, then a small one that is wanted.
fn bomb() -> Tar {
    Tar::new()
        .file("zeros", vec![0; 8_000_000])
        .file("x", "wanted")
}

fn strict() -> engine::Limits {
    engine::Limits {
        max_ratio: Some(100),
        ratio_grace_bytes: 1_000_000,
        ..engine::Limits::default()
    }
}

fn only_x() -> Selection {
    Selection::Filter(Arc::new(|entry: &Entry| entry.path.as_str() == "x"))
}

/// Extracts only `x` to `destination` within `limits`.
fn extract_x(
    mut archive: Box<dyn engine::Archive>,
    destination: Destination,
    limits: engine::Limits,
) -> Outcome {
    let mut options = SinkOptions::for_archive(archive.as_ref());
    options.limits = limits;
    let job = JobContext::new();
    engine::extract(archive.as_mut(), &destination, &only_x(), options, &job)
}

#[test]
fn data_a_selection_skips_counts_against_the_limits() {
    let total = engine::Limits {
        max_total_bytes: Some(1_000_000),
        ..engine::Limits::default()
    };
    let job = JobContext::new();
    for limits in [strict(), total] {
        let fixture = Fixture::new();
        let path = fixture.archive("bomb.tar.gz", &bomb().gz());
        for destination in [
            Destination::Folder(fixture.out()),
            Destination::Auto {
                base: fixture.out(),
                folder: "bomb".into(),
            },
        ] {
            let archive = engine::open(&path, &job).unwrap();
            let outcome = extract_x(archive, destination, limits);
            assert_eq!(error_kind(&outcome), Some(ErrorKind::LimitExceeded));
            assert!(fixture.names().is_empty(), "{:?}", fixture.names());
        }

        // From a stream it can only be noticed once decoded.
        let reader = Box::new(Cursor::new(bomb().gz()));
        let archive = engine::open_stream(reader, &job).unwrap();
        let outcome = extract_x(archive, Destination::Folder(fixture.out()), limits);
        assert_eq!(error_kind(&outcome), Some(ErrorKind::LimitExceeded));
    }

    // A plain tar is sought past, not decoded.
    let fixture = Fixture::new();
    let path = fixture.archive("a.tar", &bomb().finish());
    let archive = engine::open(&path, &job).unwrap();
    let outcome = extract_x(archive, Destination::Folder(fixture.out()), total);
    assert!(outcome.is_success(), "{outcome:?}");
}

#[test]
fn listing_a_bomb_stops() {
    let last = Tar::new().file("zeros", vec![0; 8_000_000]);
    for tar in [bomb(), last] {
        let fixture = Fixture::new();
        let job = JobContext::new();
        let list = |archive: &mut dyn engine::Archive| {
            engine::list(archive, &job, &strict(), &mut |_| ControlFlow::Continue(()))
                .map_err(|e| e.kind())
        };
        let path = fixture.archive("bomb.tar.gz", &tar.clone().gz());
        let mut archive = engine::open(&path, &job).unwrap();
        assert_eq!(list(archive.as_mut()), Err(ErrorKind::LimitExceeded));

        let reader = Box::new(Cursor::new(tar.gz()));
        let mut archive = engine::open_stream(reader, &job).unwrap();
        assert_eq!(list(archive.as_mut()), Err(ErrorKind::LimitExceeded));
    }
}

#[test]
fn entries_a_selection_skips_count_against_the_entry_limit() {
    let tar = Tar::new().file("a", "").file("b", "").file("x", "");
    let limits = engine::Limits {
        max_entries: Some(2),
        ..engine::Limits::default()
    };
    for (name, bytes) in both(tar) {
        let fixture = Fixture::new();
        let path = fixture.archive(name, &bytes);
        let archive = engine::open(&path, &JobContext::new()).unwrap();
        let outcome = extract_x(archive, Destination::Folder(fixture.out()), limits);
        assert_eq!(
            error_kind(&outcome),
            Some(ErrorKind::LimitExceeded),
            "{name}"
        );
        assert!(fixture.names().is_empty());
    }
}

/// Where the system says two names are one file.
#[cfg(unix)]
fn file_identity(path: &Path) -> (u64, u64, u64) {
    use std::os::unix::fs::MetadataExt;

    let metadata = fs::metadata(path).unwrap();
    (metadata.dev(), metadata.ino(), metadata.nlink())
}

#[cfg(windows)]
fn file_identity(path: &Path) -> (u64, u64, u64) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };

    let file = fs::File::open(path).unwrap();
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is open for the whole call and the pointer is to a live
    // structure of the right type. The standard library's own accessors for
    // these fields are not stable.
    #[allow(unsafe_code)]
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
    assert_ne!(ok, 0, "{}", io::Error::last_os_error());
    let index = u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow);
    (
        info.dwVolumeSerialNumber.into(),
        index,
        info.nNumberOfLinks.into(),
    )
}

#[test]
fn a_hard_link_is_the_same_file() {
    let tar = Tar::new()
        .file("d/first", "data")
        .hardlink("second", "d/first")
        .hardlink("third", "second")
        .file("apart", "data");
    for (name, bytes) in both(tar) {
        let fixture = Fixture::new();
        let outcome = fixture.run(&fixture.archive(name, &bytes));
        assert!(outcome.is_success(), "{outcome:?}");
        let identity = |file: &str| file_identity(&fixture.out().join(file));
        let first = identity("d/first");
        assert_eq!(first.2, 3, "three names for it");
        assert_eq!(identity("second"), first);
        assert_eq!(identity("third"), first);
        let apart = identity("apart");
        assert_eq!(apart.2, 1);
        assert_ne!(apart.1, first.1);
    }
}

/// Names that are not UTF-8, which tar allows: bytes as they are.
fn latin1() -> Tar {
    Tar::new()
        .file(b"caf\xe9.txt", "one")
        .file(b"caf\xe8.txt", "two")
        .file(b"d\xff/f", "three")
        .file("plain", "four")
}

#[cfg(target_os = "linux")]
#[test]
fn names_that_are_not_utf8_keep_their_bytes() {
    use std::os::unix::ffi::OsStrExt;

    let fixture = Fixture::new();
    let outcome = fixture.run(&fixture.archive("a.tar", &latin1().finish()));
    assert!(outcome.is_success(), "{outcome:?}");
    let mut names: Vec<Vec<u8>> = fs::read_dir(fixture.out())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().as_bytes().to_vec())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [&b"caf\xe8.txt"[..], b"caf\xe9.txt", b"d\xff", b"plain"]
    );
    let inside = std::ffi::OsStr::from_bytes(b"d\xff/f");
    assert_eq!(
        fs::read_to_string(fixture.out().join(inside)).unwrap(),
        "three"
    );
}

/// Windows names are UTF-16, so the bytes are shown as U+FFFD. Two names that
/// end up the same are a clash like any other.
#[cfg(windows)]
#[test]
fn names_that_are_not_utf8_are_replaced_on_windows() {
    let fixture = Fixture::new();
    let outcome = fixture.run(&fixture.archive("a.tar", &latin1().finish()));
    assert_eq!(
        fixture.names(),
        ["caf\u{fffd}.txt", "d\u{fffd}", "d\u{fffd}/f", "plain"]
    );
    assert_eq!(fixture.read("caf\u{fffd}.txt"), "one");
    assert_eq!(failures(&outcome).len(), 1, "{outcome:?}");
    assert_eq!(failures(&outcome)[0].1, ErrorKind::Exists);
}

/// APFS refuses such names: each entry fails saying why, and the rest go on.
#[cfg(target_os = "macos")]
#[test]
fn names_that_are_not_utf8_fail_one_by_one_where_refused() {
    let fixture = Fixture::new();
    let outcome = fixture.run(&fixture.archive("a.tar", &latin1().finish()));
    assert!(outcome.error.is_none(), "{outcome:?}");
    assert_eq!(fixture.read("plain"), "four");
    // A file system that takes any bytes is also right.
    if outcome.report.failed == 0 {
        return skip("this file system takes names that are not UTF-8");
    }
    assert_eq!(outcome.report.failed, 3, "{outcome:?}");
    for failure in &outcome.report.failures {
        assert_eq!(failure.error.kind(), ErrorKind::Io, "{failure:?}");
        assert!(failure.error.to_string().contains("UTF-8"), "{failure:?}");
    }
    assert_eq!(fixture.names(), ["plain"]);
}

#[cfg(unix)]
#[test]
fn ordinary_modes_survive() {
    use std::os::unix::fs::PermissionsExt;

    let mode_of = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o7777;
    let fixture = Fixture::new();
    // What the umask leaves of everything.
    let allowed = {
        use std::os::unix::fs::OpenOptionsExt;
        let probe = fixture.root().join("in/probe");
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o777)
            .open(&probe)
            .unwrap();
        mode_of(&probe)
    };
    let modes = [0o755, 0o600, 0o644, 0o400, 0o700, 0o444];
    let mut tar = Tar::new().member(Member::new(tar::DIRECTORY, "private").mode(0o700));
    for mode in modes {
        tar = tar.member(Member::new(tar::FILE, format!("f{mode:o}")).mode(mode));
    }
    let outcome = fixture.run(&fixture.archive("a.tar", &tar.finish()));
    assert!(outcome.is_success(), "{outcome:?}");
    for mode in modes {
        let found = mode_of(&fixture.out().join(format!("f{mode:o}")));
        assert_eq!(found, mode & allowed, "{mode:o}");
    }
    let found = mode_of(&fixture.out().join("private"));
    assert_eq!(found & 0o777, 0o700 & allowed);
}
