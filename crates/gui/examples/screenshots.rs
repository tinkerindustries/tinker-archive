//! Draws the app's main states, in light and dark, and saves each as a PNG.
//!
//!     cargo run --release -p tinker-archive-gui --example screenshots -- <folder> [name...]
//!
//! With names, only those pictures are taken.
//! The real app with the real engine, on the software renderer, which draws into memory: no screen or pointer is
//! needed. The pickers are never opened. Exits with an error, and names them, if any of the pictures was not taken.

use std::cell::RefCell;
use std::collections::HashSet;
use std::error::Error;
use std::fs;
use std::io;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use slint::ComponentHandle;
use slint::winit_030::WinitWindowAccessor;
use tinker_archive_core::{Archive, Entry, Format, JobContext, Selection, Sink};
use tinker_archive_gui::app::{App, Config, Pickers};
use tinker_archive_gui::integrate::{FileManager, Integration, Note, Status, Switch};
use tinker_archive_gui::single::{Command, Request};
use tinker_archive_gui::state::{BatchStage, Stage, WindowState};
use tinker_archive_gui::text::Places;
use tinker_archive_gui::ui;
use tinker_archive_testkit::zip::{Member, Zip};

/// A state that takes longer than this is not coming.
const PATIENCE: Duration = Duration::from_secs(60);
/// For the sheet to slide in and the list to be drawn.
const SETTLE: Duration = Duration::from_millis(700);

/// The archive whose job the pictures of a running one are of.
const MANY: &str = "server-backup.zip";
const MANY_FILES: u64 = 20_000;

/// An archive whose extraction stands still a quarter of the way for as long as it takes to be looked at, however fast
/// the disk is: the engine's counters say how far it is, and nothing is written. Cancelling, which is how each of its
/// scenes ends, lets it go.
struct Held(Box<dyn Archive>);

impl Archive for Held {
    fn format(&self) -> Format {
        self.0.format()
    }

    fn path(&self) -> Option<&Path> {
        self.0.path()
    }

    fn volumes(&self) -> Vec<PathBuf> {
        self.0.volumes()
    }

    fn input_size(&self) -> Option<u64> {
        self.0.input_size()
    }

    fn verifies_content(&self) -> bool {
        self.0.verifies_content()
    }

    fn lists_cheaply(&self) -> bool {
        self.0.lists_cheaply()
    }

    fn list(
        &mut self,
        job: &JobContext,
        visit: &mut dyn FnMut(&Entry) -> ControlFlow<()>,
    ) -> Result<(), tinker_archive_core::Error> {
        self.0.list(job, visit)
    }

    fn extract(
        &mut self,
        job: &JobContext,
        _: &Selection,
        _: &Sink,
    ) -> Result<(), tinker_archive_core::Error> {
        let progress = job.progress();
        progress.start(0);
        progress.entries_total.store(MANY_FILES, Ordering::Relaxed);
        progress.entries_done.store(5_300, Ordering::Relaxed);
        progress.output_total.store(1_000, Ordering::Relaxed);
        progress.output_done.store(265, Ordering::Relaxed);
        while !job.cancel_token().is_cancelled() {
            std::thread::sleep(Duration::from_millis(10));
        }
        job.cancel_token().check()
    }
}

fn open(path: &Path, job: &JobContext) -> Result<Box<dyn Archive>, tinker_archive_core::Error> {
    let archive = tinker_archive_core::open(path, job)?;
    if path.file_name().is_some_and(|name| name == MANY) {
        return Ok(Box::new(Held(archive)));
    }
    Ok(archive)
}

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

/// The file manager's part of Settings, as a system like this one might have it. Nothing of the system's is read or
/// written. macOS has no such part.
struct Shown;

impl Integration for Shown {
    fn has(&self, _: Switch) -> bool {
        true
    }

    fn status(&self) -> Status {
        if cfg!(windows) {
            Status {
                open: Some(true),
                here: Some(true),
                folder: Some(false),
                default_apps: true,
                explorer: true,
                note: Note::Windows11,
            }
        } else {
            Status {
                open: Some(false),
                here: Some(true),
                folder: Some(true),
                note: Note::Added(vec![FileManager::Files, FileManager::Dolphin]),
                ..Status::default()
            }
        }
    }

    fn set(&self, _: Switch, _: bool) -> io::Result<()> {
        Ok(())
    }

    fn refresh(&self) -> io::Result<()> {
        Ok(())
    }

    fn stale(&self) -> bool {
        false
    }
}

/// What a scene waits for, then does.
type Step = Box<dyn Fn(&ui::AppWindow, &WindowState) -> bool>;

struct Scene {
    name: &'static str,
    /// As the file manager's menu asks for it, which is a job window. `None` opens a window on the archives.
    command: Option<Command>,
    archives: Vec<PathBuf>,
    /// Run in turn, each once it answers `true`.
    steps: Vec<Step>,
}

fn stage(wanted: impl Fn(&Stage) -> bool + 'static) -> impl Fn(&WindowState) -> bool {
    move |state| matches!(state, WindowState::Archive { stage, .. } if wanted(stage))
}

fn when(
    wanted: impl Fn(&WindowState) -> bool + 'static,
    then: impl Fn(&ui::AppWindow) + 'static,
) -> Step {
    Box::new(move |window, state| {
        let ready = wanted(state);
        if ready {
            then(window);
        }
        ready
    })
}

/// In the app's own units, which a larger text size makes bigger than the screen's.
fn resize(window: &ui::AppWindow, width: f32, height: f32) {
    let window = window.window();
    window.set_size(slint::LogicalSize::new(width, height).to_physical(window.scale_factor()));
}

fn small(window: &ui::AppWindow) {
    resize(window, 400.0, 300.0);
}

/// Makes the window small, asking again until it is: a size asked for as a window opens is sometimes lost, as seen on
/// Wayland.
fn shrunk() -> Step {
    Box::new(|window, _| {
        let is = is_small(window);
        if !is {
            small(window);
        }
        is
    })
}

/// A step that only lets time pass.
fn after(time: Duration) -> Step {
    let from = std::cell::Cell::new(None);
    Box::new(move |_, _| {
        let start = from.get().unwrap_or_else(Instant::now);
        from.set(Some(start));
        start.elapsed() >= time
    })
}

/// Asks for a size until the window has it: asked for once, it is sometimes lost.
fn sized(width: f32, height: f32) -> Step {
    Box::new(move |window, _| {
        let (is_width, is_height) = size_of(window);
        let is = near(is_width, width) && near(is_height, height);
        if !is {
            resize(window, width, height);
        }
        is
    })
}

/// The size an archive opens at. The size the last window left may be the small one.
fn normal() -> Step {
    sized(720.0, 540.0)
}

/// In the app's own units.
fn size_of(window: &ui::AppWindow) -> (f32, f32) {
    let window = window.window();
    let size = window.size().to_logical(window.scale_factor());
    (size.width, size.height)
}

/// A scale that is not a whole number rounds.
fn near(is: f32, wanted: f32) -> bool {
    (is - wanted).abs() < 1.0
}

/// The size the window of a picture has. `grows` where it takes the height that what it shows asks for, which depends
/// on the system's fonts, so that it may be taller.
struct Size {
    width: f32,
    height: f32,
    grows: bool,
}

fn expected(scene: &str) -> Size {
    let (width, height, grows) = match scene {
        "empty" => (560.0, 400.0, false),
        "job" => (440.0, 150.0, true),
        "job-conflict" => (440.0, 505.0, false),
        "settings" => (720.0, 720.0, false),
        "small-grown" => (400.0, 300.0, true),
        name if name.starts_with("small") => (400.0, 300.0, false),
        _ => (720.0, 540.0, false),
    };
    Size {
        width,
        height,
        grows,
    }
}

fn is_small(window: &ui::AppWindow) -> bool {
    let (width, height) = size_of(window);
    width <= 400.0 && height <= 300.0
}

fn asking() -> impl Fn(&WindowState) -> bool {
    stage(|stage| matches!(stage, Stage::Running(r) if r.question.is_some()))
}

fn browsing() -> impl Fn(&WindowState) -> bool {
    stage(|stage| matches!(stage, Stage::Browsing { .. }))
}

/// 2026-10-28 20:08 as DOS stores it: digits that are wide in most fonts, and a month and an hour of two, so that a
/// column too narrow for a date shows in the pictures.
const DATE: u16 = (46 << 9) | (10 << 5) | 28;
const TIME: u16 = (20 << 11) | (8 << 5);

/// The archives of the pictures, made to look like the design's.
fn samples(folder: &Path) -> std::io::Result<Samples> {
    let photo = vec![7u8; 90_000];
    // The design's trip, with sizes a picture can afford.
    let mut trip = Zip::new()
        .dir("Day 1 - Reykjavik")
        .dir("Day 2 - Golden Circle")
        .dir("Day 2 - Golden Circle/Geysir")
        .dir("Day 3 - Vik")
        .file("Day 1 - Reykjavik/Harbour.jpg", &photo)
        .file("Day 2 - Golden Circle/Geysir/Strokkur.mp4", &photo)
        .file(
            "Day 2 - Golden Circle/Gullfoss from the lower path, long exposure, second attempt.jpg",
            &photo[..60_000],
        )
        .file("Day 2 - Golden Circle/Gullfoss panorama.jpg", &photo)
        .file("Day 2 - Golden Circle/Thingvellir drone.mp4", &photo)
        .file("Day 3 - Vik/Black sand.jpg", &photo)
        .file("Budget.xlsx", &photo[..48_000])
        .file("Itinerary.pdf", &photo[..70_000])
        .file("Packing list.txt", "Pack a raincoat.\n")
        .file("route.gpx", &photo[..31_000]);
    for number in 1..=20 {
        trip = trip.file(format!("IMG_{number:04}.jpg"), &photo[..5_000]);
    }
    let write = |name: &str, bytes: Vec<u8>| -> std::io::Result<PathBuf> {
        let path = folder.join(name);
        fs::write(&path, bytes)?;
        Ok(path)
    };
    let locked = Zip::new()
        .member(Member::new("taxes/2025.pdf").data("pdf").aes("pw", 3, 2))
        .member(
            Member::new("taxes/receipts.txt")
                .data("txt")
                .aes("pw", 3, 2),
        )
        .dated(DATE, TIME)
        .finish();
    let unsafe_items = Zip::new()
        .file("invoice.pdf", &photo[..40_000])
        .file("../../update.exe", "no")
        .file("/etc/passwd", "no")
        .file("readme.txt", "hello")
        .dated(DATE, TIME)
        .finish();
    let mut many = Zip::new();
    for number in 0..MANY_FILES {
        many = many.file(format!("backup/{number:05}.log"), "line\n");
    }
    // Names that are long, run the other way, or try to hide their extension.
    let awkward = Zip::new()
        .file(format!("{}.jpeg", "A very long name ".repeat(14)), "x")
        .file("تقرير السنوي.pdf", "x")
        .file("דוח שנתי.docx", "x")
        .file("旅行の写真、二日目.png", "x")
        .file("invoice\u{202e}fdp.exe", "x")
        .file("two\nlines.txt", "x")
        .dated(DATE, TIME)
        .finish();
    let half = Zip::new()
        .file("letters/first.txt", "Dear you,\n")
        .member(
            Member::new("letters/second.txt")
                .data("txt")
                .aes("pw", 3, 2),
        )
        .dated(DATE, TIME)
        .finish();
    // One of its files is beside it already, so extracting it there has to ask.
    let reports = Zip::new()
        .file("Budget.xlsx", &photo[..48_000])
        .file("Notes.txt", "Seen.\n")
        .dated(DATE, TIME)
        .finish();
    write("Budget.xlsx", photo[..1_000].to_vec())?;
    Ok(Samples {
        reports: write("reports.zip", reports)?,
        half: write("letters.zip", half)?,
        names: write("names.zip", awkward)?,
        trip: write("Iceland trip.zip", trip.dated(DATE, TIME).finish())?,
        locked: write("taxes-2025.zip", locked)?,
        unsafe_items: write("invoice.zip", unsafe_items)?,
        many: write(MANY, many.dated(DATE, TIME).finish())?,
        broken: write("holiday.zip", b"<!DOCTYPE html><html></html>".to_vec())?,
    })
}

struct Samples {
    reports: PathBuf,
    half: PathBuf,
    names: PathBuf,
    trip: PathBuf,
    locked: PathBuf,
    unsafe_items: PathBuf,
    many: PathBuf,
    broken: PathBuf,
}

fn scenes(samples: &Samples) -> Vec<Scene> {
    let scene = |name, archives: &[&PathBuf], steps| Scene {
        name,
        command: None,
        archives: archives.iter().map(|p| (*p).clone()).collect(),
        steps,
    };
    let job = |name, command, archive: &PathBuf, steps| Scene {
        name,
        command: Some(command),
        archives: vec![archive.clone()],
        steps,
    };
    let nothing = |_: &ui::AppWindow| {};
    let listed = || when(browsing(), |_| {});
    let finished = || {
        when(
            stage(|s| matches!(s, Stage::Finished(_) | Stage::Problems(_))),
            |_| {},
        )
    };
    vec![
        scene("empty", &[], vec![when(|_| true, nothing)]),
        scene(
            "browsing",
            &[&samples.trip],
            vec![when(browsing(), |w| w.invoke_row_expanded(1))],
        ),
        scene(
            "selected",
            &[&samples.trip],
            vec![
                when(browsing(), |w| w.invoke_row_expanded(1)),
                when(browsing(), |w| {
                    w.invoke_row_pressed(4, false, false);
                    w.invoke_row_toggled(5);
                }),
            ],
        ),
        scene("unsafe", &[&samples.unsafe_items], vec![listed()]),
        scene(
            "password",
            &[&samples.locked],
            vec![
                when(browsing(), |w| w.invoke_primary()),
                when(
                    stage(|s| matches!(s, Stage::Running(r) if r.question.is_some())),
                    nothing,
                ),
            ],
        ),
        scene(
            "running",
            &[&samples.many],
            vec![
                when(browsing(), |w| w.invoke_primary()),
                when(
                    stage(
                        |s| matches!(s, Stage::Running(r) if r.progress.is_some_and(|p| p > 0.25)),
                    ),
                    nothing,
                ),
            ],
        ),
        scene(
            "finished",
            &[&samples.trip],
            vec![when(browsing(), |w| w.invoke_primary()), finished()],
        ),
        // The second time the folder is there, and `Use that one` asks what to do.
        scene(
            "conflict",
            &[&samples.trip],
            vec![
                when(browsing(), |_| {}),
                Box::new(|w: &ui::AppWindow, _: &WindowState| {
                    let taken = !w.get_label().note_action.is_empty();
                    if taken {
                        w.invoke_use_existing_folder();
                    }
                    taken
                }),
                when(browsing(), |w| w.invoke_primary()),
                when(
                    stage(|s| {
                        matches!(
                            s,
                            Stage::Browsing {
                                question: Some(_),
                                ..
                            }
                        )
                    }),
                    nothing,
                ),
            ],
        ),
        scene(
            "cant-open",
            &[&samples.broken],
            vec![when(stage(|s| matches!(s, Stage::CantOpen(_))), nothing)],
        ),
        scene(
            "batch",
            &[&samples.trip, &samples.locked, &samples.unsafe_items],
            vec![when(
                |s| matches!(s, WindowState::Batch { stage: BatchStage::Ready { files, .. }, .. } if *files > 0),
                nothing,
            )],
        ),
        scene("names", &[&samples.names], vec![listed()]),
        // The smallest the window goes.
        scene(
            "small",
            &[&samples.trip],
            vec![when(browsing(), |_| {}), shrunk()],
        ),
        // Made smaller while it asks: the sheet scrolls.
        scene(
            "small-password",
            &[&samples.locked],
            vec![
                when(browsing(), |_| {}),
                normal(),
                when(browsing(), |w| w.invoke_primary()),
                // The sheet has said what it needs by then, and is not asked again.
                after(Duration::from_millis(500)),
                when(asking(), |_| {}),
                shrunk(),
            ],
        ),
        // Asked while the window is small: it grows to hold the sheet.
        scene(
            "small-grown",
            &[&samples.locked],
            vec![
                when(browsing(), |_| {}),
                shrunk(),
                when(browsing(), |w| w.invoke_primary()),
                when(asking(), |_| {}),
            ],
        ),
        // Two buttons at 400: the second has a row of its own.
        scene(
            "small-cancelled",
            &[&samples.half],
            vec![
                when(browsing(), |w| w.invoke_primary()),
                when(asking(), |w| w.invoke_sheet_dismissed()),
                when(stage(|s| matches!(s, Stage::Cancelled { .. })), |_| {}),
                shrunk(),
            ],
        ),
        // The file manager's `Extract to folder`: a small window that shows its progress.
        job(
            "job",
            Command::ExtractTo,
            &samples.many,
            vec![when(
                stage(|s| matches!(s, Stage::Running(r) if r.progress.is_some_and(|p| p > 0.25))),
                nothing,
            )],
        ),
        // And one that has to ask: the window grows to hold the sheet.
        job(
            "job-conflict",
            Command::ExtractHere,
            &samples.reports,
            vec![
                when(
                    stage(|s| {
                        matches!(
                            s,
                            Stage::Browsing {
                                question: Some(_),
                                ..
                            }
                        )
                    }),
                    nothing,
                ),
                after(Duration::from_millis(500)),
                // A session that is not connected has a screen of 640x480, which stops the window short. This is
                // the height the sheet asks for on a real one.
                sized(440.0, 505.0),
            ],
        ),
        scene(
            "settings",
            &[&samples.trip],
            vec![
                when(browsing(), |_| {}),
                normal(),
                when(browsing(), |w| w.invoke_open_settings()),
                after(Duration::from_millis(500)),
                // As above: the height the window grows to where the screen allows it.
                sized(720.0, 720.0),
            ],
        ),
        scene(
            "about",
            &[&samples.trip],
            vec![
                when(browsing(), |_| {}),
                normal(),
                when(browsing(), |w| w.invoke_open_about()),
            ],
        ),
        // Too short for the sheet, which opens at its top.
        scene(
            "small-about",
            &[&samples.trip],
            vec![
                when(browsing(), |_| {}),
                shrunk(),
                when(browsing(), |w| w.invoke_open_about()),
                after(Duration::from_millis(500)),
                shrunk(),
            ],
        ),
    ]
}

fn save(window: &ui::AppWindow, path: &Path) -> Result<(), Box<dyn Error>> {
    let picture = window.window().take_snapshot()?;
    let file = std::io::BufWriter::new(fs::File::create(path)?);
    let mut encoder = png::Encoder::new(file, picture.width(), picture.height());
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::High);
    encoder
        .write_header()?
        .write_image_data(picture.as_bytes())?;
    Ok(())
}

struct Shoot {
    scenes: Vec<Scene>,
    out: PathBuf,
    scene: usize,
    step: usize,
    dark: bool,
    since: Instant,
    opened: bool,
    failed: Vec<String>,
    /// The pictures that were written.
    taken: HashSet<String>,
}

fn file_name(scene: &str, dark: bool) -> String {
    format!("{scene}-{}.png", if dark { "dark" } else { "light" })
}

/// One turn. `false` when every picture has been taken.
fn turn(app: &App, shoot: &mut Shoot) -> bool {
    let Some(scene) = shoot.scenes.get(shoot.scene) else {
        return false;
    };
    if !shoot.opened {
        match scene.command {
            Some(command) => app.request(Request {
                command,
                paths: scene.archives.clone(),
            }),
            None => app.open(scene.archives.clone()),
        }
        shoot.opened = true;
        shoot.step = 0;
        shoot.since = Instant::now();
        return true;
    }
    // Scenes before this one closed their windows, so this scene's is the last. Nothing can be sized or drawn before
    // the system has made it, and a job's is not there at once, nor shown at once.
    let window = app
        .windows()
        .pop()
        .filter(|window| window.window().has_winit_window() && window.window().is_visible());
    let index = app.windows().len().saturating_sub(1);
    let Some((window, state)) = window.and_then(|window| Some((window, app.state(index)?))) else {
        if shoot.since.elapsed() > PATIENCE {
            shoot
                .failed
                .push(format!("{}: no window to draw", scene.name));
            app.close(index);
            shoot.next();
        }
        return true;
    };
    let mut next = false;
    if let Some(step) = scene.steps.get(shoot.step) {
        if step(&window, &state) {
            shoot.step += 1;
            shoot.since = Instant::now();
        } else if shoot.since.elapsed() > PATIENCE {
            let (width, height) = size_of(&window);
            shoot.failed.push(format!(
                "{}: stuck at step {}, {width}x{height}, showing {state:?}",
                scene.name, shoot.step
            ));
            next = true;
        }
    } else {
        // Set every turn: the system's scheme, which may be either, can arrive after the window.
        window.invoke_show_scheme(shoot.dark);
        if shoot.since.elapsed() >= SETTLE {
            let name = file_name(scene.name, shoot.dark);
            let wanted = expected(scene.name);
            let (width, height) = size_of(&window);
            let fits = near(width, wanted.width)
                && (near(height, wanted.height) || wanted.grows && height > wanted.height);
            let saved = if fits {
                save(&window, &shoot.out.join(&name))
            } else {
                Err(format!(
                    "the window is {width}x{height}, not {}x{}",
                    wanted.width, wanted.height
                )
                .into())
            };
            match saved {
                Ok(()) => {
                    shoot.taken.insert(name);
                }
                Err(error) => shoot.failed.push(format!("{name}: {error}")),
            }
            if shoot.dark {
                next = true;
            } else {
                shoot.dark = true;
                shoot.since = Instant::now();
            }
        }
    }
    if next {
        shoot.next();
        // A window with a job asks before it closes; there is one window at a time, so hiding it is enough.
        if !app.close(index) {
            window.invoke_sheet_other_clicked();
        }
    }
    true
}

impl Shoot {
    /// On to the next scene.
    fn next(&mut self) {
        self.scene += 1;
        self.dark = false;
        self.opened = false;
    }
}

fn run() -> Result<Vec<String>, Box<dyn Error>> {
    let out = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("give the folder to write the pictures to")?,
    );
    fs::create_dir_all(&out)?;
    let only: Vec<String> = std::env::args().skip(2).collect();
    let work = tempfile::tempdir()?;
    let samples = samples(work.path())?;

    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .select()?;
    let app = Rc::new(App::new(Config {
        opener: Arc::new(open),
        pickers: Rc::new(Nothing),
        reveal: Box::new(|_| {}),
        places: Places {
            known: vec![(work.path().to_owned(), "Downloads".to_owned())],
            home: None,
        },
        downloads: None,
        settings_dir: Some(work.path().join("settings")),
        // For looking at a larger text size than the system has.
        text_scale: std::env::var("TKA_TEXT_SCALE")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(1.0),
        dragger: None,
        temporary: std::env::temp_dir(),
    }));

    if !cfg!(target_os = "macos") {
        app.offer_switches(Arc::new(Shown));
    }
    let mut scenes = scenes(&samples);
    if let Some(unknown) = only.iter().find(|n| !scenes.iter().any(|s| s.name == **n)) {
        return Err(format!("there is no picture called {unknown}").into());
    }
    scenes.retain(|s| only.is_empty() || only.iter().any(|n| n == s.name));

    let shoot = Rc::new(RefCell::new(Shoot {
        scenes,
        out,
        scene: 0,
        step: 0,
        dark: false,
        since: Instant::now(),
        opened: false,
        failed: Vec::new(),
        taken: HashSet::new(),
    }));
    let timer = slint::Timer::default();
    let (driven, progress) = (app.clone(), shoot.clone());
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(20),
        move || {
            if !turn(&driven, &mut progress.borrow_mut()) {
                let _ = slint::quit_event_loop();
            }
        },
    );
    slint::run_event_loop_until_quit()?;
    let shoot = shoot.borrow();
    let mut failed = shoot.failed.clone();
    // However the run ended.
    for scene in &shoot.scenes {
        for dark in [false, true] {
            let name = file_name(scene.name, dark);
            if !shoot.taken.contains(&name) {
                failed.push(format!("{name}: not taken"));
            }
        }
    }
    Ok(failed)
}

fn main() -> ExitCode {
    match run() {
        Ok(failed) if failed.is_empty() => ExitCode::SUCCESS,
        Ok(failed) => {
            for failure in failed {
                eprintln!("{failure}");
            }
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
