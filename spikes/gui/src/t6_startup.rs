//! Test 6: from starting the program to its first frame.
//!
//!     gui-spike startup [--runs 10]      both renderers
//!
//! The clock starts before the process is spawned and stops when the parent reads the line the
//! child writes after its first frame has been presented. `warm` launches the same file again and
//! again. `new copy` launches a copy of the program that has just been written, which is the
//! first run after an install or update, virus scan included. Neither is a cold start after a
//! reboot: the graphics driver and the system's libraries stay loaded.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;

use gui_spike::machine::{self, stats};
use gui_spike::{AppWindow, later, report, select_backend};
use slint::ComponentHandle;
use slint::winit_030::winit::event::WindowEvent as WinitEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor};

use crate::scenes;

pub fn main(args: &[String]) {
    if args.first().is_some_and(|a| a == "--child") {
        child(args.get(1).map_or("femtovg", String::as_str));
        return;
    }
    let runs: usize = args
        .iter()
        .position(|a| a == "--runs")
        .and_then(|i| args.get(i + 1))
        .map_or(10, |v| v.parse().expect("--runs"));
    parent(runs);
}

fn child(renderer: &str) {
    let entered = Instant::now();
    select_backend(renderer);
    let ui = AppWindow::new().expect("window");
    scenes::archive(&ui);
    let mut told = false;
    ui.window().on_winit_window_event(move |_, event| {
        if matches!(event, WinitEvent::RedrawRequested) && !told {
            told = true;
            // Runs once this frame has been drawn and presented.
            let _ = slint::invoke_from_event_loop(move || {
                println!("FRAME {}", entered.elapsed().as_secs_f64() * 1000.0);
                let _ = slint::quit_event_loop();
            });
        }
        EventResult::Propagate
    });
    later(10_000, || std::process::exit(2));
    ui.run().expect("event loop");
}

/// Milliseconds from before the spawn to the first frame, and from `main` to the first frame.
fn launch(program: &Path, renderer: &str) -> Option<(f64, f64)> {
    let started = Instant::now();
    let mut process = Command::new(program)
        .args(["startup", "--child", renderer])
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let mut line = String::new();
    BufReader::new(process.stdout.take()?)
        .read_line(&mut line)
        .ok()?;
    let total = started.elapsed().as_secs_f64() * 1000.0;
    let inside = line.trim().strip_prefix("FRAME ")?.parse().ok()?;
    let _ = process.wait();
    Some((total, inside))
}

fn parent(runs: usize) {
    machine::describe();
    println!(
        "COMMAND     {}",
        std::env::args().collect::<Vec<_>>().join(" ")
    );
    let exe = std::env::current_exe().expect("own path");
    let size = std::fs::metadata(&exe).map_or(0, |m| m.len());
    println!("MACHINE     program size {:.1} MB", size as f64 / 1e6);
    let folder = std::env::temp_dir().join(format!("tka-spike-start-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("temporary folder");

    println!(
        "\n   {:<34}{:>10}{:>10}{:>10}",
        "start to first frame (ms)", "median", "lowest", "highest"
    );
    let row = |name: &str, values: &[f64]| {
        let s = stats(values);
        println!(
            "   {name:<34}{:>10.0}{:>10.0}{:>10.0}",
            s.median, s.min, s.max
        );
    };
    for renderer in ["femtovg", "software"] {
        // Not counted: the first launch after a build is a new copy as far as the system knows.
        let _ = launch(&exe, renderer);
        let warm: Vec<(f64, f64)> = (0..runs).filter_map(|_| launch(&exe, renderer)).collect();
        let fresh: Vec<(f64, f64)> = (0..runs)
            .filter_map(|i| {
                let own_folder = folder.join(format!("{renderer}-{i}"));
                std::fs::create_dir_all(&own_folder).ok()?;
                let copy = own_folder.join(exe.file_name()?);
                std::fs::copy(&exe, &copy).ok()?;
                let result = launch(&copy, renderer);
                let _ = std::fs::remove_file(&copy);
                result
            })
            .collect();
        for (kind, values) in [("warm", &warm), ("new copy", &fresh)] {
            let totals: Vec<f64> = values.iter().map(|v| v.0).collect();
            row(&format!("{renderer}, {kind}"), &totals);
            row(
                &format!("{renderer}, {kind}, from main"),
                &values.iter().map(|v| v.1).collect::<Vec<_>>(),
            );
            report::check(
                values.len() == runs,
                &format!("{renderer}, {kind}: every launch drew a frame"),
                format!("{} of {runs}", values.len()),
            );
        }
        let median = stats(&warm.iter().map(|v| v.0).collect::<Vec<_>>()).median;
        report::check(
            median < 200.0,
            &format!("{renderer}: warm start under 200 ms"),
            format!("median {median:.0} ms"),
        );
    }
    let _ = std::fs::remove_dir_all(&folder);
    machine::describe_after();
    std::process::exit(report::finish());
}
