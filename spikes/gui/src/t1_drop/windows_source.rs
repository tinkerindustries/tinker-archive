//! A second process acts as Explorer: a real OLE drag of real shell data, which drops on the
//! window under the cursor. The test window is moved there first; the cursor is not touched.

use std::path::PathBuf;
use std::process::Command;

use gui_spike::{AppWindow, later, report, win};
use slint::ComponentHandle;
use windows::Win32::Foundation::DRAGDROP_S_DROP;

pub const NAME: &str = "second process, DoDragDrop with the shell's data object";

pub fn inject(ui: &AppWindow, files: &[PathBuf]) -> Result<(), String> {
    let hwnd = win::hwnd(ui.window()).ok_or("no window handle")?;
    win::place_under_cursor(hwnd);
    let weak = ui.as_weak();
    let files = files.to_vec();
    // Give the window manager a moment to move it.
    later(300, move || {
        if weak.upgrade().is_none() {
            return;
        }
        if win::buttons_down() || win::pid_under_cursor() != std::process::id() {
            report::fail(
                "drop source",
                "a button was held or another window was under the cursor",
            );
            return;
        }
        let exe = std::env::current_exe().expect("own path");
        let mut source = Command::new(exe)
            .args(["drop", "--source"])
            .arg(std::process::id().to_string())
            .args(&files)
            .spawn()
            .expect("cannot start the drag source");
        // The window has to keep running while the source drags, so wait elsewhere.
        std::thread::spawn(move || source.wait());
    });
    Ok(())
}

/// The child process: `drop --source <parent pid> <files>...`
pub fn source_process(args: &[String]) {
    // A drag loop with no button held can sit until the next mouse move and then drop there, so
    // this process must not outlive the test.
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(2));
        println!("FAIL        drop source: the drag did not end, giving up");
        std::process::exit(1);
    });
    win::make_dpi_aware();
    let parent: u32 = args[0].parse().expect("parent pid");
    // The program name, `drop`, `--source` and the parent's pid come first.
    let files: Vec<PathBuf> = std::env::args_os().skip(4).map(PathBuf::from).collect();
    // Never drop on anything but the test window.
    if win::buttons_down() || win::pid_under_cursor() != parent {
        println!("FAIL        drop source: the test window is not under the cursor");
        return;
    }
    match win::drag(&files, win::SourceEnd::DropNow) {
        Ok(outcome) => println!(
            "INFO        drag source: {} ({:#010x}), effect {} after {} QueryContinueDrag call(s), {:?}",
            if outcome.result == DRAGDROP_S_DROP {
                "DRAGDROP_S_DROP"
            } else {
                "no drop"
            },
            outcome.result.0,
            outcome.effect.0,
            outcome.queries,
            outcome.took,
        ),
        Err(e) => println!("FAIL        drop source: {e}"),
    }
}
