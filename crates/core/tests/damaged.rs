//! Damaged tar, gzip, ZIP and 7z archives do no harm.
//!
//! Each sample is damaged in a few places, the same way for the same case
//! number, then listed, tested and extracted. Nothing may panic, even where the
//! engine would catch it, hang, ask for more memory than the job's budget
//! allows, or write outside the destination. RAR has the same in `rar.rs`.
//!
//! A normal run does a few cases for each sample. For a longer one set
//! `TKA_FUZZ_CASES` to the number for each sample, and `TKA_FUZZ_FIRST` to
//! start elsewhere. `TKA_FUZZ_TRACE=1` says each case before it runs, so that a
//! crash names its input.

use std::alloc::{GlobalAlloc, Layout, System};
use std::fs;
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use tinker_archive_core as engine;
use tinker_archive_testkit::damage::{Damage, fix_tar_checksums};
use tinker_archive_testkit::sevenz::{self, Bcj as Branch, Coding, SevenZ};
use tinker_archive_testkit::tar::{self, Member, Tar};
use tinker_archive_testkit::{gzip, zip};

use engine::{Destination, JobContext, Limits, Password, Selection, SinkOptions};

/// The memory each case's job may use.
const BUDGET: usize = 64 << 20;
/// What a case may hold beyond its budget: names, buffers of a few MiB, and the
/// threads' own.
const SLACK: usize = 64 << 20;
/// A case that takes longer has hung.
const PATIENCE: Duration = Duration::from_secs(120);

/// Counts what is allocated from Rust. The C decoders (zstd, libdeflate) use
/// their own `malloc`, which is not seen.
struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
/// The largest single request, whether or not it was met.
static LARGEST: AtomicUsize = AtomicUsize::new(0);

fn grew(by: usize) {
    let live = LIVE.fetch_add(by, Ordering::Relaxed) + by;
    PEAK.fetch_max(live, Ordering::Relaxed);
}

// SAFETY: every request is passed to the system's allocator unchanged; only
// counters are touched besides.
#[allow(unsafe_code)]
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LARGEST.fetch_max(layout.size(), Ordering::Relaxed);
        // SAFETY: the caller keeps `GlobalAlloc`'s rules.
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            grew(layout.size());
        }
        pointer
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        LARGEST.fetch_max(layout.size(), Ordering::Relaxed);
        // SAFETY: as above.
        let pointer = unsafe { System.alloc_zeroed(layout) };
        if !pointer.is_null() {
            grew(layout.size());
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: as above.
        unsafe { System.dealloc(pointer, layout) };
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        LARGEST.fetch_max(size, Ordering::Relaxed);
        // SAFETY: as above.
        let new = unsafe { System.realloc(pointer, layout, size) };
        if !new.is_null() {
            LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
            grew(size);
        }
        new
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Where each panic was, those that something caught too.
static PANICS: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// The counters are the whole program's, so one sample set runs at a time.
static TURN: Mutex<()> = Mutex::new(());

fn watch_for_panics() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let usual = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            PANICS
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(info.to_string());
            usual(info);
        }));
    });
}

/// How a sample is damaged.
#[derive(Clone, Copy)]
enum Shape {
    /// The bytes as they are, leaving the first few, which say the format.
    Bytes { keep: usize },
    /// A tar, with its checksums repaired in most cases.
    Tar,
    /// A tar that is damaged and then compressed, so that the damage is found
    /// by the tar parser and not by gzip.
    TarGz,
    /// A 7z: the header is damaged more often than the data, and its checksums
    /// are repaired in most cases.
    SevenZ,
    /// A ZIP: the directory at the end is damaged more often than the rest.
    Zip,
}

struct Sample {
    name: String,
    extension: &'static str,
    bytes: Vec<u8>,
    shape: Shape,
}

impl Sample {
    fn new(name: impl Into<String>, extension: &'static str, bytes: Vec<u8>, shape: Shape) -> Self {
        Self {
            name: name.into(),
            extension,
            bytes,
            shape,
        }
    }

    fn damaged(&self, damage: &mut Damage) -> Vec<u8> {
        let mut bytes = self.bytes.clone();
        match self.shape {
            Shape::Bytes { keep } => damage.apply(&mut bytes, keep),
            Shape::Tar => {
                damage.apply(&mut bytes, 0);
                if damage.below(4) > 0 {
                    fix_tar_checksums(&mut bytes);
                }
            }
            Shape::TarGz => {
                damage.apply(&mut bytes, 0);
                fix_tar_checksums(&mut bytes);
                bytes = gzip::compress(&bytes);
                if damage.below(4) == 0 {
                    damage.apply(&mut bytes, 3);
                }
            }
            Shape::SevenZ => {
                let header = sevenz::header_range(&bytes);
                let from = if damage.below(3) > 0 && header.start < bytes.len() {
                    header.start
                } else {
                    8
                };
                damage.apply(&mut bytes, from);
                if damage.below(4) > 0 {
                    sevenz::fix_checksums(&mut bytes);
                }
            }
            Shape::Zip => {
                let from = if damage.below(2) == 0 {
                    // The last third holds the directory and its end.
                    bytes.len() - (bytes.len() / 3).max(1)
                } else {
                    4
                };
                damage.apply(&mut bytes, from);
            }
        }
        bytes
    }
}

fn number(name: &str) -> Option<u64> {
    std::env::var(name).ok()?.parse().ok()
}

fn options(archive: &dyn engine::Archive) -> SinkOptions {
    let mut options = SinkOptions::for_archive(archive);
    options.limits.max_total_bytes = Some(4 << 20);
    options.limits.max_entries = Some(5_000);
    options
}

/// Everything a front end does with an archive. Errors are expected and
/// ignored; what matters is what else happens.
fn exercise(path: &Path, out: &Path, threads: usize) {
    let job = JobContext::new()
        .with_threads(threads)
        .with_memory_budget(BUDGET as u64)
        .with_password_provider(Arc::new(Password::new("secret")));
    let Ok(mut archive) = engine::open(path, &job) else {
        return;
    };
    let limits = Limits {
        max_total_bytes: Some(64 << 20),
        max_entries: Some(5_000),
        ..Limits::default()
    };
    let _ = engine::list(archive.as_mut(), &job, &limits, &mut |_| {
        ControlFlow::Continue(())
    });
    let tested = options(archive.as_ref());
    let _ = engine::test(archive.as_mut(), &Selection::All, tested, &job);
    let extracted = options(archive.as_ref());
    let _ = engine::extract(
        archive.as_mut(),
        &Destination::Folder(out.to_owned()),
        &Selection::All,
        extracted,
        &job,
    );
}

/// Removes what an extraction made, read-only files included.
fn remove(directory: &Path) {
    if fs::remove_dir_all(directory).is_ok() || !directory.exists() {
        return;
    }
    let mut pending = vec![directory.to_owned()];
    while let Some(next) = pending.pop() {
        for entry in fs::read_dir(&next).into_iter().flatten().flatten() {
            let path = entry.path();
            if let Ok(metadata) = fs::symlink_metadata(&path) {
                let mut permissions = metadata.permissions();
                #[cfg(unix)]
                std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o700);
                #[cfg(windows)]
                #[allow(clippy::permissions_set_readonly_false)]
                permissions.set_readonly(false);
                if !metadata.is_symlink() {
                    let _ = fs::set_permissions(&path, permissions);
                }
                if metadata.is_dir() {
                    pending.push(path);
                }
            }
        }
    }
    fs::remove_dir_all(directory).expect("removing extracted files");
}

fn run(samples: &[Sample], cases_by_default: u64) {
    let _turn = TURN.lock().unwrap_or_else(|p| p.into_inner());
    watch_for_panics();
    let cases = number("TKA_FUZZ_CASES").unwrap_or(cases_by_default);
    let first = number("TKA_FUZZ_FIRST").unwrap_or(0);
    let trace = std::env::var_os("TKA_FUZZ_TRACE").is_some();

    let around = tempfile::tempdir().unwrap();
    let out = around.path().join("out");
    for (which, sample) in samples.iter().enumerate() {
        let path = around.path().join(format!("damaged{}", sample.extension));
        // Case 0 of every sample is the sample as it is.
        for case in first..first + cases {
            let mut damage = Damage::new((which as u64) << 32 | case);
            let bytes = match (case, sample.shape) {
                (0, Shape::TarGz) => gzip::compress(&sample.bytes),
                (0, _) => sample.bytes.clone(),
                _ => sample.damaged(&mut damage),
            };
            fs::write(&path, &bytes).unwrap();
            let what = format!("{} case {case}", sample.name);
            if trace {
                eprintln!("{what}");
            }

            let (done, finished) = channel();
            let (for_thread, into) = (path.clone(), out.clone());
            let threads = if case % 2 == 0 { 4 } else { 1 };
            PANICS.lock().unwrap_or_else(|p| p.into_inner()).clear();
            LARGEST.store(0, Ordering::Relaxed);
            let before = LIVE.load(Ordering::Relaxed);
            PEAK.store(before, Ordering::Relaxed);
            let worker = std::thread::spawn(move || {
                exercise(&for_thread, &into, threads);
                let _ = done.send(());
            });
            match finished.recv_timeout(PATIENCE) {
                Ok(()) => {}
                Err(RecvTimeoutError::Timeout) => panic!("{what} hung"),
                // The thread ended by panicking, which is reported below.
                Err(RecvTimeoutError::Disconnected) => {}
            }
            let crashed = worker.join().is_err();
            let panics = std::mem::take(&mut *PANICS.lock().unwrap_or_else(|p| p.into_inner()));
            assert!(panics.is_empty() && !crashed, "{what} panicked: {panics:?}");
            let largest = LARGEST.load(Ordering::Relaxed);
            let peak = PEAK.load(Ordering::Relaxed).saturating_sub(before);
            assert!(
                largest <= BUDGET + SLACK && peak <= BUDGET + SLACK,
                "{what} held {peak} bytes and asked for {largest} at once"
            );

            // Nothing appears beside the destination.
            for entry in fs::read_dir(around.path()).unwrap() {
                let found = entry.unwrap().file_name();
                assert!(
                    found == path.file_name().unwrap() || found == "out",
                    "{what} wrote {found:?}"
                );
            }
            if case == 0 {
                let wrote = fs::read_dir(&out).is_ok_and(|mut entries| entries.next().is_some());
                assert!(wrote, "{what} is not a sample that extracts");
            }
            remove(&out);
        }
        fs::remove_file(&path).unwrap();
    }
}

/// Text that compresses, and bytes that do not.
fn content(seed: u64, length: usize) -> Vec<u8> {
    let mut random = Damage::new(seed);
    (0..length)
        .map(|i| {
            if (i / 512) % 2 == 0 {
                b"the quick brown fox "[i % 20]
            } else {
                random.below(256) as u8
            }
        })
        .collect()
}

fn files() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("one.txt", content(1, 3000)),
        ("dir/two.bin", content(2, 5000)),
        ("dir/sub/three", b"three".to_vec()),
    ]
}

/// A header block with fields that the testkit's writer does not set.
fn patched(mut tar: Vec<u8>, at: usize, patches: &[(usize, &[u8])]) -> Vec<u8> {
    for &(offset, bytes) in patches {
        tar[at + offset..at + offset + bytes.len()].copy_from_slice(bytes);
    }
    fix_tar_checksums(&mut tar);
    tar
}

fn tars() -> Vec<(&'static str, Vec<u8>)> {
    let long = "a-long-name-".repeat(20);
    let mut plain = Tar::new().dir("dir");
    for (name, data) in files() {
        plain = plain.file(name, data);
    }
    let linked = plain
        .clone()
        .symlink("link", "one.txt")
        .hardlink("hard", "one.txt")
        .member(Member::new(tar::FIFO, "fifo"))
        .member(Member::new(tar::CHARACTER_DEVICE, "device"));
    let pax = Tar::new()
        .member(Member::new(b'g', "global").data(tar::pax_record("mtime", b"1.5")))
        .file(&long, content(3, 700))
        .member(
            Member::new(b'x', "pax").data(
                [
                    tar::pax_record("path", b"named/by/pax"),
                    tar::pax_record("size", b"600"),
                    tar::pax_record("linkpath", b"elsewhere"),
                    tar::pax_record("mtime", b"-1.25"),
                ]
                .concat(),
            ),
        )
        .file("short", content(4, 600));
    let gnu = Tar::new()
        .member(Member::new(b'L', "././@LongLink").data([long.as_bytes(), b"\0"].concat()))
        .member(Member::new(b'K', "././@LongLink").data(b"one.txt\0"))
        .member(Member::new(tar::SYMLINK, "cut").link("x"))
        .member(Member::new(b'V', "volume label"))
        .member(Member::new(b'D', "dumped").data(b"listing"))
        .file("after", content(5, 100));
    // An AppleDouble file beside what it describes, before and after it.
    let apple_double = [&[0, 5, 22, 7][..], &[0, 2, 0, 0], &[0; 80]].concat();
    let apple = Tar::new()
        .file("._paired", &apple_double)
        .file("paired", "data")
        .file("late", "data")
        .file("._late", &apple_double)
        .file("._alone", &apple_double);
    // A sparse header of GNU's, with an extension block, and sparse records.
    // A file follows each, since a sparse one is not written. The size does
    // not count the extension block.
    let sparse = Tar::new()
        .member(Member::new(b'S', "sparse").data([vec![0; 512], content(6, 512)].concat()))
        .file("after", "data")
        .finish();
    let sparse = patched(sparse, 0, &[(124, b"00000001000\0"), (482, &[1])]);
    let pax_sparse = Tar::new()
        .member(
            Member::new(b'x', "pax").data(
                [
                    tar::pax_record("GNU.sparse.major", b"1"),
                    tar::pax_record("GNU.sparse.name", b"real"),
                    tar::pax_record("GNU.sparse.realsize", b"1000000"),
                ]
                .concat(),
            ),
        )
        .file("sparse.0/real", content(7, 600))
        .file("after", "data");
    // A size in base 256.
    let mut size = [0_u8; 12];
    size[0] = 0x80;
    size[10..].copy_from_slice(&3000_u16.to_be_bytes());
    let base256 = patched(
        Tar::new().file("big", content(8, 3000)).finish(),
        0,
        &[(124, &size)],
    );
    vec![
        ("plain", plain.finish()),
        ("linked", linked.finish()),
        ("pax", pax.finish()),
        ("gnu", gnu.finish()),
        ("apple", apple.finish()),
        ("sparse", sparse),
        ("pax-sparse", pax_sparse.finish()),
        ("base256", base256),
    ]
}

#[test]
fn damaged_tar_archives_do_no_harm() {
    let samples: Vec<Sample> = tars()
        .into_iter()
        .map(|(name, bytes)| Sample::new(format!("tar {name}"), ".tar", bytes, Shape::Tar))
        .collect();
    run(&samples, 40);
}

#[test]
fn damaged_gzip_and_tar_gz_archives_do_no_harm() {
    let data = content(9, 6000);
    let members = [
        gzip::compress(&data[..2000]),
        gzip::compress_named("name.txt", &data[2000..]),
    ]
    .concat();
    let mut samples = vec![
        Sample::new(
            "gzip",
            ".gz",
            gzip::compress(&data),
            Shape::Bytes { keep: 3 },
        ),
        Sample::new("gzip members", ".gz", members, Shape::Bytes { keep: 3 }),
        Sample::new(
            "gzip named",
            ".gz",
            gzip::compress_named("../../escape", &data),
            Shape::Bytes { keep: 3 },
        ),
        Sample::new(
            "gzip padded",
            ".gz",
            [gzip::compress(&data), vec![0; 600]].concat(),
            Shape::Bytes { keep: 3 },
        ),
    ];
    for (name, bytes) in tars() {
        samples.push(Sample::new(
            format!("tar.gz {name}"),
            ".tar.gz",
            bytes,
            Shape::TarGz,
        ));
    }
    run(&samples, 30);
}

fn zips() -> Vec<(String, Vec<u8>)> {
    let data = content(10, 4000);
    let member = |name: &str| zip::Member::new(name).data(&data);
    let mut all = zip::Zip::new().dir("dir");
    let methods = [
        ("stored", zip::STORED),
        ("deflate", zip::DEFLATE),
        ("deflate64", zip::DEFLATE64),
        ("bzip2", zip::BZIP2),
        ("lzma", zip::LZMA),
        ("zstd", zip::ZSTD),
        ("xz", zip::XZ),
    ];
    let mut samples = Vec::new();
    for (name, method) in methods {
        let one = zip::Zip::new()
            .member(member("dir/a").method(method))
            .member(member("b").method(method));
        samples.push((name.to_owned(), one.finish()));
        all = all.member(member(name).method(method));
    }
    samples.push(("every method".into(), all.finish()));
    let encrypted = zip::Zip::new()
        .member(member("classic").method(zip::DEFLATE).zipcrypto("secret"))
        .member(member("aes128").aes("secret", 1, 1))
        .member(member("aes256").method(zip::DEFLATE).aes("secret", 3, 2));
    samples.push(("encrypted".into(), encrypted.finish()));
    let extras = zip::Zip::new()
        .member(member("wide").zip64())
        .member(
            member("described")
                .method(zip::DEFLATE)
                .flags(zip::DESCRIPTOR),
        )
        .member(
            member("named")
                .extra(0x7075, zip::unicode_path(b"named", "other name"))
                .extra(0x5455, zip::timestamp(1_700_000_000))
                .extra(0x000a, zip::ntfs_times(133_000_000_000_000_000)),
        )
        .symlink("link", "wide")
        .member(member("dos").made_by(zip::DOS).external(0x23))
        .file("._paired", [&[0, 5, 22, 7][..], &[0; 40]].concat())
        .file("paired", "data")
        .zip64_end()
        .comment("a comment with PK\x05\x06 in it");
    samples.push(("extras".into(), extras.finish()));
    let prefixed = zip::Zip::new()
        .deflated("a", &data)
        .prefix(b"MZ a program in front ".repeat(20));
    samples.push(("prefixed".into(), prefixed.finish()));
    samples
}

#[test]
fn damaged_zip_archives_do_no_harm() {
    let samples: Vec<Sample> = zips()
        .into_iter()
        .map(|(name, bytes)| Sample::new(format!("zip {name}"), ".zip", bytes, Shape::Zip))
        .collect();
    run(&samples, 40);
}

fn sevenzs() -> Vec<(String, Vec<u8>)> {
    use Coding::*;

    let files = files();
    let chains: &[(&str, &[Coding])] = &[
        ("copy", &[Copy]),
        ("lzma", &[Lzma]),
        ("lzma2", &[Lzma2]),
        ("lzma2 parts", &[Lzma2Parts(4)]),
        ("ppmd", &[Ppmd]),
        ("bzip2", &[Bzip2]),
        ("deflate", &[Deflate]),
        ("deflate64", &[Deflate64]),
        ("zstd", &[Zstd]),
        ("zstd frames", &[ZstdFrames]),
        ("lz4", &[Lz4]),
        ("lz4 frames", &[Lz4Frames]),
        ("brotli", &[Brotli]),
        ("brotli frames", &[BrotliFrames]),
        ("delta", &[Delta(4), Lzma2]),
        ("x86", &[Bcj(Branch::X86), Lzma]),
        ("arm64", &[Bcj(Branch::Arm64), Lzma2]),
        ("bcj2", &[Bcj2, Lzma]),
        ("aes", &[Lzma2, Aes("secret")]),
    ];
    let mut samples: Vec<(String, Vec<u8>)> = chains
        .iter()
        .map(|&(name, coding)| (name.to_owned(), SevenZ::new().solid(coding, &files).build()))
        .collect();
    let mixed = SevenZ::new()
        .directory("dir")
        .empty_file("empty")
        .solid(&[Coding::Lzma2], &files)
        .file(&[Coding::Deflate], "alone", content(11, 2000))
        .symlink(&[Coding::Copy], "link", "one.txt")
        .anti("gone")
        .modified(133_000_000_000_000_000);
    // Large enough to be cut into units that are decoded on their own.
    let large: Vec<(&str, Vec<u8>)> = vec![
        ("first.bin", content(12, 1_200_000)),
        ("second.bin", content(13, 1_200_000)),
        ("third.bin", content(14, 1_200_000)),
    ];
    let units = SevenZ::new().solid(&[Coding::Lzma2Parts(3)], &large);
    samples.push(("lzma2 units".into(), units.build()));
    samples.push(("folders".into(), mixed.build()));
    samples.push((
        "coded header".into(),
        mixed.clone().header_coding(&[Coding::Lzma2]).build(),
    ));
    samples.push((
        "encrypted header".into(),
        mixed
            .header_coding(&[Coding::Lzma2, Coding::Aes("secret")])
            .build(),
    ));
    samples
}

#[test]
fn damaged_7z_archives_do_no_harm() {
    let samples: Vec<Sample> = sevenzs()
        .into_iter()
        .map(|(name, bytes)| Sample::new(format!("7z {name}"), ".7z", bytes, Shape::SevenZ))
        .collect();
    run(&samples, 30);
}

/// A 7z or a ZIP in parts, with damage in one of them.
#[test]
fn damaged_split_archives_do_no_harm() {
    let _turn = TURN.lock().unwrap_or_else(|p| p.into_inner());
    watch_for_panics();
    let cases = number("TKA_FUZZ_CASES").unwrap_or(40);
    let first = number("TKA_FUZZ_FIRST").unwrap_or(0);

    let sevenz = SevenZ::new().solid(&[Coding::Lzma2], &files()).build();
    let sevenz: Vec<(String, Vec<u8>)> = sevenz
        .chunks(sevenz.len().div_ceil(3))
        .enumerate()
        .map(|(i, part)| (format!("split.7z.{:03}", i + 1), part.to_vec()))
        .collect();
    let spanned = zips_in_parts();
    let around = tempfile::tempdir().unwrap();
    let out = around.path().join("out");
    let folder = around.path().join("in");
    for (which, parts) in [sevenz, spanned].iter().enumerate() {
        for case in first..first + cases {
            remove(&folder);
            fs::create_dir(&folder).unwrap();
            let mut damage = Damage::new(1 << 40 | (which as u64) << 32 | case);
            let damaged = damage.below(parts.len());
            for (i, (name, bytes)) in parts.iter().enumerate() {
                let mut bytes = bytes.clone();
                if i == damaged && case > 0 {
                    damage.apply(&mut bytes, if i == 0 { 8 } else { 0 });
                }
                fs::write(folder.join(name), bytes).unwrap();
            }
            PANICS.lock().unwrap_or_else(|p| p.into_inner()).clear();
            let opened = &parts[if which == 0 { 0 } else { parts.len() - 1 }].0;
            exercise(&folder.join(opened), &out, 4);
            let panics = std::mem::take(&mut *PANICS.lock().unwrap_or_else(|p| p.into_inner()));
            assert!(panics.is_empty(), "split {which} case {case}: {panics:?}");
            for entry in fs::read_dir(around.path()).unwrap() {
                let found = entry.unwrap().file_name();
                assert!(found == "in" || found == "out", "wrote {found:?}");
            }
            remove(&out);
        }
    }
}

fn zips_in_parts() -> Vec<(String, Vec<u8>)> {
    let data = content(12, 4000);
    let parts = zip::Zip::new()
        .deflated("a", &data)
        .file("b", &data)
        .deflated("c", &data)
        .spanned(3000);
    let count = parts.len();
    parts
        .into_iter()
        .enumerate()
        .map(|(i, part)| {
            let name = if i + 1 == count {
                "split.zip".to_owned()
            } else {
                format!("split.z{:02}", i + 1)
            };
            (name, part)
        })
        .collect()
}
