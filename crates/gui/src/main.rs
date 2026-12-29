//! Tinker Archive. Arguments are the archives to open.

// A window program: no console window on Windows.
#![windows_subsystem = "windows"]

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use tinker_archive_gui::app::{App, Config, Mailbox};
use tinker_archive_gui::single::{self, Claim, Command, Request};
use tinker_archive_gui::{backend, dragout, platform, text};

/// The app's identifier on Linux: phase 7's desktop file is to be `tinker-archive.desktop`.
#[cfg(all(unix, not(target_os = "macos")))]
const APP_ID: &str = "tinker-archive";

/// The name that makes launches of this app find each other. `TKA_INSTANCE` changes it, so that tests and
/// measurements do not hand their files to an app that is running. Not shown to users.
fn instance() -> String {
    std::env::var("TKA_INSTANCE").unwrap_or_else(|_| "tinker-archive".to_owned())
}

/// `[--extract-here | --extract-to] [archive]...`, the commands of the file manager's menu.
fn request(arguments: impl Iterator<Item = OsString>) -> Request {
    let mut command = Command::Open;
    let mut paths = Vec::new();
    for argument in arguments {
        match argument.to_str() {
            Some("--extract-here") => command = Command::ExtractHere,
            Some("--extract-to") => command = Command::ExtractTo,
            // macOS passes a process serial number to a program it starts from the Finder.
            Some(text) if text.starts_with("-psn_") => {}
            _ => {
                let path = PathBuf::from(argument);
                // The instance that gets this may be running in another folder.
                paths.push(std::path::absolute(&path).unwrap_or(path));
            }
        }
    }
    Request { command, paths }
}

/// Says what was asked for, for the script that checks that one instance hears the others.
fn trace(request: &Request) {
    use std::io::Write;
    if std::env::var_os("TKA_TRACE_OPEN").is_none() {
        return;
    }
    let names: Vec<_> = request
        .paths
        .iter()
        .filter_map(|path| path.file_name())
        .map(|name| name.to_string_lossy())
        .collect();
    let mut out = std::io::stdout();
    let _ = writeln!(out, "REQUEST {:?} {}", request.command, names.join(" | "));
    let _ = out.flush();
}

fn main() -> ExitCode {
    let started = Instant::now();
    let request = request(std::env::args_os().skip(1));
    match run(request, started) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // A window program has nowhere else to say that it could not make a window.
            eprintln!("tinker-archive: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(request: Request, started: Instant) -> Result<(), slint::PlatformError> {
    let mailbox = Mailbox::default();
    let theirs = mailbox.clone();
    // Before anything is loaded: a launch that only hands over is done in a moment.
    let claim = single::claim(&instance(), &request, move |request| {
        trace(&request);
        theirs.deliver(request);
    });
    let primary = match claim {
        Claim::Forwarded => return Ok(()),
        Claim::Primary(primary) => Some(primary),
        Claim::Alone(why) => {
            eprintln!("tinker-archive: opening alone: {why}");
            None
        }
    };
    // What was dragged out long ago. Off this thread: it reads the disk.
    let _ = std::thread::Builder::new()
        .name("sweep".to_owned())
        .spawn(|| dragout::sweep(&std::env::temp_dir()));
    text::set_numbers(platform::numbers());
    backend::select()?;
    // Wayland matches a window to its .desktop file, and so to its icon, by this. X11 has the program's name already.
    #[cfg(all(unix, not(target_os = "macos")))]
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        slint::set_xdg_app_id(APP_ID)?;
    }
    let app = App::with_mailbox(Config::system(), mailbox);
    if let Some(primary) = primary {
        app.stay(primary);
    }
    app.watch_motion();
    app.watch_opened_files(trace);
    trace(&request);
    app.request(request);
    // For `examples/measure.rs`: say when the first frame has been drawn, and end.
    if std::env::var_os("TKA_MEASURE_START").is_some() {
        app.on_first_frame(move || {
            println!("FRAME {:.1}", started.elapsed().as_secs_f64() * 1000.0);
            let _ = slint::quit_event_loop();
        });
    }
    app.run()
}
