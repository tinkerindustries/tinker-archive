//! For test 6's recommendation: the same window drawn by a renderer, so the two can be compared.
//!
//!     gui-spike snap femtovg|software <folder>
//!
//! Writes `<renderer>-<state>-<width>x<height>.rgba`, raw pixels.

use std::path::PathBuf;

use gui_spike::{AppWindow, SheetKind, later, report, select_backend};
use slint::ComponentHandle;

use crate::scenes;

pub fn main(args: &[String]) {
    let (Some(renderer), Some(folder)) = (args.first(), args.get(1)) else {
        report::fail("usage", "snap femtovg|software <folder>");
        std::process::exit(report::finish());
    };
    select_backend(renderer);
    let ui = AppWindow::new().expect("window");
    scenes::archive(&ui);
    ui.show().expect("show");
    let weak = ui.as_weak();
    let (renderer, folder) = (renderer.clone(), PathBuf::from(folder));
    let save = move |ui: &AppWindow, state: &str| match ui.window().take_snapshot() {
        Ok(picture) => {
            let name = format!(
                "{renderer}-{state}-{}x{}.rgba",
                picture.width(),
                picture.height()
            );
            let written = std::fs::write(folder.join(&name), picture.as_bytes());
            report::check(written.is_ok(), "snapshot", name);
        }
        Err(e) => report::fail("snapshot", e),
    };
    later(800, move || {
        let Some(ui) = weak.upgrade() else { return };
        save(&ui, "archive");
        scenes::open_sheet(&ui, "password", SheetKind::Password);
        ui.set_dark(true);
        later(600, move || {
            save(&ui, "sheet");
            let _ = slint::quit_event_loop();
        });
    });
    let _ = slint::run_event_loop();
    std::process::exit(report::finish());
}
