//! Tests 2 and 4: drag files out of a Slint window.
//!
//!     gui-spike dragout          drag a row by hand: 2 s of pretend staging, then a real drag
//!     gui-spike dragout --auto   everything that needs no hands
//!
//! Here: the window, the counters that show what keeps running, and the drag gesture.

#[cfg(target_os = "macos")]
mod auto_mac;
#[cfg(windows)]
mod auto_windows;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use gui_spike::dragout::{self, DragEnd};
use gui_spike::dropin::{self, DropEvent};
use gui_spike::{DragWindow, later, report, sample_files, select_backend};
use slint::ComponentHandle;

/// Pretend staging time, from test 4.
pub const STAGING: Duration = Duration::from_secs(2);

static INVOKED: AtomicU32 = AtomicU32::new(0);
static TICKS: AtomicU32 = AtomicU32::new(0);
static FRAMES: AtomicU32 = AtomicU32::new(0);
/// What the unattended test was last doing, for its watchdog.
pub static STAGE: Mutex<&str> = Mutex::new("waiting for the event loop to start the test");
/// The counters as the drag was started.
pub static STARTED: Mutex<Option<Sample>> = Mutex::new(None);
/// Cleared to see what a drag does when nothing else wakes the event loop.
pub static WORKER_ON: AtomicBool = AtomicBool::new(true);

/// Things that should keep happening during a drag. Statics, so that the watchdog can read them
/// while the UI thread is stuck.
#[derive(Clone, Default)]
pub struct Counters;

#[derive(Clone, Copy, Default)]
pub struct Sample {
    pub ticks: u32,
    pub frames: u32,
    pub invoked: u32,
}

impl Counters {
    pub fn now(&self) -> Sample {
        Sample {
            ticks: TICKS.load(Ordering::SeqCst),
            frames: FRAMES.load(Ordering::SeqCst),
            invoked: INVOKED.load(Ordering::SeqCst),
        }
    }
}

impl Sample {
    pub fn since(&self, earlier: Sample) -> String {
        format!(
            "{} timer ticks, {} posted events, {} frames",
            self.ticks - earlier.ticks,
            self.invoked - earlier.invoked,
            self.frames - earlier.frames
        )
    }
}

#[derive(Clone)]
pub struct App {
    pub ui: slint::Weak<DragWindow>,
    pub files: Vec<PathBuf>,
    pub counters: Counters,
    /// Files that arrived on our own window.
    pub dropped: Rc<RefCell<Vec<PathBuf>>>,
    pub staged: Rc<Cell<bool>>,
}

/// A 32 x 32 PNG for the drag picture: one of the design's own renders.
pub fn icon() -> Vec<u8> {
    include_bytes!("../../../../docs/design/gui/png/app-icon.png").to_vec()
}

pub fn main(args: &[String]) {
    let auto = args.iter().any(|a| a == "--auto");
    #[cfg(windows)]
    gui_spike::win::make_dpi_aware();
    select_backend("femtovg");
    let ui = DragWindow::new().expect("window");
    let (dir, files) = sample_files("dragout", 3);
    let names: Vec<slint::SharedString> = files
        .iter()
        .map(|f| {
            f.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .as_ref()
                .into()
        })
        .collect();
    ui.set_names(Rc::new(slint::VecModel::from(names)).into());
    ui.set_facts("Press a row and move to drag it out.".into());

    let app = App {
        ui: ui.as_weak(),
        files,
        counters: Counters,
        dropped: Rc::default(),
        staged: Rc::default(),
    };

    let tick_timer = slint::Timer::default();
    tick_timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(50),
        move || {
            TICKS.fetch_add(1, Ordering::SeqCst);
        },
    );
    std::thread::spawn(|| {
        loop {
            std::thread::sleep(Duration::from_millis(100));
            if WORKER_ON.load(Ordering::SeqCst)
                && slint::invoke_from_event_loop(|| {
                    INVOKED.fetch_add(1, Ordering::SeqCst);
                })
                .is_err()
            {
                break;
            }
        }
    });
    ui.window()
        .set_rendering_notifier(move |state, _| {
            if matches!(state, slint::RenderingState::AfterRendering) {
                FRAMES.fetch_add(1, Ordering::SeqCst);
            }
        })
        .expect("rendering notifier");

    let dropped = app.dropped.clone();
    dropin::watch(ui.window(), move |event| {
        if let DropEvent::Dropped(files) = event {
            println!(
                "EVENT       our own window received {} file(s)",
                files.len()
            );
            dropped.borrow_mut().extend(files);
        }
    });

    if auto {
        // A drag that never ends would block the UI thread for good.
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(45));
            let stage = *STAGE.lock().unwrap();
            let since = STARTED.lock().unwrap().map_or_else(
                || "the drag was not started".to_string(),
                |before| format!("since the drag started: {}", Counters.now().since(before)),
            );
            // Only the macOS test keeps track of where it is.
            let detail = if cfg!(target_os = "macos") {
                format!("; last: {stage}; {since}")
            } else {
                String::new()
            };
            println!("FAIL        watchdog: the test did not finish in 45 s{detail}");
            std::process::exit(1);
        });
        #[cfg(windows)]
        auto_windows::start(app);
        #[cfg(target_os = "macos")]
        auto_mac::start(app);
    } else {
        by_hand(app, &ui);
    }
    ui.run().expect("event loop");
    let _ = std::fs::remove_dir_all(dir);
    std::process::exit(report::finish());
}

/// The gesture as the design has it: stage, and drag only if the button is still down.
fn by_hand(app: App, ui: &DragWindow) {
    report::info(
        "drag by hand",
        "drag a row to the desktop and keep the button down for 3 s before moving out; \
         then drag again; then press and release quickly; then click a row twice; then close",
    );
    let clicks_app = app.clone();
    ui.on_released(move |_| {
        let Some(ui) = clicks_app.ui.upgrade() else {
            return;
        };
        report::info(
            "release",
            format!("seen; {} clicks so far", ui.get_clicks()),
        );
    });
    ui.on_drag_wanted(move |row| {
        let Some(ui) = app.ui.upgrade() else { return };
        let app = app.clone();
        let file = app.files[row as usize].clone();
        let begin = move |app: App| {
            let Some(ui) = app.ui.upgrade() else { return };
            if ui.get_pressed_row() < 0 {
                ui.set_facts("Ready. Drag again, or press Extract.".into());
                report::info(
                    "drag",
                    "button released during staging: the Drag again path",
                );
                return;
            }
            let before = app.counters.now();
            let started = Instant::now();
            report::info("drag", "starting");
            let after = app.clone();
            dragout::start(ui.window(), vec![file.clone()], icon(), move |end| {
                let during = after.counters.now();
                report::check(
                    end != DragEnd::Failed,
                    "drag by hand",
                    format!("{end:?} after {:.1} s", started.elapsed().as_secs_f64()),
                );
                report::info("during the drag", during.since(before));
                if let Some(ui) = after.ui.upgrade() {
                    report::check(
                        ui.get_pressed_row() < 0,
                        "release after the drag",
                        format!("pressed row is {}", ui.get_pressed_row()),
                    );
                    ui.set_facts(format!("{end:?}. Click a row: it must react.").into());
                }
                let later_app = after.clone();
                later(1000, move || {
                    report::info("one second after", later_app.counters.now().since(during));
                });
            });
        };
        if app.staged.get() {
            begin(app);
        } else {
            ui.set_facts("Getting 1 item ready to drag…".into());
            later(STAGING.as_millis() as u64, move || {
                app.staged.set(true);
                begin(app);
            });
        }
    });
}
