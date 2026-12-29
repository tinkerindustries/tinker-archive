//! Test 10: a screen's scale changing under the window, and Windows' text size. Nothing on the
//! system is changed: the window is sent the message Windows sends when it moves to another screen.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use gui_spike::{AppWindow, later, report, textscale, win};
use i_slint_backend_testing::ElementHandle;
use slint::ComponentHandle;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, MINMAXINFO, PostMessageW, SendMessageW, WM_DPICHANGED, WM_GETMINMAXINFO,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
};

use crate::scenes;

type Step = (u64, Box<dyn FnOnce(&AppWindow)>);

fn run_steps(ui: slint::Weak<AppWindow>, mut steps: VecDeque<Step>) {
    let Some((wait, step)) = steps.pop_front() else {
        let _ = slint::quit_event_loop();
        return;
    };
    later(wait, move || {
        if let Some(window) = ui.upgrade() {
            step(&window);
            run_steps(ui, steps);
        }
    });
}

/// Where the controls of the label are, in logical pixels.
fn layout(ui: &AppWindow) -> Vec<(String, i32, i32, i32, i32)> {
    [
        "Extract 2 items",
        "Delete those files",
        "Change where files go",
        "Clear selection",
        "Menu",
    ]
    .iter()
    .filter_map(|label| {
        let e = ElementHandle::find_by_accessible_label(ui, label).next()?;
        let (p, s) = (e.absolute_position(), e.size());
        Some((
            (*label).to_string(),
            p.x as i32,
            p.y as i32,
            s.width as i32,
            s.height as i32,
        ))
    })
    .collect()
}

#[derive(Clone, PartialEq, Debug)]
struct Shape {
    scale: f32,
    logical: (i32, i32),
    physical: (u32, u32),
}

fn shape(ui: &AppWindow) -> Shape {
    let window = ui.window();
    let physical = window.size();
    let logical = physical.to_logical(window.scale_factor());
    Shape {
        scale: window.scale_factor(),
        logical: (logical.width.round() as i32, logical.height.round() as i32),
        physical: (physical.width, physical.height),
    }
}

fn near(a: (i32, i32), b: (i32, i32)) -> bool {
    (a.0 - b.0).abs() <= 1 && (a.1 - b.1).abs() <= 1
}

/// Sends what Windows sends when the window lands on a screen with another DPI: the new DPI and
/// the rectangle it suggests.
fn move_to_dpi(ui: &AppWindow, hwnd: HWND, dpi: u32, from: u32) {
    let mut rect = RECT::default();
    // SAFETY: our own window.
    if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
        return;
    }
    let size = ui.window().size();
    let (frame_w, frame_h) = (
        rect.right - rect.left - size.width as i32,
        rect.bottom - rect.top - size.height as i32,
    );
    let scaled = |v: u32| (v * dpi / from) as i32;
    let suggested = RECT {
        left: rect.left,
        top: rect.top,
        right: rect.left + scaled(size.width) + frame_w,
        bottom: rect.top + scaled(size.height) + frame_h,
    };
    let both = (dpi | (dpi << 16)) as usize;
    // SAFETY: our own window; `suggested` lives until SendMessageW returns.
    unsafe {
        SendMessageW(
            hwnd,
            WM_DPICHANGED,
            Some(WPARAM(both)),
            Some(LPARAM((&raw const suggested) as isize)),
        );
    }
}

/// Clicks the middle of a control with posted mouse messages, which go through winit like real ones.
fn click(ui: &AppWindow, hwnd: HWND, label: &str) {
    let Some(e) = ElementHandle::find_by_accessible_label(ui, label).next() else {
        return;
    };
    let (p, s) = (e.absolute_position(), e.size());
    let scale = ui.window().scale_factor();
    let (x, y) = (
        (p.x + s.width / 2.0) * scale,
        (p.y + s.height / 2.0) * scale,
    );
    let at = ((y as u32) << 16) | (x as u32 & 0xffff);
    for (message, keys) in [(WM_MOUSEMOVE, 0), (WM_LBUTTONDOWN, 1), (WM_LBUTTONUP, 0)] {
        // SAFETY: a mouse message to our own window.
        let _ = unsafe { PostMessageW(Some(hwnd), message, WPARAM(keys), LPARAM(at as isize)) };
    }
}

/// The client size Windows would hold the user to when dragging the window's edge.
fn smallest(ui: &AppWindow, hwnd: HWND) -> Option<(i32, i32)> {
    let mut rect = RECT::default();
    let mut info = MINMAXINFO::default();
    // SAFETY: our own window; `info` lives until SendMessageW returns.
    unsafe {
        GetWindowRect(hwnd, &mut rect).ok()?;
        SendMessageW(
            hwnd,
            WM_GETMINMAXINFO,
            None,
            Some(LPARAM((&raw mut info) as isize)),
        );
    }
    let size = ui.window().size();
    Some((
        info.ptMinTrackSize.x - (rect.right - rect.left - size.width as i32),
        info.ptMinTrackSize.y - (rect.bottom - rect.top - size.height as i32),
    ))
}

pub fn main(_args: &[String]) {
    gui_spike::select_backend("femtovg");
    let ui = AppWindow::new().expect("window");
    scenes::archive(&ui);
    let clicks = Rc::new(Cell::new(0));
    let count = clicks.clone();
    ui.on_primary(move || count.set(count.get() + 1));
    ui.show().expect("show");

    report::info(
        "Windows text size on this PC",
        format!("{:.0}%", textscale::text_scale() * 100.0),
    );
    let first: Rc<RefCell<Option<(Shape, Vec<_>)>>> = Rc::default();
    let mut steps: VecDeque<Step> = VecDeque::new();
    let store = first.clone();
    steps.push_back((
        900,
        Box::new(move |ui| {
            let now = shape(ui);
            report::info("at start", format!("{now:?}"));
            report::info("controls", format!("{:?}", layout(ui)));
            *store.borrow_mut() = Some((now, layout(ui)));
            report::info(
                "smallest client size before any change",
                format!(
                    "{:?} physical",
                    win::hwnd(ui.window()).and_then(|h| smallest(ui, h))
                ),
            );
        }),
    ));

    // The screen's scale: 200%, 100%, 150%, each from the one before.
    let mut from = 96;
    for dpi in [192u32, 96, 144, 96] {
        let previous = from;
        from = dpi;
        steps.push_back((
            100,
            Box::new(move |ui| {
                if let Some(hwnd) = win::hwnd(ui.window()) {
                    move_to_dpi(ui, hwnd, dpi, previous);
                }
            }),
        ));
        let first = first.clone();
        steps.push_back((
            600,
            Box::new(move |ui| {
                let Some((start, controls)) = first.borrow().clone() else {
                    return;
                };
                let now = shape(ui);
                let scale = dpi as f32 / 96.0;
                let snapshot = ui.window().take_snapshot().map(|s| (s.width(), s.height()));
                report::check(
                    now.scale == scale
                        && near(now.logical, start.logical)
                        && layout(ui) == controls
                        && snapshot.as_ref().is_ok_and(|&s| s == now.physical),
                    &format!(
                        "moved to a {:.0}% screen: redrawn at that scale, same layout",
                        scale * 100.0
                    ),
                    format!("{now:?}, drawn at {snapshot:?}"),
                );
            }),
        ));
    }

    // Text size at 150%, applied as a zoom.
    steps.push_back((
        100,
        Box::new(|ui| textscale::follow(ui, 1.5, slint::LogicalSize::new(400.0, 300.0))),
    ));
    let store = first.clone();
    steps.push_back((
        700,
        Box::new(move |ui| {
            let Some((start, controls)) = store.borrow().clone() else {
                return;
            };
            let now = shape(ui);
            report::check(
                now.scale == start.scale * 1.5
                    && near(now.logical, start.logical)
                    && layout(ui) == controls,
                "text size 150% as a zoom: everything grows together and nothing moves",
                format!("{now:?}"),
            );
            if let Some(hwnd) = win::hwnd(ui.window()) {
                click(ui, hwnd, "Extract 2 items");
            }
        }),
    ));
    let count = clicks.clone();
    steps.push_back((
        400,
        Box::new(move |ui| {
            report::check(
                count.get() == 1,
                "a click lands on the button it is over while zoomed",
                format!("{} click(s)", count.get()),
            );
            if let Some(hwnd) = win::hwnd(ui.window()) {
                move_to_dpi(ui, hwnd, 192, 96);
            }
        }),
    ));
    let store = first.clone();
    steps.push_back((
        700,
        Box::new(move |ui| {
            let Some((start, controls)) = store.borrow().clone() else {
                return;
            };
            let now = shape(ui);
            report::check(
                now.scale == 3.0 && near(now.logical, start.logical) && layout(ui) == controls,
                "the zoom stays when the window moves to a 200% screen",
                format!("{now:?}"),
            );
            if let Some(hwnd) = win::hwnd(ui.window()) {
                move_to_dpi(ui, hwnd, 96, 192);
            }
        }),
    ));
    // The smallest size the window may be dragged to, while zoomed and on the 100% screen.
    steps.push_back((
        600,
        Box::new(|ui| {
            let now = shape(ui);
            let Some((width, height)) = win::hwnd(ui.window()).and_then(|h| smallest(ui, h)) else {
                return report::fail("the smallest size while zoomed", "could not ask");
            };
            let logical = (
                (width as f32 / now.scale) as i32,
                (height as f32 / now.scale) as i32,
            );
            report::check(
                logical.0 >= 399 && logical.1 >= 299,
                "while zoomed, the window cannot be dragged smaller than its 400 x 300 minimum",
                format!(
                    "{width} x {height} physical = {} x {} zoomed",
                    logical.0, logical.1
                ),
            );
        }),
    ));

    let weak = ui.as_weak();
    later(100, move || run_steps(weak, steps));
    later(30_000, || std::process::exit(3));
    let _ = slint::run_event_loop();
    std::process::exit(report::finish());
}
