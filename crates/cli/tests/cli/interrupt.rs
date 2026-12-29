//! Ctrl+C (row 43).

use std::io::Write;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use crate::harness::*;

/// Sends what Ctrl+C sends. False if this machine cannot.
#[cfg(unix)]
#[allow(unsafe_code)]
fn interrupt(child: &Child) -> bool {
    let id = i32::try_from(child.id()).unwrap();
    // SAFETY: signals the child this test started, which is still waited for.
    unsafe { libc::kill(id, libc::SIGINT) == 0 }
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn interrupt(child: &Child) -> bool {
    use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, GenerateConsoleCtrlEvent};

    // SAFETY: the child was started as the leader of its own process group, so
    // the event reaches nothing else.
    unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, child.id()) != 0 }
}

/// Starts `tka` on a tar that stops arriving in the middle of its second file,
/// interrupts it, and returns what it did.
fn interrupted(work: &Work, args: &[&str]) -> Option<Run> {
    let tar = Tar::new()
        .file("root/first", noise(100_000))
        .file("root/second", noise(4_000_000))
        .finish();
    let mut command = work.command(args);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP;
        command.creation_flags(CREATE_NEW_PROCESS_GROUP);
    }
    let mut child = command.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(&tar[..2_000_000]).unwrap();
    stdin.flush().unwrap();

    let first = work.path("out/root/first");
    let waited = Instant::now();
    while std::fs::metadata(&first).map_or(0, |m| m.len()) < 100_000 {
        assert!(waited.elapsed() < Duration::from_secs(20), "nothing came");
        std::thread::sleep(Duration::from_millis(10));
    }
    // Into the second file, and waiting for more.
    std::thread::sleep(Duration::from_millis(200));
    if !interrupt(&child) {
        let _ = child.kill();
        let _ = child.wait();
        skip("this process has no console to send Ctrl+Break through");
        return None;
    }
    let sent = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if sent.elapsed() > Duration::from_secs(10) {
            let _ = child.kill();
            panic!("still running after Ctrl+C");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        sent.elapsed() < Duration::from_secs(1),
        "{:?}",
        sent.elapsed()
    );
    drop(stdin);
    Some(Run::new(child.wait_with_output().unwrap()))
}

#[test]
fn row43_ctrl_c_keeps_finished_files_and_leaves_no_unfinished_one() {
    let work = Work::new();
    let Some(run) = interrupted(&work, &["-", "-o", "out"]) else {
        return;
    };
    let line = format!(
        "Stopped. 1 file was extracted to {} before that\n",
        native("out/root/")
    );
    run.is(130, "", &line);
    assert_eq!(work.made(), ["out", "out/root", "out/root/first"]);
    assert_eq!(
        std::fs::read(work.path("out/root/first")).unwrap(),
        noise(100_000)
    );
}

#[test]
fn row43_ctrl_c_with_json_still_ends_with_done_and_summary() {
    let work = Work::new();
    let Some(run) = interrupted(&work, &["-", "-o", "out", "--json"]) else {
        return;
    };
    assert_eq!(run.code, 130);
    let lines = json_lines(&run);
    assert_eq!(of(&lines, "done")[0]["status"], "cancelled");
    assert_eq!(of(&lines, "summary")[0]["status"], "cancelled");
    assert!(of(&lines, "error").is_empty());
}
