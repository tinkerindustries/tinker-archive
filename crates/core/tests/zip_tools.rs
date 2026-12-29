//! ZIP against other tools: archives they made, committed here, and 7-Zip when
//! it is installed.

mod common;

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::SystemTime;

use common::*;
use engine::{JobContext, Password};
use tinker_archive_testkit::zip::{self, Member, Zip};

const PASSWORD: &str = "fixture";

fn fixture_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/zip")
        .join(name)
}

/// The files the committed archives hold.
fn contents() -> Vec<(&'static str, Vec<u8>)> {
    let lines = (0..150)
        .flat_map(|i| format!("line {i} of the fixture\n").into_bytes())
        .collect();
    let bytes = (0..700usize).map(|i| (i * 7 + i / 256) as u8).collect();
    vec![
        ("bytes.bin", bytes),
        ("empty", Vec::new()),
        ("lines.txt", lines),
        ("sub/café π.txt", b"named\n".to_vec()),
    ]
}

fn files(tree: &BTreeMap<String, Node>) -> Vec<(&str, &[u8])> {
    tree.iter()
        .filter_map(|(name, node)| match node {
            Node::File(data) => Some((name.as_str(), data.as_slice())),
            _ => None,
        })
        .collect()
}

fn job(password: &str) -> JobContext {
    JobContext::new().with_password_provider(Arc::new(Password::new(password)))
}

fn extract(archive: &Path, password: &str) -> Fixture {
    let fixture = Fixture::new();
    let outcome = fixture.run_with(archive, &job(password), |_| {});
    assert!(outcome.is_success(), "{}: {outcome:?}", archive.display());
    fixture
}

#[test]
fn archives_made_by_other_tools() {
    let expected = contents();
    let expected: Vec<(&str, &[u8])> = expected
        .iter()
        .map(|(name, data)| (*name, data.as_slice()))
        .collect();
    for name in [
        "7z-deflate",
        "7z-deflate64",
        "7z-bzip2",
        "7z-lzma",
        "7z-zipcrypto",
        "7z-aes256",
        "7z-aes128-lzma",
        "python-zstd",
        "python-lzma",
        "python-bzip2",
        "python-descriptors",
        "python-zip64",
    ] {
        let out = extract(&fixture_path(&format!("{name}.zip")), PASSWORD);
        assert_eq!(files(&out.tree()), expected, "{name}");
    }
}

#[test]
fn xz_streams_from_the_xz_tool() {
    let expected = contents();
    let data = |name: &str| {
        let found = expected.iter().find(|(n, _)| *n == name).unwrap();
        found.1.clone()
    };
    for (stream, holds) in [
        ("lines", "lines.txt"),
        ("lines-blocks", "lines.txt"),
        ("lines-sha", "lines.txt"),
        ("bytes", "bytes.bin"),
    ] {
        let packed = fs::read(fixture_path(&format!("{stream}.xz"))).unwrap();
        let member = Member::new("f")
            .data(data(holds))
            .method(zip::XZ)
            .packed(packed);
        let fixture = Fixture::new();
        let path = fixture.archive("a.zip", &Zip::new().member(member).finish());
        let out = extract(&path, PASSWORD);
        assert!(out.tree()["f"] == Node::File(data(holds)), "{stream}");
    }
}

/// 7-Zip, or `None` with the test marked as skipped.
fn seven_zip(test: &str) -> Option<PathBuf> {
    let found = tinker_archive_testkit::seven_zip();
    if found.is_none() {
        skip(&format!("{test}: 7-Zip is not installed"));
    }
    found
}

fn run_tool(tool: &Path, current: &Path, arguments: &[&OsStr]) {
    let output = Command::new(tool)
        .current_dir(current)
        .args(arguments)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{arguments:?}:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// What 7-Zip makes of an archive.
fn seven_zip_extract(tool: &Path, archive: &Path, password: &str) -> Fixture {
    let fixture = Fixture::new();
    let mut output = std::ffi::OsString::from("-o");
    output.push(fixture.out());
    let password = format!("-p{password}");
    run_tool(
        tool,
        fixture.root(),
        &[
            "x".as_ref(),
            "-y".as_ref(),
            &output,
            password.as_ref(),
            archive.as_os_str(),
        ],
    );
    fixture
}

/// Modification times of the files, to the second: 7-Zip and Windows round
/// the rest differently.
fn times(root: &Path, tree: &BTreeMap<String, Node>) -> Vec<(String, u64)> {
    files(tree)
        .into_iter()
        .map(|(name, _)| {
            let modified = fs::metadata(root.join(name)).unwrap().modified().unwrap();
            let seconds = modified
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_secs();
            (name.to_owned(), seconds)
        })
        .collect()
}

fn assert_same_as_seven_zip(tool: &Path, archive: &Path, password: &str) {
    let theirs = seven_zip_extract(tool, archive, password);
    let ours = extract(archive, password);
    let (their_tree, our_tree) = (theirs.tree(), ours.tree());
    let names = |tree: &BTreeMap<String, Node>| tree.keys().cloned().collect::<Vec<_>>();
    assert_eq!(
        names(&our_tree),
        names(&their_tree),
        "{}",
        archive.display()
    );
    assert!(our_tree == their_tree, "{}: contents", archive.display());
    assert_eq!(
        times(&ours.out(), &our_tree),
        times(&theirs.out(), &their_tree),
        "{}: times",
        archive.display()
    );
}

/// A few megabytes of files that compress in different ways.
fn write_sources(root: &Path) {
    fs::create_dir_all(root.join("deep/er")).unwrap();
    let mut state = 0x1234_5678_u32;
    let mut noise = |length: usize| -> Vec<u8> {
        (0..length)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                (state >> 11) as u8
            })
            .collect()
    };
    let block = noise(40_000);
    // Repeats further apart than deflate can reach, which deflate64 uses.
    fs::write(root.join("far.bin"), [&block[..], &block, &block].concat()).unwrap();
    fs::write(root.join("noise.bin"), noise(1_500_000)).unwrap();
    let text: Vec<u8> = (0..120_000)
        .flat_map(|i| format!("record {i}: value {}\n", i * 7919 % 1000).into_bytes())
        .collect();
    fs::write(root.join("deep/text.log"), &text).unwrap();
    fs::write(root.join("deep/er/naïve café.txt"), "x").unwrap();
    for i in 0..60 {
        fs::write(root.join(format!("deep/er/{i}.txt")), &text[..i * 100]).unwrap();
    }
}

#[test]
fn what_seven_zip_writes() {
    let Some(tool) = seven_zip("what_seven_zip_writes") else {
        return;
    };
    let tool = tool.as_path();
    let work = Fixture::new();
    let sources = work.root().join("src");
    write_sources(&sources);
    for (name, options) in [
        ("deflate", &["-mm=Deflate"][..]),
        ("deflate64", &["-mm=Deflate64"]),
        ("bzip2", &["-mm=BZip2"]),
        ("lzma", &["-mm=LZMA"]),
        ("store-aes", &["-mm=Copy", "-psecret", "-mem=AES256"]),
        ("aes192", &["-psecret", "-mem=AES192"]),
        ("zipcrypto", &["-psecret"]),
        ("cu", &["-mcu=on"]),
    ] {
        let archive = work.root().join(format!("{name}.zip"));
        let mut arguments: Vec<&OsStr> = vec!["a".as_ref(), "-tzip".as_ref()];
        arguments.extend(options.iter().map(OsStr::new));
        arguments.extend([archive.as_os_str(), ".".as_ref()]);
        run_tool(tool, &sources, &arguments);
        assert_same_as_seven_zip(tool, &archive, "secret");
    }

    // Split into numbered parts.
    let split = work.root().join("split.zip");
    run_tool(
        tool,
        &sources,
        &[
            "a".as_ref(),
            "-tzip".as_ref(),
            "-v300k".as_ref(),
            split.as_os_str(),
            ".".as_ref(),
        ],
    );
    let first = work.root().join("split.zip.001");
    assert!(work.root().join("split.zip.003").is_file());
    assert_same_as_seven_zip(tool, &first, "secret");
}

/// The other way round: 7-Zip reads what the tests' own writer makes, so the
/// writer is right about the format.
#[test]
fn what_the_testkit_writes() {
    let Some(tool) = seven_zip("what_the_testkit_writes") else {
        return;
    };
    let tool = tool.as_path();
    let text: Vec<u8> = (0..30_000)
        .flat_map(|i| format!("{i} ").into_bytes())
        .collect();
    let member = |name: &str, method| Member::new(name).data(&text).method(method);
    let mut methods = Zip::new().dir("folder");
    for (name, method) in [
        ("folder/stored", zip::STORED),
        ("deflated", zip::DEFLATE),
        ("deflate64", zip::DEFLATE64),
        ("bzip2", zip::BZIP2),
        ("lzma", zip::LZMA),
        ("xz", zip::XZ),
    ] {
        methods = methods.member(member(name, method));
    }
    let encrypted = Zip::new()
        .member(member("old", zip::DEFLATE).zipcrypto(PASSWORD))
        .member(
            member("old-descriptor", zip::DEFLATE)
                .flags(zip::DESCRIPTOR)
                .zipcrypto(PASSWORD),
        )
        .member(member("ae1", zip::DEFLATE).aes(PASSWORD, 1, 1))
        .member(member("ae2", zip::STORED).aes(PASSWORD, 3, 2));
    let names = Zip::new()
        .member(Member::new("né").made_by(zip::DOS).flags(zip::UTF8))
        .member(
            Member::new("plain")
                .made_by(zip::DOS)
                .extra(0x7075, zip::unicode_path(b"plain", "ünï")),
        )
        .member(Member::new("π"));
    let timed = Zip::new()
        .member(Member::new("dos"))
        .member(Member::new("unix").extra(0x5455, zip::timestamp(1_111_111_111)))
        .member(Member::new("ntfs").extra(0x000a, zip::ntfs_times(133_123_456_780_000_000)));
    let wide = Zip::new()
        .member(member("a", zip::DEFLATE).zip64())
        .member(member("b", zip::STORED).zip64().flags(zip::DESCRIPTOR))
        .zip64_end();
    let prefixed = Zip::new()
        .deflated("a", &text)
        .prefix(b"MZ and then a program".repeat(200));

    let fixture = Fixture::new();
    for (name, zip) in [
        ("methods.zip", methods),
        ("encrypted.zip", encrypted),
        ("names.zip", names),
        ("times.zip", timed),
        ("zip64.zip", wide),
        ("program.exe", prefixed),
    ] {
        let path = fixture.archive(name, &zip.finish());
        assert_same_as_seven_zip(tool, &path, PASSWORD);
    }

    // A name that DOS wrote without the UTF-8 flag is in code page 437. 7-Zip
    // and unzip on other systems write its bytes as they are, so only the
    // Windows 7-Zip is compared.
    let dos = Zip::new().member(Member::new(b"caf\x82").made_by(zip::DOS));
    let path = fixture.archive("cp437.zip", &dos.finish());
    assert!(extract(&path, PASSWORD).out().join("caf\u{e9}").is_file());
    if cfg!(windows) {
        assert_same_as_seven_zip(tool, &path, PASSWORD);
    }

    // A set split the PKZIP way.
    let mut spanned = Zip::new();
    for i in 0..6 {
        spanned = spanned.file(format!("f{i}"), &text[..20_000 + i]);
    }
    let parts = spanned.spanned(50_000);
    let (last, numbered) = parts.split_last().unwrap();
    for (i, part) in numbered.iter().enumerate() {
        fixture.archive(&format!("set.z{:02}", i + 1), part);
    }
    let main = fixture.archive("set.zip", last);
    assert_same_as_seven_zip(tool, &main, PASSWORD);
}

/// Entries with data that are marked as a pipe, a socket or a device: 7-Zip
/// makes files of them too.
#[test]
fn data_marked_as_a_pipe_reads_as_it_does_in_seven_zip() {
    let Some(tool) = seven_zip("data_marked_as_a_pipe_reads_as_it_does_in_seven_zip") else {
        return;
    };
    let marked = [
        ("pipe", 0o010_600),
        ("character", 0o020_640),
        ("block", 0o060_660),
        ("socket", 0o140_700),
    ];
    let zip = marked.iter().fold(Zip::new(), |zip, &(name, mode)| {
        let member = Member::new(name).data("from a pipe").mode(mode);
        zip.member(member.method(zip::DEFLATE))
    });
    let fixture = Fixture::new();
    let path = fixture.archive("a.zip", &zip.finish());
    assert_same_as_seven_zip(&tool, &path, PASSWORD);
}

/// What the tools themselves write when they read a pipe. Only on Unix do they
/// mark it as one.
#[test]
fn data_that_tools_read_from_a_pipe() {
    let data = b"from a pipe\n";
    let work = Fixture::new();
    let mut made = Vec::new();
    if Command::new("zip").arg("-v").output().is_ok() {
        let archive = work.root().join("zip.zip");
        let mut zip = Command::new("zip");
        pipe_into(zip.arg("-q").arg(&archive).arg("-"), data);
        made.push((archive, "-"));
    } else {
        skip("data_that_tools_read_from_a_pipe: Info-ZIP is not installed");
    }
    if let Some(tool) = seven_zip("data_that_tools_read_from_a_pipe") {
        let archive = work.root().join("7z.zip");
        let mut seven = Command::new(tool);
        seven.args(["a", "-tzip", "-sidump.sql"]).arg(&archive);
        pipe_into(&mut seven, data);
        made.push((archive, "dump.sql"));
    }
    for (archive, name) in made {
        let out = extract(&archive, PASSWORD);
        assert_eq!(fs::read(out.out().join(name)).unwrap(), data, "{name}");
    }
}
