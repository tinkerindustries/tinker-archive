//! Where output goes, selection, overwriting and damaged input.

use std::fs;

use crate::harness::*;

#[test]
fn row01_one_top_level_item_goes_straight_into_the_current_folder() {
    let mut work = Work::new();
    work.archive("one-root.tar.gz", one_root().gz());
    let run = work.run("one-root.tar.gz");
    let line = format!(
        "Extracted one-root.tar.gz to {} (2 files, 2 B, T)\n",
        native("root/")
    );
    run.is(0, &line, "");
    assert_eq!(work.made(), ["root", "root/a", "root/b"]);
}

#[test]
fn row02_several_top_level_items_get_a_folder_named_after_the_archive() {
    let mut work = Work::new();
    work.archive("many-roots.tar.gz", many_roots().gz());
    let run = work.run("many-roots.tar.gz");
    let line = format!(
        "Extracted many-roots.tar.gz to {} (2 files, 2 B, T)\n",
        native("many-roots/")
    );
    run.is(0, &line, "");
    assert_eq!(
        work.made(),
        [
            "many-roots",
            "many-roots/dir",
            "many-roots/dir/a",
            "many-roots/loose"
        ]
    );
}

fn late_second_item() -> Tar {
    let mut tar = Tar::new();
    for i in 0..50 {
        tar = tar.file(format!("dir/{i}"), "x");
    }
    tar.file("loose", "b")
}

#[test]
fn row03_a_second_item_at_the_very_end_gives_the_same_layout() {
    let mut work = Work::new();
    work.archive("late.tar", late_second_item().finish());
    work.archive("zipped.tar.gz", late_second_item().gz());
    assert_eq!(work.run("late.tar zipped.tar.gz").code, 0);
    let made = work.made();
    for folder in ["late", "zipped"] {
        assert!(made.contains(&format!("{folder}/dir/49")), "{made:?}");
        assert!(made.contains(&format!("{folder}/loose")), "{made:?}");
    }
    assert!(!made.iter().any(|n| n.starts_with("dir") || n == "loose"));
}

#[test]
fn row04_a_folder_already_there_is_neither_touched_nor_moved() {
    let mut work = Work::new();
    work.archive("late.tar", late_second_item().finish());
    work.write("dir/theirs", "mine");
    assert_eq!(work.run("late.tar").code, 0);
    assert_eq!(work.read("dir/theirs"), "mine");
    let made = work.made();
    assert_eq!(
        made.iter().filter(|n| n.starts_with("dir")).count(),
        2,
        "{made:?}"
    );
    assert!(made.contains(&"late/dir/0".to_owned()));
}

#[test]
fn row05_names_that_start_with_dot_slash_are_one_item() {
    let mut work = Work::new();
    let tar = Tar::new()
        .dir("./")
        .dir("./root")
        .file("./root/a", "a")
        .file("./root/b", "b");
    work.archive("dotted.tar", tar.finish());
    assert_eq!(work.run("dotted.tar").code, 0);
    assert_eq!(work.made(), ["root", "root/a", "root/b"]);
}

#[test]
fn row06_with_an_output_folder_everything_goes_directly_into_it() {
    let mut work = Work::new();
    work.archive("many-roots.tar.gz", many_roots().gz());
    let run = work.run("many-roots.tar.gz -o out");
    let line = format!(
        "Extracted many-roots.tar.gz to {} (2 files, 2 B, T)\n",
        native("out/")
    );
    run.is(0, &line, "");
    assert_eq!(work.made(), ["out", "out/dir", "out/dir/a", "out/loose"]);
}

#[test]
fn row07_folder_always_keeps_two_archives_apart() {
    let mut work = Work::new();
    work.archive("a.tar", many_roots().finish());
    work.archive("b.tar", one_root().finish());
    let run = work.run("a.tar b.tar -o out --folder always");
    let out = format!(
        "Extracted a.tar to {} (2 files, 2 B, T)\nExtracted b.tar to {} (2 files, 2 B, T)\n\
         2 archives (4 files, 4 B, T)\n",
        native("out/a/"),
        native("out/b/root/")
    );
    run.is(0, &out, "");
    let made = work.made();
    assert!(made.contains(&"out/a/loose".to_owned()), "{made:?}");
    assert!(made.contains(&"out/b/root/a".to_owned()), "{made:?}");
}

#[test]
fn row08_folder_never_leaves_everything_loose() {
    let mut work = Work::new();
    work.archive("many-roots.tar.gz", many_roots().gz());
    let run = work.run("many-roots.tar.gz --folder never");
    let line = format!(
        "Extracted many-roots.tar.gz to {} (2 files, 2 B, T)\n",
        native("./")
    );
    run.is(0, &line, "");
    assert_eq!(work.made(), ["dir", "dir/a", "loose"]);
}

#[test]
fn row09_an_archive_without_an_extension_gets_a_folder_beside_it() {
    let mut work = Work::new();
    work.archive("bundle", many_roots().finish());
    assert_eq!(work.run("bundle").code, 0);
    assert_eq!(
        work.made(),
        [
            "bundle-extracted",
            "bundle-extracted/dir",
            "bundle-extracted/dir/a",
            "bundle-extracted/loose"
        ]
    );
}

#[test]
fn row10_stripping_the_root_leaves_several_items_which_get_a_folder() {
    let mut work = Work::new();
    work.archive("one-root.tar.gz", one_root().gz());
    assert_eq!(work.run("one-root.tar.gz --strip-components 1").code, 0);
    assert_eq!(work.made(), ["one-root", "one-root/a", "one-root/b"]);
}

#[test]
fn row11_stripping_everything_is_no_match() {
    let mut work = Work::new();
    work.archive("one.tar.gz", one_root().gz());
    let run = work.run("one.tar.gz --strip-components 9");
    run.is(
        1,
        "",
        "error: one.tar.gz: nothing is left after removing 9 leading folders\n  \
         hint: use a smaller --strip-components\n",
    );
    assert!(work.made().is_empty());
    let (run, lines) = work.json("one.tar.gz --strip-components 9 -o out");
    assert_eq!(run.code, 1);
    assert_eq!(of(&lines, "error")[0]["kind"], "no_match");
    assert!(work.made().is_empty());
}

#[test]
fn row12_an_empty_archive_makes_nothing() {
    let mut work = Work::new();
    work.archive("empty.tar", Tar::new().finish());
    work.run("empty.tar")
        .is(0, "Extracted empty.tar (it is empty)\n", "");
    work.run("empty.tar -o out")
        .is(0, "Extracted empty.tar (it is empty)\n", "");
    assert!(work.made().is_empty());
}

#[test]
fn row13_the_command_word_may_be_left_out() {
    let runs: Vec<_> = ["x one.tar", "extract one.tar", "one.tar"]
        .iter()
        .map(|line| {
            let mut work = Work::new();
            work.archive("one.tar", one_root().finish());
            let run = work.run(line);
            (run.code, run.out, run.err, work.made())
        })
        .collect();
    assert_eq!(runs[0], runs[1]);
    assert_eq!(runs[0], runs[2]);
}

#[test]
fn row18_a_damaged_archive_does_not_stop_the_next() {
    let mut work = Work::new();
    work.archive("first.tar.gz", Tar::new().file("one", "1").gz());
    let cut = Tar::new().file("big", noise(100_000)).gz();
    work.archive("second.tar.gz", &cut[..cut.len() / 2]);
    work.archive("third.tar.gz", Tar::new().file("three", "3").gz());
    let run = work.run("first.tar.gz second.tar.gz third.tar.gz");
    assert_eq!(run.code, 3, "{run:?}");
    assert_eq!(work.made(), ["one", "three"]);
    assert!(
        run.out
            .ends_with("3 archives, 1 with problems (2 files, 2 B, T)\n"),
        "{run:?}"
    );
    assert!(
        run.out
            .contains("Nothing was extracted from second.tar.gz\n")
    );
}

#[test]
fn row21_patterns_match_case_unless_told_otherwise() {
    let mut work = Work::new();
    work.archive("one.tar", one_root().finish());
    work.run("one.tar -i ROOT/A").is(
        1,
        "",
        "error: no entry matches ROOT/A\n  hint: root/a does. Matching is case-sensitive; add \
         --ignore-case, or run: tka l one.tar\n",
    );
    assert!(work.made().is_empty());
    assert_eq!(work.run("one.tar -i ROOT/A --ignore-case").code, 0);
    assert_eq!(work.made(), ["root", "root/a"]);
}

#[test]
fn row22_a_pattern_that_matches_nothing_is_an_error_but_the_others_extract() {
    let mut work = Work::new();
    work.archive("one.tar", one_root().finish());
    let run = work.run("one.tar -i root/a -i nothing");
    assert_eq!(run.code, 1);
    assert_eq!(
        run.err,
        "error: no entry matches nothing\n  hint: run: tka l one.tar\n"
    );
    assert!(run.out.starts_with("Extracted one.tar to "), "{run:?}");
    assert_eq!(work.made(), ["root", "root/a"]);
    let (_, lines) = work.json("one.tar -i nothing -o out");
    let error = of(&lines, "error")[0];
    assert!(error["archive"].is_null());
    assert_eq!(error["path"], "nothing");
    assert_eq!(of(&lines, "summary")[0]["status"], "partial");
}

#[test]
fn row23_a_folder_is_included_and_an_exclusion_wins() {
    let mut work = Work::new();
    let tar = Tar::new()
        .file("docs/a.md", "a")
        .file("docs/b.tmp", "b")
        .file("docs/deep/c.md", "c")
        .file("other", "o");
    work.archive("site.tar", tar.finish());
    let run = work.tka(&["site.tar", "-i", "docs", "-e", "*.tmp"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(
        work.made(),
        ["docs", "docs/a.md", "docs/deep", "docs/deep/c.md"]
    );
    // Nothing selected and nothing asked for: no result line.
    work.run("site.tar -e * -o out").is(0, "", "");
}

#[test]
fn row24_an_existing_file_is_kept_and_the_others_extracted() {
    let mut work = Work::new();
    work.archive("one.tar", one_root().finish());
    work.write("root/a", "mine");
    let run = work.run("one.tar");
    let out = format!(
        "Extracted one.tar to {} with 1 problem (1 file, 1 B, T)\n",
        native("root/")
    );
    run.is(
        1,
        &out,
        "error: one.tar: root/a: already exists\n  \
         hint: choose with --overwrite replace, skip or rename\n",
    );
    assert_eq!(work.read("root/a"), "mine");
    assert_eq!(work.read("root/b"), "b");
}

#[test]
fn row25_each_overwrite_mode() {
    for (option, a, extra, renamed) in [
        ("--overwrite skip", "mine", "; 1 skipped", false),
        ("--overwrite replace", "a", "", false),
        ("-y", "a", "", false),
        ("--overwrite rename", "mine", "; 1 renamed", true),
    ] {
        let mut work = Work::new();
        work.archive("one.tar", one_root().finish());
        work.write("root/a", "mine");
        let run = work.run(&format!("one.tar {option}"));
        assert_eq!((run.code, run.err.as_str()), (0, ""), "{option}");
        assert!(run.out.contains(extra), "{option}: {run:?}");
        assert_eq!(work.read("root/a"), a, "{option}");
        assert_eq!(work.path("root/a (1)").exists(), renamed, "{option}");
    }
}

#[test]
fn row26_rename_takes_the_lowest_free_number() {
    let mut work = Work::new();
    work.archive("a.tar", Tar::new().file("a.txt", "new").finish());
    work.write("a.txt", "one");
    work.write("a (1).txt", "two");
    let run = work.run("a.tar --overwrite rename -v");
    assert_eq!(run.code, 0);
    assert!(run.out.starts_with("a.txt -> a (2).txt\n"), "{run:?}");
    assert_eq!(work.read("a (2).txt"), "new");
    assert_eq!(work.read("a.txt"), "one");
}

/// A tar.gz that ends in the middle of its second file.
fn cut_in_half() -> Vec<u8> {
    let whole = Tar::new()
        .file("before", "kept")
        .file("big", noise(400_000))
        .gz();
    whole[..whole.len() / 2].to_vec()
}

#[test]
fn row27_replacing_with_a_damaged_entry_keeps_the_old_file() {
    let mut work = Work::new();
    work.archive("cut.tar.gz", cut_in_half());
    work.write("big", "old");
    assert_eq!(work.run("cut.tar.gz -o . -y").code, 3);
    assert_eq!(work.read("big"), "old");
    assert_eq!(work.made(), ["before", "big"]);
}

#[test]
fn row28_a_folder_is_never_replaced_by_a_file() {
    let mut work = Work::new();
    work.archive("one.tar", one_root().finish());
    work.write("root/a/inside", "mine");
    let run = work.run("one.tar -y");
    assert_eq!(run.code, 1);
    assert_eq!(
        run.err,
        "error: one.tar: root/a: a folder with that name already exists\n  \
         hint: move it away, or choose another folder with -o\n"
    );
    assert_eq!(work.read("root/a/inside"), "mine");
}

#[test]
fn row31_from_stdin_there_is_no_extra_folder() {
    let work = Work::new();
    let run = work.piped("-", &many_roots().gz());
    let line = format!("Extracted stdin to {} (2 files, 2 B, T)\n", native("./"));
    run.is(0, &line, "");
    assert_eq!(work.made(), ["dir", "dir/a", "loose"]);
    let run = work.piped(
        "x - -o out --strip-components 1 --overwrite skip",
        &one_root().finish(),
    );
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(work.read("out/a"), "a");
}

#[test]
fn row32_a_zip_from_stdin_needs_a_file() {
    let work = Work::new();
    let zip = b"PK\x03\x04and then nothing much";
    work.piped("-", zip).is(
        3,
        "",
        "error: stdin: zip archives cannot be read from a pipe\n  \
         hint: save it to a file first, then run tka on that\n",
    );
    let run = work.piped("- --json", zip);
    let lines = json_lines(&run);
    assert_eq!(of(&lines, "archive")[0]["format"], "zip");
    assert_eq!(of(&lines, "archive")[0]["path"], "-");
    assert_eq!(of(&lines, "error")[0]["kind"], "needs_seek");
}

#[test]
fn row35_a_gzip_file_is_named_after_itself_not_after_its_header() {
    let mut work = Work::new();
    work.archive("log.txt.gz", gzip::compress(b"lines"));
    let run = work.run("log.txt.gz");
    run.is(0, "Extracted log.txt.gz to log.txt (1 file, 5 B, T)\n", "");
    assert_eq!(work.read("log.txt"), "lines");

    let mut work = Work::new();
    work.archive("x", gzip::compress_named("../../etc/y", b"stored"));
    // `tka x` alone would be the command with no archive.
    let run = work.run("x x");
    run.is(0, "Extracted x to y (1 file, 6 B, T)\n", "");
    assert_eq!(work.made(), ["y"]);
}

#[test]
fn row36_content_decides_what_a_file_is() {
    let mut work = Work::new();
    work.archive("really-a-tarball.zip", one_root().gz());
    let run = work.run("really-a-tarball.zip -v");
    assert_eq!(run.code, 0);
    assert_eq!(run.err, "note: really-a-tarball.zip is a tar.gz archive\n");

    for (name, bytes, message, hint) in [
        (
            "page.zip",
            &b"<!DOCTYPE html><html>sign in</html>"[..],
            "not an archive",
            "it looks like a web page. The download may have needed a login; open the link in a \
             browser",
        ),
        (
            "empty.zip",
            b"",
            "not an archive",
            "it looks like an empty file",
        ),
        (
            "a.xz",
            b"\xfd7zXZ\0\0\x04",
            "xz archives are not supported",
            "use another tool for this one",
        ),
        (
            "junk.zip",
            b"\x00\x01\x02\x03",
            "not an archive",
            "it may be damaged or only partly downloaded",
        ),
    ] {
        work.archive(name, bytes);
        work.run(name).is(
            3,
            "",
            &format!("error: {name}: {message}\n  hint: {hint}\n"),
        );
    }
    // Recognised, and not supported by a build without RAR.
    #[cfg(not(feature = "rar"))]
    {
        work.archive("a.rar", b"Rar!\x1a\x07\x01\0more");
        let (run, lines) = work.json("l a.rar");
        assert_eq!(run.code, 3);
        assert_eq!(of(&lines, "archive")[0]["format"], "rar");
        assert_eq!(of(&lines, "error")[0]["kind"], "unsupported_format");
    }
}

#[test]
fn row37_a_truncated_archive_keeps_what_was_finished() {
    let mut work = Work::new();
    work.archive("cut.tar.gz", cut_in_half());
    let run = work.run("cut.tar.gz -o out");
    let out = format!(
        "Extracted cut.tar.gz to {} with 1 problem (1 file, 4 B, T)\n",
        native("out/")
    );
    assert_eq!(
        run.err,
        "error: cut.tar.gz: the archive ends too early\n  \
         hint: it is probably only partly downloaded. Download it again\n"
    );
    assert_eq!((run.code, run.out), (3, out));
    assert_eq!(work.made(), ["out", "out/before"]);
    assert_eq!(work.json("t cut.tar.gz").0.code, 3);
    assert_eq!(work.json("l cut.tar.gz").0.code, 3);
}

#[test]
fn row38_extra_data_after_the_end_is_only_a_warning() {
    let mut work = Work::new();
    let mut bytes = gzip::compress(b"data");
    bytes.extend_from_slice(b"garbage");
    work.archive("a.gz", bytes);
    let run = work.run("a.gz");
    run.is(
        0,
        "Extracted a.gz to a (1 file, 4 B, T)\n",
        "warning: a.gz: ignored extra data after the end of the archive\n",
    );
    let (_, lines) = work.json("a.gz -o out");
    assert_eq!(of(&lines, "warning")[0]["kind"], "trailing_data");
}

#[test]
fn row41_a_gzip_bomb_stops_at_the_ratio_and_leaves_nothing() {
    let mut work = Work::new();
    work.archive("zeros.gz", gzip::zeros(2_000_000_000));
    let run = work.run("zeros.gz");
    run.is(
        5,
        "Nothing was extracted from zeros.gz\n",
        "error: zeros.gz: stopped: it expands more than 1000 times, like an archive bomb\n  \
         hint: if you trust it, run again with --max-ratio none\n",
    );
    assert!(work.made().is_empty());
    // Testing decodes all of it without filling the disk.
    let run = work.run("t zeros.gz --max-ratio none");
    run.is(0, "zeros.gz: OK (1 file, 2.0 GB, T)\n", "");
}

#[test]
fn row42_size_and_entry_limits_name_their_options() {
    let mut work = Work::new();
    work.archive("big.tar", Tar::new().file("a", noise(2000)).finish());
    work.run("big.tar --max-size 1KB").is(
        5,
        "Nothing was extracted from big.tar\n",
        "error: big.tar: stopped: more than 1.0 KB of output\n  \
         hint: if you trust it, run again with --max-size none\n",
    );
    assert!(work.made().is_empty());
    work.archive("three.tar", one_root().finish());
    let run = work.run("three.tar --max-entries 2");
    assert_eq!(run.code, 5);
    assert_eq!(
        run.err,
        "error: three.tar: stopped: more than 2 entries\n  \
         hint: if you trust it, run again with --max-entries none\n"
    );
    for command in ["l", "t"] {
        assert_eq!(
            work.run(&format!("{command} three.tar --max-entries 2"))
                .code,
            5
        );
    }
    assert_eq!(work.json("three.tar --max-entries 2 -o j").0.code, 5);
}

#[cfg(windows)]
#[test]
fn row56_a_symlink_that_windows_refuses_is_one_entry_error() {
    if tinker_archive_testkit::symlinks_work() {
        return skip("symbolic links can be made here");
    }
    let mut work = Work::new();
    let tar = Tar::new().file("d/target", "t").symlink("d/link", "target");
    work.archive("links.tar", tar.finish());
    let run = work.run("links.tar");
    assert_eq!(run.code, 1);
    assert_eq!(
        run.err,
        "error: links.tar: d/link: Windows did not allow creating a symbolic link\n  \
         hint: turn on Developer Mode in Windows settings, or run as administrator\n"
    );
    assert_eq!(work.made(), ["d", "d/target"]);
}

#[test]
fn row69_an_archive_is_never_replaced_by_its_own_contents() {
    let mut work = Work::new();
    let tar = Tar::new().file("a.tar", "impostor").file("b", "b").finish();
    work.archive("a.tar", &tar);
    let run = work.run("a.tar -y -o .");
    assert_eq!(run.code, 1);
    assert_eq!(
        run.err.lines().next(),
        Some("error: a.tar: a.tar: already exists")
    );
    assert_eq!(fs::read(work.path("a.tar")).unwrap(), tar);
    assert_eq!(work.read("b"), "b");
}

#[test]
fn row71_the_top_item_that_shares_the_folders_name_is_moved_inside_it() {
    let mut names = vec!["photos"];
    // One name to these file systems.
    if cfg!(any(windows, target_os = "macos")) {
        names.push("Photos");
    }
    for top in names {
        let mut work = Work::new();
        let tar = Tar::new()
            .file(format!("{top}/a.jpg"), "a")
            .file("LICENSE", "l");
        work.archive("photos.tar", tar.finish());
        let run = work.run("photos.tar");
        assert_eq!(run.code, 0, "{run:?}");
        assert_eq!(
            work.made(),
            [
                "photos".to_owned(),
                "photos/LICENSE".to_owned(),
                format!("photos/{top}"),
                format!("photos/{top}/a.jpg")
            ],
            "{top}"
        );
    }
}

#[test]
fn row72_a_clash_in_the_named_folder_is_reported_where_it_is() {
    let tar = Tar::new().file("src/a.txt", "new").file("LICENSE", "l");
    let mut work = Work::new();
    work.archive("many.tar", tar.clone().finish());
    work.write("many/src/a.txt", "mine");
    let run = work.run("many.tar");
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        run.err.lines().next(),
        Some("error: many.tar: src/a.txt: already exists")
    );
    assert_eq!(work.read("many/src/a.txt"), "mine");
    assert_eq!(work.read("many/LICENSE"), "l");
    assert!(!work.path("src").exists());

    assert_eq!(work.run("many.tar -y").code, 0);
    assert_eq!(work.read("many/src/a.txt"), "new");
    assert!(!work.path("src").exists());
}

#[test]
fn json_results_name_where_things_ended_up_after_a_late_folder() {
    let mut work = Work::new();
    work.archive("many-roots.tar", many_roots().finish());
    let (run, lines) = work.json("many-roots.tar -v");
    assert_eq!(run.code, 0);
    let folder = fs::canonicalize(work.root()).unwrap().join("many-roots");
    for result in of(&lines, "result") {
        let output = result["output"].as_str().unwrap();
        assert!(
            fs::canonicalize(output).unwrap().starts_with(&folder),
            "{output}"
        );
    }
    let done = of(&lines, "done")[0];
    assert!(
        done["destination"]
            .as_str()
            .unwrap()
            .ends_with("many-roots")
    );
    assert!(done["top_level"].is_null());
    assert_eq!(done["files"], 2);
}

#[test]
fn a_refused_name_is_not_blamed_on_the_folder() {
    let mut work = Work::new();
    let long = "n".repeat(300);
    work.archive(
        "a.tar",
        Tar::new().file(&long, "x").file("ok", "y").finish(),
    );
    let run = work.run("x a.tar");
    assert_eq!(run.code, 1, "{run:?}");
    let hint = "hint: this disk cannot hold that name. Leave the file out with -e";
    assert!(run.err.contains(hint), "{run:?}");
}

/// Two names that the disk takes for one leave one file: `tka` says so, naming
/// both, and counts one. The test goes by what the disk does.
#[test]
fn names_that_become_one_are_warned_of() {
    let mut work = Work::new();
    let tar = Tar::new()
        .file("d/Name.txt", "first")
        .file("d/name.txt", "two");
    work.archive("a.tar", tar.finish());
    work.write("probe", "");
    let folds = work.path("PROBE").exists();

    let run = work.run("a.tar -o out --overwrite replace");
    let line = |files: &str| format!("Extracted a.tar to {} ({files}, T)\n", native("out/d/"));
    if folds {
        let warning = "warning: a.tar: d/name.txt: replaced d/Name.txt: \
                       this disk takes the two names for one\n";
        run.is(0, &line("1 file, 3 B"), warning);
    } else {
        run.is(0, &line("2 files, 8 B"), "");
    }

    let (run, lines) = work.json("a.tar -o json --overwrite replace");
    assert_eq!(run.code, 0, "{run:?}");
    let done = of(&lines, "done")[0];
    assert_eq!(done["files"], if folds { 1 } else { 2 });
    assert_eq!(done["bytes"], if folds { 3 } else { 8 });
    let warnings = of(&lines, "warning");
    assert_eq!(warnings.len(), usize::from(folds), "{run:?}");
    if let [warning] = warnings[..] {
        assert_eq!(warning["kind"], "merged_names");
        assert_eq!(warning["index"], 1);
        assert_eq!(warning["path"], "d/name.txt");
    }

    // Like errors, only so many are printed.
    let mut tar = Tar::new();
    for i in 0..25 {
        tar = tar.file(format!("N{i}"), "").file(format!("n{i}"), "");
    }
    work.archive("many.tar", tar.finish());
    let run = work.run("many.tar -o many --overwrite replace");
    assert_eq!(run.code, 0, "{run:?}");
    let warnings = run
        .err
        .lines()
        .filter(|l| l.starts_with("warning:"))
        .count();
    assert_eq!(warnings, if folds { 20 } else { 0 }, "{run:?}");
    let rest = "and 5 more warnings. Use -v or --json to see them all";
    assert_eq!(run.err.contains(rest), folds, "{run:?}");
}
