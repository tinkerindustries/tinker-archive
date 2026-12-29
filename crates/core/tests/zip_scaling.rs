//! How ZIP extraction time falls as threads are added. A measurement, not a
//! test; it writes about 500 MB to the system's temporary folder.
//!
//!     cargo test --release -p tinker-archive-core --test zip_scaling -- --ignored --nocapture
//!
//! The bench harness of phase 6 will replace it.

mod common;

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::*;
use engine::{Destination, JobContext, Selection, SinkOptions};
use tinker_archive_testkit::zip::{Member, Zip};

/// Words in random order: deflate shrinks it to about a third.
fn text(seed: u32, length: usize) -> Vec<u8> {
    const WORDS: [&str; 16] = [
        "the ", "archive ", "entry ", "of ", "bytes ", "and ", "a ", "folder ", "is ", "read ",
        "written ", "to ", "disk ", "in ", "order ", "then ",
    ];
    let mut state = seed.wrapping_mul(0x9e37_79b9) | 1;
    let mut out = Vec::with_capacity(length + 8);
    while out.len() < length {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        out.extend_from_slice(WORDS[(state >> 7) as usize % 16].as_bytes());
        if state.is_multiple_of(7) {
            out.extend_from_slice(&(state >> 16).to_le_bytes());
        }
    }
    out.truncate(length);
    out
}

fn archive(files: u32, size: impl Fn(u32) -> usize) -> Vec<u8> {
    let mut zip = Zip::new();
    for i in 0..files {
        let data = text(i, size(i));
        zip = zip.member(
            Member::new(format!("d{}/f{i}", i % 64))
                .data(data)
                .method(tinker_archive_testkit::zip::DEFLATE),
        );
    }
    zip.finish()
}

fn time(fixture: &Fixture, path: &Path, threads: usize, write: bool) -> Duration {
    let job = JobContext::new().with_threads(threads);
    let start = Instant::now();
    let mut archive = engine::open(path, &job).unwrap();
    let options = SinkOptions::for_archive(archive.as_ref());
    let outcome = if write {
        let to = Destination::Folder(fixture.out());
        engine::extract(archive.as_mut(), &to, &Selection::All, options, &job)
    } else {
        engine::test(archive.as_mut(), &Selection::All, options, &job)
    };
    let taken = start.elapsed();
    assert!(outcome.is_success(), "{outcome:?}");
    if write {
        fs::remove_dir_all(fixture.out()).unwrap();
    }
    taken
}

/// 7-Zip doing the same, if it is installed.
fn seven_zip(fixture: &Fixture, path: &Path, write: bool) -> Option<Duration> {
    let tool = Path::new(r"C:\Program Files\7-Zip\7z.exe");
    if !tool.is_file() {
        return None;
    }
    let mut command = Command::new(tool);
    if write {
        let mut to = std::ffi::OsString::from("-o");
        to.push(fixture.out());
        command.args(["x", "-y"]).arg(to);
    } else {
        command.arg("t");
    }
    let start = Instant::now();
    let status = command.arg(path).stdout(Stdio::null()).status().unwrap();
    let taken = start.elapsed();
    assert!(status.success());
    if write {
        fs::remove_dir_all(fixture.out()).unwrap();
    }
    Some(taken)
}

/// Median, and the spread it came from.
fn summary(mut samples: Vec<Duration>) -> String {
    samples.sort();
    let seconds = |i: usize| samples[i].as_secs_f64();
    format!(
        "{:>6.3} s ({:.3} to {:.3})",
        seconds(samples.len() / 2),
        seconds(0),
        seconds(samples.len() - 1)
    )
}

const ROUNDS: usize = 3;

#[test]
#[ignore = "a measurement: run it in release with --ignored --nocapture"]
fn thread_scaling() {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let fixture = Fixture::new();
    let mut counts = vec![1, 2, 4, 8, cores];
    counts.retain(|&n| n <= cores);
    counts.dedup();
    for (title, bytes) in [
        (
            "4,000 small files, 0 to 16 KiB",
            archive(4_000, |i| i as usize * 7919 % 16_384),
        ),
        ("8 large files of 48 MiB", archive(8, |_| 48 << 20)),
    ] {
        let path = fixture.archive("a.zip", &bytes);
        println!("\n{title}: {} MB archive", bytes.len() / 1_000_000);
        // 0 stands for 7-Zip. One round of each in turn, so that whatever else
        // the machine does falls on all of them.
        let mut rows = counts.clone();
        if seven_zip(&fixture, &path, false).is_some() {
            rows.push(0);
        }
        let mut samples = vec![(Vec::new(), Vec::new()); rows.len()];
        for _ in 0..ROUNDS {
            for (&threads, (extract, test)) in rows.iter().zip(&mut samples) {
                if threads == 0 {
                    extract.extend(seven_zip(&fixture, &path, true));
                    test.extend(seven_zip(&fixture, &path, false));
                } else {
                    extract.push(time(&fixture, &path, threads, true));
                    test.push(time(&fixture, &path, threads, false));
                }
            }
        }
        println!("threads   extract                    test (no writing)");
        for (threads, (extract, test)) in rows.into_iter().zip(samples) {
            let name = match threads {
                0 => "7-Zip".to_owned(),
                n => n.to_string(),
            };
            println!("{name:>7}   {}   {}", summary(extract), summary(test));
        }
    }
}
