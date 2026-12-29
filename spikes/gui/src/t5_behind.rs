//! Is the window still redrawn when it is not in front, as it must be to show progress during an
//! extraction?
//!
//!     gui-spike behind [--renderer femtovg]
//!
//! A window changes something 10 times a second and counts the changes that get drawn: on its own,
//! then half covered by another program's window and not the active one, then fully covered, then on
//! its own again. The covering window is a second process. Both windows stay above other programs'
//! windows, so that nothing else on the screen hides them by accident.

use std::cell::{Cell, RefCell};
use std::process::{Child, Command};
use std::rc::Rc;
use std::time::Duration;

use gui_spike::{FramesWindow, later, report, select_backend};
use slint::ComponentHandle;
use slint::winit_030::winit::dpi::{LogicalPosition, LogicalSize};
use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::winit::window::WindowLevel;
use slint::winit_030::{EventResult, WinitWindowAccessor};

/// How long each arrangement is watched, and how often something changes.
const WATCH: Duration = Duration::from_secs(2);
const CHANGE: Duration = Duration::from_millis(100);
/// Time for the windows to settle after they are rearranged.
const SETTLE: Duration = Duration::from_millis(1500);

pub fn main(args: &[String]) {
    match args.first().map(String::as_str) {
        Some("--child") if args.len() == 2 => subject(&args[1]),
        Some("--cover") if args.len() == 5 => {
            let number = |i: usize| args[i].parse().unwrap_or(0.0);
            cover(number(1), number(2), number(3), number(4));
        }
        _ => {
            let renderers = args
                .iter()
                .position(|a| a == "--renderer")
                .and_then(|i| args.get(i + 1))
                .map_or_else(
                    || vec!["femtovg".to_string(), "software".to_string()],
                    |r| vec![r.clone()],
                );
            let exe = std::env::current_exe().expect("own path");
            let mut failed = false;
            for renderer in renderers {
                println!("INFO        behind: renderer {renderer}");
                let status = Command::new(&exe)
                    .args(["behind", "--child", &renderer])
                    .status();
                failed |= !status.is_ok_and(|s| s.success());
            }
            std::process::exit(i32::from(failed));
        }
    }
}

/// Puts the window somewhere known, above other programs' windows, and asks for it to be the active
/// one.
fn place(window: &slint::Window, at: (f64, f64), size: (f64, f64)) {
    window.with_winit_window(|w| {
        let _ = w.request_inner_size(LogicalSize::new(size.0, size.1));
        w.set_outer_position(LogicalPosition::new(at.0, at.1));
        w.set_window_level(WindowLevel::AlwaysOnTop);
        w.focus_window();
    });
    // macOS may refuse to make a second program the active one, and then leaves its window behind
    // the first one's unless told otherwise.
    #[cfg(target_os = "macos")]
    if let Some(main_thread) = objc2::MainThreadMarker::new() {
        let app = objc2_app_kit::NSApplication::sharedApplication(main_thread);
        for window in app.windows().iter() {
            window.orderFrontRegardless();
        }
    }
}

/// The other program's window. It stays until it is killed.
fn cover(x: f64, y: f64, width: f64, height: f64) {
    select_backend("software");
    let ui = FramesWindow::new().expect("window");
    ui.show().expect("show");
    let weak = ui.as_weak();
    later(500, move || {
        if let Some(ui) = weak.upgrade() {
            place(ui.window(), (x, y), (width, height));
        }
    });
    later(20_000, || std::process::exit(0));
    let _ = slint::run_event_loop();
}

#[derive(Default)]
struct Counts {
    changes: Cell<u32>,
    drawn: Cell<u32>,
}

#[derive(Clone, Copy)]
struct Phase {
    name: &'static str,
    /// Where the covering window goes: x, y, width, height.
    cover: Option<[u32; 4]>,
}

const PHASES: [Phase; 4] = [
    Phase {
        name: "on its own",
        cover: None,
    },
    Phase {
        name: "half covered and not in front",
        cover: Some([310, 60, 420, 460]),
    },
    Phase {
        name: "fully covered",
        cover: Some([60, 60, 640, 520]),
    },
    Phase {
        name: "uncovered again",
        cover: None,
    },
];

struct Watch {
    ui: slint::Weak<FramesWindow>,
    counts: Rc<Counts>,
    cover: RefCell<Option<Child>>,
    /// Whether the system last said none of the window can be seen. Windows never says so here.
    hidden: Rc<Cell<bool>>,
}

impl Watch {
    fn uncover(&self) {
        if let Some(mut process) = self.cover.borrow_mut().take() {
            let _ = process.kill();
            let _ = process.wait();
        }
    }
}

fn subject(renderer: &str) {
    select_backend(renderer);
    let ui = FramesWindow::new().expect("window");
    let counts: Rc<Counts> = Rc::default();
    let drawn = counts.clone();
    ui.on_probe(move |request| {
        if request > 0 {
            drawn.drawn.set(drawn.drawn.get() + 1);
        }
        slint::Color::default()
    });

    // Only the property changes, as for a progress bar: nothing asks for a frame.
    let changes = slint::Timer::default();
    let weak = ui.as_weak();
    let changed = counts.clone();
    changes.start(slint::TimerMode::Repeated, CHANGE, move || {
        if let Some(ui) = weak.upgrade() {
            changed.changes.set(changed.changes.get() + 1);
            ui.set_frame_request(ui.get_frame_request() + 1);
        }
    });

    let hidden: Rc<Cell<bool>> = Rc::default();
    let said = hidden.clone();
    ui.window().on_winit_window_event(move |_, event| {
        if let WindowEvent::Occluded(occluded) = event {
            said.set(*occluded);
        }
        EventResult::Propagate
    });

    let watch = Rc::new(Watch {
        ui: ui.as_weak(),
        counts,
        cover: RefCell::default(),
        hidden,
    });
    let first = watch.clone();
    later(500, move || {
        if let Some(ui) = first.ui.upgrade() {
            place(ui.window(), (100.0, 120.0), (420.0, 320.0));
        }
        later(1000, move || arrange(first, 0));
    });
    ui.run().expect("event loop");
    watch.uncover();
    std::process::exit(report::finish());
}

fn arrange(watch: Rc<Watch>, index: usize) {
    watch.uncover();
    let Some(&phase) = PHASES.get(index) else {
        let _ = slint::quit_event_loop();
        return;
    };
    if let Some(at) = phase.cover {
        let child = Command::new(std::env::current_exe().expect("own path"))
            .args(["behind", "--cover"])
            .args(at.map(|n| n.to_string()))
            .spawn()
            .expect("covering window");
        *watch.cover.borrow_mut() = Some(child);
    }
    later(SETTLE.as_millis() as u64, move || {
        // The other program may not be allowed to take over, so give up being active as well.
        #[cfg(target_os = "macos")]
        if phase.cover.is_some()
            && let Some(main_thread) = objc2::MainThreadMarker::new()
        {
            objc2_app_kit::NSApplication::sharedApplication(main_thread).deactivate();
        }
        later(300, move || {
            let before = (watch.counts.changes.get(), watch.counts.drawn.get());
            later(WATCH.as_millis() as u64, move || {
                judge(&watch, phase, before);
                arrange(watch, index + 1);
            });
        });
    });
}

fn judge(watch: &Watch, phase: Phase, before: (u32, u32)) {
    let changes = watch.counts.changes.get() - before.0;
    let drawn = watch.counts.drawn.get() - before.1;
    let focused = watch
        .ui
        .upgrade()
        .and_then(|ui| ui.window().with_winit_window(|w| w.has_focus()))
        .unwrap_or(false);
    let hidden = watch.hidden.get();
    let detail = format!(
        "{drawn} of {changes} changes drawn in {} s, focused {focused}, reported hidden {hidden}",
        WATCH.as_secs()
    );
    let kept_up = changes > 0 && drawn * 4 >= changes * 3;
    match phase.name {
        // What happens here is the system's choice. The next phase shows it comes back.
        "fully covered" => report::info(phase.name, detail),
        name if hidden => report::hands(
            name,
            format!("the window was hidden altogether, so this was not tried: {detail}"),
        ),
        "half covered and not in front" if focused => report::hands(
            phase.name,
            format!("the window kept the focus, so this was not tried: {detail}"),
        ),
        name => {
            report::check(kept_up, name, detail);
        }
    }
}
