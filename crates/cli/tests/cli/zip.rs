//! The rows ZIP brings. Row 59 needs a terminal and is in `tty.rs`; row 70 is
//! also tested beside the engine.

use tinker_archive_testkit::zip::{self, Member, Zip};

use crate::harness::*;

fn secret(password: &str) -> Vec<u8> {
    Zip::new()
        .member(
            Member::new("secret.txt")
                .data("hidden")
                .method(zip::DEFLATE)
                .aes(password, 3, 2),
        )
        .finish()
}

#[test]
fn row57_no_password_a_wrong_one_and_the_right_one() {
    let mut work = Work::new();
    work.archive("a.zip", secret("right"));

    let run = work.run("a.zip");
    assert_eq!(run.code, 4, "{run:?}");
    assert!(
        run.err
            .starts_with("error: a.zip: secret.txt: a password is needed\n  hint: "),
        "{}",
        run.err
    );

    work.archive("wrong.txt", "wrong\n");
    let run = work.run("a.zip --password-file wrong.txt");
    assert_eq!(run.code, 4, "{run:?}");
    assert!(
        run.err.starts_with(
            "error: a.zip: secret.txt: wrong password\n  hint: check the password, including capital letters\n"
        ),
        "{}",
        run.err
    );
    assert!(!format!("{}{}", run.out, run.err).contains("wrong\n  "));
    assert!(work.made().is_empty());

    work.archive("right.txt", "right\n");
    let run = work.run("a.zip --password-file right.txt");
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(work.read("secret.txt"), "hidden");

    let run = work.piped("a.zip -o piped --password-stdin", b"right\n");
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(work.read("piped/secret.txt"), "hidden");
    assert!(!format!("{}{}", run.out, run.err).contains("right"));
}

#[test]
fn row58_two_archives_and_two_passwords_in_one_file() {
    let mut work = Work::new();
    work.archive("one.zip", secret("first"));
    work.archive(
        "two.zip",
        Zip::new()
            .member(Member::new("other.txt").data("2").zipcrypto("second"))
            .finish(),
    );
    work.archive("passwords", "second\nfirst\n");
    let run = work.run("one.zip two.zip --password-file passwords");
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(work.made(), ["other.txt", "secret.txt"]);
}

#[test]
fn row58_entries_of_one_archive_with_their_own_passwords() {
    // The password that is wrong for the first entry is the one the second
    // wants.
    let mut work = Work::new();
    let mut zip = Zip::new();
    for i in 0..40 {
        let password = if i % 2 == 0 { "first" } else { "second" };
        zip = zip.member(Member::new(format!("m/{i}")).data("x").aes(password, 3, 2));
    }
    work.archive("mixed.zip", zip.finish());
    work.archive("passwords", "second\nfirst\n");
    let run = work.run("mixed.zip --password-file passwords --threads 8");
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(work.made().len(), 41);
}

#[test]
fn row60_the_plain_entry_is_extracted_without_a_password() {
    let mut work = Work::new();
    work.archive(
        "a.zip",
        Zip::new()
            .member(Member::new("m/locked").data("s").zipcrypto("pw"))
            .file("m/plain", "p")
            .finish(),
    );
    let run = work.run("a.zip");
    assert_eq!(run.code, 4, "{run:?}");
    assert!(
        run.err.contains("m/locked: a password is needed"),
        "{run:?}"
    );
    assert_eq!(work.made(), ["m", "m/plain"]);
}

/// What Finder makes of a folder of two pictures.
fn from_finder() -> Vec<u8> {
    Zip::new()
        .dir("photos")
        .file("photos/a.jpg", "aaaa")
        .file("photos/b.jpg", "bbbb")
        .dir("__MACOSX")
        .dir("__MACOSX/photos")
        .file("__MACOSX/photos/._a.jpg", "meta")
        .file("__MACOSX/photos/._b.jpg", "meta")
        .finish()
}

#[test]
fn row61_a_zip_from_finder_gives_one_folder() {
    let mut work = Work::new();
    work.archive("finder.zip", from_finder());
    let run = work.run("finder.zip");
    run.is(
        0,
        &format!(
            "Extracted finder.zip to {} (2 files, 8 B, T; 2 macOS metadata files left out)\n",
            native("photos/")
        ),
        "",
    );
    assert_eq!(work.made(), ["photos", "photos/a.jpg", "photos/b.jpg"]);

    let (run, lines) = work.json("finder.zip -o again");
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(of(&lines, "done")[0]["metadata_skipped"], 2);

    // Listing and testing include it.
    assert!(
        work.run("l finder.zip")
            .out
            .contains("__MACOSX/photos/._a.jpg")
    );
    let (_, lines) = work.json("t finder.zip");
    assert_eq!(of(&lines, "done")[0]["files"], 4);
    assert_eq!(of(&lines, "done")[0]["metadata_skipped"], 0);

    // Asking for entries brings it back.
    let run = work.run("x finder.zip -i ** -o all");
    assert_eq!(run.code, 0, "{run:?}");
    assert!(!run.out.contains("left out"), "{run:?}");
    assert_eq!(work.read("all/__MACOSX/photos/._a.jpg"), "meta");
}

#[test]
fn a_tar_made_on_a_mac_gives_its_files_without_their_companions() {
    // The magic number and version of AppleDouble, and the rest of a header.
    let apple = b"\x00\x05\x16\x07\x00\x02\x00\x00Mac OS X        \x00\x00";
    let mut work = Work::new();
    work.archive(
        "mac.tar.gz",
        Tar::new()
            .file("./._photos", apple)
            .dir("./photos/")
            .file("./photos/._a.jpg", apple)
            .file("./photos/a.jpg", "aaaa")
            .file("./photos/b.jpg", "bbbb")
            .file("./photos/._mine", "not metadata, though it starts so")
            .gz(),
    );
    let run = work.run("mac.tar.gz");
    run.is(
        0,
        &format!(
            "Extracted mac.tar.gz to {} (3 files, 41 B, T; 2 macOS metadata files left out)\n",
            native("photos/")
        ),
        "",
    );
    assert_eq!(
        work.made(),
        ["photos", "photos/._mine", "photos/a.jpg", "photos/b.jpg"]
    );

    let (run, lines) = work.json("mac.tar.gz -o again");
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(of(&lines, "done")[0]["metadata_skipped"], 2);

    // Listing and testing include them.
    assert!(work.run("l mac.tar.gz").out.contains("photos/._a.jpg"));
    let (_, lines) = work.json("t mac.tar.gz");
    assert_eq!(of(&lines, "done")[0]["files"], 5);
    assert_eq!(of(&lines, "done")[0]["metadata_skipped"], 0);

    // Asking for entries brings them back.
    let run = work.run("x mac.tar.gz -i ** -o all");
    assert_eq!(run.code, 0, "{run:?}");
    assert!(!run.out.contains("left out"), "{run:?}");
    assert_eq!(
        std::fs::read(work.path("all/photos/._a.jpg")).unwrap(),
        apple.as_slice()
    );
}

/// What `ditto -c -k` makes without `--sequesterRsrc`.
#[test]
fn a_zip_made_by_ditto_gives_its_files_without_their_companions() {
    let apple = b"\x00\x05\x16\x07\x00\x02\x00\x00Mac OS X        \x00\x00";
    let mut work = Work::new();
    work.archive(
        "ditto.zip",
        Zip::new()
            .file("big.bin", "bbbb")
            .deflated("._big.bin", apple)
            .file("._mine", "not metadata, though it starts so")
            .finish(),
    );
    let run = work.run("ditto.zip -o out");
    assert_eq!((run.code, run.err.as_str()), (0, ""), "{run:?}");
    assert!(
        run.out.contains("1 macOS metadata file left out"),
        "{run:?}"
    );
    assert_eq!(work.made(), ["out", "out/._mine", "out/big.bin"]);

    assert!(work.run("l ditto.zip").out.contains("._big.bin"));
    let run = work.run("x ditto.zip -i ** -o all");
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(
        std::fs::read(work.path("all/._big.bin")).unwrap(),
        apple.as_slice()
    );
}

#[test]
fn row62_one_damaged_entry_does_not_stop_the_others() {
    let mut work = Work::new();
    let mut zip = Zip::new();
    for i in 0..100 {
        let mut member = Member::new(format!("m/{i}"))
            .data("some data")
            .method(zip::DEFLATE);
        if i == 41 {
            member = member.claimed_crc(7);
        }
        zip = zip.member(member);
    }
    work.archive("a.zip", zip.finish());
    let run = work.run("a.zip");
    assert_eq!(run.code, 1, "{run:?}");
    assert!(
        run.err
            .starts_with("error: a.zip: m/41: the data is damaged (checksum does not match)\n"),
        "{}",
        run.err
    );
    assert_eq!(work.made().len(), 100);
    assert!(!work.path("m/41").exists());
}

#[test]
fn row63_an_overlapping_entry_bomb_is_refused() {
    let mut work = Work::new();
    // One megabyte listed 900 times: just under the size at which the ratio
    // limit would stop it first.
    let one = Zip::new().deflated("a", vec![0; 1 << 20]).finish();
    let end = one.len() - 22;
    let offset = u32::from_le_bytes(one[end + 16..end + 20].try_into().unwrap()) as usize;
    let record = &one[offset..end];
    let count = 900_u16;
    let mut bomb = one[..offset].to_vec();
    for _ in 0..count {
        bomb.extend_from_slice(record);
    }
    let mut tail = one[end..].to_vec();
    tail[8..10].copy_from_slice(&count.to_le_bytes());
    tail[10..12].copy_from_slice(&count.to_le_bytes());
    let size = u32::from(count) * record.len() as u32;
    tail[12..16].copy_from_slice(&size.to_le_bytes());
    bomb.extend(tail);
    work.archive("bomb.zip", bomb);

    let run = work.run("bomb.zip -o out");
    assert_eq!(run.code, 1, "{run:?}");
    assert!(run.err.contains("zip bomb"), "{}", run.err);
    assert!(!work.path("out/a").exists());
}

#[test]
fn row70_more_than_the_free_space_is_warned_of() {
    let mut work = Work::new();
    work.archive(
        "a.zip",
        Zip::new()
            .file("m/honest", "h")
            .member(
                Member::new("m/huge")
                    .data("x")
                    .claimed_size(1 << 55)
                    .zip64(),
            )
            .finish(),
    );
    let run = work.run("a.zip --max-ratio none");
    assert_eq!(run.code, 1, "{run:?}");
    assert!(
        run.err.contains("warning: a.zip: this needs "),
        "{}",
        run.err
    );
    assert!(run.err.contains(" free\n"), "{}", run.err);
    assert_eq!(work.read("m/honest"), "h");

    // Declared sizes over a limit stop it before anything is written.
    let run = work.run("a.zip -o out --max-size 1GB");
    assert_eq!(run.code, 5, "{run:?}");
    assert!(!work.path("out").exists());
}

#[test]
fn dates_without_a_zone_are_shown_as_stored() {
    let mut work = Work::new();
    work.archive(
        "a.zip",
        Zip::new()
            .member(Member::new("dos").data("d").made_by(zip::DOS))
            .member(
                Member::new("utc")
                    .data("u")
                    .extra(0x5455, zip::timestamp(0)),
            )
            .finish(),
    );
    let (_, lines) = work.json("l a.zip");
    let entries = of(&lines, "entry");
    assert_eq!(entries[0]["modified"], "2023-11-14T22:13:20");
    assert_eq!(entries[1]["modified"], "1970-01-01T00:00:00Z");
    assert_eq!(entries[0]["method"], "store");
    assert!(work.run("l a.zip").out.contains("2023-11-14 22:13  dos"));
}

#[test]
fn split_archives_are_read_from_their_first_part() {
    let mut work = Work::new();
    let data = noise(5000);
    let zip = Zip::new().file("m/a", &data).file("m/b", &data);
    let whole = zip.finish();
    let parts: Vec<_> = whole.chunks(3000).collect();
    for (i, part) in parts.iter().enumerate() {
        work.archive(&format!("set.zip.{:03}", i + 1), part);
    }
    // Every part is named, as a shell's `*` would, and it is done once.
    let line: Vec<String> = (1..=parts.len())
        .map(|i| format!("set.zip.{i:03}"))
        .collect();
    let (run, lines) = work.json(&line.join(" "));
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(of(&lines, "done").len(), 1);
    assert_eq!(work.made(), ["m", "m/a", "m/b"]);

    std::fs::remove_file(work.path("set.zip.002")).unwrap();
    let (run, lines) = work.json("set.zip.001 -o gone");
    assert_eq!(run.code, 3, "{run:?}");
    assert_eq!(of(&lines, "error")[0]["kind"], "missing_volume");
    assert!(run.out.contains("set.zip.002 is missing"), "{}", run.out);

    let spanned = zip.spanned(4000);
    let (last, numbered) = spanned.split_last().unwrap();
    for (i, part) in numbered.iter().enumerate() {
        work.archive(&format!("pk.z{:02}", i + 1), part);
    }
    work.archive("pk.zip", last);
    let run = work.run("pk.zip -o spanned");
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(
        std::fs::read(work.path("spanned/m/b")).unwrap(),
        data,
        "{run:?}"
    );
}

/// What Windows packs, with a read-only file, a hidden one and one that is both.
fn from_windows(data: &str) -> Vec<u8> {
    let member = |name, attributes| {
        Member::new(name)
            .data(data)
            .made_by(zip::DOS)
            .external(attributes)
    };
    Zip::new()
        .member(member("d/readonly", 0x01))
        .member(member("d/hidden", 0x02))
        .member(member("d/both", 0x03))
        .member(member("d/plain", 0x20))
        .finish()
}

#[test]
fn read_only_and_hidden_files_are_replaced_on_a_second_run() {
    let mut work = Work::new();
    work.archive("first.zip", from_windows("first"));
    work.archive("second.zip", from_windows("second"));
    for (line, data) in [
        ("first.zip -o out", "first"),
        ("first.zip -o out --overwrite replace", "first"),
        ("second.zip -o out --overwrite replace", "second"),
    ] {
        let run = work.run(line);
        assert_eq!((run.code, run.err.as_str()), (0, ""), "{line}: {run:?}");
        for (name, _attributes) in [("readonly", 1), ("hidden", 2), ("both", 3), ("plain", 0)] {
            let name = format!("out/d/{name}");
            assert_eq!(work.read(&name), data, "{line}: {name}");
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                let found = std::fs::metadata(work.path(&name))
                    .unwrap()
                    .file_attributes();
                assert_eq!(found & 3, _attributes, "{line}: {name}");
            }
        }
        // No temporary file is left behind.
        assert_eq!(work.made().len(), 6, "{line}: {:?}", work.made());
    }
}
