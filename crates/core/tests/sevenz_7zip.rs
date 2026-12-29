//! 7z archives that 7-Zip made: the fixtures in `fixtures/7z`, and fresh ones
//! where 7-Zip is installed. The fixtures' contents and commands are in the
//! README beside them.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use common::*;
use engine::{
    Entry, ErrorKind, JobContext, Outcome, Password, PasswordProvider, PasswordReply,
    PasswordRequest,
};
use tinker_archive_testkit::seven_zip;
use tinker_archive_testkit::sevenz::{Bcj, Coding, SevenZ};

struct Secret;

impl PasswordProvider for Secret {
    fn password(&self, request: &PasswordRequest<'_>) -> PasswordReply {
        if request.attempt > 1 {
            return PasswordReply::GiveUp;
        }
        PasswordReply::Password(Password::new("secret"))
    }
}

fn job() -> JobContext {
    JobContext::new().with_password_provider(Arc::new(Secret))
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/7z")
}

fn first_file() -> Vec<u8> {
    (0..200)
        .map(|i| format!("line {i} of the first file\n"))
        .collect::<String>()
        .into_bytes()
}

fn second_file() -> Vec<u8> {
    (0..4096_u32)
        .map(|i| {
            if i % 16 == 0 {
                0xE8
            } else {
                (i * 7 % 251) as u8
            }
        })
        .collect()
}

fn contents() -> BTreeMap<String, Node> {
    BTreeMap::from([
        ("a.txt".into(), Node::File(first_file())),
        ("empty.txt".into(), Node::File(Vec::new())),
        ("emptydir".into(), Node::Dir),
        ("sub".into(), Node::Dir),
        ("sub/b.bin".into(), Node::File(second_file())),
    ])
}

fn run(archive: &Path, job: &JobContext) -> (Fixture, Outcome) {
    let fixture = Fixture::new();
    let outcome = fixture.run_with(archive, job, |_| {});
    (fixture, outcome)
}

fn entries(archive: &Path, job: &JobContext) -> Vec<Entry> {
    let mut archive = engine::open(archive, job).unwrap();
    let mut entries = Vec::new();
    archive
        .list(job, &mut |entry| {
            entries.push(entry.clone());
            ControlFlow::Continue(())
        })
        .unwrap();
    entries
}

/// Each fixture and the method its larger files are listed with.
const FIXTURES: &[(&str, &str)] = &[
    ("copy.7z", "copy"),
    ("lzma.7z", "lzma"),
    ("lzma2.7z", "lzma2"),
    ("ppmd.7z", "ppmd"),
    ("bzip2.7z", "bzip2"),
    ("deflate.7z", "deflate"),
    ("deflate64.7z", "deflate64"),
    ("bcj.7z", "lzma2+bcj"),
    ("bcj2.7z", "lzma+bcj2"),
    ("delta.7z", "lzma2+delta"),
    ("arm.7z", "lzma2+arm"),
    ("armt.7z", "lzma2+armt"),
    ("ppc.7z", "lzma2+ppc"),
    ("ia64.7z", "lzma2+ia64"),
    ("sparc.7z", "lzma2+sparc"),
    ("aes.7z", "aes256+lzma2"),
    ("aes-headers.7z", "aes256+lzma2"),
    ("nonsolid.7z", "lzma2"),
    ("split.7z.001", "copy"),
    ("split.7z.004", "copy"),
    ("zstd.7z", "zstd"),
    ("zstd-frames.7z", "zstd"),
    ("lz4.7z", "lz4"),
    ("lz4-frames.7z", "lz4"),
    ("brotli.7z", "brotli"),
    ("brotli-frames.7z", "brotli"),
    ("arm64.7z", "lzma2+arm64"),
    ("riscv.7z", "lzma2+riscv"),
];

#[test]
fn every_fixture_extracts() {
    for &(name, method) in FIXTURES {
        let path = fixtures().join(name);
        let (fixture, outcome) = run(&path, &job());
        assert!(
            outcome.is_success(),
            "{name}: {:?} {:?}",
            outcome.error,
            outcome.report.failures
        );
        assert!(
            fixture.tree() == contents(),
            "{name}: {:?}",
            fixture.names()
        );

        let listed = entries(&path, &job());
        let first = listed.iter().find(|e| e.path.as_str() == "a.txt").unwrap();
        assert!(
            first.method.as_deref().is_some_and(|m| m.contains(method)),
            "{name}: {:?}",
            first.method
        );
        assert!(first.modified.is_some() || name.contains("zstd") || !made_by_7zip(name));
    }
}

fn made_by_7zip(name: &str) -> bool {
    !["zstd", "lz4", "brotli", "arm64", "riscv"]
        .iter()
        .any(|other| name.starts_with(other))
}

#[test]
fn passwords_on_what_7_zip_encrypted() {
    for name in ["aes.7z", "aes-headers.7z"] {
        let path = fixtures().join(name);
        match engine::open(&path, &JobContext::new()) {
            Err(error) => {
                assert_eq!(name, "aes-headers.7z");
                assert_eq!(error.kind(), ErrorKind::PasswordRequired);
            }
            Ok(_) => {
                assert_eq!(name, "aes.7z");
                let (_, outcome) = run(&path, &JobContext::new());
                assert_eq!(outcome.report.failed, 2, "{name}");
                assert!(
                    failures(&outcome)
                        .iter()
                        .all(|&(_, kind)| kind == ErrorKind::PasswordRequired)
                );
            }
        }
    }
}

#[test]
fn an_unsupported_fixture_names_its_method() {
    let (_, outcome) = run(&fixtures().join("swap4.7z"), &JobContext::new());
    assert!(!outcome.report.failures.is_empty());
    for failure in &outcome.report.failures {
        match &failure.error {
            engine::Error::UnsupportedMethod { method } => assert_eq!(method, "swap4"),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn an_anti_item_deletes_nothing() {
    let fixture = Fixture::new();
    fixture.existing("sub/gone.txt", "still here");
    let outcome = fixture.run(&fixtures().join("anti.7z"));
    assert!(outcome.error.is_none(), "{:?}", outcome.error);
    assert_eq!(
        failures(&outcome),
        [("sub/gone.txt", ErrorKind::UnsupportedEntry)]
    );
    assert_eq!(fixture.read("sub/gone.txt"), "still here");
}

/// Writes the fixtures 7-Zip 19 cannot. Run by hand; see the README.
#[test]
#[ignore = "writes into the source tree"]
fn write_fixtures() {
    use Coding::*;
    for (name, coding) in [
        ("zstd", vec![Zstd]),
        ("zstd-frames", vec![ZstdFrames]),
        ("lz4", vec![Lz4]),
        ("lz4-frames", vec![Lz4Frames]),
        ("brotli", vec![Brotli]),
        ("brotli-frames", vec![BrotliFrames]),
        ("arm64", vec![Coding::Bcj(self::Bcj::Arm64), Lzma2]),
        ("riscv", vec![Coding::Bcj(self::Bcj::RiscV), Lzma2]),
    ] {
        write_one(name, &coding);
    }
}

fn write_one(name: &str, coding: &[Coding]) {
    let archive = SevenZ::new()
        .solid(
            coding,
            &[("a.txt", first_file()), ("sub/b.bin", second_file())],
        )
        .empty_file("empty.txt")
        .directory("emptydir")
        .directory("sub")
        .build();
    fs::write(fixtures().join(format!("{name}.7z")), archive).unwrap();
}

fn sevenz(program: &Path, folder: &Path, arguments: &[&str]) {
    let output = Command::new(program)
        .current_dir(folder)
        .args(arguments)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "7z {arguments:?}: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A few megabytes in several files, compressible but not trivially.
fn write_sources(folder: &Path) {
    let mut state = 0x2545_F491_4F6C_DD1D_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    fs::create_dir_all(folder.join("deep/er")).unwrap();
    for (name, length) in [
        ("big.txt", 3 << 20),
        ("deep/middle.txt", 100_000),
        ("deep/er/small.txt", 40),
        ("unicode \u{e9}\u{4e2d}\u{1f600}.txt", 1000),
        ("program.exe", 300_000),
    ] {
        let mut data = Vec::with_capacity(length);
        while data.len() < length {
            let value = next();
            if name.ends_with(".exe") && value % 5 == 0 {
                data.push(0xE8);
                data.extend_from_slice(&((value >> 24) as u32 % 0x1_0000).to_le_bytes());
            } else {
                data.extend_from_slice(format!("entry {} ", value % 4096).as_bytes());
            }
        }
        data.truncate(length);
        fs::write(folder.join(name), data).unwrap();
    }
    fs::write(folder.join("empty"), []).unwrap();
    fs::create_dir(folder.join("void")).unwrap();
}

#[test]
fn fresh_archives_from_7_zip_match_their_sources() {
    let Some(program) = seven_zip() else {
        return skip("7-Zip is not installed");
    };
    let work = tempfile::tempdir().unwrap();
    let sources = work.path().join("src");
    fs::create_dir(&sources).unwrap();
    write_sources(&sources);
    let expected = tree(&sources);

    let options: &[&[&str]] = &[
        &["-mx1"],
        // Many places to cut the stream.
        &["-mx3", "-m0=LZMA2:d=256k", "-mmt=4"],
        &["-mx9"],
        &["-ms=off"],
        &["-ms=2m"],
        &["-mf=BCJ2"],
        &["-m0=PPMd"],
        &["-m0=BZip2", "-mmt=4"],
        &["-m0=Deflate64"],
        &["-mx1", "-psecret"],
        &["-mx1", "-psecret", "-mhe=on"],
        &["-m0=Copy", "-psecret"],
        &["-m0=PPMd", "-psecret"],
        &["-mx1", "-v700k"],
        &["-mhc=off"],
    ];
    for (i, extra) in options.iter().enumerate() {
        let name = format!("{i}.7z");
        let archive = work.path().join(&name);
        let mut arguments = vec!["a", archive.to_str().unwrap(), "."];
        arguments.extend_from_slice(extra);
        sevenz(&program, &sources, &arguments);
        let split = extra.iter().any(|option| option.starts_with("-v"));
        let archive = if split {
            work.path().join(format!("{name}.001"))
        } else {
            archive
        };
        for threads in [1, 8] {
            let (fixture, outcome) = run(&archive, &job().with_threads(threads));
            assert!(
                outcome.is_success(),
                "{extra:?}: {:?} {:?}",
                outcome.error,
                outcome.report.failures
            );
            assert!(
                fixture.tree() == expected,
                "{extra:?}, {threads} threads: {:?}",
                fixture.names()
            );
        }
    }

    // 7-Zip's self-extractor, which is not ours to commit.
    let stub = program.with_file_name("7z.sfx");
    if stub.is_file() {
        let mut bytes = fs::read(stub).unwrap();
        bytes.extend(fs::read(work.path().join("0.7z")).unwrap());
        let path = work.path().join("setup.exe");
        fs::write(&path, bytes).unwrap();
        let (fixture, outcome) = run(&path, &job());
        assert!(outcome.is_success(), "{:?}", outcome.error);
        assert!(fixture.tree() == expected);
    }
}

/// What 7-Zip writes when it reads a pipe. Only on Unix is the entry marked as
/// one.
#[test]
fn data_that_7_zip_read_from_a_pipe() {
    let Some(program) = seven_zip() else {
        return skip("7-Zip is not installed");
    };
    let work = tempfile::tempdir().unwrap();
    let archive = work.path().join("a.7z");
    let mut command = Command::new(program);
    pipe_into(
        command.args(["a", "-sidump.sql"]).arg(&archive),
        b"from a pipe\n",
    );
    let (fixture, outcome) = run(&archive, &job());
    assert!(outcome.is_success(), "{:?}", outcome.report.failures);
    assert_eq!(fixture.read("dump.sql"), "from a pipe\n");
}

/// The testkit's writer makes what 7-Zip accepts, so that the tests built on it
/// test reading real archives.
#[test]
fn seven_zip_reads_the_testkits_archives() {
    use Coding::*;
    let Some(program) = seven_zip() else {
        return skip("7-Zip is not installed");
    };
    let work = tempfile::tempdir().unwrap();
    let files = [("a.txt", first_file()), ("sub/b.bin", second_file())];
    let filtered = |filter| vec![Coding::Bcj(filter), Lzma2];
    let chains = [
        vec![Copy],
        vec![Lzma],
        vec![Lzma2],
        vec![Lzma2Parts(4)],
        vec![Ppmd],
        vec![Bzip2],
        vec![Deflate],
        vec![Deflate64],
        vec![Delta(4), Lzma2],
        vec![Bcj2, Lzma],
        filtered(self::Bcj::X86),
        filtered(self::Bcj::Arm),
        filtered(self::Bcj::ArmThumb),
        filtered(self::Bcj::PowerPc),
        filtered(self::Bcj::Sparc),
        filtered(self::Bcj::Ia64),
        vec![Lzma2, Aes("secret")],
    ];
    for chain in chains {
        let archive = SevenZ::new()
            .solid(&chain, &files)
            .directory("folder")
            .empty_file("empty")
            .anti("gone")
            .modified(132_000_000_000_000_000)
            .build();
        fs::write(work.path().join("t.7z"), archive).unwrap();
        sevenz(&program, work.path(), &["t", "-psecret", "t.7z"]);
    }
    // Entries with data that are marked as a pipe, a socket or a device: 7-Zip
    // makes files of them.
    let marked = [
        ("pipe", 0o010_600),
        ("character", 0o020_640),
        ("block", 0o060_660),
        ("socket", 0o140_700),
    ];
    let archive = marked.iter().fold(SevenZ::new(), |archive, &(name, mode)| {
        archive.file(&[Lzma2], name, "from a pipe").unix_mode(mode)
    });
    let path = work.path().join("marked.7z");
    fs::write(&path, archive.build()).unwrap();
    sevenz(&program, work.path(), &["x", "-y", "-otheirs", "marked.7z"]);
    let (fixture, outcome) = run(&path, &job());
    assert!(outcome.is_success(), "{:?}", outcome.report.failures);
    assert!(fixture.tree() == tree(&work.path().join("theirs")));

    let archive = SevenZ::new()
        .solid(&[Lzma2, Aes("secret")], &files)
        .header_coding(&[Lzma, Aes("secret")])
        .build();
    fs::write(work.path().join("h.7z"), archive).unwrap();
    sevenz(&program, work.path(), &["t", "-psecret", "h.7z"]);
}
