//! The command line itself: help, old habits, conflicts and argument lists.

#[cfg(windows)]
use std::process::Command;

use crate::harness::*;

#[test]
fn row14_no_arguments_print_help_to_stderr() {
    let work = Work::new();
    let run = work.tka(&[] as &[&str]);
    assert_eq!((run.code, run.out.as_str()), (2, ""));
    assert!(
        run.err
            .starts_with("Extract ZIP, tar, gzip, 7z and RAR archives.\n")
    );
}

#[test]
fn row15_old_habits_get_a_hint() {
    let mut work = Work::new();
    for name in ["a.tgz", "a.zip", "a.rar", "a.7z"] {
        work.archive(name, "not read");
    }
    let hint = |line: &str, code: i32, hint: &str| {
        let run = work.run(line);
        assert_eq!(run.code, code, "{line}: {run:?}");
        assert_eq!(run.out, "", "{line}");
        assert!(
            run.err.ends_with(&format!("  hint: {hint}\n")),
            "{line}: {run:?}"
        );
    };
    hint("xf a.tgz", 2, "no letters needed: tka x a.tgz");
    hint(
        "-xvf a.tgz -C out",
        2,
        "no letters needed: tka x a.tgz -C out",
    );
    hint("tf a.tgz", 2, "to list an archive: tka l a.tgz");
    hint(
        "a.zip docs/readme.md",
        3,
        "to extract only that entry: tka x a.zip -i \"docs/readme.md\"",
    );
    hint(
        "a.rar out/",
        3,
        "to choose the output folder: tka x a.rar -o out/",
    );
    hint("e a.7z", 3, "to extract: tka x a.7z");
    hint("p a.7z", 3, "to write files to the screen: tka x a.7z -O");
    for line in ["c a.zip dir", "a a.zip dir"] {
        hint(
            line,
            3,
            "tka only extracts. Use another tool to create archives",
        );
    }
    hint(
        "-czf out.tar.gz dir",
        2,
        "tka only extracts. Use another tool to create archives",
    );
    // With `--json` given, the hint is in the JSON.
    let run = work.run("--json l a.zip");
    let lines = json_lines(&run);
    assert_eq!(run.code, 3);
    assert_eq!(
        of(&lines, "error")[0]["hint"],
        "the command goes first: tka l --json a.zip"
    );
    assert!(work.made().is_empty());
}

#[test]
fn row16_conflicting_options_do_nothing() {
    let mut work = Work::new();
    work.archive("a.tar", one_root().finish());
    for line in [
        "x a.tar -y --overwrite skip",
        "x a.tar -q -v",
        "t a.tar -q -v",
        "l a.tar -1 -v",
        "l a.tar -1 --json",
        "x a.tar --password-file a.tar --password-stdin",
        "x a.tar -O -o d",
        "x a.tar -O --folder auto",
        "x a.tar -O --strip-components 1",
        "x a.tar -O --overwrite skip",
        "x a.tar -O -y",
        "x a.tar -O --json",
        "x a.tar -O -v",
        "x a.tar --overwrite ask",
        "x a.tar --overwrite ask --json",
        "x - a.tar",
        "x - --password-stdin",
        "x - --folder auto",
        "x - --folder always",
        "x a.tar -o d -o e",
        "x a.tar --overwrite sometimes",
        "x a.tar --max-memory none",
        "x a.tar --threads 0",
        "x a.tar -o",
        "l a.tar -q",
        "l a.tar -o d",
        "x",
    ] {
        let run = work.run(line);
        assert_eq!((run.code, run.out.as_str()), (2, ""), "{line}: {run:?}");
        assert!(run.err.starts_with("error: "), "{line}: {run:?}");
    }
    assert!(work.made().is_empty());
}

#[test]
fn usage_errors_say_what_is_wrong() {
    let work = Work::new();
    for (line, message, hint) in [
        (
            "x a.zip --ouput out",
            "unknown option --ouput",
            "did you mean --output? For all options: tka x --help",
        ),
        (
            "x - --folder always",
            "there is no name for a folder when reading stdin",
            "choose the folder with -o DIR",
        ),
        (
            "x",
            "no archive given",
            "to read the archive from stdin: tka -",
        ),
        (
            "x a --max-ratio lots",
            "invalid value lots for --max-ratio: it takes a whole number or none",
            "for all options: tka x --help",
        ),
        (
            "x a --color blue",
            "invalid value blue for --color: it takes auto, always or never",
            "for all options: tka x --help",
        ),
        (
            "x a -o d -o e",
            "--output cannot be given more than once",
            "for all options: tka x --help",
        ),
    ] {
        work.run(line)
            .is(2, "", &format!("error: {message}\n  hint: {hint}\n"));
    }
}

#[test]
fn row17_every_argument_is_looked_up_before_any_work() {
    let mut work = Work::new();
    work.archive("here.tar", one_root().finish());
    let run = work.run("here.tar gone.tar also-gone.tar");
    run.is(
        3,
        "",
        "error: gone.tar: no such file\n  hint: check the name and folder\n\
         error: also-gone.tar: no such file\n  hint: check the name and folder\n",
    );
    assert!(work.made().is_empty());
    work.write("folder/x", "");
    work.run("folder").is(
        3,
        "",
        "error: folder: this is a folder, not an archive\n  \
         hint: name the archive file inside it\n",
    );
    let (run, lines) = work.json("here.tar gone.tar");
    assert_eq!(run.code, 3);
    assert_eq!(of(&lines, "archive").len(), 1);
    assert!(of(&lines, "archive")[0]["format"].is_null());
    assert_eq!(of(&lines, "error")[0]["kind"], "not_found");
}

#[cfg(windows)]
#[test]
fn row19_windows_expands_wildcards_for_cmd_and_powershell() {
    for shell in ["cmd", "powershell", "pwsh"] {
        let mut work = Work::new();
        work.archive("b.tar", Tar::new().file("from-b", "b").finish());
        work.archive("A.tar", Tar::new().file("from-a", "a").finish());
        let run = |pattern: &str| {
            let mut command = Command::new(shell);
            if shell == "cmd" {
                use std::os::windows::process::CommandExt;
                command.raw_arg(format!("/D /C \"\"{TKA}\" {pattern}\""));
            } else {
                command.args(["-NoProfile", "-Command"]);
                command.arg(format!("& '{TKA}' {pattern}; exit $LASTEXITCODE"));
            }
            command.current_dir(work.root()).output()
        };
        let Ok(output) = run("*.tar") else {
            skip(&format!("there is no {shell}"));
            continue;
        };
        let found = Run::new(output);
        assert_eq!(found.code, 0, "{shell}: {found:?}");
        assert_eq!(work.made(), ["from-a", "from-b"], "{shell}");
        let order: Vec<&str> = found
            .out
            .lines()
            .filter_map(|line| line.strip_prefix("Extracted "))
            .filter_map(|line| line.split(' ').next())
            .collect();
        assert_eq!(order, ["A.tar", "b.tar"], "{shell}");

        let none = Run::new(run("*.zip").unwrap());
        assert_eq!(none.code, 3, "{shell}: {none:?}");
        assert!(
            none.err.contains("*.zip: no files match"),
            "{shell}: {none:?}"
        );
    }
}

#[test]
fn row53_a_password_on_the_command_line_is_refused_and_not_repeated() {
    let work = Work::new();
    for line in [
        "x a.7z -pSECRET",
        "a.7z --password=SECRET",
        "x a.7z --password SECRET",
        "t a.7z -p SECRET",
        "x a.7z -yp SECRET",
        "x a.7z -ypSECRET",
        "x a.7z --passwrd=SECRET",
    ] {
        let run = work.run(line);
        assert_eq!(run.code, 2, "{line}");
        let said = format!("{}{}", run.out, run.err);
        assert!(!said.contains("SECRET"), "{line}: {said}");
    }
    let run = work.run("x a.7z -pSECRET");
    assert!(
        run.err.ends_with(
            "  hint: passwords are not accepted on the command line. Use --password-file or \
             --password-stdin\n"
        ),
        "{run:?}"
    );
}

#[test]
fn password_sources_are_read_before_any_work() {
    let mut work = Work::new();
    work.archive("a.tar", one_root().finish());
    work.write("empty", "\n\n");
    let run = work.run("a.tar --password-file empty");
    run.is(2, "", "error: the password file empty holds no password\n");
    assert_eq!(work.run("a.tar --password-file missing").code, 2);
    assert_eq!(work.piped("a.tar --password-stdin", b"").code, 2);
    assert!(!work.path("root").exists());
    assert_eq!(work.piped("a.tar --password-stdin", b"unused\n").code, 0);
}

#[cfg(windows)]
#[test]
fn row55_a_quote_left_by_a_trailing_backslash_is_named() {
    use std::os::windows::process::CommandExt;

    let work = Work::new();
    let output = Command::new("cmd")
        .raw_arg(format!("/D /C \"\"{TKA}\" -o \"C:\\my dir\\\" a.zip\""))
        .current_dir(work.root())
        .output()
        .unwrap();
    Run::new(output).is(
        2,
        "",
        "error: a path cannot contain \"\n  hint: remove the \\ before the closing quote\n",
    );
}
