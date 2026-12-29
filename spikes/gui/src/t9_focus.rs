//! Test 9: Tab order and `inert`, section 14, on the design's own components. No screen.
//!
//!     gui-spike focus
//!
//! It also checks two things the list relies on: rows inserted above do not move what is on
//! screen, and pressing and moving on a row does not scroll.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gui_spike::tree::{RowsModel, Tree};
use gui_spike::{AppWindow, FramesWindow, ProbeWindow, SheetKind, View, report};
use i_slint_backend_testing::{ElementHandle, mock_elapsed_time};
use i_slint_core::accessibility::AccessibleStringProperty;
use i_slint_core::item_tree::ParentItemTraversalMode;
use i_slint_core::items::AccessibleRole;
use i_slint_core::window::WindowInner;
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, SharedString};

use crate::scenes;

/// The nearest accessible element around whatever has focus, and whether it is in a sheet.
fn focused(window: &slint::Window) -> (String, bool) {
    let Some(mut item) = WindowInner::from_pub(window)
        .focus_item
        .borrow()
        .clone()
        .upgrade()
    else {
        return ("nothing".into(), false);
    };
    let mut name = None;
    loop {
        let role = item.accessible_role();
        if role != AccessibleRole::None {
            let label = item
                .accessible_string_property(AccessibleStringProperty::Label)
                .unwrap_or_default();
            if role == AccessibleRole::Region {
                return (
                    name.unwrap_or_else(|| format!("sheet area \"{label}\"")),
                    true,
                );
            }
            name.get_or_insert_with(|| format!("{role:?} \"{label}\""));
        }
        match item.parent_item(ParentItemTraversalMode::StopAtPopups) {
            Some(parent) => item = parent,
            None => {
                return (
                    name.unwrap_or_else(|| "something without a role".into()),
                    false,
                );
            }
        }
    }
}

fn press(window: &slint::Window, text: impl Into<SharedString>) {
    let text = text.into();
    window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    window.dispatch_event(WindowEvent::KeyReleased { text });
    // Runs `changed` handlers and timers.
    mock_elapsed_time(Duration::from_millis(20));
}

fn chord(window: &slint::Window, modifiers: &[Key], text: &str) {
    for &m in modifiers {
        window.dispatch_event(WindowEvent::KeyPressed { text: m.into() });
    }
    press(window, text);
    for &m in modifiers {
        window.dispatch_event(WindowEvent::KeyReleased { text: m.into() });
    }
}

/// Presses `key` until the focus comes round again.
fn walk(window: &slint::Window, key: Key) -> Vec<(String, bool)> {
    let mut stops: Vec<(String, bool)> = Vec::new();
    for _ in 0..30 {
        press(window, key);
        let stop = focused(window);
        if stops.first() == Some(&stop) {
            break;
        }
        stops.push(stop);
    }
    stops
}

fn names(stops: &[(String, bool)]) -> String {
    stops
        .iter()
        .map(|s| s.0.as_str())
        .collect::<Vec<_>>()
        .join(" > ")
}

fn window() -> AppWindow {
    let ui = AppWindow::new().expect("window");
    ui.window().set_size(slint::LogicalSize::new(720.0, 540.0));
    ui.show().expect("show");
    mock_elapsed_time(Duration::from_millis(20));
    ui
}

/// Counts the callbacks a key press reaches.
#[derive(Clone, Default)]
struct Calls(Rc<RefCell<Vec<String>>>);

impl Calls {
    fn attach(ui: &AppWindow) -> Calls {
        let calls = Calls::default();
        macro_rules! note {
            ($on:ident, $name:literal $(, $arg:ident)*) => {{
                let calls = calls.clone();
                ui.$on(move |$($arg),*| {
                    $(let _ = $arg;)*
                    calls.0.borrow_mut().push($name.to_string());
                });
            }};
        }
        note!(on_primary, "primary");
        note!(on_extract_all, "extract-all");
        note!(on_change_destination, "change");
        note!(on_row_toggled, "row-toggled", a);
        note!(on_sheet_dismissed, "sheet-dismissed");
        note!(on_find_requested, "find-requested");
        let list = calls.clone();
        ui.on_list_key(move |event| {
            list.0
                .borrow_mut()
                .push(format!("list-key {:?}", event.text.as_str()));
            Default::default()
        });
        calls
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.0.borrow_mut())
    }
}

fn tab_to(window: &slint::Window, wanted: &str) -> bool {
    (0..30).any(|_| {
        press(window, Key::Tab);
        focused(window).0.starts_with(wanted)
    })
}

fn tab_order() {
    let ui = window();
    scenes::archive(&ui);
    mock_elapsed_time(Duration::from_millis(20));
    let stops = walk(ui.window(), Key::Tab);
    // Section 14: menu button, Clear, Change…, Use that one, second button, main button, Find,
    // column headings, list.
    let want = [
        "Button \"Menu\"",
        "Button \"Clear selection\"",
        "Button \"Change where files go\"",
        "Button \"Use that one\"",
        "Button \"Delete those files\"",
        "Button \"Extract 2 items\"",
        "TextInput \"Find in this archive\"",
        "Button \"Sort by",
        "List \"Contents of",
    ];
    report::info("tab order", names(&stops));
    let order: Vec<usize> = want
        .iter()
        .map(|w| {
            stops
                .iter()
                .position(|s| s.0.starts_with(w))
                .unwrap_or(usize::MAX)
        })
        .collect();
    let missing: Vec<&str> = want
        .iter()
        .zip(&order)
        .filter(|(_, at)| **at == usize::MAX)
        .map(|(w, _)| *w)
        .collect();
    report::check(
        missing.is_empty(),
        "every control of section 14 is a tab stop",
        if missing.is_empty() {
            "all".into()
        } else {
            format!("never focused: {missing:?}")
        },
    );
    // Rotate so that the menu is first, then compare the order of what was found.
    let start = order[0];
    let turned: Vec<usize> = order
        .iter()
        .filter(|&&at| at != usize::MAX)
        .map(|&at| (at + stops.len() - start) % stops.len().max(1))
        .collect();
    report::check(
        turned.windows(2).all(|w| w[0] < w[1]),
        "tab order is that of section 14",
        format!("positions from the menu button: {turned:?}"),
    );
    let back = walk(ui.window(), Key::Backtab);
    report::check(
        back.len() == stops.len(),
        "Shift+Tab goes round too",
        names(&back),
    );
    ui.hide().ok();
}

fn sheets() {
    for (name, kind) in scenes::SHEETS {
        let ui = window();
        if name == "conflict during a job" {
            scenes::extracting(&ui);
        } else {
            scenes::archive(&ui);
        }
        let calls = Calls::attach(&ui);
        mock_elapsed_time(Duration::from_millis(20));
        let reached = tab_to(ui.window(), "List");
        calls.take();

        // The sheet opens while the list has focus.
        scenes::open_sheet(&ui, name, kind);
        mock_elapsed_time(Duration::from_millis(200));
        let at_open = focused(ui.window());
        press(ui.window(), Key::DownArrow);
        press(ui.window(), Key::Space);
        let leaked = calls.take();
        report::check(
            at_open.1,
            &format!("{name}: focus moves into the sheet"),
            format!(
                "focus is on {} (list was focused first: {reached})",
                at_open.0
            ),
        );
        report::check(
            leaked.is_empty(),
            &format!("{name}: keys do not reach what is behind"),
            format!("{leaked:?}"),
        );

        let stops = walk(ui.window(), Key::Tab);
        let outside: Vec<&str> = stops
            .iter()
            .filter(|s| !s.1 && !(name == "conflict during a job" && s.0.contains("\"Cancel\"")))
            .map(|s| s.0.as_str())
            .collect();
        report::check(
            !stops.is_empty() && outside.is_empty(),
            &format!("{name}: Tab stays in the sheet"),
            names(&stops),
        );
        report::check(
            stops.iter().all(|s| !s.0.starts_with("sheet area")),
            &format!("{name}: every stop is a control"),
            names(&stops),
        );

        calls.take();
        chord(ui.window(), &[Key::Control, Key::Shift], "E");
        chord(ui.window(), &[Key::Control], "d");
        let shortcuts = calls.take();
        report::check(
            !shortcuts
                .iter()
                .any(|c| c == "extract-all" || c == "change"),
            &format!("{name}: shortcuts that act behind the sheet are off"),
            format!("{shortcuts:?}"),
        );

        tab_to(ui.window(), "Button");
        calls.take();
        press(ui.window(), Key::Escape);
        let escaped = calls.take();
        report::check(
            escaped.iter().any(|c| c == "sheet-dismissed"),
            &format!("{name}: Esc closes"),
            format!("{escaped:?}"),
        );

        ui.set_sheet(SheetKind::None);
        mock_elapsed_time(Duration::from_millis(200));
        report::info(
            &format!("{name}: focus after closing"),
            focused(ui.window()).0,
        );
        ui.hide().ok();
    }
}

fn list_keys() {
    let ui = window();
    scenes::archive(&ui);
    let calls = Calls::attach(&ui);
    mock_elapsed_time(Duration::from_millis(20));
    tab_to(ui.window(), "List");
    calls.take();
    press(ui.window(), Key::DownArrow);
    press(ui.window(), "g");
    let got = calls.take();
    report::check(
        got.len() == 2,
        "the list is one stop and gets its keys",
        format!("{got:?}"),
    );
    chord(ui.window(), &[Key::Control], "f");
    report::info(
        "Ctrl+F",
        format!(
            "callbacks {:?}; focus on {} (AppWindow has no way to focus Find: it is inside an `if`)",
            calls.take(),
            focused(ui.window()).0
        ),
    );
    ui.hide().ok();

    let ui = window();
    ui.set_view(View::Empty);
    mock_elapsed_time(Duration::from_millis(20));
    report::info(
        "empty window: tab stops",
        names(&walk(ui.window(), Key::Tab)),
    );
    ui.hide().ok();
}

/// The small window in `spike.slint` that shows how to get what the mockups lack.
fn probe() {
    let ui = ProbeWindow::new().expect("window");
    ui.show().expect("show");
    let shortcuts = Rc::new(Cell::new(0));
    let counted = shortcuts.clone();
    ui.on_shortcut(move || counted.set(counted.get() + 1));
    let weak = ui.as_weak();
    ui.on_closed(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_sheet_open(false);
        }
    });
    mock_elapsed_time(Duration::from_millis(20));
    let stops = walk(ui.window(), Key::Tab);
    let at = |w: &str| stops.iter().position(|s| s.0.contains(w)).unwrap_or(99);
    let start = at("Menu");
    let turned: Vec<usize> = ["Menu", "Clear", "First", "Second"]
        .iter()
        .map(|w| (at(w) + stops.len() - start) % stops.len().max(1))
        .collect();
    report::check(
        turned.windows(2).all(|w| w[0] < w[1]),
        "recipe: declaring the menu button first makes it the first stop",
        names(&stops),
    );

    tab_to(ui.window(), "Button \"Second\"");
    ui.invoke_remember(1);
    ui.set_sheet_open(true);
    mock_elapsed_time(Duration::from_millis(50));
    let opened = focused(ui.window()).0;
    report::check(
        opened.contains("Sheet OK"),
        "recipe: `init => take-focus()` moves focus into a sheet",
        opened,
    );
    let inside = walk(ui.window(), Key::Tab);
    report::check(
        inside.len() == 2
            && inside
                .iter()
                .all(|s| s.1 && s.0.starts_with("Button \"Sheet")),
        "recipe: inert controls behind, and no tab stop for the sheet itself",
        names(&inside),
    );
    tab_to(ui.window(), "Button \"Sheet Cancel\"");
    press(ui.window(), Key::Escape);
    mock_elapsed_time(Duration::from_millis(50));
    report::check(
        focused(ui.window()).0.contains("Second"),
        "recipe: Esc from a control reaches the sheet, which closes and gives focus back",
        focused(ui.window()).0,
    );
    ui.set_sheet_open(true);
    mock_elapsed_time(Duration::from_millis(50));
    chord(ui.window(), &[Key::Control], "e");
    report::check(
        shortcuts.get() == 0,
        "recipe: a MenuItem disabled while a sheet is open ignores its shortcut",
        format!("fired {} times", shortcuts.get()),
    );
    press(ui.window(), Key::Return);
    mock_elapsed_time(Duration::from_millis(50));
    let back = focused(ui.window()).0;
    report::check(
        back.contains("Second"),
        "recipe: remembering the area gives focus back",
        back,
    );
    ui.set_focus_find_request(1);
    mock_elapsed_time(Duration::from_millis(50));
    let find = focused(ui.window()).0;
    report::check(
        find.contains("Find"),
        "recipe: a `changed` property focuses an element inside an `if`",
        find,
    );
    ui.hide().ok();
}

/// The label of the first row whose top is inside the list.
fn top_row(ui: &FramesWindow) -> String {
    // The list starts under the label, the find field and the headings.
    let mut rows: Vec<(f32, String)> = ElementHandle::find_by_element_type_name(ui, "EntryLine")
        .filter_map(|e| Some((e.absolute_position().y, e.accessible_label()?.to_string())))
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    rows.iter()
        .find(|r| r.0 >= 200.0)
        .map_or_else(|| "none".into(), |r| format!("{} at {:.0}", r.1, r.0))
}

/// Opens three folders, shows `row`, then closes and reopens the first folder, which puts 499
/// rows back above the view. Returns the top row before and after.
fn reopen_above(row: i32, one_range: bool) -> (String, String) {
    let model = Rc::new(RowsModel::new(Tree::sample(5_000)));
    model.toggle_open(2);
    model.toggle_open(1);
    model.toggle_open(0);
    let ui = FramesWindow::new().expect("window");
    ui.set_rows(model.clone().into());
    ui.window().set_size(slint::LogicalSize::new(720.0, 540.0));
    ui.show().expect("show");
    mock_elapsed_time(Duration::from_millis(100));
    ui.invoke_reveal(row);
    mock_elapsed_time(Duration::from_millis(100));
    let before = top_row(&ui);
    model.toggle_open(0);
    mock_elapsed_time(Duration::from_millis(100));
    model.one_range.set(one_range);
    model.toggle_open(0);
    mock_elapsed_time(Duration::from_millis(100));
    let after = top_row(&ui);
    ui.hide().ok();
    (before, after)
}

fn list_behaviour() {
    // Row 1300 leaves more than 499 rows above the view while the folder is closed; 800 does not.
    for (row, name) in [
        (1300, "more rows above than inserted"),
        (800, "fewer rows above than inserted"),
    ] {
        for (one_range, how) in [(true, "as one range"), (false, "one row at a time")] {
            let (before, after) = reopen_above(row, one_range);
            report::check(
                before != "none" && after == before,
                &format!("rows inserted above, {how}, {name}: the view does not move"),
                format!("before: {before}; after: {after}"),
            );
        }
    }

    let model = Rc::new(RowsModel::new(Tree::sample(5_000)));
    model.toggle_open(0);
    let ui = FramesWindow::new().expect("window");
    ui.set_rows(model.clone().into());
    ui.window().set_size(slint::LogicalSize::new(720.0, 540.0));
    ui.show().expect("show");
    mock_elapsed_time(Duration::from_millis(100));

    // Press a row and move far up and down, as a drag would.
    let pressed = Rc::new(Cell::new(false));
    let flag = pressed.clone();
    ui.on_row_pressed(move || flag.set(true));
    ui.invoke_reveal(400);
    mock_elapsed_time(Duration::from_millis(100));
    let before = top_row(&ui);
    let at = |y: f32| LogicalPosition::new(300.0, y);
    let window = ui.window();
    window.dispatch_event(WindowEvent::PointerMoved {
        position: at(400.0),
    });
    window.dispatch_event(WindowEvent::PointerPressed {
        position: at(400.0),
        button: PointerEventButton::Left,
    });
    for y in [380.0, 340.0, 300.0, 260.0] {
        mock_elapsed_time(Duration::from_millis(16));
        window.dispatch_event(WindowEvent::PointerMoved { position: at(y) });
    }
    window.dispatch_event(WindowEvent::PointerReleased {
        position: at(260.0),
        button: PointerEventButton::Left,
    });
    mock_elapsed_time(Duration::from_millis(500));
    let after = top_row(&ui);
    report::check(
        pressed.get() && after == before,
        "pressing and moving on a row does not scroll the list",
        format!("before: {before}; after: {after}"),
    );
}

pub fn main(_args: &[String]) {
    i_slint_backend_testing::init_no_event_loop();
    tab_order();
    sheets();
    list_keys();
    probe();
    list_behaviour();
    std::process::exit(report::finish());
}
