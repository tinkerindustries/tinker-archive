//! Test 1: files dropped onto a Slint window arrive as one group.
//!
//!     gui-spike drop              a window to drop files on by hand
//!     gui-spike drop --selftest   drives the platform's own drop path with 1 and then 20 files

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use gui_spike::dropin::{self, DropEvent};
use gui_spike::{AppWindow, View, later, report, sample_files, select_backend};
use slint::ComponentHandle;

#[cfg(windows)]
mod windows_source;
#[cfg(windows)]
use windows_source as platform;

#[cfg(target_os = "macos")]
mod mac_source;
#[cfg(target_os = "macos")]
use mac_source as platform;

#[cfg(target_os = "linux")]
mod x11_source;
#[cfg(target_os = "linux")]
use x11_source as platform;

/// What the window has been told so far.
#[derive(Default)]
pub struct Seen {
    groups: Vec<(Vec<PathBuf>, Instant)>,
    hovers: usize,
}

pub fn main(args: &[String]) {
    if args.first().is_some_and(|a| a == "--source") {
        platform::source_process(&args[1..]);
        return;
    }
    let selftest = args.iter().any(|a| a == "--selftest");

    select_backend("femtovg");
    let ui = AppWindow::new().expect("window");
    ui.set_view(View::Empty);
    let seen = Rc::new(RefCell::new(Seen::default()));

    let weak = ui.as_weak();
    let record = seen.clone();
    dropin::watch(ui.window(), move |event| {
        let Some(ui) = weak.upgrade() else { return };
        match event {
            DropEvent::Hover(files) => {
                record.borrow_mut().hovers += 1;
                ui.set_dropping(true);
                ui.set_drop_text(describe(&files).into());
            }
            DropEvent::Left => ui.set_dropping(false),
            DropEvent::Dropped(files) => {
                ui.set_dropping(false);
                let folders = files.iter().filter(|f| f.is_dir()).count();
                println!("EVENT       group of {} ({folders} folders)", files.len());
                for file in &files {
                    println!("            {}", file.display());
                }
                record.borrow_mut().groups.push((files, Instant::now()));
            }
        }
    });

    if selftest {
        let (dir, files) = sample_files("drop", 20);
        let cases = vec![files[..1].to_vec(), files.clone()];
        run_case(ui.as_weak(), seen.clone(), cases, 0, dir);
    } else {
        report::info(
            "drop by hand",
            "drag one file, then 20 files, onto the window, then close it",
        );
    }
    ui.run().expect("event loop");
    if !selftest {
        for (i, (group, _)) in seen.borrow().groups.iter().enumerate() {
            report::info("group", format!("{}: {} files", i + 1, group.len()));
        }
        report::info("hover", format!("{} hover groups", seen.borrow().hovers));
    }
    std::process::exit(report::finish());
}

fn describe(files: &[PathBuf]) -> String {
    match files {
        [one] => format!(
            "Open {}",
            one.file_name().unwrap_or_default().to_string_lossy()
        ),
        _ => format!("Open {} archives", files.len()),
    }
}

fn run_case(
    ui: slint::Weak<AppWindow>,
    seen: Rc<RefCell<Seen>>,
    cases: Vec<Vec<PathBuf>>,
    index: usize,
    dir: PathBuf,
) {
    // The first wait lets the window appear.
    later(if index == 0 { 800 } else { 200 }, move || {
        let Some(files) = cases.get(index).cloned() else {
            let _ = std::fs::remove_dir_all(&dir);
            let _ = slint::quit_event_loop();
            return;
        };
        let name = format!("drop {} file(s)", files.len());
        seen.borrow_mut().groups.clear();
        seen.borrow_mut().hovers = 0;
        let started = Instant::now();
        let Some(window) = ui.upgrade() else { return };
        if let Err(why) = platform::inject(&window, &files) {
            report::fail(&name, format!("could not drive the drop: {why}"));
            run_case(ui, seen, cases, index + 1, dir);
            return;
        }
        later(2500, move || {
            {
                let seen = seen.borrow();
                match seen.groups.as_slice() {
                    [(group, at)] => {
                        report::check(
                            same_files(group, &files),
                            &name,
                            format!(
                                "one group of {} after {:.0} ms, {} hover group(s); source: {}",
                                group.len(),
                                (*at - started).as_secs_f64() * 1000.0,
                                seen.hovers,
                                platform::NAME,
                            ),
                        );
                    }
                    groups => {
                        report::fail(
                            &name,
                            format!(
                                "expected one group, got {:?}",
                                groups.iter().map(|g| g.0.len()).collect::<Vec<_>>()
                            ),
                        );
                    }
                }
            }
            run_case(ui, seen, cases, index + 1, dir);
        });
    });
}

/// Compares by file name: platforms may resolve links in the folder part.
fn same_files(got: &[PathBuf], want: &[PathBuf]) -> bool {
    let names = |v: &[PathBuf]| {
        v.iter()
            .map(|p| p.file_name().map(|n| n.to_owned()))
            .collect::<Vec<_>>()
    };
    names(got) == names(want)
}
