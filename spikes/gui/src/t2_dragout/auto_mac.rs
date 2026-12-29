//! What can be checked of `drag::start_drag` on macOS with no button held: that it starts, that
//! timers, posted events and drawing carry on, and that a later click works.

use std::path::PathBuf;
use std::time::Duration;

use gui_spike::dragout::{self, DragEnd};
use gui_spike::{later, report};
use slint::ComponentHandle;
use slint::platform::{PointerEventButton, WindowEvent};

use super::{App, STAGE, STARTED, icon};

fn stage(now: &'static str) {
    *STAGE.lock().unwrap() = now;
}

pub fn start(app: App) {
    later(1000, move || {
        let Some(ui) = app.ui.upgrade() else { return };
        let ended = std::rc::Rc::new(std::cell::Cell::new(None));
        let slot = ended.clone();
        let before = app.counters.now();
        *STARTED.lock().unwrap() = Some(before);
        stage("inside drag::start_drag");
        dragout::start(ui.window(), app.files.clone(), icon(), move |end| {
            slot.set(Some(end))
        });
        report::check(
            ended.get() != Some(DragEnd::Failed),
            "drag::start_drag",
            "returned without an error",
        );
        stage("start_drag returned; waiting for a 1.5 s timer to fire during the drag");
        later(1500, move || {
            stage("the 1.5 s timer fired; checking");
            let during = app.counters.now();
            report::check(
                during.ticks - before.ticks > 15 && during.frames - before.frames > 15,
                "while the drag session is open",
                during.since(before),
            );
            report::info(
                "drag session",
                format!("after 1.5 s: {:?} (no button was held)", ended.get()),
            );
            // A click through Slint: shows the app still handles pointer events. Whether the
            // window server still delivers real ones needs a person.
            if let Some(ui) = app.ui.upgrade() {
                let before = ui.get_clicks();
                let position = slint::LogicalPosition::new(60.0, 54.0);
                for event in [
                    WindowEvent::PointerMoved { position },
                    WindowEvent::PointerPressed {
                        position,
                        button: PointerEventButton::Left,
                    },
                    WindowEvent::PointerReleased {
                        position,
                        button: PointerEventButton::Left,
                    },
                ] {
                    ui.window().dispatch_event(event);
                }
                report::check(
                    ui.get_clicks() == before + 1,
                    "a later click (through Slint, not the window server)",
                    format!("{} click(s)", ui.get_clicks() - before),
                );
            }
            report::hands(
                "drop from a real drag",
                "run without --auto, drag a row to the desktop, then click a row",
            );
            // With no button to release, the session may still be open. If so, see whether the
            // event loop can be quit at all: the program must not wait here for good.
            if ended.get().is_none() {
                stage("checks done; quitting with the drag session still open");
                let folder = app
                    .files
                    .first()
                    .and_then(|f| f.parent())
                    .map(PathBuf::from);
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(5));
                    report::info(
                        "quit during a drag session",
                        "had not taken effect after 5 s; ending the process",
                    );
                    if let Some(folder) = folder {
                        let _ = std::fs::remove_dir_all(folder);
                    }
                    std::process::exit(report::finish());
                });
            }
            let _ = slint::quit_event_loop();
        });
    });
}
