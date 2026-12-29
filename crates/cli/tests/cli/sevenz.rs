//! 7z through `tka`: rows 64 and 65, and what else `docs/design/cli.md` says
//! the format adds.

use tinker_archive_testkit::sevenz::{Coding, SevenZ};

use crate::harness::{Work, noise, of};

/// The archive of rows 64 and the wrong passwords: names and contents
/// encrypted with `secret`.
fn hidden() -> Vec<u8> {
    SevenZ::new()
        .solid(
            &[Coding::Lzma2, Coding::Aes("secret")],
            &[("plans/a.txt", "one"), ("plans/b.txt", "two")],
        )
        .header_coding(&[Coding::Lzma, Coding::Aes("secret")])
        .build()
}

#[test]
fn row64_encrypted_names_need_the_password_to_list() {
    let mut work = Work::new();
    work.archive("secret.7z", hidden());
    work.archive("password", "secret\n");
    work.archive("wrong", "guess\n");

    let run = work.run("l secret.7z");
    assert_eq!(run.code, 4, "{}{}", run.out, run.err);
    assert!(run.err.contains("a password is needed"), "{}", run.err);
    assert!(!run.out.contains("plans"), "{}", run.out);

    let (run, lines) = work.json("l secret.7z --password-file wrong");
    assert_eq!(run.code, 4);
    assert_eq!(of(&lines, "error")[0]["kind"], "wrong_password");
    // 7z cannot tell the one from the other.
    let message = of(&lines, "error")[0]["message"].as_str().unwrap();
    assert!(message.contains("damaged"), "{message}");

    let run = work.run("l secret.7z --password-file password");
    assert_eq!(run.code, 0, "{}", run.err);
    assert!(run.out.contains("plans/a.txt"), "{}", run.out);

    let run = work.piped("x secret.7z --password-stdin -o out", b"secret\n");
    assert_eq!(run.code, 0, "{}", run.err);
    assert_eq!(work.read("out/plans/b.txt"), "two");
}

#[test]
fn row65_the_memory_hint_gives_a_value_that_works() {
    let mut work = Work::new();
    let data = noise(256 << 10);
    for (name, coding) in [("lzma2.7z", Coding::Lzma2), ("ppmd.7z", Coding::Ppmd)] {
        work.archive(
            name,
            SevenZ::new().solid(&[coding], &[("big", &data)]).build(),
        );
        for command in ["x", "t"] {
            let (run, lines) = work.json(&format!("{command} {name} --max-memory 100kB"));
            assert_eq!(run.code, 5, "{}", run.out);
            let error = of(&lines, "error")[0];
            assert_eq!(error["kind"], "limit_exceeded");
            let hint = error["hint"].as_str().unwrap();
            let option = &hint[hint.find("--max-memory").expect(hint)..];
            assert_eq!(work.made(), Vec::<String>::new(), "nothing was written");

            let destination = match command {
                "x" => format!("-o {name}.out"),
                _ => String::new(),
            };
            let run = work.run(&format!("{command} {name} {option} {destination}"));
            assert_eq!(run.code, 0, "{option}: {}", run.err);
            let _ = std::fs::remove_dir_all(work.path(&format!("{name}.out")));
        }
    }
}

#[test]
fn a_split_7z_is_found_from_any_of_its_parts() {
    let mut work = Work::new();
    let data = noise(30_000);
    let whole = SevenZ::new()
        .solid(&[Coding::Copy], &[("x/data", &data), ("x/more", &data)])
        .build();
    for (i, part) in whole.chunks(25_000).enumerate() {
        work.archive(&format!("set.7z.00{}", i + 1), part);
    }
    let run = work.run("set.7z.002");
    assert_eq!(run.code, 0, "{}", run.err);
    assert_eq!(work.made(), ["x", "x/data", "x/more"]);

    std::fs::remove_file(work.path("set.7z.003")).unwrap();
    let (run, lines) = work.json("t set.7z.001");
    assert_eq!(run.code, 3);
    assert_eq!(of(&lines, "error")[0]["kind"], "missing_volume");
}

#[test]
fn what_a_solid_block_skips_counts_towards_the_limits() {
    let mut work = Work::new();
    let zeros = vec![0; 4 << 20];
    work.archive(
        "solid.7z",
        SevenZ::new()
            .solid(
                &[Coding::Lzma2],
                &[("zeros", &zeros[..]), ("small", b"wanted")],
            )
            .build(),
    );
    let (run, lines) = work.json("x solid.7z -i small --max-size 1MB -o out");
    assert_eq!(run.code, 5, "{}", run.out);
    assert_eq!(of(&lines, "error")[0]["kind"], "limit_exceeded");

    let run = work.run("x solid.7z -i small --max-size 5MB -o out");
    assert_eq!(run.code, 0, "{}", run.err);
    assert_eq!(work.read("out/small"), "wanted");
}

#[test]
fn what_is_read_for_a_link_counts_once() {
    let mut work = Work::new();
    let zeros = vec![0; 4 << 20];
    work.archive(
        "links.7z",
        SevenZ::new()
            .solid(
                &[Coding::Lzma2],
                &[
                    ("first", &zeros[..]),
                    ("target", b"contents"),
                    ("link", b"target"),
                ],
            )
            .unix_mode(0o120_777)
            .build(),
    );
    // Chosen by name, so that nothing is listed to choose the folder by.
    for (limit, code) in [("3MB", 5), ("4300kB", 0)] {
        let run = work.run(&format!("t links.7z --max-size {limit}"));
        assert_eq!(run.code, code, "{limit}: {}", run.err);
    }
    let (run, lines) = work.json("l links.7z");
    assert_eq!(run.code, 0);
    let link = of(&lines, "entry")[2];
    assert_eq!(link["kind"], "symlink");
    assert_eq!(link["link_target"], "target");
}
