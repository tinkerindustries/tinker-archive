//! The app from the outside: real windows, the real engine, real files.

mod common;

use std::cell::Cell;
use std::fs;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{
    Gate, Harness, claiming_opener, gated_opener, press, real_opener, shortcut, slow_list_opener,
    type_text,
};
use i_slint_backend_testing::{ElementHandle, ElementQuery};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, Model};
use tinker_archive_core::Limit;
use tinker_archive_gui::dragout::DragEnd;
use tinker_archive_gui::look::{Contrast, Look};
use tinker_archive_gui::settings::Settings;
use tinker_archive_gui::state::{BatchStage, JobQuestion, Preflight, Stage, WindowState};
use tinker_archive_gui::ui;
use tinker_archive_testkit::sevenz::{Coding, SevenZ};
use tinker_archive_testkit::tar::Tar;
use tinker_archive_testkit::zip::{Member, Zip};

fn trip() -> Vec<u8> {
    Zip::new()
        .dir("trip")
        .file("trip/a.txt", "alpha")
        .file("trip/b.txt", "bravo")
        .finish()
}

fn locked() -> Vec<u8> {
    Zip::new()
        .member(Member::new("s.txt").data("secret").aes("pw", 3, 2))
        .finish()
}

fn stems(window: &ui::AppWindow) -> Vec<String> {
    window
        .get_rows()
        .iter()
        .map(|row| format!("{}{}", row.stem, row.ext))
        .collect()
}

/// Presses `Use that one`, once it is there to be pressed.
fn use_existing(h: &Harness, window: &ui::AppWindow) {
    h.wait("the offer", |_| {
        window.get_label().note_action == "Use that one"
    });
    window.invoke_use_existing_folder();
    h.settle();
}

fn found(window: &ui::AppWindow, label: &str) -> bool {
    ElementHandle::find_by_accessible_label(window, label)
        .next()
        .is_some()
}

#[test]
fn opens_lists_and_extracts_everything() {
    let h = Harness::new();
    let archive = h.file("trip.zip", trip());
    let window = h.open(&[&archive]);
    h.listed();

    assert_eq!(stems(&window), ["trip", "a.txt", "b.txt"]);
    assert_eq!(window.get_label().facts, "ZIP, 2 files, 10 B unpacked");
    assert_eq!(window.get_label().primary, "Extract all");
    assert!(found(&window, "Extract all"));

    window.invoke_primary();
    h.finished();
    assert_eq!(h.read("trip/a.txt"), "alpha");
    assert_eq!(h.read("trip/b.txt"), "bravo");
    assert_eq!(window.get_label().facts, "Extracted 2 files");

    h.settle();
    window.invoke_primary();
    assert_eq!(
        h.answers.revealed.borrow().as_slice(),
        [h.folder.path().join("trip")]
    );
}

#[test]
fn extracts_only_what_is_selected_and_without_the_folders_above() {
    let h = Harness::new();
    let archive = h.file("trip.zip", trip());
    let window = h.open(&[&archive]);
    h.listed();

    window.invoke_row_pressed(2, false, false);
    h.turn();
    assert_eq!(window.get_label().primary, "Extract 1 file");

    window.invoke_primary();
    h.finished();
    assert_eq!(h.read("b.txt"), "bravo");
    assert!(!h.exists("trip"));
    assert_eq!(window.get_label().facts, "Extracted b.txt");
}

#[test]
fn a_taken_name_gets_a_number_unless_that_folder_is_asked_for() {
    let h = Harness::new();
    let archive = h.file("trip.zip", trip());
    h.file("trip/a.txt", "mine");
    let window = h.open(&[&archive]);
    h.listed();
    h.wait("the new name", |_| {
        window.get_label().dest_leaf == "trip (1)"
    });
    assert_eq!(window.get_label().note_action, "Use that one");

    window.invoke_use_existing_folder();
    h.turn();
    assert_eq!(window.get_label().dest_leaf, "trip");

    window.invoke_primary();
    h.wait_stage("the question", |stage| {
        matches!(
            stage,
            Stage::Browsing {
                question: Some(_),
                ..
            }
        )
    });
    assert_eq!(window.get_sheet(), ui::SheetKind::Conflict);
    assert_eq!(h.read("trip/a.txt"), "mine");

    window.invoke_conflict_answered(1);
    h.finished();
    assert_eq!(h.read("trip/a.txt"), "alpha");
}

#[test]
fn the_password_sheet_takes_the_keyboard_and_says_when_it_was_wrong() {
    let h = Harness::new();
    let archive = h.file("locked.zip", locked());
    let window = h.open(&[&archive]);
    h.listed();

    window.invoke_primary();
    let asking = |stage: &Stage| matches!(stage, Stage::Running(running) if matches!(running.question, Some(JobQuestion::Password(_))));
    h.wait_stage("the password question", asking);
    assert_eq!(window.get_sheet(), ui::SheetKind::Password);
    assert_eq!(window.get_sheet_wrong_text(), "");

    // The line that says it was wrong makes the sheet taller, which it says once.
    h.settle();
    let asked = Rc::new(Cell::new(0));
    let count = asked.clone();
    window.on_sheet_wants(move |_| count.set(count.get() + 1));
    // Typed straight away: the field has the keyboard without a click.
    type_text(&window, "no");
    press(&window, Key::Return);
    h.wait("the wrong password to be said", |_| {
        window.get_sheet_wrong_text() != ""
    });
    h.settle();
    h.settle();
    assert_eq!(asked.get(), 1);

    // A click beside the field leaves the keyboard where it is.
    let sheet = ElementHandle::find_by_element_id(&window, "Sheet::panel")
        .next()
        .expect("the sheet");
    let corner = sheet.absolute_position();
    let position = slint::LogicalPosition::new(corner.x + 6.0, corner.y + 6.0);
    let button = PointerEventButton::Left;
    for event in [
        WindowEvent::PointerPressed { position, button },
        WindowEvent::PointerReleased { position, button },
    ] {
        window.window().dispatch_event(event);
    }

    type_text(&window, "pw");
    press(&window, Key::Return);
    h.finished();
    assert_eq!(h.read("s.txt"), "secret");
}

#[test]
fn shortcuts_and_the_list_do_nothing_behind_a_sheet() {
    let h = Harness::new();
    let archive = h.file("trip.zip", trip());
    let window = h.open(&[&archive]);
    h.listed();

    window.invoke_open_about();
    h.turn();
    assert_eq!(window.get_sheet(), ui::SheetKind::About);
    shortcut(&window, true, "E");
    h.settle();
    assert!(!h.exists("trip"));
    assert!(matches!(
        h.app.state(0),
        Some(WindowState::Archive {
            stage: Stage::Browsing { .. },
            ..
        })
    ));

    press(&window, Key::Escape);
    h.turn();
    assert_eq!(window.get_sheet(), ui::SheetKind::None);

    shortcut(&window, true, "E");
    h.finished();
    assert!(h.exists("trip/a.txt"));
}

#[test]
fn escape_clears_the_search_and_then_the_selection() {
    let h = Harness::new();
    let archive = h.file("trip.zip", trip());
    let window = h.open(&[&archive]);
    h.listed();

    window.invoke_row_pressed(1, false, false);
    window.invoke_find("b".into());
    window.set_query("b".into());
    h.wait("the search", |_| window.get_found_text() == "1 found");

    press(&window, Key::Escape);
    h.wait("the search to go", |_| window.get_found_text() == "");
    assert!(window.get_ticks_on());

    press(&window, Key::Escape);
    h.turn();
    assert!(!window.get_ticks_on());
}

#[test]
fn what_is_not_an_archive_says_so() {
    let h = Harness::new();
    let file = h.file("notes.zip", "just some words\n");
    let window = h.open(&[&file]);
    h.wait_stage("the page", |stage| matches!(stage, Stage::CantOpen(_)));
    assert_eq!(window.get_view(), ui::View::Message);
    assert_eq!(
        window.get_message_heading(),
        "This isn’t an archive Tinker Archive can read"
    );
    assert_eq!(window.get_label().primary, "Open another…");
}

#[test]
fn several_archives_are_extracted_one_after_another() {
    let h = Harness::new();
    let first = h.file("trip.zip", trip());
    let second = h.file("one.zip", Zip::new().file("only.txt", "x").finish());
    let window = h.open(&[&first, &second]);
    h.wait_batch("both listings", |stage| {
        matches!(stage, BatchStage::Ready { files: 3, .. })
    });
    assert_eq!(window.get_view(), ui::View::Batch);
    assert_eq!(window.get_archives().row_count(), 2);

    window.invoke_primary();
    h.wait_batch("the job", |stage| matches!(stage, BatchStage::Done { .. }));
    assert_eq!(window.get_label().facts, "Extracted 2 of 2 archives");
    assert_eq!(h.read("trip/a.txt"), "alpha");
    assert_eq!(h.read("only.txt"), "x");
}

/// Two archives that say they unpack to far more than any disk has, after `Extract all`.
fn without_room() -> (Harness, ui::AppWindow) {
    let h = Harness::with_opener(claiming_opener(u64::MAX / 8));
    let first = h.file("trip.zip", trip());
    let second = h.file("one.zip", Zip::new().file("only.txt", "x").finish());
    let window = h.open(&[&first, &second]);
    h.wait_batch("both listings", |stage| {
        matches!(stage, BatchStage::Ready { files: 3, .. })
    });
    h.settle();
    window.invoke_primary();
    h.wait_batch("the question", asks_about_room);
    h.settle();
    assert_eq!(window.get_sheet(), ui::SheetKind::Notice);
    (h, window)
}

fn asks_about_room(stage: &BatchStage) -> bool {
    matches!(
        stage,
        BatchStage::Ready {
            question: Some(Preflight::LowSpace { .. }),
            ..
        }
    )
}

#[test]
fn several_archives_without_room_are_asked_about_before_any_is_written() {
    let (h, window) = without_room();
    assert!(!h.exists("trip") && !h.exists("only.txt"));

    window.invoke_sheet_dismissed();
    h.wait_batch("no question", |stage| !asks_about_room(stage));
    h.settle();
    assert_eq!(window.get_sheet(), ui::SheetKind::None);
    assert!(!h.exists("trip") && !h.exists("only.txt"));

    // It asks again, and `Try anyway` believes the reader.
    window.invoke_primary();
    h.wait_batch("the question", asks_about_room);
    window.invoke_sheet_other_clicked();
    h.wait_batch("the job", |stage| matches!(stage, BatchStage::Done { .. }));
    assert_eq!(h.read("trip/a.txt"), "alpha");
    assert_eq!(h.read("only.txt"), "x");
}

#[test]
fn another_folder_is_chosen_for_several_archives_without_room() {
    let (h, window) = without_room();
    let other = h.folder.path().join("other");
    fs::create_dir(&other).expect("made");
    *h.answers.folder.borrow_mut() = Some(other.clone());
    window.invoke_sheet_confirmed();
    h.wait_batch(
        "the other folder",
        |stage| matches!(stage, BatchStage::Ready { to: Some(to), question: None, .. } if to.path.parent.ends_with("other")),
    );
    assert!(!h.exists("trip") && !h.exists("other/trip"));
}

#[test]
fn another_folder_is_chosen_for_one_archive_without_room() {
    let h = Harness::with_opener(claiming_opener(u64::MAX / 8));
    let archive = h.file("trip.zip", trip());
    let window = h.open(&[&archive]);
    h.listed();
    h.settle();
    window.invoke_primary();
    h.wait("the question", |_| {
        window.get_sheet() == ui::SheetKind::Notice
    });
    h.settle();

    // The folder dialog is cancelled: the question is still there.
    window.invoke_sheet_confirmed();
    h.settle();
    assert_eq!(window.get_sheet(), ui::SheetKind::Notice);

    let other = h.folder.path().join("other");
    fs::create_dir(&other).expect("made");
    *h.answers.folder.borrow_mut() = Some(other);
    window.invoke_sheet_confirmed();
    h.wait_stage(
        "the other folder",
        |stage| matches!(stage, Stage::Browsing { to, .. } if to.path.parent.ends_with("other")),
    );
    h.settle();
    assert_eq!(window.get_sheet(), ui::SheetKind::None);
    // It waits for `Extract all`.
    assert!(!h.exists("trip") && !h.exists("other/trip"));
}

#[test]
fn a_locked_archive_does_not_hold_up_the_others() {
    let h = Harness::new();
    let first = h.file("locked.zip", locked());
    let second = h.file("trip.zip", trip());
    let window = h.open(&[&first, &second]);
    h.wait_batch("both listings", |stage| {
        matches!(stage, BatchStage::Ready { files: 3, .. })
    });

    window.invoke_primary();
    h.wait("the other archive", |_| h.exists("trip/b.txt"));
    assert_eq!(window.get_sheet(), ui::SheetKind::Password);

    window.invoke_archive_skipped();
    h.wait_batch("the job", |stage| matches!(stage, BatchStage::Done { .. }));
    assert_eq!(
        window.get_label().facts,
        "Extracted 1 of 2 archives. 1 has problems."
    );
}

#[test]
fn a_dropped_folder_is_refused_and_dropped_files_are_opened() {
    let h = Harness::new();
    let window = h.open(&[]);
    let archive = h.file("trip.zip", trip());
    fs::create_dir(h.folder.path().join("a folder")).expect("a folder");

    h.app
        .drop_files(0, vec![h.folder.path().join("a folder")], false);
    h.turn();
    assert_eq!(window.get_notice(), "Drop archive files, not folders");

    h.app.drop_files(0, vec![archive.clone()], true);
    h.turn();
    assert!(window.get_dropping());
    assert_eq!(window.get_drop_text(), "Open trip.zip");

    h.app.drop_files(0, vec![archive], false);
    h.listed();
    assert!(!window.get_dropping());
}

#[test]
fn a_fixed_folder_is_chosen_in_settings_and_remembered() {
    let h = Harness::new();
    let archive = h.file("trip.zip", trip());
    let elsewhere = h.folder.path().join("elsewhere");
    fs::create_dir(&elsewhere).expect("a folder");
    let window = h.open(&[&archive]);
    h.listed();

    window.invoke_open_settings();
    h.turn();
    *h.answers.folder.borrow_mut() = Some(elsewhere.clone());
    window.invoke_choose_fixed_folder();
    window.invoke_sheet_dismissed();
    h.wait("the new destination", |_| {
        window.get_label().dest_full.ends_with("trip")
            && window.get_label().dest_full.contains("elsewhere")
    });
    assert_eq!(
        Settings::load(Some(h.settings_folder())).fixed_folder,
        Some(elsewhere)
    );

    window.invoke_primary();
    h.finished();
    assert_eq!(h.read("elsewhere/trip/a.txt"), "alpha");
}

#[test]
fn rows_say_where_they_are_in_the_list() {
    let h = Harness::new();
    let archive = h.file("trip.zip", trip());
    let window = h.open(&[&archive]);
    h.listed();

    let rows: Vec<_> = window
        .get_rows()
        .iter()
        .map(|row| row.spoken.to_string())
        .collect();
    assert!(rows[1].starts_with("a.txt, 5 bytes"), "{rows:?}");
    let element = ElementHandle::find_by_accessible_label(&window, &rows[1])
        .next()
        .expect("the row is on screen");
    assert_eq!(element.accessible_item_index(), Some(1));
}

/// One stored file beside one that needs a password: a job writes the first and then waits.
fn half_locked() -> Vec<u8> {
    Zip::new()
        .dir("trip")
        .file("trip/a.txt", "alpha")
        .member(Member::new("trip/s.txt").data("secret").aes("pw", 3, 2))
        .finish()
}

fn asks_for_a_password(stage: &Stage) -> bool {
    matches!(stage, Stage::Running(running) if matches!(running.question, Some(JobQuestion::Password(_))))
}

/// Enough files that a job is still going when the second press arrives.
fn many() -> Vec<u8> {
    let mut zip = Zip::new();
    for number in 0..2_000 {
        zip = zip.file(format!("many/{number}.txt"), "x");
    }
    zip.finish()
}

// The keyboard is safe because focus moves to the list when a job starts.
#[test]
fn a_second_enter_straight_away_does_not_cancel() {
    let h = Harness::new();
    let archive = h.file("many.zip", many());
    let window = h.open(&[&archive]);
    h.listed();
    h.settle();

    press(&window, Key::Return);
    h.turn();
    press(&window, Key::Return);
    h.finished();
    assert!(h.exists("many/1999.txt"));
}

// A double click lands on the button both times, and it has become `Cancel`.
#[test]
fn a_second_click_straight_away_does_not_cancel() {
    let h = Harness::new();
    let archive = h.file("many.zip", many());
    let window = h.open(&[&archive]);
    h.listed();
    h.settle();

    window.invoke_primary();
    // Until the button says `Cancel`, without letting the 400ms pass.
    let start = Instant::now();
    while !matches!(
        h.app.state(0),
        Some(WindowState::Archive {
            stage: Stage::Running(_),
            ..
        })
    ) {
        assert!(start.elapsed() < Duration::from_secs(30), "never started");
        h.app.pump();
    }
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(100));
    window.invoke_primary();
    h.finished();
    assert!(h.exists("many/1999.txt"));
}

#[test]
fn several_items_get_a_folder_and_a_second_time_a_numbered_one() {
    let h = Harness::new();
    let archive = h.file("two.zip", Zip::new().file("a", "1").file("b", "2").finish());
    for folder in ["two", "two (1)"] {
        let window = h.open(&[&archive]);
        h.listed();
        h.wait("the folder's name", |_| {
            window.get_label().dest_leaf == folder
        });
        window.invoke_primary();
        h.finished();
        assert_eq!(window.get_sheet(), ui::SheetKind::None);
        assert_eq!(h.read(&format!("{folder}/b")), "2");
        assert!(h.app.close(0));
    }
}

#[test]
fn an_archive_in_the_temporary_folder_goes_to_downloads() {
    let downloads = tempfile::tempdir().expect("a temporary folder");
    let h = Harness::with(real_opener(), Some(downloads.path().to_owned()));
    let archive = h.file("trip.zip", trip());
    let window = h.open(&[&archive]);
    h.listed();

    window.invoke_primary();
    h.finished();
    assert!(downloads.path().join("trip/a.txt").is_file());
    assert!(!h.exists("trip"));
}

#[test]
fn a_folder_with_something_taken_out_of_it_shows_a_dash_and_extracts_the_rest() {
    let h = Harness::new();
    let archive = h.file(
        "pack.zip",
        Zip::new()
            .dir("trip")
            .file("trip/a.txt", "alpha")
            .file("trip/b.txt", "bravo")
            .file("notes.txt", "notes")
            .file("other.txt", "other")
            .finish(),
    );
    let window = h.open(&[&archive]);
    h.listed();
    let at = |name: &str| {
        stems(&window)
            .iter()
            .position(|stem| stem == name)
            .unwrap_or_else(|| panic!("no row {name} in {:?}", stems(&window))) as i32
    };
    window.invoke_row_expanded(at("trip"));
    h.wait("the folder to open", |_| window.get_rows().row_count() == 5);

    window.invoke_row_toggled(at("trip"));
    h.turn();
    window.invoke_row_toggled(at("a.txt"));
    h.turn();
    let folder = window.get_rows().row_data(at("trip") as usize);
    assert_eq!(folder.map(|row| row.tick), Some(1));
    window.invoke_row_toggled(at("notes.txt"));
    h.turn();
    assert_eq!(window.get_label().primary, "Extract 2 items");

    window.invoke_primary();
    h.finished();
    assert_eq!(h.read("pack/trip/b.txt"), "bravo");
    assert_eq!(h.read("pack/notes.txt"), "notes");
    assert!(!h.exists("pack/trip/a.txt") && !h.exists("pack/other.txt"));
}

#[test]
fn enter_on_a_clash_keeps_both() {
    let h = Harness::new();
    let archive = h.file("trip.zip", trip());
    h.file("trip/a.txt", "mine");
    let window = h.open(&[&archive]);
    h.listed();
    use_existing(&h, &window);
    window.invoke_primary();
    h.wait("the question", |_| {
        window.get_sheet() == ui::SheetKind::Conflict
    });
    h.settle();

    press(&window, Key::Return);
    h.finished();
    assert_eq!(h.read("trip/a.txt"), "mine");
    assert_eq!(h.read("trip/a (1).txt"), "alpha");
}

#[test]
fn deleting_what_a_cancelled_job_made_leaves_what_was_there() {
    let h = Harness::new();
    let archive = h.file("trip.zip", half_locked());
    h.file("trip/mine.txt", "mine");
    let window = h.open(&[&archive]);
    h.listed();
    use_existing(&h, &window);
    window.invoke_primary();
    h.wait_stage("the password question", asks_for_a_password);
    h.wait("the first file", |_| {
        fs::read_to_string(h.folder.path().join("trip/a.txt")).is_ok_and(|text| text == "alpha")
    });
    // A file still being closed when the job stops is taken away again, and then nothing was made.
    std::thread::sleep(Duration::from_millis(200));

    window.invoke_sheet_dismissed();
    h.wait_stage("the job to stop", |stage| {
        matches!(stage, Stage::Cancelled { created: true, .. })
    });
    assert_eq!(window.get_label().secondary, "Delete those files");
    h.settle();

    window.invoke_secondary();
    h.wait("the files to go", |_| !h.exists("trip/a.txt"));
    assert!(!h.exists("trip/s.txt"));
    assert_eq!(h.read("trip/mine.txt"), "mine");
}

#[test]
fn closing_during_a_job_asks_first() {
    let h = Harness::new();
    let archive = h.file("trip.zip", half_locked());
    let window = h.open(&[&archive]);
    h.listed();
    window.invoke_primary();
    h.wait_stage("the password question", asks_for_a_password);

    assert!(!h.app.close(0));
    h.turn();
    assert_eq!(window.get_sheet(), ui::SheetKind::Notice);
    assert_eq!(window.get_sheet_heading(), "Stop extracting?");

    window.invoke_sheet_other_clicked();
    let start = Instant::now();
    while !h.app.windows().is_empty() {
        assert!(start.elapsed() < Duration::from_secs(30), "still open");
        h.turn();
    }
    assert!(!h.exists("trip/s.txt"));
}

#[test]
fn blocked_entries_are_marked_and_never_written() {
    let h = Harness::new();
    let archive = h.file(
        "in/bad.zip",
        Zip::new()
            .file("../evil.txt", "x")
            .file("ok.txt", "y")
            .finish(),
    );
    let window = h.open(&[&archive]);
    h.listed();
    assert_eq!(window.get_label().primary, "Extract 1 file");
    let blocked: Vec<usize> = window
        .get_rows()
        .iter()
        .enumerate()
        .filter(|(_, row)| row.flag == ui::EntryFlag::Blocked)
        .map(|(at, _)| at)
        .collect();
    assert_eq!(blocked.len(), 1);

    window.invoke_row_pressed(blocked[0] as i32, false, false);
    h.turn();
    assert!(!window.get_ticks_on());

    window.invoke_primary();
    // The blocked entry is reported after the job, with its reason.
    h.wait_stage("the problem", |stage| matches!(stage, Stage::Problems(_)));
    assert_eq!(
        window.get_label().facts,
        "Extracted 1 of 2 files. 1 has a problem."
    );
    assert_eq!(h.read("in/ok.txt"), "y");
    assert!(!h.exists("evil.txt") && !h.exists("in/evil.txt"));
}

#[test]
fn a_slow_engine_never_holds_up_the_window() {
    let open = real_opener();
    let test = std::thread::current().id();
    let h = Harness::with_opener(std::sync::Arc::new(move |path, job| {
        assert_ne!(
            std::thread::current().id(),
            test,
            "the engine ran on the UI thread"
        );
        std::thread::sleep(Duration::from_secs(2));
        open(path, job)
    }));
    let archive = h.file("trip.zip", trip());

    let start = Instant::now();
    let window = h.open(&[&archive]);
    for _ in 0..5 {
        h.turn();
    }
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "{:?}",
        start.elapsed()
    );
    h.wait_stage("the slow opening to be said", |stage| {
        matches!(stage, Stage::Opening { slow: true, .. })
    });
    assert_eq!(window.get_label().facts, "Opening…");
    h.listed();
}

#[test]
fn the_password_is_in_no_file_of_the_app() {
    const SECRET: &str = "correct-horse-7";
    let h = Harness::new();
    let archive = h.file(
        "locked.zip",
        Zip::new()
            .member(Member::new("s.txt").data("secret").aes(SECRET, 3, 2))
            .finish(),
    );
    let window = h.open(&[&archive]);
    h.listed();
    window.invoke_primary();
    h.wait_stage("the password question", asks_for_a_password);
    type_text(&window, SECRET);
    press(&window, Key::Return);
    h.finished();
    // Closing saves the settings.
    assert!(h.app.close(0));

    let mut folders = vec![h.settings_folder().to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).expect("a folder") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let bytes = fs::read(path).expect("read");
            assert!(!String::from_utf8_lossy(&bytes).contains(SECRET));
        }
    }
}

#[test]
fn double_clicking_a_file_extracts_it_and_starts_nothing() {
    let h = Harness::new();
    let archive = h.file("trip.zip", trip());
    let window = h.open(&[&archive]);
    h.listed();
    h.settle();

    window.invoke_row_activated(2);
    h.finished();
    assert_eq!(h.read("b.txt"), "bravo");
    assert!(!h.exists("trip"));
    assert!(h.answers.revealed.borrow().is_empty());
}

#[test]
fn selecting_in_two_folders_and_through_a_search_extracts_exactly_those() {
    let h = Harness::new();
    let archive = h.file(
        "pack.zip",
        Zip::new()
            .file("one/a.txt", "a")
            .file("one/b.txt", "b")
            .file("two/c.txt", "c")
            .file("two/needle.txt", "n")
            .finish(),
    );
    let window = h.open(&[&archive]);
    h.listed();
    let at = |name: &str| {
        stems(&window)
            .iter()
            .position(|stem| stem == name)
            .unwrap_or_else(|| panic!("no row {name} in {:?}", stems(&window))) as i32
    };
    window.invoke_row_expanded(at("one"));
    h.wait("the folder to open", |_| window.get_rows().row_count() == 4);
    window.invoke_row_toggled(at("a.txt"));
    h.turn();

    window.set_query("needle".into());
    window.invoke_find("needle".into());
    h.wait("the search", |_| window.get_found_text() == "1 found");
    window.invoke_row_toggled(0);
    h.turn();
    assert_eq!(window.get_label().primary, "Extract 2 items");

    window.invoke_primary();
    h.finished();
    assert_eq!(h.read("pack/one/a.txt"), "a");
    assert_eq!(h.read("pack/two/needle.txt"), "n");
    assert!(!h.exists("pack/one/b.txt") && !h.exists("pack/two/c.txt"));
}

#[test]
fn skipping_a_clash_leaves_what_is_there_and_extracts_the_rest() {
    let h = Harness::new();
    let archive = h.file("trip.zip", trip());
    h.file("trip/a.txt", "mine");
    let window = h.open(&[&archive]);
    h.listed();
    use_existing(&h, &window);
    window.invoke_primary();
    h.wait("the question", |_| {
        window.get_sheet() == ui::SheetKind::Conflict
    });

    window.invoke_conflict_answered(2);
    h.finished();
    assert_eq!(h.read("trip/a.txt"), "mine");
    assert_eq!(h.read("trip/b.txt"), "bravo");
    assert_eq!(
        window.get_label().facts,
        "Extracted 1 file. 1 was already there."
    );
}

#[test]
fn locked_names_are_asked_for_and_can_be_asked_for_again() {
    let h = Harness::new();
    let aes = [Coding::Lzma2, Coding::Aes("pw")];
    let archive = h.file(
        "names.7z",
        SevenZ::new()
            .file(&aes, "s.txt", "secret")
            .header_coding(&[Coding::Lzma, Coding::Aes("pw")])
            .build(),
    );
    let window = h.open(&[&archive]);
    h.wait("the password sheet", |_| {
        window.get_sheet() == ui::SheetKind::Password
    });

    // Given up: the window says what is locked, and offers to ask again.
    window.invoke_sheet_dismissed();
    h.wait_stage("the locked state", |stage| {
        matches!(stage, Stage::Locked { .. })
    });
    assert_eq!(window.get_label().facts, "7z, locked");
    assert_eq!(window.get_label().primary, "Enter password…");
    h.settle();

    window.invoke_primary();
    h.wait("the password sheet again", |_| {
        window.get_sheet() == ui::SheetKind::Password
    });
    type_text(&window, "pw");
    press(&window, Key::Return);
    h.listed();
    assert_eq!(stems(&window), ["s.txt"]);
}

#[test]
fn a_drop_on_a_window_with_a_job_opens_another() {
    let h = Harness::new();
    let archive = h.file("trip.zip", half_locked());
    let other = h.file("other.zip", trip());
    let window = h.open(&[&archive]);
    h.listed();
    window.invoke_primary();
    h.wait_stage("the password question", asks_for_a_password);

    h.app.drop_files(0, vec![other], false);
    h.turn();
    assert_eq!(h.app.windows().len(), 2);
    h.wait_at(1, "the second list", |state| {
        matches!(
            state,
            WindowState::Archive {
                stage: Stage::Browsing { .. },
                ..
            }
        )
    });
    window.invoke_sheet_dismissed();
}

// `Enter` works from the first frame, which is before the app knows where the files should go.
#[test]
fn extracting_before_anything_has_come_back_still_goes_to_the_right_folder() {
    let downloads = tempfile::tempdir().expect("a temporary folder");
    let h = Harness::with(real_opener(), Some(downloads.path().to_owned()));
    let archive = h.file("trip.zip", trip());
    let window = h.open(&[&archive]);

    window.invoke_primary();
    h.finished();
    assert!(downloads.path().join("trip/a.txt").is_file());
    assert!(!h.exists("trip"));
}

#[test]
fn several_archives_extracted_at_once_go_to_the_right_folder_too() {
    let downloads = tempfile::tempdir().expect("a temporary folder");
    let h = Harness::with(real_opener(), Some(downloads.path().to_owned()));
    let first = h.file("trip.zip", trip());
    let second = h.file("one.zip", Zip::new().file("only.txt", "x").finish());
    let window = h.open(&[&first, &second]);

    window.invoke_primary();
    h.wait_batch("the job", |stage| matches!(stage, BatchStage::Done { .. }));
    assert!(downloads.path().join("trip/a.txt").is_file());
    assert!(downloads.path().join("only.txt").is_file());
    assert!(!h.exists("trip") && !h.exists("only.txt"));
}

/// `Extract` once the default folder is known, and while the archive is still being opened.
fn extract_during_the_opening(name: &str, bytes: Vec<u8>) {
    let open = real_opener();
    let h = Harness::with_opener(std::sync::Arc::new(move |path, job| {
        std::thread::sleep(Duration::from_millis(500));
        open(path, job)
    }));
    let archive = h.file(name, bytes);
    let window = h.open(&[&archive]);
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(100) {
        h.turn();
    }

    window.invoke_primary();
    h.finished();
    assert_eq!(h.read("trip/a.txt"), "alpha");
}

// The opening and the listing share a way of being stopped, which `Extract` is to use on the listing only.
#[test]
fn extracting_while_a_zip_is_being_opened_does_not_stop_the_opening() {
    extract_during_the_opening("trip.zip", trip());
}

#[test]
fn extracting_while_a_tar_gz_is_being_opened_does_not_stop_the_opening() {
    let tar = Tar::new().dir("trip").file("trip/a.txt", "alpha");
    extract_during_the_opening("trip.tar.gz", tar.gz());
}

#[test]
fn a_sheet_that_needs_more_room_makes_the_window_grow() {
    let h = Harness::new();
    let archive = h.file("trip.zip", trip());
    let window = h.open(&[&archive]);
    h.listed();
    window
        .window()
        .set_size(slint::LogicalSize::new(400.0, 300.0));
    h.settle();

    window.invoke_open_settings();
    h.settle();
    let size = window
        .window()
        .size()
        .to_logical(window.window().scale_factor());
    assert!(size.height > 400.0 && size.width == 400.0, "{size:?}");
}

#[test]
fn the_modified_column_goes_where_long_dates_would_crowd_the_names() {
    let h = Harness::new();
    let archive = h.file("trip.zip", trip());
    let window = h.open(&[&archive]);
    h.listed();
    let shown = |width: f32| {
        window
            .window()
            .set_size(slint::LogicalSize::new(width, 540.0));
        h.settle();
        found(&window, "Sort by Modified")
    };
    window.global::<ui::Dates>().set_widest(130.0);
    assert!(shown(561.0));
    assert!(!shown(559.0));
    // `Wednesday, September 30, 2026 11:13 AM` and the like.
    window.global::<ui::Dates>().set_widest(260.0);
    assert!(!shown(561.0));
    assert!(shown(720.0));
}

/// Long enough for a thread to have sent what it was going to, without reading it.
fn let_it_send() {
    std::thread::sleep(Duration::from_millis(500));
}

/// Past the 400ms in which the main button does not listen, without reading what the threads sent.
fn past_the_guard() {
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(500));
}

#[test]
fn a_question_that_arrives_after_cancel_is_dropped() {
    let gate = Arc::new(Gate::default());
    let h = Harness::with_opener(gated_opener(&gate, None));
    let archive = h.file("s.zip", locked());
    let window = h.open(&[&archive]);
    h.listed();

    window.invoke_primary();
    h.wait_stage("the job", |stage| matches!(stage, Stage::Running(_)));
    past_the_guard();
    gate.open();
    let_it_send();
    // The password question is waiting to be read, and `Cancel` gets there first.
    window.invoke_primary();
    h.wait("the job to stop", |state| !state.running());
    assert_eq!(window.get_sheet(), ui::SheetKind::None);
    assert!(!h.exists("s.txt"));
}

#[test]
fn a_question_that_arrives_after_cancel_is_dropped_in_a_batch() {
    let gate = Arc::new(Gate::default());
    let h = Harness::with_opener(gated_opener(&gate, None));
    let first = h.file("s.zip", locked());
    let second = h.file("trip.zip", trip());
    let window = h.open(&[&first, &second]);
    h.wait_batch("the rows", |stage| {
        matches!(stage, BatchStage::Ready { .. })
    });
    h.settle();

    window.invoke_primary();
    h.wait_batch("the job", |stage| {
        matches!(stage, BatchStage::Running { .. })
    });
    past_the_guard();
    gate.open();
    let_it_send();
    window.invoke_primary();
    h.wait("the job to stop", |state| !state.running());
    assert_eq!(window.get_sheet(), ui::SheetKind::None);
}

/// A job that wrote everything and then says it hit a limit, waiting at its sheet.
fn at_a_limit() -> (Harness, ui::AppWindow) {
    let gate = Arc::new(Gate::default());
    gate.open();
    let h = Harness::with_opener(gated_opener(&gate, Some(Limit::Entries { max: 1 })));
    let archive = h.file("trip.zip", trip());
    let window = h.open(&[&archive]);
    h.listed();
    window.invoke_primary();
    h.wait_stage("the limit", |stage| matches!(stage, Stage::Limit { .. }));
    h.settle();
    assert!(h.exists("trip/a.txt"));
    (h, window)
}

#[test]
fn extract_waits_for_the_first_try_to_be_deleted() {
    let (h, window) = at_a_limit();
    // `Continue anyway`, and `Extract all` before the deletion has answered.
    window.invoke_sheet_other_clicked();
    window.invoke_extract_all();
    window.invoke_primary();
    h.finished();
    let_it_send();
    h.settle();
    assert_eq!(h.read("trip/a.txt"), "alpha");
    assert!(!h.exists("trip (1)"), "it was extracted twice");
}

#[test]
fn a_closed_window_finishes_deleting() {
    let (h, window) = at_a_limit();
    // `Delete the files`, and the window is closed at once.
    window.invoke_sheet_confirmed();
    assert!(h.app.close(0));
    assert!(h.app.windows().is_empty());
    assert_eq!(h.app.leaving(), 1, "the program may not end yet");

    let start = Instant::now();
    while h.app.leaving() > 0 {
        h.turn();
        assert!(start.elapsed() < Duration::from_secs(30));
    }
    assert!(!h.exists("trip"));
}

#[test]
fn a_closed_window_waits_for_a_job_it_cancelled() {
    let downloads = tempfile::tempdir().expect("a temporary folder");
    let h = Harness::with(real_opener(), Some(downloads.path().to_owned()));
    let archive = h.file("trip.zip", trip());
    let window = h.open(&[&archive]);
    h.listed();
    // Until a worker has said where files go by default, a press is only remembered, and nothing is under way. That it
    // has shows here: the archive is in a temporary folder, so the files go to Downloads.
    let name = downloads
        .path()
        .file_name()
        .expect("a name")
        .to_string_lossy();
    h.wait("the default folder", |_| {
        window.get_label().dest_full.contains(&*name)
    });
    h.settle();

    // Asked of the engine, which has not answered when the window closes.
    window.invoke_primary();
    assert!(h.app.close(0));
    assert_eq!(h.app.leaving(), 1, "the program may not end yet");
    let start = Instant::now();
    while h.app.leaving() > 0 {
        h.turn();
        assert!(start.elapsed() < Duration::from_secs(30));
    }
}

#[test]
fn a_job_begun_before_the_list_ended_says_where_it_is_really_going() {
    let listing = Arc::new(Gate::default());
    let extracting = Arc::new(Gate::default());
    let h = Harness::with_opener(slow_list_opener(&listing, &extracting));
    let archive = h.file(
        "taxes-2025.zip",
        Zip::new().dir("taxes").file("taxes/a.txt", "a").finish(),
    );
    let window = h.open(&[&archive]);
    h.wait("the button", |_| window.get_label().primary_enabled);
    h.settle();
    window.invoke_primary();
    h.settle();
    assert_eq!(window.get_label().dest_leaf, "taxes-2025", "a guess so far");

    listing.open();
    h.wait("the folder", |_| window.get_label().dest_leaf == "taxes");
    assert!(!h.exists("taxes"), "nothing has been written yet");
    extracting.open();
    h.finished();
    assert_eq!(h.read("taxes/a.txt"), "a");
}

#[test]
fn the_edit_menu_reaches_the_field_that_has_the_keyboard() {
    let h = Harness::new();
    let archive = h.file("trip.zip", trip());
    let window = h.open(&[&archive]);
    h.listed();
    shortcut(&window, false, "f");
    h.turn();
    type_text(&window, "b.txt");
    h.wait("the search", |_| stems(&window) == ["b.txt"]);
    shortcut(&window, false, "a");
    window.invoke_edit_text(ui::EditCommand::Cut);
    h.wait("the field to be empty", |_| stems(&window).len() == 3);
}

/// Presses row `row` of the list and moves away, which is what a drag begins with.
fn drag(window: &ui::AppWindow, row: i32) {
    window.invoke_row_pressed(row, false, false);
    window.invoke_row_dragged(row);
}

#[test]
fn dragged_rows_are_extracted_to_a_folder_of_their_own_and_carried_from_there() {
    let h = Harness::new();
    let archive = h.file("trip.zip", trip());
    let window = h.open(&[&archive]);
    h.listed();

    // `b.txt`, while the button stays down.
    drag(&window, 2);
    h.wait("the drag", |_| !h.answers.dragged.borrow().is_empty());
    let files = h.answers.dragged.borrow()[0].clone();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].file_name().unwrap(), "b.txt");
    assert_eq!(fs::read_to_string(&files[0]).unwrap(), "bravo");
    assert!(!h.exists("b.txt") && !h.exists("trip"), "only staged");
    window.invoke_row_released(2, true);
    h.settle();

    // Again, without staging anything again. The copy was taken, so the folder stays when the window goes.
    drag(&window, 2);
    h.wait("the second drag", |_| h.answers.dragged.borrow().len() == 2);
    assert_eq!(h.answers.dragged.borrow()[1], files);
    window.invoke_row_released(2, true);
    h.settle();
    assert!(h.app.close(0));
    h.settle();
    assert!(files[0].exists());
}

#[test]
fn one_drag_after_another_starts_although_no_release_is_heard() {
    let h = Harness::new();
    let archive = h.file("trip.zip", trip());
    let window = h.open(&[&archive]);
    h.listed();
    let spoken = window.get_rows().row_data(2).unwrap().spoken;
    let row = ElementHandle::find_by_accessible_label(&window, &spoken)
        .next()
        .expect("the row is on screen");
    let (at, size) = (row.absolute_position(), row.size());
    let place = |along: f32| {
        slint::LogicalPosition::new(at.x + size.width * along, at.y + size.height / 2.0)
    };
    // The first is staged and starts later. The others start with the move.
    for count in 1..=3 {
        let button = PointerEventButton::Left;
        for event in [
            WindowEvent::PointerMoved {
                position: place(0.3),
            },
            WindowEvent::PointerPressed {
                position: place(0.3),
                button,
            },
            WindowEvent::PointerMoved {
                position: place(0.6),
            },
        ] {
            window.window().dispatch_event(event);
        }
        h.wait("the drag", |_| h.answers.dragged.borrow().len() == count);
        h.settle();
    }
}

#[test]
fn a_staging_folder_that_nothing_took_from_goes_with_the_window() {
    let h = Harness::new();
    let archive = h.file("trip.zip", trip());
    let window = h.open(&[&archive]);
    h.listed();
    h.answers.drag_end.set(Some(DragEnd::Cancelled));
    drag(&window, 0);
    h.wait("the drag", |_| !h.answers.dragged.borrow().is_empty());
    let folder = h.answers.dragged.borrow()[0][0].clone();
    assert!(folder.join("a.txt").is_file());
    window.invoke_row_released(0, true);
    h.settle();
    assert!(h.app.close(0));
    h.wait_until_gone();
    assert!(!folder.exists());
}

#[test]
fn a_drag_let_go_too_soon_says_that_it_is_ready() {
    let gate = Arc::new(Gate::default());
    let h = Harness::with_opener(gated_opener(&gate, None));
    let archive = h.file("trip.zip", trip());
    let window = h.open(&[&archive]);
    h.listed();

    drag(&window, 0);
    h.settle();
    assert_eq!(window.get_label().facts, "Getting 1 item ready to drag…");
    window.invoke_row_released(0, true);
    gate.open();
    h.wait("the offer", |_| {
        window.get_label().facts == "Ready. Drag again, or press Extract."
    });
    assert!(h.answers.dragged.borrow().is_empty());

    drag(&window, 0);
    h.wait("the drag", |_| !h.answers.dragged.borrow().is_empty());
}

#[test]
fn extract_pressed_during_staging_extracts() {
    let gate = Arc::new(Gate::default());
    let h = Harness::with_opener(gated_opener(&gate, None));
    let archive = h.file("trip.zip", trip());
    let window = h.open(&[&archive]);
    h.listed();

    drag(&window, 0);
    window.invoke_row_released(0, true);
    h.settle();
    window.invoke_primary();
    gate.open();
    h.finished();
    assert_eq!(h.read("trip/a.txt"), "alpha");
    assert!(h.answers.dragged.borrow().is_empty());
}

#[test]
fn a_locked_file_is_asked_for_and_then_waits_to_be_dragged_again() {
    let h = Harness::new();
    let archive = h.file("locked.zip", locked());
    let window = h.open(&[&archive]);
    h.listed();

    drag(&window, 0);
    h.wait("the password question", |_| {
        window.get_sheet() == ui::SheetKind::Password
    });
    window.invoke_row_released(0, true);
    h.settle();
    type_text(&window, "pw");
    press(&window, Key::Return);
    h.wait("the offer", |_| {
        window.get_label().facts == "Ready. Drag again, or press Extract."
    });
    assert!(!h.exists("s.txt"));
    drag(&window, 0);
    h.wait("the drag", |_| !h.answers.dragged.borrow().is_empty());
}

#[test]
fn a_press_on_one_of_several_selected_rows_drags_them_all() {
    let h = Harness::new();
    let archive = h.file("trip.zip", trip());
    let window = h.open(&[&archive]);
    h.listed();
    window.invoke_row_pressed(1, false, false);
    window.invoke_row_pressed(2, true, false);
    h.turn();
    assert_eq!(window.get_label().primary, "Extract 2 items");

    drag(&window, 1);
    h.wait("the drag", |_| !h.answers.dragged.borrow().is_empty());
    assert_eq!(h.answers.dragged.borrow()[0].len(), 2);
    window.invoke_row_released(1, true);
    h.settle();

    // Without a drag, letting go selects the one row.
    window.invoke_row_pressed(1, false, false);
    window.invoke_row_released(1, false);
    h.turn();
    assert_eq!(window.get_label().primary, "Extract 1 file");
}

#[test]
fn closing_while_a_drag_asks_for_a_password_leaves_nothing_behind() {
    let h = Harness::new();
    let archive = h.file("locked.zip", locked());
    let window = h.open(&[&archive]);
    h.listed();
    drag(&window, 0);
    h.wait("the password question", |_| {
        window.get_sheet() == ui::SheetKind::Password
    });
    assert!(h.app.close(0));
    h.wait_until_gone();
    assert_eq!(h.app.leaving(), 0);
}

fn marks(window: &ui::AppWindow) -> Vec<String> {
    ElementQuery::from_root(window)
        .match_predicate(|element| element.accessible_id().is_some_and(|id| !id.is_empty()))
        .find_all()
        .iter()
        .filter_map(|element| element.accessible_id())
        .map(|id| id.to_string())
        .collect()
}

// What `spoken.rs` makes roles of.
#[test]
fn a_sheet_and_what_it_covers_are_marked_for_screen_readers() {
    let h = Harness::new();
    let archive = h.file("trip.zip", trip());
    let window = h.open(&[&archive]);
    h.listed();
    h.settle();
    let before = marks(&window);
    for mark in ["heading 1", "tree", "tree-item 1", "tree-item 2", "plain"] {
        assert!(before.iter().any(|m| m == mark), "{mark}: {before:?}");
    }
    assert!(!before.iter().any(|m| m == "behind" || m == "dialog"));

    window.invoke_open_settings();
    h.settle();
    let during = marks(&window);
    for mark in ["dialog", "heading 2", "behind"] {
        assert!(during.iter().any(|m| m == mark), "{mark}: {during:?}");
    }
    assert!(!during.iter().any(|m| m == "plain"), "{during:?}");
}

#[test]
fn a_contrast_theme_comes_and_goes_while_windows_are_open() {
    let h = Harness::new();
    let first = h.file("trip.zip", trip());
    let window = h.open(&[&first]);
    h.listed();
    let colours = |window: &ui::AppWindow| {
        let theme = window.global::<ui::Theme>();
        let pairs = [
            (theme.get_ink(), theme.get_surface()),
            (theme.get_on_mat(), theme.get_mat()),
            (theme.get_on_signal(), theme.get_signal()),
        ];
        pairs.map(|(text, under)| (text.as_argb_encoded(), under.as_argb_encoded()))
    };
    let usual = colours(&window);

    let contrast = Contrast {
        window: 0x00_0000,
        text: 0xff_ffff,
        selected: 0x8e_e3f0,
        on_selected: 0x26_3b50,
        disabled: 0xa6_a6a6,
        link: 0x75_e9fc,
    };
    h.app.restyle(Look {
        contrast: Some(contrast),
        ..Look::default()
    });
    let themed = [
        (0xffff_ffff, 0xff00_0000),
        (0xffff_ffff, 0xff00_0000),
        (0xff26_3b50, 0xff8e_e3f0),
    ];
    assert_eq!(colours(&window), themed);
    // A window made now has them from the start.
    h.app.open(vec![first]);
    assert_eq!(colours(&h.window(1)), themed);

    h.app.restyle(Look::default());
    assert_eq!(colours(&window), usual);
    assert_eq!(colours(&h.window(1)), usual);
}
