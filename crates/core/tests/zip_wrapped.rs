//! ZIPs over 4 GB written without ZIP64. The archives are sparse files, so that
//! they take next to no disk. The tests that decode 4 GiB are ignored; run them
//! with `cargo test --release -p tinker-archive-core --test zip_wrapped -- --ignored`.

mod common;

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::*;
use engine::{Destination, Entry, ErrorKind, JobContext, Outcome, Selection, SinkOptions};
use flate2::{Compress, Compression, Crc, FlushCompress};
use tinker_archive_testkit::zip::{self, Member, Zip};

const WRAP: u64 = 1 << 32;

/// Writes `bytes` with `hole` zeros put in at `at`. `false` if that would take
/// as much disk as it looks.
fn write_sparse(path: &Path, bytes: &[u8], at: usize, hole: u64) -> bool {
    File::create(path).unwrap();
    // Elsewhere what is never written takes no room anyway.
    if cfg!(windows) {
        let marked = Command::new("fsutil")
            .args(["sparse", "setflag"])
            .arg(path)
            .output();
        if !marked.is_ok_and(|output| output.status.success()) {
            skip("a sparse file cannot be made here");
            return false;
        }
    }
    let mut file = OpenOptions::new().write(true).open(path).unwrap();
    file.write_all(&bytes[..at]).unwrap();
    file.seek(SeekFrom::Current(hole.try_into().unwrap()))
        .unwrap();
    file.write_all(&bytes[at..]).unwrap();
    true
}

fn crc_of_zeros(length: u64) -> u32 {
    let zeros = vec![0; 1 << 20];
    let mut piece = Crc::new();
    piece.update(&zeros);
    let mut all = Crc::new();
    for _ in 0..length >> 20 {
        all.combine(&piece);
    }
    all.update(&zeros[..(length % (1 << 20)) as usize]);
    all.sum()
}

/// An archive whose first entry is 4 GiB and 1000 bytes, stored, with two small
/// ones after it. Every number is what a writer that keeps 32 bits would put.
/// `change` gets the bytes before the large entry's zeros are filled out.
fn over_4_gib(fixture: &Fixture, change: impl FnOnce(&mut [u8])) -> Option<PathBuf> {
    let mut bytes = Zip::new()
        .member(
            Member::new("big.bin")
                .data([0; 1000])
                .flags(zip::DESCRIPTOR)
                .claimed_crc(crc_of_zeros(WRAP + 1000)),
        )
        .member(
            Member::new("small.txt")
                .data("after the large one")
                .method(zip::DEFLATE)
                .flags(zip::DESCRIPTOR),
        )
        .file("last.txt", "the end")
        .finish();
    change(&mut bytes);
    let path = fixture.root().join("in").join("a.zip");
    let data_starts = 30 + "big.bin".len();
    write_sparse(&path, &bytes, data_starts, WRAP).then_some(path)
}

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

fn extract(fixture: &Fixture, path: &Path, indices: &[u64]) -> Outcome {
    let job = JobContext::new();
    let mut archive = engine::open(path, &job).unwrap();
    let options = SinkOptions::for_archive(archive.as_ref());
    let destination = Destination::Folder(fixture.out());
    let selection = Selection::Indices(BTreeSet::from_iter(indices.iter().copied()));
    engine::extract(archive.as_mut(), &destination, &selection, options, &job)
}

fn test(path: &Path, change: impl FnOnce(&mut SinkOptions)) -> Outcome {
    let job = JobContext::new();
    let mut archive = engine::open(path, &job).unwrap();
    let mut options = SinkOptions::for_archive(archive.as_ref());
    change(&mut options);
    engine::test(archive.as_mut(), &Selection::All, options, &job)
}

#[test]
fn entries_past_4_gib_are_found() {
    let fixture = Fixture::new();
    let Some(path) = over_4_gib(&fixture, |_| {}) else {
        return;
    };
    let listed = entries(&path);
    let sizes: Vec<_> = listed.iter().map(|e| e.size).collect();
    assert_eq!(sizes, [Some(WRAP + 1000), Some(19), Some(7)]);
    assert_eq!(listed[0].compressed_size, Some(WRAP + 1000));

    let outcome = extract(&fixture, &path, &[1, 2]);
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(fixture.names(), ["last.txt", "small.txt"]);
    assert_eq!(fixture.read("small.txt"), "after the large one");
    assert_eq!(fixture.read("last.txt"), "the end");
}

#[test]
#[ignore = "decodes 4 GiB"]
fn an_entry_over_4_gib_has_all_its_data() {
    let fixture = Fixture::new();
    let Some(path) = over_4_gib(&fixture, |_| {}) else {
        return;
    };
    let outcome = test(&path, |_| {});
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(outcome.report.bytes, WRAP + 1000 + 19 + 7);
}

#[test]
fn an_entry_whose_length_cannot_be_told_is_refused() {
    let fixture = Fixture::new();
    // The descriptor after the large entry no longer agrees with the directory.
    let descriptor = 30 + "big.bin".len() + 1000;
    let Some(path) = over_4_gib(&fixture, |bytes| bytes[descriptor + 4] ^= 1) else {
        return;
    };
    let listed = entries(&path);
    assert_eq!((listed[0].size, listed[0].compressed_size), (None, None));

    let outcome = extract(&fixture, &path, &[0, 1, 2]);
    assert_eq!(failures(&outcome), [("big.bin", ErrorKind::Corrupt)]);
    let message = outcome.report.failures[0].error.to_string();
    assert!(message.contains("without ZIP64"), "{message}");
    assert_eq!(fixture.names(), ["last.txt", "small.txt"]);
}

#[test]
fn data_in_front_that_is_really_4_gib_is_only_in_front() {
    let fixture = Fixture::new();
    // It even starts as an archive does, like two archives joined.
    let mut bytes = b"PK\x03\x04".to_vec();
    let start = bytes.len();
    bytes.extend(Zip::new().file("a", "first").file("b", "second").finish());
    let path = fixture.root().join("in").join("a.zip");
    if !write_sparse(&path, &bytes, start, WRAP - start as u64) {
        return;
    }
    let outcome = extract(&fixture, &path, &[0, 1]);
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(fixture.read("a"), "first");
    assert_eq!(fixture.read("b"), "second");
}

/// Deflate data for 4 GiB and 100 bytes of zeros: one block that stands on its
/// own, repeated, so that it is quick to make.
fn deflated_zeros() -> Vec<u8> {
    let compress = |length: usize, flush| {
        let mut out = Vec::with_capacity(length / 512 + 1024);
        let mut compressor = Compress::new(Compression::default(), false);
        compressor
            .compress_vec(&vec![0; length], &mut out, flush)
            .unwrap();
        assert_eq!(compressor.total_in(), length as u64);
        out
    };
    let mut data = compress(64 << 20, FlushCompress::Full).repeat(64);
    data.extend(compress(100, FlushCompress::Finish));
    data
}

/// A small archive, with no offset to wrap, whose one entry is over 4 GiB and
/// says `size`.
fn wrapped_size(fixture: &Fixture, size: u64) -> PathBuf {
    let member = Member::new("zeros")
        .method(zip::DEFLATE)
        .packed(deflated_zeros())
        .claimed_size(size)
        .claimed_crc(crc_of_zeros(WRAP + 100));
    fixture.archive("a.zip", &Zip::new().member(member).finish())
}

#[test]
fn a_size_that_wrapped_is_not_shown_and_limits_count_what_is_written() {
    let fixture = Fixture::new();
    let path = wrapped_size(&fixture, 100);
    let listed = entries(&path);
    assert_eq!(listed[0].size, None);
    assert!(listed[0].compressed_size < Some(8 << 20));

    let limit = |o: &mut SinkOptions| o.limits.max_total_bytes = Some(8 << 20);
    let outcome = test(&path, limit);
    assert_eq!(error_kind(&outcome), Some(ErrorKind::LimitExceeded));
    let outcome = fixture.run_with(&path, &JobContext::new(), limit);
    assert_eq!(error_kind(&outcome), Some(ErrorKind::LimitExceeded));
    assert_eq!(fs::read_dir(fixture.out()).map_or(0, |d| d.count()), 0);
}

#[test]
#[ignore = "decodes 4 GiB"]
fn a_size_that_wrapped_is_accepted_only_modulo_4_gib() {
    let unlimited = |o: &mut SinkOptions| o.limits.max_ratio = None;
    let fixture = Fixture::new();
    let outcome = test(&wrapped_size(&fixture, 100), unlimited);
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(outcome.report.bytes, WRAP + 100);

    let outcome = test(&wrapped_size(&fixture, 101), unlimited);
    assert_eq!(failures(&outcome), [("zeros", ErrorKind::Corrupt)]);
}
