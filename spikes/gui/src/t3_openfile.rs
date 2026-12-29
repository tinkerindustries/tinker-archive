//! Test 3: a bundled Mac app is handed files, at start and while running. It is run as a bundle by
//! `scripts/run-macos.sh`, which reads the log this writes next to the bundle.

use std::cell::Cell;
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gui_spike::{AppWindow, View, macos_open, select_backend};
use slint::ComponentHandle;

/// `Name.app/Contents/MacOS/gui-spike` writes `openfile.log` beside `Name.app`.
fn log_path() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    exe.ancestors()
        .nth(3)
        .and_then(|bundle| bundle.parent())
        .map_or_else(std::env::temp_dir, PathBuf::from)
        .join("openfile.log")
}

pub fn main(_args: &[String]) {
    let started = Instant::now();
    let Ok(mut log) = File::options().create(true).append(true).open(log_path()) else {
        return;
    };
    let mut say = move |line: String| {
        let _ = writeln!(log, "{:>6} {line}", started.elapsed().as_millis());
    };
    say("START".into());
    select_backend("femtovg");

    // Quit 8s after the last thing that happened, so nothing is left running.
    let last = Rc::new(Cell::new(Instant::now()));
    let seen = last.clone();
    let mut record = {
        let mut say = say;
        move |line: String| say(line)
    };
    let shown = Rc::new(Cell::new(false));
    let is_shown = shown.clone();
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let from_open = tx.clone();
    let watching = macos_open::watch(move |files| {
        seen.set(Instant::now());
        let names: Vec<String> = files
            .iter()
            .filter_map(|f| f.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        let when = if is_shown.get() {
            "running"
        } else {
            "starting"
        };
        let _ = from_open.send(format!("FILES {when} {}", names.join("|")));
    });
    record(match watching {
        Ok(()) => "WATCH ok".into(),
        Err(why) => format!("WATCH failed: {why}"),
    });

    let ui = AppWindow::new().expect("window");
    ui.set_view(View::Empty);
    let timer = slint::Timer::default();
    let window_up = shown.clone();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(100),
        move || {
            if started.elapsed() > Duration::from_secs(2) {
                window_up.set(true);
            }
            while let Ok(line) = rx.try_recv() {
                record(line);
            }
            if last.get().elapsed() > Duration::from_secs(8)
                || started.elapsed() > Duration::from_secs(40)
            {
                record("QUIT".into());
                let _ = slint::quit_event_loop();
            }
        },
    );
    let _ = ui.run();
}
