//! A few states of the design, as `tools/scenes.py` has them, for the tests that need a filled
//! window.

use std::rc::Rc;

use gui_spike::{AppWindow, EntryFlag, EntryKind, EntryRow, LabelText, SheetKind, View};

fn row(stem: &str, ext: &str, kind: EntryKind, size: &str, depth: i32) -> EntryRow {
    let folder = kind == EntryKind::Folder;
    let spoken = format!(
        "{stem}{ext}{}, {size}, level {}",
        if folder { ", folder" } else { "" },
        depth + 1
    );
    EntryRow {
        stem: stem.into(),
        ext: ext.into(),
        kind,
        size: size.into(),
        modified: "15 Jun 2026 16:20".into(),
        depth,
        spoken: spoken.into(),
        ..Default::default()
    }
}

pub fn tree() -> Vec<EntryRow> {
    let mut rows = vec![
        row("Day 1 - Reykjavik", "", EntryKind::Folder, "412 MB", 0),
        row("Day 2 - Golden Circle", "", EntryKind::Folder, "988 MB", 0),
        row("Geysir", "", EntryKind::Folder, "301 MB", 1),
        row("Gullfoss panorama", ".jpg", EntryKind::Image, "22.8 MB", 1),
        row("Thingvellir drone", ".mp4", EntryKind::Video, "640 MB", 1),
        row("Budget", ".xlsx", EntryKind::File, "48 KB", 0),
        row("Itinerary", ".pdf", EntryKind::Text, "1.1 MB", 0),
        row("update", ".exe", EntryKind::File, "9 KB", 0),
    ];
    rows[1].open = true;
    rows[3].tick = 2;
    rows[4].tick = 2;
    rows[7].flag = EntryFlag::Blocked;
    rows[7].detail = "It would be written outside the folder".into();
    rows[7].spoken = "update.exe, blocked, it would be written outside the folder".into();
    rows
}

/// An open archive with every control the label can have.
pub fn archive(ui: &AppWindow) {
    ui.set_view(View::Archive);
    ui.set_label(LabelText {
        title_stem: "Iceland trip".into(),
        title_ext: ".zip".into(),
        facts: "2 items selected, 663 MB.".into(),
        dest_lead: "Extract to".into(),
        dest_parent: "Downloads".into(),
        dest_leaf: "Iceland trip (1)".into(),
        dest_note: "A new folder, because Iceland trip is already there.".into(),
        note_action: "Use that one".into(),
        change_text: "Change…".into(),
        clear_text: "Clear".into(),
        primary: "Extract 2 items".into(),
        secondary: "Delete those files".into(),
        progress: -1.0,
        ..Default::default()
    });
    ui.set_rows(Rc::new(slint::VecModel::from(tree())).into());
    ui.set_ticks_on(true);
    ui.set_current(3);
    ui.set_can_extract(true);
    ui.set_has_selection(true);
}

pub fn extracting(ui: &AppWindow) {
    archive(ui);
    let mut label = ui.get_label();
    label.facts = "412 of 1,284 files, about 20 seconds left".into();
    label.primary = "Cancel".into();
    label.primary_quiet = true;
    label.secondary = "".into();
    label.clear_text = "".into();
    label.note_action = "".into();
    label.change_text = "".into();
    label.dest_note = "".into();
    label.progress = 0.36;
    label.spoken = "36 percent".into();
    ui.set_label(label);
}

pub const SHEETS: [(&str, SheetKind); 6] = [
    ("password", SheetKind::Password),
    ("conflict", SheetKind::Conflict),
    ("conflict during a job", SheetKind::Conflict),
    ("notice", SheetKind::Notice),
    ("settings", SheetKind::Settings),
    ("about", SheetKind::About),
];

/// Opens a sheet over an archive that is already set up.
pub fn open_sheet(ui: &AppWindow, name: &str, kind: SheetKind) {
    let (heading, body) = match kind {
        SheetKind::Password => (
            "“Iceland trip.zip” needs a password",
            "You can see the file names, but the files are locked.",
        ),
        SheetKind::Conflict => (
            "12 files are already in Downloads",
            "Your answer applies to all of them.",
        ),
        _ => (
            "Not enough space on Data (D:)",
            "These files need 3.2 GB and there is 1.1 GB free.",
        ),
    };
    ui.set_sheet_heading(heading.into());
    ui.set_sheet_body(body.into());
    ui.set_sheet_example("Budget (1).xlsx".into());
    ui.set_sheet_several(true);
    ui.set_sheet_confirm("Choose another folder…".into());
    ui.set_sheet_other("Try anyway".into());
    ui.set_sheet_cancel(if name == "conflict during a job" {
        "".into()
    } else {
        "Cancel".into()
    });
    ui.set_sheet(kind);
}
