//! 7z, with archives from the testkit's writer: every method, the shapes an
//! archive takes, and headers that lie. Archives made by 7-Zip itself are in
//! `sevenz_7zip.rs`.

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use common::*;
use engine::{
    Destination, Entry, EntryKind, Error, ErrorKind, JobContext, Limit, Password, PasswordProvider,
    PasswordReply, PasswordRequest, Selection, SinkOptions,
};
use tinker_archive_testkit::sevenz::{Bcj as Filter, Coding, SevenZ, fix_checksums, header_range};

/// Text with some x86 calls in it, so that the filters have work to do.
fn sample(seed: u64, length: usize) -> Vec<u8> {
    let words = [
        "solid", "block", "stream", "filter", "header", "the", "of", "a",
    ];
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut out = Vec::with_capacity(length + 16);
    while out.len() < length {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        if state.is_multiple_of(11) {
            out.push(0xE8);
            out.extend_from_slice(&((state >> 20) as u32 & 0xFFFF).to_le_bytes());
        } else {
            out.extend_from_slice(words[(state % 8) as usize].as_bytes());
            out.extend_from_slice(format!(" {} ", state % 1000).as_bytes());
        }
    }
    out.truncate(length);
    out
}

fn files() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("one.txt", sample(1, 3_000)),
        ("dir/two.bin", sample(2, 70_000)),
        ("dir/three.txt", sample(3, 17)),
    ]
}

/// Passwords in turn, counting the questions.
struct Passwords {
    answers: Vec<&'static str>,
    asked: AtomicU32,
}

impl PasswordProvider for Passwords {
    fn password(&self, _: &PasswordRequest<'_>) -> PasswordReply {
        let n = self.asked.fetch_add(1, Ordering::Relaxed) as usize;
        match self.answers.get(n) {
            Some(answer) => PasswordReply::Password(Password::new(*answer)),
            None => PasswordReply::GiveUp,
        }
    }
}

fn passwords(answers: &[&'static str]) -> Arc<Passwords> {
    Arc::new(Passwords {
        answers: answers.to_vec(),
        asked: AtomicU32::new(0),
    })
}

fn with(answers: &[&'static str]) -> JobContext {
    JobContext::new().with_password_provider(passwords(answers))
}

fn entries(path: &std::path::Path, job: &JobContext) -> Vec<Entry> {
    let mut archive = engine::open(path, job).unwrap();
    let mut entries = Vec::new();
    archive
        .list(job, &mut |entry| {
            entries.push(entry.clone());
            ControlFlow::Continue(())
        })
        .unwrap();
    entries
}

/// Extracts and checks that exactly `files` came out.
fn extracts(bytes: &[u8], files: &[(&str, Vec<u8>)], job: &JobContext, what: &str) {
    let fixture = Fixture::new();
    let outcome = fixture.run_with(&fixture.archive("a.7z", bytes), job, |_| {});
    assert!(
        outcome.is_success(),
        "{what}: {:?} {:?}",
        outcome.error,
        outcome.report.failures
    );
    let tree = fixture.tree();
    for (name, content) in files {
        assert_eq!(
            tree.get(*name),
            Some(&Node::File(content.clone())),
            "{what}: {name}"
        );
    }
    fixture.assert_contained();
}

fn chains() -> Vec<(&'static str, Vec<Coding>)> {
    use Coding::*;
    let mut chains = vec![
        ("copy", vec![Copy]),
        ("lzma", vec![Lzma]),
        ("lzma2", vec![Lzma2]),
        ("lzma2", vec![Lzma2Parts(4)]),
        ("ppmd", vec![Ppmd]),
        ("bzip2", vec![Bzip2]),
        ("deflate", vec![Deflate]),
        ("deflate64", vec![Deflate64]),
        ("zstd", vec![Zstd]),
        ("zstd", vec![ZstdFrames]),
        ("lz4", vec![Lz4]),
        ("lz4", vec![Lz4Frames]),
        ("brotli", vec![Brotli]),
        ("brotli", vec![BrotliFrames]),
        ("lzma2+delta", vec![Delta(1), Lzma2]),
        ("lzma2+delta", vec![Delta(256), Lzma2]),
        ("copy+bcj2", vec![Bcj2, Copy]),
        ("lzma+bcj2", vec![Bcj2, Lzma]),
        ("lzma2+bcj2", vec![Bcj2, Lzma2]),
        ("lzma+bcj", vec![Bcj(Filter::X86), Lzma]),
    ];
    for (name, filter) in [
        ("lzma2+bcj", Filter::X86),
        ("lzma2+arm", Filter::Arm),
        ("lzma2+armt", Filter::ArmThumb),
        ("lzma2+arm64", Filter::Arm64),
        ("lzma2+ppc", Filter::PowerPc),
        ("lzma2+sparc", Filter::Sparc),
        ("lzma2+ia64", Filter::Ia64),
        ("lzma2+riscv", Filter::RiscV),
    ] {
        chains.push((name, vec![Bcj(filter), Lzma2]));
    }
    chains
}

#[test]
fn every_method_extracts() {
    let files = files();
    for (method, chain) in chains() {
        let bytes = SevenZ::new().solid(&chain, &files).build();
        extracts(&bytes, &files, &JobContext::new(), method);
        extracts(&bytes, &files, &JobContext::new().with_threads(1), method);

        let fixture = Fixture::new();
        let listed = entries(&fixture.archive("a.7z", &bytes), &JobContext::new());
        assert_eq!(listed[0].method.as_deref(), Some(method), "{chain:?}");
        assert!(!listed[0].encrypted);
    }
}

#[test]
fn every_method_extracts_when_encrypted() {
    let files = files();
    for (method, mut chain) in chains() {
        // BCJ2's four streams are not encrypted by the writer.
        if matches!(chain[0], Coding::Bcj2) {
            continue;
        }
        chain.push(Coding::Aes("secret"));
        let bytes = SevenZ::new().solid(&chain, &files).build();
        extracts(&bytes, &files, &with(&["secret"]), method);

        let fixture = Fixture::new();
        let path = fixture.archive("a.7z", &bytes);
        let outcome = fixture.run_with(&path, &with(&["wrong"]), |_| {});
        assert_eq!(
            failures(&outcome),
            files
                .iter()
                .map(|(name, _)| (*name, ErrorKind::WrongPassword))
                .collect::<Vec<_>>(),
            "{method}"
        );
        assert!(fixture.tree().values().all(|node| *node == Node::Dir));
    }
}

#[test]
fn an_unsupported_method_is_named_and_the_rest_extracts() {
    let bytes = SevenZ::new()
        .file(&[Coding::Swap4], "swapped", "abcd")
        .file(&[Coding::Lzma2], "plain", "readable")
        .build();
    let fixture = Fixture::new();
    let outcome = fixture.run(&fixture.archive("a.7z", &bytes));
    assert!(outcome.error.is_none());
    match &outcome.report.failures[..] {
        [failure] => match &failure.error {
            Error::UnsupportedMethod { method } => assert_eq!(method, "swap4"),
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
    assert_eq!(fixture.names(), ["plain"]);
}

#[test]
fn content_passwords() {
    let files = files();
    let bytes = SevenZ::new()
        .solid(&[Coding::Lzma2, Coding::Aes("pässword 🔑")], &files)
        .file(&[Coding::Lzma2], "clear.txt", "not encrypted")
        .build();
    let fixture = Fixture::new();
    let path = fixture.archive("a.7z", &bytes);

    // Names are not encrypted.
    let listed = entries(&path, &JobContext::new());
    assert_eq!(listed.len(), 4);
    assert!(listed[0].encrypted && !listed[3].encrypted);
    assert_eq!(listed[0].method.as_deref(), Some("aes256+lzma2"));

    // Without a password the rest is still extracted.
    let outcome = fixture.run(&path);
    assert!(
        failures(&outcome)
            .iter()
            .all(|&(_, kind)| kind == ErrorKind::PasswordRequired)
    );
    assert_eq!(outcome.report.failed, 3);
    assert_eq!(fixture.read("clear.txt"), "not encrypted");

    // A wrong password is followed by the right one, asked for once.
    let provider = passwords(&["wrong", "pässword 🔑"]);
    let job = JobContext::new().with_password_provider(provider.clone());
    extracts(&bytes, &files, &job, "second try");
    assert_eq!(provider.asked.load(Ordering::Relaxed), 2);
}

#[test]
fn encrypted_names() {
    let files = files();
    let bytes = SevenZ::new()
        .solid(&[Coding::Lzma2, Coding::Aes("secret")], &files)
        .header_coding(&[Coding::Lzma, Coding::Aes("secret")])
        .build();
    let fixture = Fixture::new();
    let path = fixture.archive("a.7z", &bytes);
    let open = |job: &JobContext| engine::open(&path, job).map(|_| ()).unwrap_err();
    assert_eq!(open(&JobContext::new()).kind(), ErrorKind::PasswordRequired);
    match open(&with(&["wrong"])) {
        Error::WrongPassword { certain } => assert!(!certain),
        other => panic!("{other:?}"),
    }

    // The header's password opens the contents without another question.
    let provider = passwords(&["secret"]);
    let job = JobContext::new().with_password_provider(provider.clone());
    extracts(&bytes, &files, &job, "encrypted names");
    assert_eq!(provider.asked.load(Ordering::Relaxed), 1);

    // Nor when a listing comes first, and the folder is chosen from it.
    let provider = passwords(&["secret"]);
    let job = JobContext::new().with_password_provider(provider.clone());
    let mut archive = engine::open(&path, &job).unwrap();
    let limits = SinkOptions::for_archive(archive.as_ref()).limits;
    engine::list(archive.as_mut(), &job, &limits, &mut |_| {
        ControlFlow::Continue(())
    })
    .unwrap();
    let destination = Destination::Auto {
        base: fixture.out(),
        folder: "a".into(),
    };
    let options = SinkOptions::for_archive(archive.as_ref());
    let all = Selection::All;
    let outcome = engine::extract(archive.as_mut(), &destination, &all, options, &job);
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(provider.asked.load(Ordering::Relaxed), 1);
}

/// Extracting into a folder lists first for the sizes, and that must not decode
/// for a link's target: extraction does, counting it against the limits and only
/// for a link that is selected.
#[test]
fn a_link_is_read_once_and_counts_towards_the_limits() {
    let files = [("big", sample(4, 100_000)), ("link", b"big".to_vec())];
    let bytes = SevenZ::new()
        .solid(&[Coding::Lzma2], &files)
        .unix_mode(0o120_777)
        .build();
    let fixture = Fixture::new();
    let path = fixture.archive("a.7z", &bytes);
    let job = JobContext::new();
    let mut archive = engine::open(&path, &job).unwrap();
    let mut options = SinkOptions::for_archive(archive.as_ref());
    options.limits.max_total_bytes = Some(1000);
    let outcome = engine::extract(
        archive.as_mut(),
        &Destination::Folder(fixture.out()),
        &Selection::Indices(BTreeSet::from([1])),
        options,
        &job,
    );
    assert_eq!(error_kind(&outcome), Some(ErrorKind::LimitExceeded));
}

#[test]
fn a_compressed_header_needs_nothing() {
    let files = files();
    let bytes = SevenZ::new()
        .solid(&[Coding::Lzma2], &files)
        .header_coding(&[Coding::Lzma])
        .build();
    extracts(&bytes, &files, &JobContext::new(), "compressed header");
}

#[test]
fn volumes() {
    let files = files();
    let bytes = SevenZ::new().solid(&[Coding::Lzma2], &files).build();
    let fixture = Fixture::new();
    let parts: Vec<_> = bytes
        .chunks(bytes.len() / 3 + 1)
        .enumerate()
        .map(|(i, part)| fixture.archive(&format!("set.7z.{:03}", i + 1), part))
        .collect();
    assert_eq!(parts.len(), 3);

    // Any part may be named.
    for part in &parts {
        let job = JobContext::new();
        let archive = engine::open(part, &job).unwrap();
        assert_eq!(archive.path(), Some(parts[0].as_path()));
        assert_eq!(archive.volumes(), parts);
        assert_eq!(archive.input_size(), Some(bytes.len() as u64));
    }
    let outcome = fixture.run(&parts[1]);
    assert!(outcome.is_success(), "{:?}", outcome.report.failures);
    for (name, content) in &files {
        assert_eq!(fixture.tree()[*name], Node::File(content.clone()));
    }

    for (gone, named) in [(2, "set.7z.003"), (1, "set.7z.002"), (0, "set.7z.001")] {
        let kept = fs::read(&parts[gone]).unwrap();
        fs::remove_file(&parts[gone]).unwrap();
        let from = if gone == 0 { &parts[1] } else { &parts[0] };
        match engine::open(from, &JobContext::new()).map(|_| ()) {
            Err(Error::MissingVolume { volume }) => assert_eq!(volume, named),
            other => panic!("without {named}: {other:?}"),
        }
        fs::write(&parts[gone], kept).unwrap();
    }
}

#[test]
fn self_extractors() {
    let files = files();
    let archive = SevenZ::new().solid(&[Coding::Lzma2], &files).build();
    for stub in [100, 65_536 - 3, 70_000] {
        // A program, with the signature lying about in it as in a real one.
        let mut bytes = b"MZ".to_vec();
        bytes.extend_from_slice(b"7z\xbc\xaf\x27\x1c");
        bytes.resize(stub, 0x90);
        bytes.extend_from_slice(&archive);
        let fixture = Fixture::new();
        let outcome = fixture.run(&fixture.archive("setup.exe", &bytes));
        assert!(outcome.is_success(), "{stub}: {:?}", outcome.error);
        for (name, content) in &files {
            assert_eq!(fixture.tree()[*name], Node::File(content.clone()));
        }
    }

    let fixture = Fixture::new();
    let plain = fixture.archive("tool.exe", &[b"MZ".to_vec(), vec![0; 5000]].concat());
    assert_eq!(
        engine::detect(&plain).unwrap_err().kind(),
        ErrorKind::NotAnArchive
    );
}

#[test]
fn entries_without_data() {
    let bytes = SevenZ::new()
        .directory("empty")
        .modified(132_000_000_000_000_000)
        .empty_file("nothing")
        .file(&[Coding::Lzma2], "something", "data")
        .anti("kept")
        .build();
    let fixture = Fixture::new();
    fixture.existing("kept", "still here");
    let path = fixture.archive("a.7z", &bytes);

    let listed = entries(&path, &JobContext::new());
    let kinds: Vec<_> = listed.iter().map(|e| (e.kind.as_str(), e.size)).collect();
    assert_eq!(
        kinds,
        [
            ("dir", None),
            ("file", Some(0)),
            ("file", Some(4)),
            ("other", None)
        ]
    );
    assert!(listed[0].modified.is_some());

    let outcome = fixture.run(&path);
    assert!(outcome.error.is_none());
    // Nothing is ever deleted.
    assert_eq!(failures(&outcome), [("kept", ErrorKind::UnsupportedEntry)]);
    assert_eq!(fixture.read("kept"), "still here");
    assert_eq!(fixture.tree()["empty"], Node::Dir);
    assert_eq!(fixture.tree()["nothing"], file(""));
    assert_eq!(fixture.read("something"), "data");
}

#[test]
fn an_archive_with_no_entries() {
    let fixture = Fixture::new();
    let outcome = fixture.run(&fixture.archive("a.7z", &SevenZ::new().build()));
    assert!(outcome.is_success(), "{:?}", outcome.error);
    // What 7-Zip writes for one: no header at all.
    let mut bare = tinker_archive_testkit::sevenz::wrap(&[], &[]);
    fix_checksums(&mut bare);
    let fixture = Fixture::new();
    let outcome = fixture.run(&fixture.archive("b.7z", &bare));
    assert!(outcome.is_success(), "{:?}", outcome.error);
}

#[test]
fn unix_modes_and_links() {
    let bytes = SevenZ::new()
        .file(&[Coding::Lzma2], "run.sh", "#!/bin/sh\n")
        .unix_mode(0o100_755)
        .solid(&[Coding::Lzma2], &[("real", "contents")])
        .symlink(&[Coding::Lzma2], "link", "real")
        .symlink(&[Coding::Lzma2], "out", "../../etc/passwd")
        .empty_file("pipe")
        .unix_mode(0o010_644)
        .build();
    let fixture = Fixture::new();
    let path = fixture.archive("a.7z", &bytes);

    let listed = entries(&path, &JobContext::new());
    assert_eq!(listed[0].unix_mode, Some(0o755));
    match &listed[2].kind {
        EntryKind::Symlink(target) => assert_eq!(target.as_str(), "real"),
        other => panic!("{other:?}"),
    }
    assert_eq!(listed[4].kind, EntryKind::Other("device files"));

    let outcome = fixture.run(&path);
    let failed = failures(&outcome);
    assert!(
        failed.contains(&("out", ErrorKind::UnsafeLink)),
        "{failed:?}"
    );
    assert!(failed.contains(&("pipe", ErrorKind::UnsupportedEntry)));
    fixture.assert_contained();
    if symlinks_work() {
        assert_eq!(failed.len(), 2);
        assert_eq!(fixture.tree()["link"], Node::Link("real".into()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(fixture.out().join("run.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111);
    }
}

/// What `7zz a -si` writes is marked with the mode of the pipe it read. A device
/// or socket mark on an entry with data means no more than that.
#[test]
fn data_marked_as_a_pipe_or_device_is_a_file() {
    let marked = [
        ("pipe", 0o010_600),
        ("character", 0o020_640),
        ("block", 0o060_660),
        ("socket", 0o140_700),
    ];
    let mut archive = SevenZ::new();
    for (name, mode) in marked {
        archive = archive
            .file(&[Coding::Lzma2], name, "from a pipe")
            .unix_mode(mode)
            .empty_file(&format!("{name}-empty"))
            .unix_mode(mode)
            // A stream of no length is no data either.
            .file(&[Coding::Copy], &format!("{name}-nothing"), "")
            .unix_mode(mode);
    }
    let fixture = Fixture::new();
    let path = fixture.archive("a.7z", &archive.build());

    let listed = entries(&path, &JobContext::new());
    assert_eq!(listed.len(), 12);
    let mut refused = Vec::new();
    for (three, (name, mode)) in listed.chunks(3).zip(marked) {
        assert_eq!(three[0].kind, EntryKind::File, "{name}");
        assert_eq!(three[0].size, Some(11));
        assert_eq!(three[0].unix_mode, Some(mode & 0o777));
        for empty in &three[1..] {
            assert_eq!(empty.kind, EntryKind::Other("device files"), "{name}");
            refused.push((empty.path.as_str(), ErrorKind::UnsupportedEntry));
        }
    }

    let job = JobContext::new();
    let mut opened = engine::open(&path, &job).unwrap();
    let options = SinkOptions::for_archive(opened.as_ref());
    let tested = engine::test(opened.as_mut(), &Selection::All, options, &job);
    assert_eq!(failures(&tested), refused);
    assert_eq!(tested.report.files, 4);

    let outcome = fixture.run(&path);
    assert_eq!(failures(&outcome), refused);
    assert_eq!(fixture.names(), ["block", "character", "pipe", "socket"]);
    for entry in listed.iter().step_by(3) {
        assert_eq!(fixture.read(entry.path.as_str()), "from a pipe");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let out = fixture.out().join(entry.path.as_str());
            let mode = fs::metadata(out).unwrap().permissions().mode();
            // The umask may take from the group and others.
            assert_eq!(Some(mode & 0o700), entry.unix_mode.map(|m| m & 0o700));
        }
    }
}

#[test]
fn unsafe_names_are_refused() {
    let bytes = SevenZ::new()
        .file(&[Coding::Lzma2], "../escape", "x")
        .file(&[Coding::Lzma2], "/absolute", "x")
        .directory("../directory")
        .file(&[Coding::Lzma2], "fine", "x")
        .build();
    let fixture = Fixture::new();
    let outcome = fixture.run(&fixture.archive("a.7z", &bytes));
    assert!(outcome.error.is_none());
    assert_eq!(outcome.report.failed, 3);
    assert_eq!(fixture.names(), ["fine"]);
    fixture.assert_contained();
}

#[test]
fn an_entry_without_a_name_takes_the_archives() {
    let bytes = SevenZ::new().file(&[Coding::Lzma2], "", "piped").build();
    let fixture = Fixture::new();
    let outcome = fixture.run(&fixture.archive("report.txt.7z", &bytes));
    assert!(outcome.is_success(), "{:?}", outcome.report.failures);
    assert_eq!(fixture.read("report.txt"), "piped");
}

#[test]
fn a_bad_checksum_spoils_one_file() {
    let mut archive = SevenZ::new().solid(&[Coding::Lzma2], &files());
    archive.folders[0].files[1].1 = Some(1);
    let fixture = Fixture::new();
    let outcome = fixture.run(&fixture.archive("a.7z", &archive.build()));
    assert_eq!(failures(&outcome), [("dir/two.bin", ErrorKind::Corrupt)]);
    assert_eq!(fixture.names(), ["dir", "dir/three.txt", "one.txt"]);
}

#[test]
fn testing_checks_contents() {
    let good = SevenZ::new().solid(&[Coding::Lzma2], &files()).build();
    let mut bad = good.clone();
    bad[40] ^= 0xFF;
    for (bytes, passes) in [(&good, true), (&bad, false)] {
        let fixture = Fixture::new();
        let job = JobContext::new();
        let mut archive = engine::open(&fixture.archive("a.7z", bytes), &job).unwrap();
        assert!(archive.verifies_content());
        let options = SinkOptions::for_archive(archive.as_ref());
        let outcome = engine::test(archive.as_mut(), &Selection::All, options, &job);
        assert_eq!(
            outcome.is_success(),
            passes,
            "{:?}",
            outcome.report.failures
        );
    }
}

#[test]
fn choosing_a_file_decodes_no_more_than_it_takes() {
    let files = files();
    let mut archive = SevenZ::new()
        .solid(&[Coding::Lzma2Parts(8)], &files)
        .solid(&[Coding::Lzma2], &[("other", sample(9, 5000))]);
    // Damage what follows the first file, and all of the second block.
    let length = archive.folders[0].packs[0].len();
    for byte in &mut archive.folders[0].packs[0][length * 3 / 4..] {
        *byte = 0x55;
    }
    archive.folders[1].packs[0].fill(0x55);

    let fixture = Fixture::new();
    let job = JobContext::new();
    let mut opened = engine::open(&fixture.archive("a.7z", &archive.build()), &job).unwrap();
    let options = SinkOptions::for_archive(opened.as_ref());
    let outcome = engine::extract(
        opened.as_mut(),
        &Destination::Folder(fixture.out()),
        &Selection::Indices(BTreeSet::from([0])),
        options,
        &job,
    );
    assert!(outcome.is_success(), "{:?}", outcome.report.failures);
    assert_eq!(fixture.names(), ["one.txt"]);
    assert_eq!(fixture.tree()["one.txt"], Node::File(files[0].1.clone()));
}

#[test]
fn many_blocks_and_solid_blocks_at_once() {
    let contents: Vec<(String, Vec<u8>)> = (0..120)
        .map(|i| (format!("d{}/f{i}", i % 7), sample(i, 500 + i as usize * 97)))
        .collect();
    let mut archive = SevenZ::new();
    for (name, content) in &contents[..60] {
        archive = archive.file(&[Coding::Lzma2], name, content);
    }
    archive = archive
        .directory("between")
        .solid(&[Coding::Lzma2Parts(3)], &contents[60..90])
        .empty_file("nothing")
        .solid(&[Coding::Deflate], &contents[90..]);
    let bytes = archive.build();
    let expected: Vec<(&str, Vec<u8>)> = contents
        .iter()
        .map(|(name, content)| (name.as_str(), content.clone()))
        .collect();
    for threads in [1, 2, 3, 16] {
        extracts(
            &bytes,
            &expected,
            &JobContext::new().with_threads(threads),
            "many blocks",
        );
    }
}

#[test]
fn a_stream_decoded_by_several_threads_is_whole() {
    let files = [("large", sample(5, 5 << 20)), ("after", sample(6, 100))];
    for parts in [1, 4] {
        let bytes = SevenZ::new()
            .solid(&[Coding::Lzma2Parts(parts)], &files)
            .build();
        for (threads, budget) in [(1, 1 << 30), (8, 1 << 30), (8, 24 << 20), (8, 6 << 20)] {
            let job = JobContext::new()
                .with_threads(threads)
                .with_memory_budget(budget);
            extracts(&bytes, &files, &job, &format!("{parts} parts, {budget}"));
        }
    }
}

#[test]
fn damage_is_the_same_however_many_threads_decode() {
    let contents: Vec<(String, Vec<u8>)> = (0..6)
        .map(|i| (format!("f{i}"), sample(i, 700 << 10)))
        .collect();
    let base = SevenZ::new().solid(&[Coding::Lzma2Parts(4)], &contents);
    let length = base.folders[0].packs[0].len();
    let mut random = Random(77);
    for _ in 0..8 {
        let mut archive = base.clone();
        let at = random.below(length);
        archive.folders[0].packs[0][at] ^= 0x5A;
        let bytes = archive.build();
        // Every file that comes out is right, and as many do either way, but
        // for one that the damage may sit at the end of.
        let extracted = |threads| {
            let fixture = Fixture::new();
            let job = JobContext::new().with_threads(threads);
            fixture.run_with(&fixture.archive("a.7z", &bytes), &job, |_| {});
            let tree = fixture.tree();
            for (name, content) in &contents {
                if let Some(node) = tree.get(name) {
                    assert!(
                        *node == Node::File(content.clone()),
                        "damage at {at}: {name} is wrong"
                    );
                }
            }
            tree.len()
        };
        let (one, several) = (extracted(1), extracted(8));
        assert!(
            one.abs_diff(several) <= 1,
            "damage at {at}: {one} files with one thread, {several} with several"
        );
    }
}

#[test]
fn memory_is_limited_and_the_amount_needed_is_said() {
    for chain in [Coding::Lzma2, Coding::Lzma, Coding::Ppmd] {
        let files = [("big", sample(4, 3 << 20))];
        let bytes = SevenZ::new().solid(&[chain], &files).build();
        let fixture = Fixture::new();
        let path = fixture.archive("a.7z", &bytes);
        let job = JobContext::new().with_memory_budget(64 * 1024);
        let outcome = fixture.run_with(&path, &job, |_| {});
        let needed = match outcome.error {
            Some(Error::LimitExceeded(Limit::Memory { needed, max })) => {
                assert_eq!(max, 64 * 1024);
                needed
            }
            other => panic!("{chain:?}: {other:?}"),
        };
        assert!(fixture.tree().is_empty());
        // The amount said is enough.
        let job = JobContext::new().with_memory_budget(needed);
        extracts(&bytes, &files, &job, "with what was asked for");
    }
}

#[test]
fn a_dictionary_is_only_as_large_as_it_can_be_used() {
    let files = files();
    let mut archive = SevenZ::new().solid(&[Coding::Lzma2], &files);
    // Claims 4 GiB.
    archive.folders[0].coders[0].properties = vec![40];
    let job = JobContext::new().with_memory_budget(8 << 20);
    extracts(&archive.build(), &files, &job, "a 4 GiB dictionary");
}

/// Opens and tests an archive, whatever happens to it. Returns whether all of
/// it was found to be good.
fn survives(bytes: &[u8], fixture: &Fixture) -> bool {
    let job = JobContext::new()
        .with_memory_budget(64 << 20)
        .with_password_provider(passwords(&["secret"]));
    let path = fixture.archive("a.7z", bytes);
    let Ok(mut archive) = engine::open(&path, &job) else {
        return false;
    };
    let _ = archive.list(&job, &mut |_| ControlFlow::Continue(()));
    let options = SinkOptions::for_archive(archive.as_ref());
    engine::test(archive.as_mut(), &Selection::All, options, &job).is_success()
}

#[test]
fn headers_that_lie() {
    let base = || SevenZ::new().solid(&[Coding::Delta(1), Coding::Lzma2], &files());
    let mut lies: Vec<(&str, SevenZ)> = Vec::new();
    let mut add = |what, change: &dyn Fn(&mut SevenZ)| {
        let mut archive = base();
        change(&mut archive);
        lies.push((what, archive));
    };
    add("output too long", &|a| {
        a.folders[0].coders[0].size += 100;
        a.folders[0].coders[1].size += 100;
        a.folders[0].files[2].0 += 100;
    });
    add("output too short", &|a| a.folders[0].coders[1].size -= 1);
    add("stream shorter than its files", &|a| {
        a.folders[0].coders[0].size = 10;
    });
    add("a file larger than its block", &|a| {
        a.folders[0].files[0].0 = u64::MAX / 2;
    });
    add("sizes that overflow", &|a| {
        for file in &mut a.folders[0].files {
            file.0 = u64::MAX;
        }
        a.folders[0].coders[1].size = u64::MAX;
    });
    add("a huge output", &|a| {
        for coder in &mut a.folders[0].coders {
            coder.size = u64::MAX;
        }
        a.folders[0].files[2].0 = u64::MAX / 2;
    });
    add("a coder reading itself", &|a| {
        a.folders[0].bind_pairs = vec![(1, 1)];
    });
    add("no way out", &|a| {
        a.folders[0].bind_pairs = vec![(0, 1), (1, 0)];
        a.folders[0].packed = vec![];
    });
    add("a coder that is not there", &|a| {
        a.folders[0].bind_pairs = vec![(1, 7)];
    });
    add("a packed stream that is not there", &|a| {
        a.folders[0].bind_pairs.clear();
        a.folders[0].packed = vec![0, 9];
    });
    add("a coder with many inputs", &|a| {
        a.folders[0].coders[0].inputs = 1 << 40;
    });
    add("short properties", &|a| {
        a.folders[0].coders[0].properties.clear();
    });
    add("a bad dictionary", &|a| {
        a.folders[0].coders[0].properties = vec![255];
    });
    add("an unknown method", &|a| {
        a.folders[0].coders[0].id = vec![9; 15];
    });
    add("no coders", &|a| a.folders[0].coders.clear());
    add("too many coders", &|a| {
        let coder = a.folders[0].coders[1].clone();
        for i in 2..200 {
            a.folders[0].coders.push(coder.clone());
            a.folders[0].bind_pairs.push((i, i - 1));
        }
    });

    for (what, archive) in lies {
        let fixture = Fixture::new();
        assert!(!survives(&archive.build(), &fixture), "{what}");
    }

    // A model size and a block that would take gigabytes.
    for chain in [Coding::Ppmd, Coding::Lzma] {
        let mut archive = SevenZ::new().solid(&[chain], &files());
        let properties = &mut archive.folders[0].coders[0].properties;
        properties[1..5].copy_from_slice(&0xF000_0000_u32.to_le_bytes());
        if matches!(chain, Coding::Lzma) {
            archive.folders[0].coders[0].size = 1 << 40;
        }
        let fixture = Fixture::new();
        let job = JobContext::new().with_memory_budget(64 << 20);
        let outcome = fixture.run_with(&fixture.archive("a.7z", &archive.build()), &job, |_| {});
        assert_eq!(
            error_kind(&outcome),
            Some(ErrorKind::LimitExceeded),
            "{chain:?}"
        );
    }
}

#[test]
fn cut_short() {
    let bytes = SevenZ::new().solid(&[Coding::Lzma2], &files()).build();
    let fixture = Fixture::new();
    for length in [6, 20, 32, 40, bytes.len() / 2, bytes.len() - 1] {
        let path = fixture.archive("a.7z", &bytes[..length]);
        let error = engine::open(&path, &JobContext::new())
            .map(|_| ())
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Truncated, "{length}: {error:?}");
    }
}

struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit.max(1) as u64) as usize
    }
}

#[test]
fn damaged_archives_do_no_harm() {
    let small = [("a", sample(1, 300)), ("b", sample(2, 40))];
    let bases = [
        SevenZ::new()
            .solid(&[Coding::Delta(2), Coding::Lzma2], &small)
            .directory("d")
            .empty_file("e")
            .anti("f")
            .symlink(&[Coding::Lzma], "l", "a")
            .modified(132_000_000_000_000_000),
        SevenZ::new()
            .solid(&[Coding::Bcj2, Coding::Lzma], &small)
            .file(&[Coding::Ppmd], "p", sample(3, 400))
            .file(
                &[Coding::Deflate, Coding::Aes("secret")],
                "q",
                "secret text",
            ),
        SevenZ::new()
            .solid(&[Coding::Bzip2], &small)
            .file(&[Coding::Lz4Frames], "z", sample(4, 200))
            .file(&[Coding::BrotliFrames], "y", sample(5, 200))
            .file(&[Coding::ZstdFrames], "x", sample(6, 200))
            .header_coding(&[Coding::Lzma]),
    ];
    let mut random = Random(0x1234_5678_9ABC_DEF1);
    let fixture = Fixture::new();
    for base in bases {
        let bytes = base.build();
        assert!(!survives(&[], &fixture));
        let header = header_range(&bytes);
        for round in 0..1500 {
            let mut damaged = bytes.clone();
            // Two in three in the header, the rest in the data.
            let range = if round % 3 < 2 {
                header.clone()
            } else {
                32..header.start
            };
            for _ in 0..1 + random.below(4) {
                let at = range.start + random.below(range.len());
                damaged[at] = match random.below(4) {
                    0 => 0xFF,
                    1 => 0,
                    2 => damaged[at].wrapping_add(1),
                    _ => random.below(256) as u8,
                };
            }
            fix_checksums(&mut damaged);
            survives(&damaged, &fixture);
        }
    }
}
