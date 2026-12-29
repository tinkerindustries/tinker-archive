//! Test 5: frame times with 100,000 rows from a custom model.
//!
//!     gui-spike frames [--runs 10] [--size 720x540] [--renderer femtovg]
//!                                                  each run is a fresh process
//!     gui-spike frames --child femtovg|software 720x540
//!
//! Each frame follows one input, a wheel notch or a key. Slint's winit backend holds redraws to
//! the screen's refresh rate, so two things are timed:
//!
//! - work: handling the input, then from winit's redraw request until the renderer has drawn.
//!   For the software renderer, which has no notifier, until presented.
//! - frame to frame: a gap of two refreshes or more is a dropped frame.
//!
//! On macOS 14 and later Slint draws from a `CADisplayLink` and winit reports no redraw request. There
//! a frame is noticed by a property the renderer reads as it draws, so work starts a little later
//! than elsewhere. `--probe` does the same on other platforms.
//!
//! Input goes through `slint::Window::dispatch_event`, so it skips the operating system's queue.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gui_spike::machine::{self, stats};
use gui_spike::tree::{RowsModel, Tree};
use gui_spike::{FramesWindow, SortColumn, later, report, select_backend};
use slint::ComponentHandle;
use slint::platform::{Key, WindowEvent};
use slint::winit_030::winit::event::WindowEvent as WinitEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor};

const ENTRIES: usize = 100_000;
const FRAMES: usize = 120;

pub fn main(args: &[String]) {
    let option = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    if args.first().is_some_and(|a| a == "--child") {
        let size = parse_size(&args[2]);
        child(&args[1], size, args.iter().any(|a| a == "--probe"));
        return;
    }
    let runs: usize = option("--runs").map_or(10, |v| v.parse().expect("--runs"));
    let sizes = option("--size").map_or_else(
        || vec!["720x540".to_string(), "1600x1000".to_string()],
        |s| vec![s],
    );
    let renderers = option("--renderer").map_or_else(
        || vec!["femtovg".to_string(), "software".to_string()],
        |r| vec![r],
    );
    let probe = args.iter().any(|a| a == "--probe");
    parent(runs, &sizes, &renderers, probe);
}

fn parse_size(text: &str) -> (f32, f32) {
    let (w, h) = text.split_once('x').expect("WxH");
    (w.parse().expect("width"), h.parse().expect("height"))
}

fn parent(runs: usize, sizes: &[String], renderers: &[String], probe: bool) {
    machine::describe();
    println!(
        "COMMAND     {}",
        std::env::args().collect::<Vec<_>>().join(" ")
    );
    let exe = std::env::current_exe().expect("own path");
    for size in sizes {
        for renderer in renderers {
            // metric -> one value per run
            let mut results: BTreeMap<String, Vec<f64>> = BTreeMap::new();
            let mut graphics = String::new();
            let mut window_note = String::new();
            for _ in 0..runs {
                let output = std::process::Command::new(&exe)
                    .args(["frames", "--child", renderer, size])
                    .args(probe.then_some("--probe"))
                    .output()
                    .expect("cannot run a child");
                for line in String::from_utf8_lossy(&output.stdout).lines() {
                    if let Some(rest) = line.strip_prefix("VALUE ")
                        && let Some((name, value)) = rest.rsplit_once(' ')
                    {
                        results
                            .entry(name.to_string())
                            .or_default()
                            .push(value.parse().unwrap_or(f64::NAN));
                    } else if let Some(rest) = line.strip_prefix("GRAPHICS ") {
                        graphics = rest.to_string();
                    } else if let Some(rest) = line.strip_prefix("WINDOW ") {
                        window_note = rest.to_string();
                    }
                }
                if !output.status.success() {
                    report::fail(
                        "frames",
                        format!(
                            "a {renderer} run failed: {}",
                            String::from_utf8_lossy(&output.stderr).trim()
                        ),
                    );
                }
            }
            println!(
                "\n== {renderer}, window {size} logical ({window_note}), {runs} runs {graphics}"
            );
            println!(
                "   {:<34}{:>10}{:>10}{:>10}",
                "metric (ms)", "median", "lowest", "highest"
            );
            for (name, values) in &results {
                let s = stats(values);
                println!(
                    "   {:<34}{:>10.2}{:>10.2}{:>10.2}",
                    name, s.median, s.min, s.max
                );
            }
            let total = |metric: &str| -> f64 {
                results
                    .iter()
                    .filter(|(n, _)| n.ends_with(metric) || n.contains(&format!("{metric} ")))
                    .flat_map(|(_, v)| v)
                    .sum()
            };
            report::info(
                &format!("{renderer} {size}"),
                format!(
                    "{} frames over 25 ms and {} over 1.5 refreshes in {runs} runs",
                    total("frames over 25 ms"),
                    total("late frames")
                ),
            );
        }
    }
    machine::describe_after();
    std::process::exit(report::finish());
}

struct Run {
    ui: slint::Weak<FramesWindow>,
    model: Rc<RowsModel>,
    /// When the current input was given.
    input: Cell<Option<Instant>>,
    last: Cell<Option<Instant>>,
    samples: RefCell<Vec<Sample>>,
    /// How long the last input took to handle.
    handled: Cell<Duration>,
    /// Set by winit's redraw request, before Slint draws.
    redraw: Rc<Cell<Option<Instant>>>,
    /// Set by the renderer when drawing is done and only presenting is left.
    drawn: Rc<Cell<Option<Instant>>>,
    scenario: Cell<usize>,
    frame: Cell<usize>,
    /// The list operation whose frame is awaited.
    op: Cell<Option<usize>>,
    seen: Rc<Seen>,
    /// One refresh of the screen the window is on, in milliseconds.
    refresh: Cell<f64>,
}

/// What has happened to the window, to say what a run that stops was waiting for.
#[derive(Default)]
struct Seen {
    /// Redraw requests from winit, which macOS does not send for Slint's own drawing.
    redraws: Cell<u32>,
    /// Frames noticed by the probe.
    probed: Cell<u32>,
    /// The renderer has drawn the window at least once.
    first: Cell<bool>,
    occluded: Cell<bool>,
}

#[derive(Clone, Copy)]
struct Sample {
    work: f64,
    presented: f64,
    gap: f64,
}

const SCENARIOS: [&str; 4] = [
    "1 wheel, 3 rows a frame",
    "2 fling, 100 rows a frame",
    "3 held Down arrow",
    "4 held Page Down",
];

thread_local! {
    static RUN: RefCell<Option<Rc<Run>>> = const { RefCell::new(None) };
}

fn child(renderer: &str, size: (f32, f32), probe: bool) {
    let by_probe = probe || cfg!(target_os = "macos");
    select_backend(renderer);
    let started = Instant::now();
    let tree = Tree::sample(ENTRIES);
    let built = started.elapsed();
    let started = Instant::now();
    let model = Rc::new(RowsModel::new(tree));
    model.open_all();
    println!("VALUE model: build 100,000 entries {}", ms(built));
    println!("VALUE model: sort and open all {}", ms(started.elapsed()));

    let ui = FramesWindow::new().expect("window");
    ui.set_rows(model.clone().into());
    ui.window()
        .set_size(slint::LogicalSize::new(size.0, size.1));

    let current = Rc::new(Cell::new(-1i32));
    let weak = ui.as_weak();
    let keys_model = model.clone();
    let cur = current.clone();
    ui.on_list_key(move |event| {
        let Some(ui) = weak.upgrade() else {
            return false;
        };
        let count = slint::Model::row_count(keys_model.as_ref()) as i32;
        let page = 12;
        let next = if event.text == slint::SharedString::from(Key::DownArrow) {
            cur.get() + 1
        } else if event.text == slint::SharedString::from(Key::PageDown) {
            cur.get() + page
        } else {
            return false;
        };
        let next = next.min(count - 1);
        cur.set(next);
        keys_model.select(next as usize, false);
        ui.set_current(next);
        ui.invoke_reveal(next);
        true
    });

    // Which GPU drew it, and when. The software renderer has no notifier.
    let drawn: Rc<Cell<Option<Instant>>> = Rc::default();
    let _ = ui.window().set_rendering_notifier({
        let mut told = false;
        let drawn = drawn.clone();
        move |state, api| {
            if matches!(state, slint::RenderingState::AfterRendering) {
                drawn.set(Some(Instant::now()));
            }
            if let (false, slint::RenderingState::RenderingSetup) = (told, &state)
                && let slint::GraphicsAPI::NativeOpenGL { get_proc_address } = api
            {
                told = true;
                println!("GRAPHICS (OpenGL: {})", gl_renderer(get_proc_address));
            }
        }
    });

    let redraw: Rc<Cell<Option<Instant>>> = Rc::default();
    let seen: Rc<Seen> = Rc::default();
    let run = Rc::new(Run {
        ui: ui.as_weak(),
        model,
        input: Cell::new(None),
        last: Cell::new(None),
        samples: RefCell::default(),
        handled: Cell::default(),
        redraw: redraw.clone(),
        drawn,
        scenario: Cell::new(0),
        frame: Cell::new(0),
        op: Cell::new(None),
        seen: seen.clone(),
        refresh: Cell::new(1000.0 / 60.0),
    });
    RUN.with(|r| *r.borrow_mut() = Some(run));

    let requested = redraw.clone();
    let events = seen.clone();
    ui.window().on_winit_window_event(move |_, event| {
        match event {
            WinitEvent::RedrawRequested => {
                events.redraws.set(events.redraws.get() + 1);
                if !by_probe {
                    requested.set(Some(Instant::now()));
                    // Runs once this frame has been drawn and presented.
                    let _ = slint::invoke_from_event_loop(frame_done);
                }
            }
            WinitEvent::Occluded(occluded) => events.occluded.set(*occluded),
            _ => {}
        }
        EventResult::Propagate
    });
    let requested = redraw.clone();
    let drawing = seen.clone();
    ui.on_probe(move |request| {
        drawing.first.set(true);
        // 0 is the value before the first input.
        if by_probe && request > 0 {
            drawing.probed.set(drawing.probed.get() + 1);
            requested.set(Some(Instant::now()));
            let _ = slint::invoke_from_event_loop(frame_done);
        }
        slint::Color::default()
    });

    later(800, || {
        with_run(|run| {
            if let Some(ui) = run.ui.upgrade() {
                // A window that another one covers completely is not drawn on macOS, so the app
                // is made the active one and the window kept above the others.
                #[cfg(target_os = "macos")]
                ui.window().with_winit_window(|w| {
                    use slint::winit_030::winit::window::WindowLevel;
                    w.set_window_level(WindowLevel::AlwaysOnTop);
                    w.focus_window();
                });
                ui.invoke_focus_list();
                let size = ui.window().size();
                let rate = ui
                    .window()
                    .with_winit_window(|w| w.current_monitor()?.refresh_rate_millihertz())
                    .flatten()
                    .filter(|&millihertz| millihertz > 0);
                if let Some(millihertz) = rate {
                    run.refresh.set(1_000_000.0 / f64::from(millihertz));
                }
                println!(
                    "WINDOW {}x{} physical at scale {}, refresh {:.1} ms",
                    size.width,
                    size.height,
                    ui.window().scale_factor(),
                    run.refresh.get()
                );
            }
            step(run);
        })
    });
    // Never hang: a hidden window may stop being redrawn.
    later(30_000, || {
        eprintln!("timed out{}", waiting_for());
        std::process::exit(2);
    });
    ui.run().expect("event loop");
}

/// What the run was doing when it ran out of time.
fn waiting_for() -> String {
    let mut text = String::new();
    with_run(|run| {
        let what = match run.op.get() {
            Some(index) => format!("the frame after `{}`", OPERATIONS[index].0),
            None => match SCENARIOS.get(run.scenario.get()) {
                Some(name) => format!("frame {} of `{name}`", run.frame.get() + 1),
                None => "the list operations to start".to_string(),
            },
        };
        let input = if run.input.get().is_some() {
            "input given and not yet drawn"
        } else {
            "no input pending"
        };
        let state = run.ui.upgrade().and_then(|ui| {
            ui.window()
                .with_winit_window(|w| (w.has_focus(), w.is_visible()))
        });
        text = format!(
            " waiting for {what} ({input}); first frame drawn {}, winit redraw requests {}, \
             probed frames {}, occluded {}, (focused, visible) {state:?}",
            run.seen.first.get(),
            run.seen.redraws.get(),
            run.seen.probed.get(),
            run.seen.occluded.get(),
        );
    });
    text
}

#[allow(unsafe_code)]
fn gl_renderer(get: &dyn Fn(&std::ffi::CStr) -> *const std::ffi::c_void) -> String {
    const GL_RENDERER: u32 = 0x1F01;
    let pointer = get(c"glGetString");
    if pointer.is_null() {
        return "unknown".into();
    }
    // SAFETY: the pointer is glGetString, called on the thread that has the context current;
    // it returns a static NUL-terminated string or null.
    unsafe {
        let get_string: unsafe extern "system" fn(u32) -> *const std::ffi::c_char =
            std::mem::transmute(pointer);
        let text = get_string(GL_RENDERER);
        if text.is_null() {
            return "unknown".into();
        }
        std::ffi::CStr::from_ptr(text)
            .to_string_lossy()
            .into_owned()
    }
}

fn with_run(f: impl FnOnce(&Rc<Run>)) {
    RUN.with(|r| {
        let run = r.borrow().clone();
        if let Some(run) = run {
            f(&run);
        }
    });
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// Gives one piece of input and asks for a frame.
fn step(run: &Rc<Run>) {
    let Some(ui) = run.ui.upgrade() else { return };
    run.input.set(Some(Instant::now()));
    let window = ui.window();
    match run.scenario.get() {
        scroll @ (0 | 1) => {
            let delta_y = if scroll == 0 { -90.0 } else { -3000.0 };
            window.dispatch_event(WindowEvent::PointerScrolled {
                position: slint::LogicalPosition::new(200.0, 300.0),
                delta_x: 0.0,
                delta_y,
            });
        }
        keys => {
            let key = if keys == 2 {
                Key::DownArrow
            } else {
                Key::PageDown
            };
            window.dispatch_event(WindowEvent::KeyPressRepeated { text: key.into() });
        }
    }
    run.handled
        .set(run.input.get().map_or(Duration::ZERO, |i| i.elapsed()));
    run.redraw.set(None);
    run.drawn.set(None);
    ask_for_frame(&ui);
}

fn ask_for_frame(ui: &FramesWindow) {
    ui.set_frame_request(ui.get_frame_request() + 1);
    ui.window().request_redraw();
}

fn frame_done() {
    with_run(|run| {
        // Ignore frames nobody asked for.
        let Some(input) = run.input.take() else {
            return;
        };
        let now = Instant::now();
        if let Some(index) = run.op.take() {
            println!(
                "VALUE op {}: input to frame {}",
                OPERATIONS[index].0,
                ms(now - input)
            );
            let run = run.clone();
            later(50, move || operation(run, index + 1));
            return;
        }
        let gap = run.last.get().map_or(f64::NAN, |l| ms(now - l));
        run.last.set(Some(now));
        let drawn = run.drawn.take().unwrap_or(now);
        let work = run.redraw.take().map_or(f64::NAN, |requested| {
            ms(run.handled.get() + drawn.saturating_duration_since(requested))
        });
        run.samples.borrow_mut().push(Sample {
            work,
            presented: ms(now - input),
            gap,
        });
        run.frame.set(run.frame.get() + 1);
        if run.frame.get() < FRAMES {
            step(run);
            return;
        }
        summarise(
            SCENARIOS[run.scenario.get()],
            &run.samples.borrow(),
            run.refresh.get(),
        );
        run.samples.borrow_mut().clear();
        run.frame.set(0);
        run.last.set(None);
        run.scenario.set(run.scenario.get() + 1);
        if run.scenario.get() < SCENARIOS.len() {
            step(run);
        } else {
            operation(run.clone(), 0);
        }
    });
}

fn summarise(name: &str, samples: &[Sample], refresh: f64) {
    let finite = |pick: fn(&Sample) -> f64| -> Vec<f64> {
        samples.iter().map(pick).filter(|v| v.is_finite()).collect()
    };
    let (work, shown, gaps) = (
        finite(|s| s.work),
        finite(|s| s.presented),
        finite(|s| s.gap),
    );
    let w = stats(&work);
    println!("VALUE {name}: work, median {}", w.median);
    println!("VALUE {name}: work, p99 {}", w.p99);
    println!("VALUE {name}: work, max {}", w.max);
    println!(
        "VALUE {name}: input to presented, median {}",
        stats(&shown).median
    );
    println!(
        "VALUE {name}: frame to frame, median {}",
        stats(&gaps).median
    );
    println!("VALUE {name}: frame to frame, max {}", stats(&gaps).max);
    println!(
        "VALUE {name}: frames over 25 ms {}",
        gaps.iter().filter(|&&v| v > 25.0).count()
    );
    // 25ms is one dropped frame at 60Hz but two at 120Hz, so count against the screen as well.
    println!(
        "VALUE {name}: late frames {}",
        gaps.iter().filter(|&&v| v > refresh * 1.5).count()
    );
}

/// The other limits of section 7: opening a folder, sorting and each typed letter. Sorting and
/// searching run on the UI thread here; phase 5 moves them to a worker.
type Operation = (&'static str, fn(&RowsModel));

const OPERATIONS: [Operation; 9] = [
    ("1 close a folder", |m| m.toggle_open(0)),
    ("2 open a folder", |m| m.toggle_open(0)),
    ("3 sort by size", |m| m.sort(SortColumn::Size, true)),
    ("4 sort by name", |m| m.sort(SortColumn::Name, false)),
    ("5 typed g", |m| m.set_query("g")),
    ("6 typed gu", |m| m.set_query("gu")),
    ("7 typed gul", |m| m.set_query("gul")),
    ("8 typed gull", |m| m.set_query("gull")),
    ("9 cleared search", |m| m.set_query("")),
];

fn operation(run: Rc<Run>, index: usize) {
    let Some(&(name, apply)) = OPERATIONS.get(index) else {
        println!(
            "VALUE model: rows formatted in the run {}",
            run.model.formatted.get()
        );
        let _ = slint::quit_event_loop();
        return;
    };
    let Some(ui) = run.ui.upgrade() else { return };
    let started = Instant::now();
    run.input.set(Some(started));
    run.op.set(Some(index));
    apply(&run.model);
    println!("VALUE op {name}: model only {}", ms(started.elapsed()));
    ask_for_frame(&ui);
}
