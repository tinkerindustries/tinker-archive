//! The file manager's two commands, and launches that join one another.

mod common;

use slint::Model;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Gate, Harness, claiming_opener, gated_opener, press, type_text};
use i_slint_backend_testing::mock_elapsed_time;
use slint::ComponentHandle;
use slint::platform::Key;
use tinker_archive_gui::single::{Command, Request};
use tinker_archive_gui::state::{Stage, WindowState};
use tinker_archive_gui::ui;
use tinker_archive_testkit::zip::{Member, Zip};

fn pair(text: &str) -> Vec<u8> {
    Zip::new().file("a.txt", text).file("b.txt", text).finish()
}

fn ask(h: &Harness, command: Command, paths: &[&Path]) {
    h.app.request(Request {
        command,
        paths: paths.iter().map(|p| p.to_path_buf()).collect(),
    });
}

/// Past the wait for the other launches of one selection.
fn gather() {
    mock_elapsed_time(Duration::from_millis(400));
}

/// Lets the engine work without letting any of the app's own waits run out.
fn until(h: &Harness, what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    loop {
        h.app.pump();
        mock_elapsed_time(Duration::ZERO);
        if done() {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "waited for {what}; the window shows {:?}",
            h.app.state(0)
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn after(h: &Harness, millis: u64) {
    mock_elapsed_time(Duration::from_millis(millis));
    h.app.pump();
    mock_elapsed_time(Duration::ZERO);
}

fn height(window: &ui::AppWindow) -> f32 {
    let window = window.window();
    window.size().to_logical(window.scale_factor()).height
}

fn finished(h: &Harness) -> bool {
    matches!(
        h.app.state(0),
        Some(WindowState::Archive {
            stage: Stage::Finished(_),
            ..
        })
    )
}

#[test]
fn extract_here_on_a_small_archive_shows_no_window() {
    let h = Harness::new();
    let archive = h.file("pair.zip", pair("alpha"));
    ask(&h, Command::ExtractHere, &[&archive]);
    assert!(h.app.windows().is_empty(), "it waits for other launches");
    gather();
    let window = h.window(0);
    until(&h, "the window to go", || {
        assert!(!window.window().is_visible());
        h.app.windows().is_empty()
    });
    assert_eq!(h.read("a.txt"), "alpha");
    assert_eq!(h.read("b.txt"), "alpha");
    assert!(!h.exists("pair"));
}

#[test]
fn a_slow_job_shows_a_small_window_that_closes_itself() {
    let gate = Arc::new(Gate::default());
    let h = Harness::with_opener(gated_opener(&gate, None));
    let archive = h.file("pair.zip", pair("alpha"));
    ask(&h, Command::ExtractHere, &[&archive]);
    gather();
    let window = h.window(0);
    until(&h, "the job", || {
        h.app.state(0).is_some_and(|state| state.running())
    });
    after(&h, 400);
    assert!(!window.window().is_visible(), "not before 500ms");
    after(&h, 100);
    assert!(window.window().is_visible());
    let size = window
        .window()
        .size()
        .to_logical(window.window().scale_factor());
    assert_eq!(size.width, 440.0);
    assert!(size.height < 300.0, "{size:?}");

    gate.open();
    until(&h, "the end", || finished(&h));
    after(&h, 700);
    assert_eq!(h.app.windows().len(), 1, "not before 800ms on screen");
    after(&h, 100);
    assert!(h.app.windows().is_empty());
    assert_eq!(h.read("a.txt"), "alpha");
}

#[test]
fn five_launches_of_extract_to_folder_make_one_window_and_five_folders() {
    let h = Harness::new();
    let names = ["one", "two", "three", "four"];
    let mut archives: Vec<_> = names
        .iter()
        .map(|name| h.file(&format!("{name}.zip"), pair(name)))
        .collect();
    // A single folder of the archive's own name is used as it is, not put in another.
    let nested = Zip::new().dir("trip").file("trip/a.txt", "trip").finish();
    archives.push(h.file("trip.zip", nested));
    // A taken name gets a number.
    h.file("two/kept.txt", "mine");

    for archive in &archives {
        ask(&h, Command::ExtractTo, &[archive]);
        after(&h, 100);
        assert!(h.app.windows().is_empty());
    }
    gather();
    assert_eq!(h.app.windows().len(), 1);
    until(&h, "the window to go", || h.app.windows().is_empty());

    for name in ["one", "three", "four"] {
        assert_eq!(h.read(&format!("{name}/a.txt")), name);
        assert_eq!(h.read(&format!("{name}/b.txt")), name);
    }
    assert_eq!(h.read("two (1)/a.txt"), "two");
    assert!(!h.exists("two/a.txt"));
    assert_eq!(h.read("trip/a.txt"), "trip");
    assert!(!h.exists("trip/trip"));
}

#[test]
fn a_password_keeps_the_small_window_until_it_has_been_typed() {
    let h = Harness::new();
    let locked = Zip::new()
        .member(Member::new("s.txt").data("secret").aes("pw", 3, 2))
        .finish();
    let archive = h.file("locked.zip", locked);
    ask(&h, Command::ExtractHere, &[&archive]);
    gather();
    let window = h.window(0);
    until(&h, "the question", || {
        window.get_sheet() == ui::SheetKind::Password
    });
    assert!(window.window().is_visible(), "at once, without the 500ms");
    h.settle();
    let asking = height(&window);

    type_text(&window, "pw");
    press(&window, Key::Return);
    until(&h, "the end", || finished(&h));
    after(&h, 0);
    assert!(height(&window) < asking, "it did not go back to its size");
    after(&h, 800);
    assert!(h.app.windows().is_empty());
    assert_eq!(h.read("s.txt"), "secret");
}

#[test]
fn a_clash_keeps_the_small_window_until_it_is_answered() {
    let h = Harness::new();
    h.file("a.txt", "mine");
    let archive = h.file("pair.zip", pair("alpha"));
    ask(&h, Command::ExtractHere, &[&archive]);
    gather();
    let window = h.window(0);
    until(&h, "the question", || {
        window.get_sheet() == ui::SheetKind::Conflict
    });
    assert!(window.window().is_visible());
    h.settle();
    assert_eq!(h.app.windows().len(), 1);
    assert_eq!(h.read("a.txt"), "mine");

    window.invoke_conflict_answered(1);
    until(&h, "the end", || finished(&h));
    after(&h, 800);
    assert!(h.app.windows().is_empty());
    assert_eq!(h.read("a.txt"), "alpha");
}

#[test]
fn several_archives_without_room_keep_the_small_window_until_it_is_answered() {
    let h = Harness::with_opener(claiming_opener(u64::MAX / 8));
    let first = h.file("first.zip", pair("alpha"));
    let second = h.file("second.zip", pair("beta"));
    ask(&h, Command::ExtractTo, &[&first, &second]);
    gather();
    let window = h.window(0);
    until(&h, "the question", || {
        window.get_sheet() == ui::SheetKind::Notice
    });
    assert!(window.window().is_visible());
    assert!(!h.exists("first") && !h.exists("second"));

    window.invoke_sheet_dismissed();
    after(&h, 2000);
    until(&h, "the window to go", || h.app.windows().is_empty());
    assert!(!h.exists("first") && !h.exists("second"));
}

/// Waits for the question about room, which every folder here is too small for.
fn asked_about_room(h: &Harness, window: &ui::AppWindow) {
    until(h, "the question", || {
        window.get_sheet() == ui::SheetKind::Notice
    });
    h.settle();
}

#[test]
fn an_archive_without_room_is_extracted_into_the_other_folder() {
    let h = Harness::with_opener(claiming_opener(u64::MAX / 8));
    let archive = h.file("pair.zip", pair("alpha"));
    ask(&h, Command::ExtractHere, &[&archive]);
    gather();
    let window = h.window(0);
    asked_about_room(&h, &window);

    // The folder dialog is cancelled: the question is still there.
    window.invoke_sheet_confirmed();
    after(&h, 2000);
    assert_eq!(h.app.windows().len(), 1);
    assert_eq!(window.get_sheet(), ui::SheetKind::Notice);

    let other = h.folder.path().join("other");
    fs::create_dir(&other).expect("made");
    *h.answers.folder.borrow_mut() = Some(other);
    window.invoke_sheet_confirmed();
    after(&h, 2000);
    asked_about_room(&h, &window);
    assert!(!h.exists("other/a.txt"));

    window.invoke_sheet_other_clicked();
    until(&h, "the window to go", || h.app.windows().is_empty());
    assert_eq!(h.read("other/a.txt"), "alpha");
    assert!(!h.exists("a.txt"));
}

#[test]
fn a_folder_that_cannot_be_written_to_is_changed_for_another() {
    let h = Harness::with_opener(claiming_opener(u64::MAX / 8));
    let archive = h.file("pair.zip", pair("alpha"));
    ask(&h, Command::ExtractTo, &[&archive]);
    gather();
    let window = h.window(0);
    asked_about_room(&h, &window);

    // Nothing can be written in a file.
    *h.answers.folder.borrow_mut() = Some(h.file("a file", ""));
    window.invoke_sheet_confirmed();
    until(&h, "the refusal", || {
        matches!(
            h.app.state(0),
            Some(WindowState::Archive {
                stage: Stage::NotWritable { .. },
                ..
            })
        )
    });
    h.settle();

    *h.answers.folder.borrow_mut() = None;
    window.invoke_primary();
    after(&h, 2000);
    assert_eq!(h.app.windows().len(), 1);

    let other = h.folder.path().join("other");
    fs::create_dir(&other).expect("made");
    *h.answers.folder.borrow_mut() = Some(other);
    window.invoke_primary();
    asked_about_room(&h, &window);
    window.invoke_sheet_other_clicked();
    until(&h, "the window to go", || h.app.windows().is_empty());
    assert_eq!(h.read("other/pair/a.txt"), "alpha");
    assert!(!h.exists("pair"));
}

#[test]
fn several_archives_without_room_are_extracted_into_the_other_folder() {
    let h = Harness::with_opener(claiming_opener(u64::MAX / 8));
    let first = h.file("first.zip", pair("alpha"));
    let second = h.file("second.zip", pair("beta"));
    ask(&h, Command::ExtractTo, &[&first, &second]);
    gather();
    let window = h.window(0);
    asked_about_room(&h, &window);

    window.invoke_sheet_confirmed();
    after(&h, 2000);
    assert_eq!(window.get_sheet(), ui::SheetKind::Notice);

    let other = h.folder.path().join("other");
    fs::create_dir(&other).expect("made");
    *h.answers.folder.borrow_mut() = Some(other);
    window.invoke_sheet_confirmed();
    asked_about_room(&h, &window);
    window.invoke_sheet_other_clicked();
    until(&h, "the window to go", || h.app.windows().is_empty());
    assert_eq!(h.read("other/first/a.txt"), "alpha");
    assert_eq!(h.read("other/second/a.txt"), "beta");
    assert!(!h.exists("first") && !h.exists("second"));
}

#[test]
fn details_turns_the_small_window_into_an_ordinary_one() {
    let h = Harness::new();
    let archive = h.file(
        "bad.zip",
        Zip::new()
            .file("ok.txt", "fine")
            .file("../out.txt", "not this")
            .finish(),
    );
    ask(&h, Command::ExtractHere, &[&archive]);
    gather();
    let window = h.window(0);
    until(&h, "the problem", || {
        window.get_label().secondary == "Details"
    });
    assert!(window.window().is_visible());
    after(&h, 5_000);
    assert_eq!(h.app.windows().len(), 1, "it stays until it is closed");
    assert_eq!(h.read("ok.txt"), "fine");

    h.settle();
    window.invoke_secondary();
    h.settle();
    let size = window
        .window()
        .size()
        .to_logical(window.window().scale_factor());
    assert_eq!((size.width, size.height), (720.0, 540.0));
    assert_ne!(window.get_label().secondary, "Details");
    assert_eq!(
        window.get_rows().row_count(),
        1,
        "the list is of what went wrong"
    );
}

#[test]
fn a_file_that_cannot_be_opened_gets_an_ordinary_window() {
    let h = Harness::new();
    let archive = h.file("broken.zip", "this is not an archive");
    ask(&h, Command::ExtractTo, &[&archive]);
    gather();
    let window = h.window(0);
    until(&h, "the window", || window.window().is_visible());
    h.settle();
    assert_eq!(h.app.windows().len(), 1);
    let size = window
        .window()
        .size()
        .to_logical(window.window().scale_factor());
    assert_eq!((size.width, size.height), (720.0, 540.0));
    assert!(fs::read_dir(h.folder.path()).unwrap().count() == 1);
}

#[test]
fn launches_close_together_join_one_window() {
    let h = Harness::new();
    let [a, b, c] = ["a", "b", "c"].map(|name| h.file(&format!("{name}.zip"), pair(name)));
    ask(&h, Command::Open, &[&a]);
    ask(&h, Command::Open, &[&b]);
    assert_eq!(h.app.windows().len(), 1);
    assert!(matches!(h.app.state(0), Some(WindowState::Batch { .. })));

    after(&h, 400);
    ask(&h, Command::Open, &[&c]);
    assert_eq!(h.app.windows().len(), 2);

    // A launch with nothing to open brings a window forward, and makes none.
    ask(&h, Command::Open, &[]);
    assert_eq!(h.app.windows().len(), 3, "there was no empty window");
    ask(&h, Command::Open, &[]);
    assert_eq!(h.app.windows().len(), 3);
}

/// A Mac app that is started for a service gets no arguments: the service arrives a moment later, and no empty window
/// is to show beside it.
#[test]
fn a_start_for_a_service_shows_no_empty_window() {
    let h = Harness::new();
    let archive = h.file("pair.zip", pair("alpha"));
    h.app.await_launch();
    h.app.launched(false);
    assert!(h.app.windows().is_empty());
    ask(&h, Command::ExtractHere, &[&archive]);
    gather();
    until(&h, "the job to end", || h.app.windows().is_empty());
    // Long after the wait has run out.
    after(&h, 5000);
    assert!(h.app.windows().is_empty());
    assert_eq!(h.read("a.txt"), "alpha");
}

#[test]
fn an_ordinary_start_opens_the_empty_window_at_once() {
    let h = Harness::new();
    h.app.await_launch();
    assert!(h.app.windows().is_empty());
    h.app.launched(true);
    assert_eq!(h.app.windows().len(), 1);
    after(&h, 5000);
    assert_eq!(h.app.windows().len(), 1);
}

#[test]
fn a_start_that_hears_nothing_still_opens_the_empty_window() {
    let h = Harness::new();
    h.app.await_launch();
    h.app.launched(false);
    after(&h, 2900);
    assert!(h.app.windows().is_empty());
    after(&h, 100);
    assert_eq!(h.app.windows().len(), 1);
}
