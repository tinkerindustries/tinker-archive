//! Draws the app's main states, in light and dark, and saves each as a PNG.
//!
//!     cargo run --release -p tinker-archive-gui --example screenshots -- <folder> [name...]
//!
//! With names, only those pictures are taken.
//! The real app with the real engine, on the software renderer, which draws into memory: no screen or pointer is
//! needed. The pickers are never opened. Exits with an error if a state is not reached.

use std::cell::RefCell;
use std::error::Error;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use slint::ComponentHandle;
use slint::winit_030::WinitWindowAccessor;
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

/// The size an archive opens at. The size the last window left may be the small one.
fn normal(window: &ui::AppWindow) {
    resize(window, 720.0, 540.0);
}

fn is_small(window: &ui::AppWindow) -> bool {
    let size = window.window().size();
    let size = size.to_logical(window.window().scale_factor());
    size.width <= 400.0 && size.height <= 300.0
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
    for number in 0..20_000 {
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
        many: write("server-backup.zip", many.dated(DATE, TIME).finish())?,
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
                when(browsing(), |w| {
                    // The size the last window left may be the small one.
                    normal(w);
                    w.invoke_primary();
                }),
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
                when(|_| true, |w| resize(w, 440.0, 505.0)),
            ],
        ),
        scene(
            "settings",
            &[&samples.trip],
            vec![
                when(browsing(), normal),
                when(browsing(), |w| w.invoke_open_settings()),
                after(Duration::from_millis(500)),
                // As above: the height the window grows to where the screen allows it.
                when(browsing(), |w| resize(w, 720.0, 720.0)),
            ],
        ),
        scene(
            "about",
            &[&samples.trip],
            vec![
                when(browsing(), normal),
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
    /// Times the scene's job has ended before its picture was taken.
    missed: u32,
    since: Instant,
    opened: bool,
    failed: Vec<String>,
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
    // Scenes before this one closed their windows, so this scene's is the last.
    let Some(window) = app.windows().pop() else {
        // A job's window is not there at once: other launches of the same command are waited for.
        return scene.command.is_some() && shoot.since.elapsed() < PATIENCE;
    };
    // Nothing can be sized or drawn before the system has made the window, and a job's waits to be shown.
    if !window.window().has_winit_window() || !window.window().is_visible() {
        return shoot.since.elapsed() < PATIENCE;
    }
    let index = app.windows().len() - 1;
    let Some(state) = app.state(index) else {
        return false;
    };
    let mut next = false;
    let mut again = false;
    if let Some(step) = scene.steps.get(shoot.step) {
        if step(&window, &state) {
            shoot.step += 1;
            shoot.since = Instant::now();
        } else if shoot.since.elapsed() > PATIENCE {
            shoot.failed.push(format!(
                "{}: stuck at step {} showing {state:?}",
                scene.name, shoot.step
            ));
            next = true;
        }
    } else {
        // A running job does not wait to be looked at, and each of its pictures is of a job of its own.
        let moving = scene.name == "running" || scene.name == "job";
        let wait = if moving {
            Duration::from_millis(50)
        } else {
            SETTLE
        };
        // Set every turn: the system's scheme, which may be either, can arrive after the window.
        window.invoke_show_scheme(shoot.dark);
        if shoot.since.elapsed() >= wait {
            let scheme = if shoot.dark { "dark" } else { "light" };
            if moving && !state.running() {
                // The job was over too soon, and this would be a picture of something else.
                shoot.missed += 1;
                if shoot.missed > 5 {
                    shoot.failed.push(format!(
                        "{}-{scheme}: the job ended before the picture",
                        scene.name
                    ));
                    next = true;
                } else {
                    again = true;
                }
            } else {
                let path = shoot.out.join(format!("{}-{scheme}.png", scene.name));
                if let Err(error) = save(&window, &path) {
                    shoot.failed.push(format!("{}: {error}", scene.name));
                }
                if shoot.dark {
                    next = true;
                } else {
                    shoot.dark = true;
                    shoot.since = Instant::now();
                    again = moving;
                }
            }
        }
    }
    if next {
        shoot.scene += 1;
        shoot.dark = false;
        shoot.missed = 0;
    }
    if next || again {
        shoot.opened = false;
        // A window with a job asks before it closes; there is one window at a time, so hiding it is enough.
        if !app.close(index) {
            window.invoke_sheet_other_clicked();
        }
    }
    true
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
        opener: Arc::new(tinker_archive_core::open),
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
        missed: 0,
        since: Instant::now(),
        opened: false,
        failed: Vec::new(),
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
    let failed = shoot.borrow().failed.clone();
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
