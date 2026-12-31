//! What is printed: listings, `-O`, help, completions and safe names.

use std::fs::File;
use std::io::{Read, Write};
use std::process::{Command, Stdio};

use crate::harness::*;

#[test]
fn row33_stdout_gets_exactly_the_bytes_in_archive_order() {
    let mut work = Work::new();
    let tar = Tar::new()
        .file("a.txt", &b"\x00first\x1b\xff\n"[..])
        .symlink("link", "a.txt")
        .dir("d")
        .file("d/a.txt", "second");
    work.archive("a.tar.gz", tar.gz());
    let run = work.tka(&["x", "a.tar.gz", "-O", "-i", "/a.txt"]);
    assert_eq!((run.code, run.err.as_str()), (0, ""));
    assert_eq!(run.bytes, b"\x00first\x1b\xff\n");
    let run = work.tka(&["x", "a.tar.gz", "-O", "-i", "a.txt"]);
    assert_eq!(run.bytes, b"\x00first\x1b\xff\nsecond");
    assert!(work.made().is_empty());
    work.run("x a.tar.gz -O -e *")
        .is(1, "", "error: a.tar.gz: no file is selected\n");
}

/// Reads a little of what `line` prints, closes the pipe and waits.
fn read_a_little(work: &Work, line: &str) -> Run {
    let args: Vec<_> = line.split_whitespace().collect();
    let mut child = work
        .command(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = child.stdout.take().unwrap();
    out.read_exact(&mut [0; 10]).unwrap();
    drop(out);
    Run::new(child.wait_with_output().unwrap())
}

#[test]
fn row34_a_reader_that_closes_early_ends_the_output_without_a_word() {
    let mut work = Work::new();
    work.archive("big.tar", Tar::new().file("big", noise(8_000_000)).finish());
    let mut many = Tar::new();
    for i in 0..5000 {
        many = many.file(format!("a-long-enough-name-to-fill-a-pipe/{i}"), "");
    }
    work.archive("many.tar", many.clone().finish());
    for line in [
        "x big.tar -O",
        "l many.tar",
        "l many.tar --json",
        "t many.tar -v",
    ] {
        let run = read_a_little(&work, line);
        assert_eq!((run.code, run.err.as_str()), (0, ""), "{line}");
    }
    // Extracting to disk finishes the job.
    let run = read_a_little(&work, "x many.tar -v -o out");
    assert_eq!((run.code, run.err.as_str()), (0, ""));
    assert!(
        work.path("out/a-long-enough-name-to-fill-a-pipe/4999")
            .exists()
    );
}

/// Whether anything a terminal would act on came through, apart from the ends
/// of lines.
fn clean(text: &str) -> bool {
    !text
        .chars()
        .any(|c| c != '\n' && (c.is_control() || matches!(c, '\u{202e}' | '\u{2066}')))
}

#[test]
fn row39_names_from_an_archive_cannot_steer_the_terminal() {
    let mut work = Work::new();
    let tar = Tar::new()
        .file("esc\x1b[31m", "1")
        .file("line\nbreak", "2")
        .file("rtl\u{202e}gpj", "3")
        .file(&b"latin\xe9"[..], "4")
        .symlink("sym\x1b", "/abs\r\x07");
    work.archive("a.tar", tar.finish());
    for line in [
        "a.tar -v -o out",
        "l a.tar",
        "l a.tar -1",
        "l a.tar -v",
        "t a.tar -v",
        "a.tar -o out",
    ] {
        let run = work.run(line);
        assert!(clean(&run.out) && clean(&run.err), "{line}: {run:?}");
    }
    let names = work.run("l a.tar -1");
    assert_eq!(
        names.out,
        "esc\\x1b[31m\nline\\nbreak\nrtl\\u{202e}gpj\nlatin\\xe9\nsym\\x1b\n"
    );
    let (_, lines) = work.json("l a.tar");
    let entry = of(&lines, "entry")[3];
    assert_eq!(entry["path"], "latin\u{fffd}");
    assert_eq!(entry["path_base64"], "bGF0aW7p");
}

#[test]
fn row40_unsafe_names_and_links_are_refused_with_their_reasons() {
    let outside = "it points outside the folder";
    let mut unsafe_entries = vec![
        (
            "/abs",
            "absolute_path",
            "unsafe name, not extracted (it is an absolute path)",
        ),
        ("../up", "parent_path", outside),
        ("d/../../up2", "parent_path", outside),
    ];
    if cfg!(windows) {
        unsafe_entries.extend([
            ("C:/drive", "device_or_drive", "it names a drive or device"),
            (
                "\\\\.\\device",
                "device_or_drive",
                "it names a drive or device",
            ),
            ("file:stream", "stream", "it contains a colon"),
            ("CON", "reserved_name", "it is a name Windows reserves"),
            ("nul.txt", "reserved_name", "it is a name Windows reserves"),
            ("dot.", "trailing_dot_or_space", "it ends in a dot or space"),
            (
                "space ",
                "trailing_dot_or_space",
                "it ends in a dot or space",
            ),
            (
                "q?",
                "invalid_character",
                "a character Windows does not allow",
            ),
        ]);
    }
    let mut tar = Tar::new();
    for (name, _, _) in &unsafe_entries {
        tar = tar.file(name, "evil");
    }
    let tar = tar
        .symlink("abslink", "/etc/passwd")
        .symlink("uplink", "../../outside")
        .hardlink("hard", "../outside")
        .file("fine", "ok");
    let mut work = Work::new();
    work.archive("evil.tar", tar.finish());

    let run = work.run("evil.tar -o out");
    assert_eq!(run.code, 1, "{run:?}");
    for (name, _, message) in &unsafe_entries {
        let start = format!("error: evil.tar: {name}: ");
        let line = run.err.lines().find(|line| line.starts_with(&start));
        assert!(line.is_some_and(|l| l.contains(message)), "{name}: {run:?}");
    }
    assert!(run.err.contains(
        "error: evil.tar: abslink: link to /etc/passwd not created (it leads outside the folder)\n"
    ));
    assert!(
        run.err
            .contains("uplink: link to ../../outside not created")
    );
    assert!(run.err.contains("tka never extracts these"));
    assert_eq!(work.made(), ["out", "out/fine"]);

    let (run, lines) = work.json("l evil.tar");
    assert_eq!(run.code, 0);
    let verdicts: Vec<(&str, Option<&str>)> = of(&lines, "entry")
        .iter()
        .map(|e| (e["path"].as_str().unwrap(), e["unsafe"].as_str()))
        .collect();
    for (at, (_, code, _)) in unsafe_entries.iter().enumerate() {
        assert_eq!(verdicts[at].1, Some(*code), "{:?}", verdicts[at]);
    }
    for name in ["abslink", "uplink", "hard"] {
        assert!(
            verdicts.contains(&(name, Some("link_outside"))),
            "{verdicts:?}"
        );
    }
    assert!(verdicts.contains(&("fine", None)));
    let warnings = of(&lines, "warning");
    assert_eq!(warnings[0]["kind"], "unsafe_entries");

    // Testing is not failed by them, and says so.
    let run = work.run("t evil.tar");
    assert_eq!(run.code, 0, "{run:?}");
    assert!(
        run.err
            .contains("would not be extracted. Run with -v to see which")
    );
    let (run, lines) = work.json("evil.tar -o j");
    assert_eq!(run.code, 1);
    assert_eq!(of(&lines, "done")[0]["status"], "partial");
}

#[test]
fn long_lists_of_errors_are_cut_short_with_one_hint() {
    let mut work = Work::new();
    let mut tar = Tar::new();
    for i in 0..30 {
        tar = tar.file(format!("../{i}"), "x");
    }
    work.archive("a.tar", tar.finish());
    let run = work.run("a.tar -o out");
    let lines: Vec<&str> = run.err.lines().collect();
    assert_eq!(lines.len(), 22, "{run:?}");
    assert_eq!(lines[20], "and 10 more. Use -v or --json to see them all");
    assert!(lines[21].starts_with("  hint: tka never extracts these"));
    assert_eq!(work.run("a.tar -o out -v").err.lines().count(), 31);
}

fn listed() -> Tar {
    one_root().symlink("root/latest", "a")
}

#[test]
fn row44_the_listing_table() {
    let mut work = Work::new();
    let bytes = listed().gz();
    let on_disk = bytes.len();
    work.archive("one.tar.gz", bytes);
    let table = format!(
        "      Size  Modified          Name\n\
         \x20        -  2023-11-14 22:13  root/\n\
         \x20      1 B  2023-11-14 22:13  root/a\n\
         \x20      1 B  2023-11-14 22:13  root/b\n\
         \x20        -  2023-11-14 22:13  root/latest -> a\n\
         \n\
         3 files, 1 folder, 2 B (tar.gz, {on_disk} B on disk)\n"
    );
    work.run("l one.tar.gz").is(0, &table, "");

    let run = work.run("l -v one.tar.gz");
    let mut rows = run.out.lines();
    assert_eq!(
        rows.next(),
        Some(
            "           Size           Packed  Modified             Mode        Method        CRC-32    Flags  Name"
        )
    );
    assert_eq!(
        rows.next(),
        Some(
            "              -                -  2023-11-14 22:13:20  drwxr-xr-x  -             -                root/"
        )
    );

    // Dates are local.
    let mut command = work.command(&["l", "-1", "one.tar.gz"]);
    let names = Run::new(command.output().unwrap());
    names.is(0, "root/\nroot/a\nroot/b\nroot/latest\n", "");
    let mut command = work.command(&["l", "one.tar.gz"]);
    let east = Run::new(command.env("TZ", "Asia/Kolkata").output().unwrap());
    assert!(east.out.contains("2023-11-15 03:43  root/a"), "{east:?}");

    // Several archives, each with its name and footer.
    work.archive("two.tar", Tar::new().file("z", "zz").finish());
    let run = work.run("l two.tar two.tar");
    let each = "two.tar:\n      Size  Modified          Name\n       2 B  2023-11-14 22:13  z\n\n\
                1 file, 2 B (tar, 2.0 KB on disk)\n";
    run.is(0, &format!("{each}\n{each}"), "");
}

#[test]
fn row45_json_of_each_command() {
    let mut work = Work::new();
    work.archive("one.tar.gz", listed().gz());
    let (run, lines) = work.json("l one.tar.gz");
    assert_eq!(run.code, 0);
    assert_eq!(of(&lines, "start")[0]["command"], "list");
    let entries = of(&lines, "entry");
    assert_eq!(entries[0]["path"], "root");
    assert_eq!(entries[0]["kind"], "dir");
    assert!(entries[0]["size"].is_null());
    assert_eq!(entries[1]["modified"], "2023-11-14T22:13:20Z");
    assert_eq!(entries[1]["mode"], "0644");
    assert_eq!(entries[3]["link_target"], "a");
    let done = of(&lines, "done")[0];
    assert_eq!(
        (
            &done["files"],
            &done["dirs"],
            &done["links"],
            &done["bytes"]
        ),
        (&2.into(), &1.into(), &1.into(), &2.into())
    );

    let (_, lines) = work.json("t one.tar.gz -v");
    assert!(
        of(&lines, "result")
            .iter()
            .all(|r| r["status"] == "ok" && r["output"].is_null())
    );
    assert_eq!(of(&lines, "done")[0]["verified"], true);

    let (_, lines) = work.json("x one.tar.gz -o out --overwrite skip");
    assert!(of(&lines, "result").is_empty());
    let (_, lines) = work.json("x one.tar.gz -o out --overwrite skip -e root/latest");
    let skipped = of(&lines, "result");
    assert_eq!(skipped.len(), 2);
    assert!(
        skipped
            .iter()
            .all(|r| r["status"] == "skipped" && r["output"].is_null())
    );

    let (run, lines) = work.json("x one.tar.gz -o out -e root/latest");
    assert_eq!(run.code, 1);
    assert_eq!(of(&lines, "error")[0]["kind"], "exists");
    assert_eq!(of(&lines, "summary")[0]["status"], "partial");
}

#[test]
fn row46_windows_powershell_reads_the_json() {
    if !cfg!(windows) {
        return;
    }
    let mut work = Work::new();
    work.archive("a.tar", Tar::new().file("caf\u{e9}.txt", "x").finish());
    let script = format!(
        "& '{TKA}' l --json a.tar | ConvertFrom-Json | Where-Object type -eq entry | \
         ForEach-Object path | Out-File -Encoding utf8 names.txt"
    );
    let ran = Command::new("powershell")
        .args(["-NoProfile", "-Command", &script])
        .current_dir(work.root())
        .output();
    let Ok(ran) = ran else {
        return skip("there is no Windows PowerShell");
    };
    assert!(ran.status.success(), "{ran:?}");
    let names = work.read("names.txt");
    assert_eq!(names.trim_start_matches('\u{feff}').trim(), "caf\u{e9}.txt");
}

#[test]
fn row47_colour_only_when_asked_without_a_terminal() {
    let mut work = Work::new();
    work.archive("a.tar", one_root().finish());
    assert!(!work.run("l a.tar").out.contains('\x1b'));
    let run = work.run("l a.tar --color always");
    assert!(run.out.contains("\x1b[34mroot/\x1b[0m"), "{run:?}");
    let run = work.run("gone --color always");
    assert_eq!(run.code, 3);
    assert!(
        run.err.starts_with("\x1b[31merror:\x1b[0m gone: "),
        "{run:?}"
    );
    assert!(run.err.contains("\x1b[36mhint:\x1b[0m"), "{run:?}");
    let mut command = work.command(&["l", "a.tar", "--color", "always"]);
    let run = Run::new(command.env("NO_COLOR", "1").output().unwrap());
    assert!(run.out.contains('\x1b'), "--color overrides NO_COLOR");
}

#[test]
fn row49_no_progress_text_goes_into_a_file() {
    let work = Work::new();
    let tar = Tar::new().file("big", noise(3_000_000)).finish();
    let errors = File::create(work.path("errors.txt")).unwrap();
    let mut child = work
        .command(&["-", "-o", "out"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(errors)
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    // Longer than the wait before progress is first drawn.
    stdin.write_all(&tar[..1_000_000]).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(700));
    stdin.write_all(&tar[1_000_000..]).unwrap();
    drop(stdin);
    assert!(child.wait().unwrap().success());
    assert_eq!(work.read("errors.txt"), "");
}

/// The help texts of section 14, by the command they are for.
fn designed() -> Vec<(String, String)> {
    let package =
        std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_else(|| env!("CARGO_MANIFEST_DIR").into());
    let design = std::path::Path::new(&package).join("../../docs/design/cli.md");
    let design = std::fs::read_to_string(design)
        .unwrap()
        .replace("\r\n", "\n");
    let section = design
        .split("\n## 14.")
        .nth(1)
        .and_then(|rest| rest.split("\n## 15.").next())
        .unwrap();
    section
        .split("\n### `tka ")
        .skip(1)
        .map(|part| {
            let (command, rest) = part.split_once('`').unwrap();
            let body = rest.split("```\n").nth(1).unwrap();
            (command.to_owned(), body.to_owned())
        })
        .collect()
}

#[test]
fn row50_help_is_the_designed_text() {
    let work = Work::new();
    let designed = designed();
    assert_eq!(designed.len(), 5);
    for (command, text) in &designed {
        let run = work.run(command);
        run.is(0, text, "");
        let short = command.replace("--help", "-h");
        work.run(&short).is(0, text, "");
        let help = format!("help {}", command.replace("--help", ""));
        work.run(&help).is(0, text, "");
        for line in text.lines() {
            assert!(line.len() <= 80, "{command}: {line}");
        }
    }
    work.run("--version")
        .is(0, concat!("tka ", env!("CARGO_PKG_VERSION"), "\n"), "");
    work.run("-V")
        .is(0, concat!("tka ", env!("CARGO_PKG_VERSION"), "\n"), "");
}

#[test]
fn row51_completion_scripts_are_accepted_by_their_shells() {
    let work = Work::new();
    for (shell, check) in [
        ("bash", &["-n"][..]),
        ("zsh", &["-n"]),
        ("fish", &["--no-execute"]),
        ("powershell", &["-NoProfile", "-Command", "-"]),
        ("elvish", &[]),
    ] {
        let script = work.run(&format!("completions {shell}"));
        assert_eq!((script.code, script.err.as_str()), (0, ""), "{shell}");
        assert!(script.out.contains("tka"), "{shell}");
        assert!(script.out.contains("strip-components"), "{shell}");
        if check.is_empty() {
            skip("elvish has no way to check a script without running it");
            continue;
        }
        let spawned = Command::new(shell)
            .args(check)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let Ok(mut child) = spawned else {
            skip(&format!("{shell} is not installed"));
            continue;
        };
        let text = if shell == "powershell" {
            // Parse it as one block, without running it.
            format!(
                "$s = @'\n{}\n'@\n$null = [ScriptBlock]::Create($s)\nif (-not $?) {{ exit 1 }}\n",
                script.out
            )
        } else {
            script.out.clone()
        };
        child
            .stdin
            .take()
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
        let checked = child.wait_with_output().unwrap();
        assert!(
            checked.status.success() && checked.stderr.is_empty(),
            "{shell}: {}",
            String::from_utf8_lossy(&checked.stderr)
        );
    }
}

#[test]
fn row54_testing_says_whether_there_were_checksums() {
    let mut work = Work::new();
    work.archive("a.tar", one_root().finish());
    work.archive("a.tar.gz", one_root().gz());
    let out = "a.tar: readable, but tar has no checksums to verify (2 files, 2 B, T)\n\
               a.tar.gz: OK (2 files, 2 B, T)\n2 archives (4 files, 4 B, T)\n";
    work.run("t a.tar a.tar.gz").is(0, out, "");
    let (_, lines) = work.json("t a.tar a.tar.gz");
    let verified: Vec<_> = of(&lines, "done")
        .iter()
        .map(|d| d["verified"].clone())
        .collect();
    assert_eq!(verified, [false, true]);
    assert!(work.made().is_empty());

    // Damage is found by the checksum.
    let mut bytes = one_root().gz();
    let at = bytes.len() - 6;
    bytes[at] ^= 1;
    work.archive("bad.tar.gz", bytes);
    let run = work.run("t bad.tar.gz");
    assert_eq!(run.code, 3);
    assert!(
        run.out.starts_with("bad.tar.gz: FAILED, 1 problem ("),
        "{run:?}"
    );
    assert!(
        run.err
            .contains("the data is damaged (checksum does not match)"),
        "{run:?}"
    );
}
