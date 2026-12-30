//! Windows' text size (Settings, Accessibility, Text size), which Slint does not read. The whole window is zoomed by
//! it: its scale factor is the screen's times the text size (docs/design/gui.md, section 16).

use slint::ComponentHandle;
use slint::platform::WindowEvent;
use slint::winit_030::WinitWindowAccessor;
use slint::winit_030::winit::dpi::PhysicalSize;

use crate::ui;

/// The narrowest a window may be, and the lowest, as `app-window.slint` has it.
const MIN_WIDTH: f32 = 400.0;
const MIN_HEIGHT: f32 = 300.0;
const JOB_MIN_HEIGHT: f32 = 150.0;

/// Sets a window's size in the app's own units. Slint passes a logical size on to winit, which converts it at the
/// screen's scale and so leaves out the text size.
pub(crate) fn resize(window: &slint::Window, width: f32, height: f32) {
    let size = slint::LogicalSize::new(width, height);
    if window.has_winit_window() {
        window.set_size(size.to_physical(window.scale_factor()));
    } else {
        // Nothing has been zoomed yet, and the screen's scale is not known.
        window.set_size(size);
    }
}

/// Zooms a window that has been shown, keeping its size in the app's own units, so that it is larger on the screen.
/// Does nothing at a text size of 1. Calling it again is harmless.
pub(crate) fn follow(ui: &ui::AppWindow, zoom: f32) {
    if zoom != 1.0 {
        change(ui, zoom);
    }
}

/// The same for a text size that has changed, which may be back to 1.
pub(crate) fn change(ui: &ui::AppWindow, zoom: f32) {
    crate::app::once_created(ui, move |ui| {
        let window = ui.window();
        let size = window.size().to_logical(window.scale_factor());
        if apply(ui, zoom) {
            window.set_size(size.to_physical(window.scale_factor()));
        }
    });
}

/// Sets the window's scale to the screen's times `zoom`, and lays it out again. Windows has already chosen a size for a
/// window it moves to another screen, so this leaves the size alone. `false` if the system's window is not there.
pub(crate) fn apply(ui: &ui::AppWindow, zoom: f32) -> bool {
    let window = ui.window();
    let Some(screen) = window.with_winit_window(|w| w.scale_factor() as f32) else {
        return false;
    };
    let scale_factor = screen * zoom;
    window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor });
    let size = window.size().to_logical(scale_factor);
    window.dispatch_event(WindowEvent::Resized { size });
    // Slint gives winit the minimum in logical pixels, which winit converts at the screen's scale alone. Without this
    // the window can be dragged smaller than its layout allows.
    let lowest = if ui.get_view() == ui::View::Job {
        JOB_MIN_HEIGHT
    } else {
        MIN_HEIGHT
    };
    window.with_winit_window(|w| {
        w.set_min_inner_size(Some(PhysicalSize::new(
            MIN_WIDTH * scale_factor,
            lowest * scale_factor,
        )));
    });
    true
}
