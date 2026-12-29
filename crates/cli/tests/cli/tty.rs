//! The rows that need a terminal, on a pseudo-terminal.

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::process::Stdio;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use crate::harness::*;

/// A `tka` whose stdin, stdout and stderr are one terminal.
struct Session {
    child: std::process::Child,
    typed: File,
    printed: Receiver<Vec<u8>>,
    seen: String,
}

#[allow(unsafe_code)]
fn terminal() -> (File, OwnedFd) {
    let (mut ours, mut theirs) = (0, 0);
    // SAFETY: openpty writes two descriptors and is given no names or settings.
    // Each is then owned by one value here.
    unsafe {
        let opened = libc::openpty(
            &mut ours,
            &mut theirs,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        assert_eq!(opened, 0, "no pseudo-terminal");
        // Only the copies given to the child should keep it open.
        libc::fcntl(ours, libc::F_SETFD, libc::FD_CLOEXEC);
        libc::fcntl(theirs, libc::F_SETFD, libc::FD_CLOEXEC);
        (File::from_raw_fd(ours), OwnedFd::from_raw_fd(theirs))
    }
}

impl Session {
    fn start(work: &Work, line: &str, environment: &[(&str, &str)]) -> Self {
        let (typed, theirs) = terminal();
        let stream = || Stdio::from(theirs.try_clone().unwrap());
        let args: Vec<_> = line.split_whitespace().collect();
        let mut command = work.command(&args);
        command
            .env("TERM", "xterm")
            .envs(environment.iter().copied())
            .stdin(stream())
            .stdout(stream())
            .stderr(stream());
        let child = command.spawn().unwrap();
        drop(command);
        drop(theirs);
        let mut output = typed.try_clone().unwrap();
        let (send, printed) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buffer = [0; 4096];
            // Ends, with an error on Linux, when the child has gone.
            while let Ok(read @ 1..) = output.read(&mut buffer) {
                if send.send(buffer[..read].to_vec()).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            typed,
            printed,
            seen: String::new(),
        }
    }

    /// Waits until `text` has been printed `times` times.
    fn wait_for(&mut self, text: &str, times: usize) {
        let since = Instant::now();
        while self.seen.matches(text).count() < times {
            let left = Duration::from_secs(20).saturating_sub(since.elapsed());
            let more = self.printed.recv_timeout(left);
            let more = more.unwrap_or_else(|_| panic!("no {text:?} in {:?}", self.seen));
            self.seen.push_str(&String::from_utf8_lossy(&more));
        }
    }

    fn answer(&mut self, text: &str) {
        self.typed
            .write_all(format!("{text}\n").as_bytes())
            .unwrap();
    }

    /// The exit code and everything printed.
    fn end(mut self) -> (i32, String) {
        let status = self.child.wait().unwrap();
        while let Ok(more) = self.printed.recv_timeout(Duration::from_secs(5)) {
            self.seen.push_str(&String::from_utf8_lossy(&more));
        }
        (status.code().unwrap_or(-1), self.seen)
    }
}

const QUESTION: &str = "[q]uit: ";

fn two_files() -> Work {
    let mut work = Work::new();
    work.archive(
        "a.tar",
        Tar::new()
            .file("d/one", "new")
            .file("d/two", "new")
            .finish(),
    );
    work.write("d/one", "old");
    work.write("d/two", "old");
    work
}

#[test]
fn row29_the_question_and_each_answer() {
    for (answers, one, two, renamed) in [
        (&["y", "n"][..], "new", "old", false),
        (&["n", "y"], "old", "new", false),
        (&["a"], "new", "new", false),
        (&["s"], "old", "old", false),
        (&["r"], "old", "old", true),
        (&["", "what", "y", "y"], "new", "new", false),
    ] {
        let work = two_files();
        let mut session = Session::start(&work, "a.tar --threads 1", &[]);
        for (asked, answer) in answers.iter().enumerate() {
            session.wait_for(QUESTION, asked + 1);
            session.answer(answer);
        }
        let (code, seen) = session.end();
        assert_eq!(code, 0, "{answers:?}: {seen}");
        assert_eq!(seen.matches(QUESTION).count(), answers.len(), "{seen}");
        // Named from where the user is, not from the root of the file system.
        assert!(
            seen.starts_with("d/one already exists.\r\n  on disk:     3 B  "),
            "{seen}"
        );
        assert_eq!(work.read("d/one"), one, "{answers:?}");
        assert_eq!(work.read("d/two"), two, "{answers:?}");
        assert_eq!(work.path("d/one (1)").exists(), renamed, "{answers:?}");
    }
}

#[test]
fn row29_an_answer_for_all_holds_for_later_archives() {
    let mut work = two_files();
    work.archive("b.tar", Tar::new().file("d/one", "newer").finish());
    let mut session = Session::start(&work, "a.tar b.tar", &[]);
    session.wait_for(QUESTION, 1);
    session.answer("a");
    let (code, seen) = session.end();
    assert_eq!(code, 0, "{seen}");
    assert_eq!(seen.matches(QUESTION).count(), 1, "{seen}");
    assert_eq!(work.read("d/one"), "newer");
}

#[test]
fn row29_quit_stops_as_ctrl_c_does() {
    let work = two_files();
    let mut session = Session::start(&work, "a.tar", &[]);
    session.wait_for(QUESTION, 1);
    session.answer("q");
    let (code, seen) = session.end();
    assert_eq!(code, 130, "{seen}");
    assert!(seen.contains("Stopped. Nothing was extracted"), "{seen}");
    // One line, and no error for the file that was being asked about.
    assert!(!seen.contains("error:"), "{seen}");
    assert_eq!(work.read("d/one"), "old");
}

#[test]
fn row30_no_input_never_asks() {
    let work = two_files();
    let (code, seen) = Session::start(&work, "a.tar --no-input", &[]).end();
    assert_eq!(code, 1, "{seen}");
    assert!(!seen.contains(QUESTION), "{seen}");
    assert_eq!(work.read("d/one"), "old");
}

#[test]
fn row47_colour_on_a_terminal() {
    let mut work = Work::new();
    work.archive("a.tar", one_root().finish());
    let printed =
        |line: &str, environment: &[(&str, &str)]| Session::start(&work, line, environment).end().1;
    assert!(printed("l a.tar", &[]).contains("\x1b[34mroot/"));
    assert!(!printed("l a.tar", &[("NO_COLOR", "1")]).contains('\x1b'));
    assert!(!printed("l a.tar", &[("TERM", "dumb")]).contains('\x1b'));
    assert!(!printed("l a.tar --color never", &[]).contains('\x1b'));
    assert!(printed("l a.tar --color always", &[("NO_COLOR", "1")]).contains('\x1b'));
}

#[test]
fn row59_a_password_is_asked_for_three_times() {
    use tinker_archive_testkit::zip::{Member, Zip};

    let archive = Zip::new()
        .member(Member::new("secret.txt").data("s").aes("right", 3, 2))
        .finish();
    for (answers, code) in [
        (["wrong", "worse", "right"], 0),
        (["wrong", "worse", "worst"], 4),
    ] {
        let mut work = Work::new();
        work.archive("a.zip", &archive);
        let mut session = Session::start(&work, "a.zip", &[]);
        for (asked, answer) in answers.iter().enumerate() {
            match asked {
                0 => session.wait_for("Password for a.zip: ", 1),
                _ => session.wait_for(&format!("Try again ({} of 3): ", asked + 1), 1),
            }
            session.answer(answer);
        }
        let (ended, seen) = session.end();
        assert_eq!(ended, code, "{seen}");
        assert!(
            !seen.contains("wrong\r\n"),
            "the password was echoed: {seen}"
        );
        assert_eq!(work.path("secret.txt").exists(), code == 0);
    }
}

#[test]
fn a_7z_with_encrypted_names_is_asked_for_once() {
    use tinker_archive_testkit::sevenz::{Coding, SevenZ};

    let coding = [Coding::Lzma2, Coding::Aes("right")];
    let archive = SevenZ::new()
        .file(&coding, "secret.txt", "s")
        .header_coding(&coding)
        .build();
    let mut work = Work::new();
    work.archive("a.7z", archive);
    let mut session = Session::start(&work, "a.7z", &[]);
    session.wait_for("Password for a.7z: ", 1);
    session.answer("right");
    let (code, seen) = session.end();
    assert_eq!(code, 0, "{seen}");
    assert_eq!(seen.matches("Password for").count(), 1, "{seen}");
    assert!(!seen.contains("Try again"), "{seen}");
    assert_eq!(work.read("secret.txt"), "s");
}
