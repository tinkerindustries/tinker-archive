//! Times what the design makes claims about, and fails if something does not work or misses its target.
//!
//!     cargo build --release -p tinker-archive-gui
//!     cargo run --release -p tinker-archive-gui --example measure              all of it
//!     cargo run --release -p tinker-archive-gui --example measure -- start     start to first frame
//!     cargo run --release -p tinker-archive-gui --example measure -- open      open and extract
//!     cargo run --release -p tinker-archive-gui --example measure -- scroll    100,000 rows, scrolling
//!     cargo run --release -p tinker-archive-gui --example measure -- list      and folders, sort and search
//!
//! `-- forget <name>` measures nothing: it removes the socket and lock that launches under that instance name left, for
//! `scripts/check.sh`.
//!
//! Windows of the app open while it runs. It reads and writes only in a temporary folder of its own.

use std::cell::RefCell;
use std::error::Error;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use slint::platform::WindowEvent;
use slint::winit_030::winit::event::WindowEvent as WinitEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{ComponentHandle, LogicalPosition, LogicalSize, Model};
use tinker_archive_gui::app::{App, Config, Pickers};
use tinker_archive_gui::look::Look;
use tinker_archive_gui::state::{Stage, WindowState};
use tinker_archive_gui::text::Places;
use tinker_archive_gui::{backend, single, ui};
use tinker_archive_testkit::zip::Zip;

/// From starting the program to its first frame, warm (docs/design/gui.md, section 22).
const START_TARGET_MS: f64 = 200.0;
/// The middle frame of a scroll, a little over one at 60 a second.
const FRAME_TARGET_MS: f64 = 20.0;
const RUNS: usize = 9;
const ENTRIES: usize = 100_000;
/// Anything that takes longer than this has failed.
const PATIENCE: Duration = Duration::from_secs(120);

const CHILD: &str = "TKA_MEASURE_CHILD";

type Failed = Box<dyn Error>;

struct Nothing;

impl Pickers for Nothing {
    fn archives(&self, _: &ui::AppWindow, _: Box<dyn FnOnce(Vec<PathBuf>)>) {}

    fn folder(
        &self,
        _: &ui::AppWindow,
        _: &str,
        _: Option<PathBuf>,
        _: Box<dyn FnOnce(Option<PathBuf>)>,
    ) {
    }
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    values.get(values.len() / 2).copied().unwrap_or(f64::NAN)
}

/// The value that 95 in 100 are at or under.
fn high(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    let at = (values.len() * 95).div_ceil(100).saturating_sub(1);
    values.get(at).copied().unwrap_or(f64::NAN)
}

fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

/// The program built beside this example.
fn program() -> Result<PathBuf, Failed> {
    let example = std::env::current_exe()?;
    let path = example
        .parent()
        .and_then(Path::parent)
        .ok_or("this example is not where cargo puts it")?
        .join(format!("tinker-archive{}", std::env::consts::EXE_SUFFIX));
    if !path.is_file() {
        return Err(format!(
            "{} is not there: build the app first, in the same profile",
            path.display()
        )
        .into());
    }
    Ok(path)
}

/// Milliseconds from before the program is started until it says it has drawn, and what it says.
fn launch(program: &Path, archive: &Path, renderer: &str) -> Result<(f64, f64), Failed> {
    // A name of its own, so that a running app is not handed the file and each start is a first one.
    static STARTS: AtomicU32 = AtomicU32::new(0);
    let number = STARTS.fetch_add(1, Ordering::Relaxed);
    let instance = format!("measure-{}-{number}", std::process::id());
    let started = Instant::now();
    let mut child = Command::new(program)
        .arg(archive)
        .env("TKA_INSTANCE", &instance)
        .env("TKA_RENDERER", renderer)
        .env("TKA_MEASURE_START", "1")
        .stdout(Stdio::piped())
        .spawn()?;
    let output = child.stdout.take().ok_or("no output to read")?;
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(output).read_line(&mut line);
        let _ = send.send((ms(started), line));
    });
    let heard = receive.recv_timeout(Duration::from_secs(30));
    if heard.is_err() {
        let _ = child.kill();
    }
    let _ = child.wait();
    single::testing::remove_leftovers(&instance);
    let (total, line) = heard.map_err(|_| "no first frame within 30 seconds")?;
    let inside = line
        .trim()
        .strip_prefix("FRAME ")
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| format!("the program ended without a first frame ({renderer})"))?;
    Ok((total, inside))
}

fn start(folder: &Path) -> Result<bool, Failed> {
    let program = program()?;
    let archive = folder.join("start.zip");
    fs::write(&archive, Zip::new().file("a.txt", "a").finish())?;
    let usual = backend::renderer();
    let mut ok = true;
    println!("\nstart to first frame, warm, {RUNS} runs (ms)");
    for renderer in ["software", "femtovg"] {
        // The first launch after a build is a new file as far as the system knows: not counted.
        let _ = launch(&program, &archive, renderer)?;
        let mut totals = Vec::new();
        let mut insides = Vec::new();
        for _ in 0..RUNS {
            let (total, inside) = launch(&program, &archive, renderer)?;
            totals.push(total);
            insides.push(inside);
        }
        let total = median(&mut totals);
        let verdict = if renderer != usual {
            "(not the renderer used here)"
        } else if total <= START_TARGET_MS {
            "PASS"
        } else {
            ok = false;
            "FAIL"
        };
        println!(
            "  {renderer:<9} median {total:>6.0}   worst {:>6.0}   from main {:>6.0}   {verdict}",
            totals.last().copied().unwrap_or_default(),
            median(&mut insides),
        );
    }
    println!("  target {START_TARGET_MS:.0} ms with {usual}");
    Ok(ok)
}

fn app(folder: &Path) -> App {
    App::new(Config {
        opener: std::sync::Arc::new(tinker_archive_core::open),
        pickers: Rc::new(Nothing),
        reveal: Box::new(|_| {}),
        places: Places::default(),
        downloads: None,
        settings_dir: Some(folder.join("settings")),
        look: Look::default(),
        dragger: None,
        temporary: std::env::temp_dir(),
    })
}

/// Runs the event loop, calling `turn` until it says it is done.
fn drive(mut turn: impl FnMut() -> Option<Result<(), String>> + 'static) -> Result<(), Failed> {
    let outcome: Rc<RefCell<Option<Result<(), String>>>> = Rc::default();
    let result = outcome.clone();
    let since = Instant::now();
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(2),
        move || {
            // The loop takes a moment to end, in which this can fire again. A turn that has said it is done is not
            // asked again: it may have nothing left to look at.
            if result.borrow().is_some() {
                return;
            }
            let done = turn()
                .or_else(|| (since.elapsed() > PATIENCE).then(|| Err("timed out".to_owned())));
            if let Some(done) = done {
                *result.borrow_mut() = Some(done);
                let _ = slint::quit_event_loop();
            }
        },
    );
    slint::run_event_loop_until_quit()?;
    let outcome = outcome.borrow_mut().take();
    outcome.unwrap_or_else(|| Err("the event loop ended early".to_owned()))?;
    Ok(())
}

fn browsing(app: &App) -> bool {
    matches!(
        app.state(0),
        Some(WindowState::Archive {
            stage: Stage::Browsing { .. },
            ..
        })
    )
}

fn open(folder: &Path) -> Result<bool, Failed> {
    const FILES: usize = 2_000;
    let content = vec![0x5a_u8; 50_000];
    let mut zip = Zip::new();
    for number in 0..FILES {
        zip = zip.file(format!("files/{number:05}.bin"), &content);
    }
    let archive = folder.join("open.zip");
    fs::write(&archive, zip.finish())?;

    backend::select()?;
    let app = Rc::new(app(folder));
    let started = Instant::now();
    app.open(vec![archive]);
    let listed = Rc::new(RefCell::new(None));
    let extracting: Rc<RefCell<Option<Instant>>> = Rc::default();
    let (driven, list_time, job) = (app.clone(), listed.clone(), extracting.clone());
    let extracted = Rc::new(RefCell::new(None));
    let job_time = extracted.clone();
    drive(move || {
        if list_time.borrow().is_none() {
            if browsing(&driven) {
                *list_time.borrow_mut() = Some(ms(started));
                *job.borrow_mut() = Some(Instant::now());
                if let Some(window) = driven.windows().first() {
                    window.invoke_primary();
                }
            }
            return None;
        }
        match driven.state(0) {
            Some(WindowState::Archive {
                stage: Stage::Finished(_),
                ..
            }) => {
                *job_time.borrow_mut() = job.borrow().map(ms);
                Some(Ok(()))
            }
            Some(WindowState::Archive {
                stage: Stage::Running(_) | Stage::Browsing { .. },
                ..
            }) => None,
            other => Some(Err(format!("the window shows {other:?}"))),
        }
    })?;

    let last = folder.join(format!("files/{:05}.bin", FILES - 1));
    let right = fs::read(&last).is_ok_and(|read| read == content);
    println!("\nopen and extract, {FILES} files, 100 MB (ms)");
    println!(
        "  list complete {:>6.0}   extracted {:>6.0}   {}",
        listed.borrow().unwrap_or(f64::NAN),
        extracted.borrow().unwrap_or(f64::NAN),
        if right {
            "PASS"
        } else {
            "FAIL: the files are not right"
        },
    );
    Ok(right)
}

/// Frames of scrolling, measured from the input to the end of the frame that shows it.
#[derive(Default)]
struct Frames {
    input: Option<Instant>,
    samples: Vec<f64>,
}

const SIZES: [(&str, f32, f32); 2] = [("default", 720.0, 540.0), ("large", 1600.0, 1000.0)];
/// How far each frame scrolls, and how many frames.
const SCROLLS: [(&str, f32, usize); 2] = [
    ("three rows", -90.0, 200),
    ("a page and more", -3000.0, 100),
];

/// Slint draws from a display link on macOS, which nothing can hook (docs/design/gui-spike.md), so there a frame is
/// drawn into a buffer and that is timed. It leaves out presenting, and FemtoVG pays to read the pixels back.
fn by_snapshot() -> bool {
    cfg!(target_os = "macos") || std::env::var_os("TKA_MEASURE_SNAPSHOT").is_some()
}

fn scroll(folder: &Path, renderer: &str) -> Result<bool, Failed> {
    let mut zip = Zip::new();
    for number in 0..ENTRIES {
        zip = zip.file(format!("all/{number:06}.txt"), "x");
    }
    let archive = folder.join("scroll.zip");
    fs::write(&archive, zip.finish())?;

    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name(renderer.into())
        .select()?;
    let app = Rc::new(app(folder));
    app.open(vec![archive]);
    let frames: Rc<RefCell<Frames>> = Rc::default();
    let results = Rc::new(RefCell::new(Vec::new()));
    let (driven, measured, rows) = (app.clone(), frames.clone(), results.clone());
    let mut size = 0;
    let mut kind = 0;
    let mut ready_at: Option<Instant> = None;
    let mut hooked = false;
    drive(move || {
        let window = driven.windows().pop()?;
        if !browsing(&driven) {
            return None;
        }
        if !hooked {
            hooked = true;
            // Takes the window's one hook from the app, which only needs it for drops.
            let measured = measured.clone();
            window.window().on_winit_window_event(move |_, event| {
                if matches!(event, WinitEvent::RedrawRequested) && measured.borrow().input.is_some()
                {
                    let measured = measured.clone();
                    // Runs once this frame has been drawn and presented.
                    slint::Timer::single_shot(Duration::ZERO, move || {
                        let mut frames = measured.borrow_mut();
                        if let Some(input) = frames.input.take() {
                            frames.samples.push(ms(input));
                        }
                    });
                }
                EventResult::Propagate
            });
        }
        let (size_name, wide, tall) = SIZES[size];
        let Some(since) = ready_at else {
            window.window().set_size(LogicalSize::new(wide, tall));
            ready_at = Some(Instant::now());
            return None;
        };
        if since.elapsed() < Duration::from_millis(700) {
            return None;
        }
        let (scroll_name, by, count) = SCROLLS[kind];
        let mut frames = measured.borrow_mut();
        if let Some(input) = frames.input {
            return (input.elapsed() > Duration::from_secs(5)).then(|| {
                Err(format!(
                    "no frame after scrolling ({size_name}, {scroll_name})"
                ))
            });
        }
        if frames.samples.len() < count {
            frames.input = Some(Instant::now());
            drop(frames);
            window
                .window()
                .dispatch_event(WindowEvent::PointerScrolled {
                    position: LogicalPosition::new(wide / 2.0, tall * 0.75),
                    delta_x: 0.0,
                    delta_y: by,
                });
            if by_snapshot() {
                if let Err(error) = window.window().take_snapshot() {
                    return Some(Err(format!("no snapshot: {error}")));
                }
                let mut frames = measured.borrow_mut();
                if let Some(input) = frames.input.take() {
                    frames.samples.push(ms(input));
                }
            }
            return None;
        }
        let mut samples = std::mem::take(&mut frames.samples);
        let physical = window.window().size();
        rows.borrow_mut().push((
            size_name,
            physical,
            scroll_name,
            median(&mut samples),
            high(&mut samples),
        ));
        kind += 1;
        if kind == SCROLLS.len() {
            kind = 0;
            size += 1;
            ready_at = None;
        }
        (size == SIZES.len()).then_some(Ok(()))
    })?;

    let usual = renderer == backend::renderer();
    let mut ok = true;
    let how = if by_snapshot() {
        "input to a frame drawn into a buffer"
    } else {
        "input to frame"
    };
    println!("\nscrolling {ENTRIES} rows with {renderer}, {how} (ms)");
    for (size, physical, scroll, middle, most) in results.borrow().iter() {
        let verdict = if !usual {
            "(not the renderer used here)"
        } else if *middle <= FRAME_TARGET_MS {
            "PASS"
        } else {
            ok = false;
            "FAIL"
        };
        println!(
            "  {size:<8} {}x{}  {scroll:<16} median {middle:>5.1}   95th {most:>5.1}   {verdict}",
            physical.width, physical.height
        );
    }
    Ok(ok)
}

/// One of the other limits of docs/design/gui.md, section 7: what is done, and how it shows that it has happened.
struct Action {
    name: &'static str,
    target: f64,
    /// `round` counts from 0.
    run: fn(&ui::AppWindow, round: usize),
    done: fn(&ui::AppWindow, round: usize) -> bool,
}

fn second_row(window: &ui::AppWindow) -> String {
    window
        .get_rows()
        .row_data(1)
        .map(|row| row.stem.to_string())
        .unwrap_or_default()
}

const ROUNDS: usize = 6;
const ACTIONS: [Action; 4] = [
    Action {
        name: "close a folder",
        target: 50.0,
        run: |w, _| w.invoke_row_expanded(0),
        done: |w, _| w.get_rows().row_count() == 1,
    },
    Action {
        name: "open a folder",
        target: 50.0,
        run: |w, _| w.invoke_row_expanded(0),
        done: |w, _| w.get_rows().row_count() == ENTRIES + 1,
    },
    Action {
        name: "sort by name",
        target: 200.0,
        run: |w, _| w.invoke_sort(ui::SortColumn::Name),
        done: |w, round| second_row(w) == if round % 2 == 0 { "099999" } else { "000000" },
    },
    // One letter that every name has, which is the most there is to find.
    Action {
        name: "a letter in Find",
        target: 100.0,
        run: |w, _| w.invoke_find("0".into()),
        done: |w, _| !w.get_found_text().is_empty(),
    },
];

/// From asking to the list having changed, to within the 2ms of the timer that looks. Drawing it is not counted.
fn list(folder: &Path) -> Result<bool, Failed> {
    let mut zip = Zip::new();
    for number in 0..ENTRIES {
        zip = zip.file(format!("all/{number:06}.txt"), "x");
    }
    let archive = folder.join("list.zip");
    fs::write(&archive, zip.finish())?;

    backend::select()?;
    let app = Rc::new(app(folder));
    app.open(vec![archive]);
    let times: Rc<RefCell<Vec<Vec<f64>>>> = Rc::new(RefCell::new(vec![Vec::new(); ACTIONS.len()]));
    let (driven, taken) = (app.clone(), times.clone());
    let (mut round, mut at) = (0, 0);
    let mut asked: Option<Instant> = None;
    let mut quiet = Instant::now();
    drive(move || {
        let window = driven.windows().pop()?;
        if !browsing(&driven) {
            quiet = Instant::now();
            return None;
        }
        let action = &ACTIONS[at];
        match asked {
            None => {
                if quiet.elapsed() >= Duration::from_millis(400) {
                    asked = Some(Instant::now());
                    (action.run)(&window, round);
                }
                None
            }
            Some(since) if !(action.done)(&window, round) => (since.elapsed()
                > Duration::from_secs(10))
            .then(|| Err(format!("nothing happened: {}", action.name))),
            Some(since) => {
                taken.borrow_mut()[at].push(ms(since));
                asked = None;
                at += 1;
                if at == ACTIONS.len() {
                    // Empties Find again for the next round.
                    window.invoke_find("".into());
                    at = 0;
                    round += 1;
                }
                quiet = Instant::now();
                (round == ROUNDS).then_some(Ok(()))
            }
        }
    })?;

    let mut ok = true;
    println!("\n{ENTRIES} rows, from asking to the list having changed, {ROUNDS} times (ms)");
    for (action, times) in ACTIONS.iter().zip(times.borrow_mut().iter_mut()) {
        let middle = median(times);
        let passed = middle <= action.target;
        ok &= passed;
        println!(
            "  {:<18} median {middle:>5.0}   worst {:>5.0}   target {:>3.0}   {}",
            action.name,
            times.last().copied().unwrap_or_default(),
            action.target,
            if passed { "PASS" } else { "FAIL" },
        );
    }
    Ok(ok)
}

/// Each renderer in a process of its own, since a process chooses once.
fn scroll_both() -> Result<bool, Failed> {
    let example = std::env::current_exe()?;
    let mut ok = true;
    for renderer in ["software", "femtovg"] {
        ok &= Command::new(&example)
            .args(["scroll-with", renderer])
            .env("TKA_RENDERER", "")
            .env(CHILD, "1")
            .status()?
            .success();
    }
    Ok(ok)
}

fn run() -> Result<bool, Failed> {
    let folder = tempfile::tempdir()?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [command, name] = args.as_slice()
        && command == "forget"
    {
        single::testing::remove_leftovers(name);
        return Ok(true);
    }
    // The parts that run in a process of their own do not say again which machine this is.
    if std::env::var_os(CHILD).is_none() {
        println!(
            "{} {}, {} threads",
            std::env::consts::OS,
            std::env::consts::ARCH,
            std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get)
        );
    }
    match args.first().map(String::as_str) {
        Some("start") => start(folder.path()),
        Some("open") => open(folder.path()),
        Some("list") => list(folder.path()),
        Some("scroll") => scroll_both(),
        Some("scroll-with") => scroll(folder.path(), args.get(1).map_or("software", |r| r)),
        None => {
            let started = start(folder.path())?;
            // One event loop for each process.
            let example = std::env::current_exe()?;
            let opened = Command::new(&example)
                .arg("open")
                .env(CHILD, "1")
                .status()?
                .success();
            let scrolled = scroll_both()?;
            let listed = Command::new(&example)
                .arg("list")
                .env(CHILD, "1")
                .status()?
                .success();
            Ok(started && opened && scrolled && listed)
        }
        Some(other) => Err(format!("unknown: {other}").into()),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("measure: {error}");
            ExitCode::FAILURE
        }
    }
}
