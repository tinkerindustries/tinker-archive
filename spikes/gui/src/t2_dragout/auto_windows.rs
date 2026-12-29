//! Drags driven without input. The window sits under the cursor, mouse messages are posted to
//! our own window only, and drags either drop straight back onto it or are cancelled.

use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use gui_spike::dragout::{self, DragEnd};
use gui_spike::{later, report, win};
use slint::ComponentHandle;
use windows::Win32::Foundation::{DRAGDROP_S_CANCEL, HWND, LPARAM, WPARAM};
use windows::Win32::System::Ole::{OleInitialize, RevokeDragDrop};
use windows::Win32::UI::Input::KeyboardAndMouse::GetCapture;
use windows::Win32::UI::Shell::DragAcceptFiles;
use windows::Win32::UI::WindowsAndMessaging::{
    PostMessageW, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
};

use super::{App, STAGING, WORKER_ON, icon};

type Step = (u64, Box<dyn FnOnce(App)>);

fn run_steps(app: App, mut steps: VecDeque<Step>) {
    let Some((wait, step)) = steps.pop_front() else {
        let _ = slint::quit_event_loop();
        return;
    };
    later(wait, move || {
        step(app.clone());
        run_steps(app, steps);
    });
}

fn step(wait: u64, f: impl FnOnce(App) + 'static) -> Step {
    (wait, Box::new(f))
}

fn post(hwnd: HWND, message: u32, x: f32, y: f32, keys: usize) {
    let lparam = ((y as i32 as u32) << 16) | (x as i32 as u32 & 0xffff);
    // SAFETY: a mouse message to our own window.
    unsafe {
        let _ = PostMessageW(Some(hwnd), message, WPARAM(keys), LPARAM(lparam as isize));
    }
}

fn hwnd_of(app: &App) -> Option<HWND> {
    win::hwnd(app.ui.upgrade()?.window())
}

/// Client position, in physical pixels, of the middle of a row.
fn row_at(app: &App, row: usize) -> (f32, f32) {
    let scale = app
        .ui
        .upgrade()
        .map_or(1.0, |ui| ui.window().scale_factor());
    // Padding, one line of text, spacing, then 30 px rows.
    (
        60.0 * scale,
        (12.0 + 19.0 + 8.0 + 15.0 + 30.0 * row as f32) * scale,
    )
}

fn captured() -> bool {
    // SAFETY: returns this thread's capture window.
    unsafe { !GetCapture().is_invalid() }
}

fn safe_to_drag(name: &str) -> bool {
    let ok = !win::buttons_down() && win::pid_under_cursor() == std::process::id();
    if !ok {
        report::hands(
            name,
            "skipped: a button was held, or the test window left the cursor",
        );
    }
    ok
}

/// Where the app's code is when it starts a drag, and what else wakes the event loop.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Context {
    SlintCallback,
    SlintTimer,
    /// A window message, with a thread posting an event every 100 ms.
    WindowMessage,
    /// A window message and nothing else going on.
    WindowMessageIdle,
    /// A window message and `dragout::Ticker`, as `dragout::start` does it.
    WindowMessageTicker,
}

/// Holds a drag open for 1.5 s and counts what still runs.
fn probe(app: App, context: Context) {
    if !safe_to_drag("drag loop") {
        return;
    }
    let body = {
        let app = app.clone();
        move || {
            let idle = matches!(
                context,
                Context::WindowMessageIdle | Context::WindowMessageTicker
            );
            WORKER_ON.store(!idle, Ordering::SeqCst);
            let ticker = (context == Context::WindowMessageTicker).then(dragout::Ticker::start);
            let before = app.counters.now();
            let outcome = win::drag(
                &app.files,
                win::SourceEnd::CancelAfter(Duration::from_millis(1500)),
            );
            let during = app.counters.now();
            drop(ticker);
            WORKER_ON.store(true, Ordering::SeqCst);
            match outcome {
                Ok(o) => {
                    let detail = format!(
                        "held {:.1} s, {} source queries: {}",
                        o.took.as_secs_f64(),
                        o.queries,
                        during.since(before)
                    );
                    let alive =
                        during.ticks - before.ticks > 20 && during.frames - before.frames > 20;
                    let name = format!("during a drag started from a {context:?}");
                    if context == Context::WindowMessageTicker {
                        report::check(o.result == DRAGDROP_S_CANCEL && alive, &name, detail);
                    } else {
                        report::info(&name, detail);
                    }
                }
                Err(e) => report::fail("drag loop", e),
            }
            later(600, move || {
                report::check(
                    app.counters.now().ticks - during.ticks > 6,
                    &format!("after a drag started from a {context:?}"),
                    format!("600 ms later: {}", app.counters.now().since(during)),
                );
            });
        }
    };
    let Some(ui) = app.ui.upgrade() else { return };
    match context {
        Context::SlintTimer => later(0, body),
        Context::SlintCallback => {
            let body = Cell::new(Some(body));
            ui.on_released(move |_| {
                if let Some(body) = body.take() {
                    body();
                }
            });
            ui.invoke_released(0);
        }
        _ => {
            dragout::outside_winit(ui.window(), move |_| body());
        }
    }
}

thread_local! {
    static ENDED: Cell<Option<DragEnd>> = const { Cell::new(None) };
}

pub fn start(app: App) {
    // SAFETY: initialises OLE on the UI thread; winit has done so already.
    unsafe {
        let _ = OleInitialize(None);
    }
    report::info("session", win::session_note());
    let gesture_started: Rc<Cell<bool>> = Rc::default();

    let mut steps = VecDeque::new();
    steps.push_back(step(800, |app| {
        if let Some(hwnd) = hwnd_of(&app) {
            win::place_under_cursor(hwnd);
        }
    }));

    for context in [
        Context::SlintCallback,
        Context::SlintTimer,
        Context::WindowMessage,
        Context::WindowMessageIdle,
        Context::WindowMessageTicker,
    ] {
        steps.push_back(step(500, move |app| probe(app, context)));
        steps.push_back(step(2500, |_| {}));
    }

    // The whole gesture: press, move, two seconds of staging, drag, drop on ourselves.
    let flag = gesture_started.clone();
    steps.push_back(step(300, move |app| {
        let (Some(ui), Some(hwnd)) = (app.ui.upgrade(), hwnd_of(&app)) else {
            return;
        };
        let app2 = app.clone();
        let flag = flag.clone();
        ui.on_drag_wanted(move |row| {
            flag.set(true);
            let app = app2.clone();
            let file = app.files[row as usize].clone();
            later(STAGING.as_millis() as u64, move || {
                let Some(ui) = app.ui.upgrade() else { return };
                report::check(
                    ui.get_pressed_row() == row,
                    "press survives 2 s of staging",
                    format!("pressed row is {}", ui.get_pressed_row()),
                );
                if !safe_to_drag("drag crate") {
                    return;
                }
                let nudger = win::Nudger::start(Duration::from_millis(30));
                dragout::start(ui.window(), vec![file], icon(), move |result| {
                    drop(nudger);
                    ENDED.set(Some(result));
                });
            });
        });
        let (x, y) = row_at(&app, 0);
        post(hwnd, WM_MOUSEMOVE, x, y, 0);
        post(hwnd, WM_LBUTTONDOWN, x, y, 1);
    }));
    steps.push_back(step(200, |app| {
        let Some(hwnd) = hwnd_of(&app) else { return };
        let (x, y) = row_at(&app, 0);
        post(hwnd, WM_MOUSEMOVE, x + 25.0, y, 1);
    }));
    let flag = gesture_started.clone();
    steps.push_back(step(3500, move |app| {
        let Some(ui) = app.ui.upgrade() else { return };
        report::check(
            flag.get(),
            "gesture",
            "moving a pressed row more than 8 px asks for a drag",
        );
        let end = ENDED.get();
        if end == Some(DragEnd::Failed) && !win::has_input_desktop() {
            report::hands(
                "drag::start_drag result",
                "no cursor in this session, so `drag` returned an error instead of the result",
            );
        } else {
            report::check(
                end == Some(DragEnd::Dropped),
                "drag::start_drag",
                format!("ended as {end:?}"),
            );
        }
        let got = app.dropped.borrow().len();
        report::check(
            got == 1,
            "dragged file arrives",
            format!("{got} file(s) on a drop target"),
        );
        report::check(
            ui.get_pressed_row() < 0 && !captured(),
            "release posted after the drag",
            format!(
                "pressed row {}, mouse captured: {}",
                ui.get_pressed_row(),
                captured()
            ),
        );
    }));

    // Later clicks.
    let clicks_before: Rc<Cell<i32>> = Rc::default();
    let before = clicks_before.clone();
    steps.push_back(step(100, move |app| {
        let (Some(ui), Some(hwnd)) = (app.ui.upgrade(), hwnd_of(&app)) else {
            return;
        };
        before.set(ui.get_clicks());
        let (x, y) = row_at(&app, 1);
        post(hwnd, WM_MOUSEMOVE, x, y, 0);
        post(hwnd, WM_LBUTTONDOWN, x, y, 1);
        post(hwnd, WM_LBUTTONUP, x, y, 0);
    }));
    let before = clicks_before.clone();
    steps.push_back(step(400, move |app| {
        let Some(ui) = app.ui.upgrade() else { return };
        report::check(
            ui.get_clicks() == before.get() + 1 && !captured(),
            "a later click",
            format!(
                "{} click(s), captured: {}",
                ui.get_clicks() - before.get(),
                captured()
            ),
        );
    }));

    // Why the posted release matters: the same drag without it.
    steps.push_back(step(100, |app| {
        let Some(hwnd) = hwnd_of(&app) else { return };
        let (x, y) = row_at(&app, 0);
        if let Some(ui) = app.ui.upgrade() {
            ui.on_drag_wanted(|_| {});
        }
        post(hwnd, WM_MOUSEMOVE, x, y, 0);
        post(hwnd, WM_LBUTTONDOWN, x, y, 1);
    }));
    steps.push_back(step(300, |app| {
        if !safe_to_drag("drag without release") {
            return;
        }
        let Some(ui) = app.ui.upgrade() else { return };
        let files = app.files.clone();
        dragout::outside_winit(ui.window(), move |_| {
            let _ = win::drag(&files[..1], win::SourceEnd::DropNow);
        });
    }));
    steps.push_back(step(1000, |app| {
        let Some(ui) = app.ui.upgrade() else { return };
        report::info(
            "without a posted release",
            format!(
                "pressed row {}, mouse captured: {}",
                ui.get_pressed_row(),
                captured()
            ),
        );
        if let Some(hwnd) = hwnd_of(&app) {
            post(hwnd, WM_LBUTTONUP, -1.0, -1.0, 0);
        }
    }));

    // What OLE reports when the target refuses: `drag` only looks at the result code.
    steps.push_back(step(500, |app| {
        let (Some(ui), Some(hwnd)) = (app.ui.upgrade(), hwnd_of(&app)) else {
            return;
        };
        app.dropped.borrow_mut().clear();
        if !safe_to_drag("refused drop") {
            return;
        }
        // SAFETY: stops our own window taking files, for the rest of this test. winit also sets
        // WS_EX_ACCEPTFILES, and OLE falls back to that (WM_DROPFILES, which winit ignores).
        unsafe {
            let _ = RevokeDragDrop(hwnd);
            DragAcceptFiles(hwnd, false);
        }
        let files = app.files[..1].to_vec();
        dragout::outside_winit(ui.window(), move |_| {
            match win::drag(&files, win::SourceEnd::DropNow) {
                Ok(o) => report::info(
                    "drop on a window that refuses it",
                    format!(
                        "DoDragDrop returned {:#010x}, effect {}",
                        o.result.0, o.effect.0
                    ),
                ),
                Err(e) => report::fail("refused drop", e),
            }
        });
    }));
    steps.push_back(step(1000, |app| {
        report::check(
            app.dropped.borrow().is_empty(),
            "refused drop delivers nothing",
            format!("{} file(s)", app.dropped.borrow().len()),
        );
    }));

    run_steps(app, steps);
}
