//! The RAR rows of the acceptance tests, on samples from the engine's corpus.
//! None has five parts, so row 66 uses sets of three and four.

use std::fs;
use std::path::Path;

use crate::harness::{Work, native};

fn sample(name: &str) -> Vec<u8> {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/data/rar");
    fs::read(corpus.join(name)).unwrap()
}

/// Copies the parts of a set, by number, into `work`.
fn parts(work: &mut Work, numbers: &[u32]) {
    for number in numbers {
        let name = format!("rar5-vols.part{number}.rar");
        work.archive(&name, sample(&format!("rarfile/{name}")));
    }
}

#[test]
fn row_66_every_part_named_or_one_of_them_is_extracted_once() {
    for named in [
        "rar5-vols.part3.rar",
        "rar5-vols.part1.rar rar5-vols.part2.rar rar5-vols.part3.rar",
        "rar5-vols.part3.rar rar5-vols.part2.rar rar5-vols.part1.rar",
    ] {
        let mut work = Work::new();
        parts(&mut work, &[1, 2, 3]);
        let first = named.split(' ').next().unwrap();
        // Everything is in one folder in the set, which is what is made.
        work.run(named).is(
            0,
            &format!(
                "Extracted {first} to {} (2 files, 207.1 KB, T)\n",
                native("vols/")
            ),
            "",
        );
        assert_eq!(
            fs::metadata(work.path("vols/bigfile.txt")).unwrap().len(),
            205_000
        );
    }
}

#[test]
fn row_67_a_missing_part_is_named() {
    for named in [
        "rar5-vols.part1.rar",
        "rar5-vols.part3.rar",
        // Said once, not again for the part after the gap.
        "rar5-vols.part1.rar rar5-vols.part3.rar",
    ] {
        let mut work = Work::new();
        parts(&mut work, &[1, 3]);
        let (run, lines) = work.json(named);
        assert_eq!(run.code, 3, "{named}");
        let errors: Vec<_> = lines.iter().filter(|l| l["type"] == "error").collect();
        assert_eq!(errors.len(), 1, "{named}: {errors:?}");
        assert_eq!(errors[0]["kind"], "missing_volume");
        let message = errors[0]["message"].as_str().unwrap();
        assert!(message.contains("rar5-vols.part2.rar"), "{message}");
        assert!(work.made().is_empty(), "{:?}", work.made());
    }
}

#[test]
fn row_68_a_rar_named_zip_is_extracted_with_a_note_when_verbose() {
    let mut work = Work::new();
    work.archive("report.zip", sample("rarfile/rar3-subdirs.rar"));
    let run = work.run("report.zip -v");
    assert_eq!(run.code, 0, "{}", run.err);
    assert!(
        run.err.starts_with("note: report.zip is a RAR archive\n"),
        "{}",
        run.err
    );
    assert_eq!(work.read("sub/dir1/file1.txt").len(), 6);
}

#[test]
fn a_password_opens_a_rar_and_its_absence_is_said() {
    let mut work = Work::new();
    work.archive("secret.rar", sample("rarfile/rar5-hpsw.rar"));

    let run = work.run("secret.rar");
    assert_eq!(run.code, 4, "{}", run.err);
    assert!(work.made().is_empty());

    let run = work.piped("secret.rar --password-stdin", b"not it\n");
    assert_eq!(run.code, 4, "{}", run.err);
    assert!(run.err.contains("wrong password"), "{}", run.err);
    assert!(!run.err.contains("not it"), "{}", run.err);
    assert!(work.made().is_empty());

    let run = work.piped("secret.rar --password-stdin", b"password\n");
    assert_eq!(run.code, 0, "{}", run.err);
    assert_eq!(work.read("secret/stest1.txt").len(), 2048);
}

#[test]
fn the_memory_a_hint_asks_for_is_enough() {
    let mut work = Work::new();
    work.archive(
        "packed.rar",
        sample("libarchive/test_read_format_rar5_compressed.rar"),
    );
    let run = work.run("packed.rar --max-memory 1M");
    assert_eq!(run.code, 5, "{}", run.err);
    let hint = run
        .err
        .lines()
        .find_map(|line| line.split("run again with ").nth(1))
        .expect(&run.err)
        .to_owned();
    let run = work.run(&format!("packed.rar {hint}"));
    assert_eq!(run.code, 0, "{hint}: {}", run.err);
}

#[test]
fn a_read_only_file_from_a_rar_is_replaced_on_a_second_run() {
    let mut work = Work::new();
    let name = "test_read_format_rar5_win32.rar";
    work.archive(name, sample(&format!("libarchive/{name}")));
    let mut made = Vec::new();
    for line in ["-o out", "-o out --overwrite replace"] {
        let run = work.run(&format!("{name} {line}"));
        assert_eq!((run.code, run.err.as_str()), (0, ""), "{line}: {run:?}");
        if made.is_empty() {
            made = work.made();
        }
        assert_eq!(work.made(), made, "{line}");
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            let read_only = made
                .iter()
                .filter(|name| {
                    let found = fs::metadata(work.path(name)).unwrap();
                    found.is_file() && found.file_attributes() & 1 != 0
                })
                .count();
            assert_eq!(read_only, 1, "{line}: {made:?}");
        }
    }
}
