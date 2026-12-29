//! Tinker Archive. Arguments are the archives to open.

// A window program: no console window on Windows.
#![windows_subsystem = "windows"]

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use tinker_archive_gui::app::{App, Config};
use tinker_archive_gui::{backend, platform, text};

fn main() -> ExitCode {
    let started = Instant::now();
    // macOS passes a process serial number to a program it starts from the Finder.
    let paths: Vec<PathBuf> = std::env::args_os()
        .skip(1)
        .filter(|arg| !arg.to_string_lossy().starts_with("-psn_"))
        .map(PathBuf::from)
        .collect();
    match run(paths, started) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // A window program has nowhere else to say that it could not make a window.
            eprintln!("tinker-archive: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(paths: Vec<PathBuf>, started: Instant) -> Result<(), slint::PlatformError> {
    text::set_numbers(platform::numbers());
    backend::select()?;
    let app = App::new(Config::system());
    app.watch_motion();
    app.open(paths);
    // For `examples/measure.rs`: say when the first frame has been drawn, and end.
    if std::env::var_os("TKA_MEASURE_START").is_some() {
        app.on_first_frame(move || {
            println!("FRAME {:.1}", started.elapsed().as_secs_f64() * 1000.0);
            let _ = slint::quit_event_loop();
        });
    }
    app.run()
}
