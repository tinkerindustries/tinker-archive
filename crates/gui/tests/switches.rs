//! The file manager's part of Settings (check 31), over a stand-in for the system. Nothing here reaches the registry
//! or the real folders: `integrate::system` is never called.

mod common;

use std::cell::RefCell;
use std::io;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use common::{Harness, press};
use i_slint_backend_testing::ElementHandle;
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, LogicalSize};
use tinker_archive_gui::integrate::{FileManager, Integration, Note, Status, Switch};
use tinker_archive_gui::ui;

#[derive(Default)]
struct System {
    status: Status,
    /// What a change answers, once.
    fails: Option<&'static str>,
    changes: Vec<(Switch, bool)>,
    default_apps: u32,
}

/// The system's entries, kept in memory.
#[derive(Default)]
struct Entries(Mutex<System>);

impl Entries {
    fn with(status: Status) -> Arc<Self> {
        Arc::new(Self(Mutex::new(System {
            status,
            ..System::default()
        })))
    }

    fn system(&self) -> std::sync::MutexGuard<'_, System> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn changes(&self) -> Vec<(Switch, bool)> {
        self.system().changes.clone()
    }
}

impl Integration for Entries {
    fn has(&self, _: Switch) -> bool {
        true
    }

    fn status(&self) -> Status {
        self.system().status.clone()
    }

    fn set(&self, switch: Switch, on: bool) -> io::Result<()> {
        let mut system = self.system();
        system.changes.push((switch, on));
        if let Some(why) = system.fails.take() {
            return Err(io::Error::other(why));
        }
        let status = &mut system.status;
        let there = match switch {
            Switch::Open => &mut status.open,
            Switch::Here => &mut status.here,
            Switch::Folder => &mut status.folder,
            Switch::Path => unreachable!("Settings has no box for PATH"),
        };
        *there = Some(on);
        if status.explorer {
            let command = status.here == Some(true) || status.folder == Some(true);
            status.note = if command {
                Note::Windows11
            } else {
                Note::Nothing
            };
        }
        Ok(())
    }

    fn refresh(&self) -> io::Result<()> {
        Ok(())
    }

    fn stale(&self) -> bool {
        false
    }

    fn open_default_apps(&self) {
        self.system().default_apps += 1;
    }
}

fn explorer() -> Status {
    Status {
        open: Some(false),
        here: Some(false),
        folder: Some(false),
        default_apps: true,
        explorer: true,
        note: Note::Nothing,
    }
}

fn settings(h: &Harness, entries: Option<&Arc<Entries>>) -> ui::AppWindow {
    if let Some(entries) = entries {
        h.app.offer_switches(entries.clone());
    }
    let window = h.open(&[]);
    // Tall enough that nothing of the sheet has to scroll: what is out of sight is not found.
    window.window().set_size(LogicalSize::new(720.0, 800.0));
    window.invoke_open_settings();
    h.settle();
    assert_eq!(window.get_sheet(), ui::SheetKind::Settings);
    window
}

fn element(window: &ui::AppWindow, label: &str) -> Option<ElementHandle> {
    ElementHandle::find_by_accessible_label(window, label).next()
}

fn click(window: &ui::AppWindow, label: &str) {
    element(window, label)
        .unwrap_or_else(|| panic!("no {label}"))
        .invoke_accessible_default_action();
}

fn ticked(window: &ui::AppWindow, label: &str) -> bool {
    element(window, label)
        .and_then(|e| e.accessible_checked())
        .unwrap_or_else(|| panic!("no box {label}"))
}

const OPEN: &str = "Offer this app for opening archives";
const HERE: &str = "“Extract here” in the right-click menu";
const FOLDER: &str = "“Extract to folder” in the right-click menu";

#[test]
fn there_is_no_section_where_there_is_nothing_to_switch() {
    let h = Harness::new();
    let window = settings(&h, None);
    assert_eq!(window.get_shell_heading(), "");
    assert!(element(&window, OPEN).is_none());
    assert!(element(&window, HERE).is_none());
}

#[test]
fn each_box_applies_at_once_and_says_what_it_should() {
    let h = Harness::new();
    let entries = Entries::with(explorer());
    let window = settings(&h, Some(&entries));
    assert_eq!(window.get_shell_heading(), "In Explorer");
    for label in [OPEN, HERE, FOLDER] {
        assert!(!ticked(&window, label), "{label}");
    }
    assert!(element(&window, "Default apps…").is_none());
    assert_eq!(window.get_shell_note(), "");

    click(&window, OPEN);
    h.wait("the change", |_| entries.changes().len() == 1);
    h.settle();
    assert_eq!(entries.changes(), [(Switch::Open, true)]);
    assert!(ticked(&window, OPEN));
    click(&window, "Default apps…");
    assert_eq!(entries.system().default_apps, 1);

    click(&window, HERE);
    click(&window, FOLDER);
    h.wait("the note", |_| {
        window.get_shell_note() == "Windows 11 shows these under Show more options."
    });
    click(&window, HERE);
    h.wait("the change", |_| entries.changes().len() == 4);
    h.settle();
    assert_eq!(
        entries.changes()[1..],
        [
            (Switch::Here, true),
            (Switch::Folder, true),
            (Switch::Here, false)
        ]
    );
    assert!(!ticked(&window, HERE) && ticked(&window, FOLDER));
}

/// A press and a release of the pointer, `along` from the left of the row of that name and half way down it. A negative
/// `along` is from its right.
fn point(window: &ui::AppWindow, label: &str, along: f32) {
    let row = element(window, label).unwrap_or_else(|| panic!("no {label}"));
    let (at, size) = (row.absolute_position(), row.size());
    let along = if along < 0.0 {
        size.width + along
    } else {
        along
    };
    let position = LogicalPosition::new(at.x + along, at.y + size.height / 2.0);
    let button = PointerEventButton::Left;
    for event in [
        WindowEvent::PointerMoved { position },
        WindowEvent::PointerPressed { position, button },
        WindowEvent::PointerReleased { position, button },
    ] {
        window.window().dispatch_event(event);
    }
}

/// A row is a box or a button, 16 wide, then 9 of space, then its words.
#[test]
fn the_words_beside_a_box_or_a_button_work_as_it_does() {
    let h = Harness::new();
    let entries = Entries::with(explorer());
    let window = settings(&h, Some(&entries));
    let changed = |count: usize| {
        h.wait("the change", |_| entries.changes().len() >= count);
        h.settle();
        assert_eq!(entries.changes().len(), count);
    };

    // The words, the box itself, and the space between them: once each.
    for (done, along) in [60.0, 8.0, 20.0].into_iter().enumerate() {
        point(&window, HERE, along);
        changed(done + 1);
        assert_eq!(ticked(&window, HERE), done % 2 == 0, "at {along}");
    }
    // Far to the right of the words there is nothing.
    point(&window, HERE, -4.0);
    h.settle();
    assert_eq!(entries.changes().len(), 3);
    assert!(ticked(&window, HERE));

    const ASK: &str = "Ask me each time";
    point(&window, ASK, -4.0);
    h.settle();
    assert!(!ticked(&window, ASK), "far to the right");
    point(&window, ASK, 60.0);
    h.settle();
    assert!(ticked(&window, ASK), "on the words");

    // In a window this small the sheet scrolls, and a press is held back to see whether it starts a scroll.
    window.window().set_size(LogicalSize::new(400.0, 300.0));
    h.turn();
    const BESIDE: &str = "The folder the archive is in";
    assert!(!ticked(&window, BESIDE));
    point(&window, BESIDE, 60.0);
    h.wait("the words in a scrolled sheet", |_| ticked(&window, BESIDE));
}

#[test]
fn a_box_is_ticked_with_the_keyboard() {
    let h = Harness::new();
    let entries = Entries::with(explorer());
    let window = settings(&h, Some(&entries));
    // From the first radio button: two more, `Choose…`, two for the end of a job, then the three boxes.
    for _ in 0..6 {
        press(&window, Key::Tab);
    }
    press(&window, Key::Space);
    h.wait("the change", |_| !entries.changes().is_empty());
    assert_eq!(entries.changes(), [(Switch::Open, true)]);
}

#[test]
fn a_box_that_cannot_be_changed_goes_back_and_says_why() {
    let h = Harness::new();
    let entries = Entries::with(explorer());
    let window = settings(&h, Some(&entries));
    entries.system().fails = Some("access is denied (os error 5)");
    click(&window, HERE);
    h.wait("the failure", |_| window.get_shell_note() != "");
    assert_eq!(
        window.get_shell_note(),
        "That couldn’t be changed. Access is denied."
    );
    assert!(!ticked(&window, HERE));

    // Opened again, the sheet starts afresh.
    window.invoke_sheet_dismissed();
    h.turn();
    window.invoke_open_settings();
    h.turn();
    assert_eq!(window.get_shell_note(), "");
}

#[test]
fn the_boxes_are_read_from_the_system_each_time_the_sheet_opens() {
    let h = Harness::new();
    let entries = Entries::with(explorer());
    let window = settings(&h, Some(&entries));
    window.invoke_sheet_dismissed();
    h.turn();
    // As the installer or another copy may have done meanwhile.
    entries.system().status.folder = Some(true);
    window.invoke_open_settings();
    h.turn();
    assert!(ticked(&window, FOLDER));
    assert!(entries.changes().is_empty());
}

#[test]
fn a_linux_desktop_shows_the_rows_it_has() {
    let h = Harness::new();
    let entries = Entries::with(Status {
        open: None,
        here: Some(true),
        folder: Some(false),
        note: Note::Added(vec![
            FileManager::Files,
            FileManager::Dolphin,
            FileManager::Thunar,
        ]),
        ..Status::default()
    });
    let window = settings(&h, Some(&entries));
    assert_eq!(window.get_shell_heading(), "In the file manager");
    assert!(element(&window, OPEN).is_none());
    assert!(ticked(&window, HERE));
    assert_eq!(
        window.get_shell_note(),
        "Added to Files, Dolphin and Thunar. In Files they are under Scripts. Thunar shows them after it restarts."
    );
}

#[test]
fn with_no_file_manager_and_a_package_there_is_no_section() {
    let h = Harness::new();
    let entries = Entries::with(Status::default());
    let window = settings(&h, Some(&entries));
    assert_eq!(window.get_shell_heading(), "");
}

/// The note under the boxes comes and goes, and each time the sheet says once what height it needs with what it then
/// holds. It once went on saying it for ever, so that the window could not be made shorter; and then said the height it
/// had needed before.
#[test]
fn a_note_that_comes_or_goes_asks_for_the_new_height_once() {
    let h = Harness::new();
    let entries = Entries::with(explorer());
    let window = settings(&h, Some(&entries));
    let said = Rc::new(RefCell::new(Vec::new()));
    let heard = said.clone();
    // In place of what makes the window taller.
    window.on_sheet_wants(move |height| heard.borrow_mut().push(height));
    // What the sheet needs as it stands: it says so when it opens.
    let needs = || {
        window.invoke_sheet_dismissed();
        h.settle();
        said.borrow_mut().clear();
        window.invoke_open_settings();
        h.settle();
        let heights = said.borrow().clone();
        assert_eq!(heights.len(), 1, "as it opens");
        heights[0]
    };
    let without = needs();

    let shown = "Windows 11 shows these under Show more options.";
    let mut heights = Vec::new();
    for (note, what) in [(shown, "the note"), ("", "the note to go")] {
        said.borrow_mut().clear();
        click(&window, HERE);
        // As between two frames of a real window: the app's own messages are taken, and Slint's timers and change
        // handlers run, but nothing that is under an `if` gets built before the timer has fired.
        let started = Instant::now();
        while window.get_shell_note() != note {
            h.app.pump();
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "waited for {what}"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        slint::platform::update_timers_and_animations();
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(2));
        h.settle();
        h.settle();
        let asked = said.borrow().clone();
        assert_eq!(asked.len(), 1, "waiting for {what}: {asked:?}");
        heights.push((asked[0], needs()));
    }
    let [(said_with, with), (said_after, after)] = heights[..] else {
        unreachable!("two turns of the loop");
    };
    assert_eq!(said_with, with, "with the note, against {without} without");
    assert_eq!(said_after, after, "without the note, against {with} with");
    assert!(
        with > without && after == without,
        "{without} {with} {after}"
    );
}

/// The window grows to fit the sheet. One the user has made smaller scrolls, and follows the keyboard.
#[test]
fn the_smallest_window_can_still_reach_every_box() {
    let h = Harness::new();
    let entries = Entries::with(explorer());
    let window = settings(&h, Some(&entries));
    window.window().set_size(LogicalSize::new(400.0, 300.0));
    h.turn();
    // What is out of sight is not found.
    assert!(element(&window, FOLDER).is_none());
    // From the first radio button to the first box, past `Default apps…` once that is there, and on to the last.
    for (done, (label, tabs)) in [(OPEN, 6), (HERE, 2), (FOLDER, 1)].into_iter().enumerate() {
        for _ in 0..tabs {
            press(&window, Key::Tab);
        }
        h.settle();
        assert!(element(&window, label).is_some(), "{label} is out of sight");
        press(&window, Key::Space);
        // The box shows its tick at once; the change is made on a thread of its own.
        h.wait("the change", |_| {
            entries.changes().len() > done && ticked(&window, label)
        });
    }
    assert_eq!(
        entries.changes(),
        [
            (Switch::Open, true),
            (Switch::Here, true),
            (Switch::Folder, true)
        ]
    );
    assert!(element(&window, "Close").is_some());
}

/// The button behind the sheet cannot be reached, and has the keyboard again once the sheet has gone.
#[test]
fn a_sheet_over_the_empty_window_keeps_the_keyboard_to_itself() {
    let h = Harness::new();
    let window = settings(&h, None);
    // More than the sheet has to tab through, so that the focus goes all the way round.
    for _ in 0..12 {
        press(&window, Key::Tab);
    }
    let open = element(&window, "Open an archive…").expect("the button behind");
    assert_eq!(open.accessible_enabled(), Some(false));
    press(&window, Key::Escape);
    h.settle();
    assert_eq!(window.get_sheet(), ui::SheetKind::None);
    let open = element(&window, "Open an archive…").expect("the button");
    assert_eq!(open.accessible_enabled(), Some(true));

    window.invoke_open_about();
    h.settle();
    assert!(element(&window, "Close").is_some(), "About is not drawn");
}
