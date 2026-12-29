//! Windows' text size setting (Settings, Accessibility, Text size). Slint 1.19.1 does not read it.
//! The answer tried here zooms the whole window by the setting: the window's scale factor becomes
//! the screen's scale times the text size.

use slint::platform::WindowEvent;
use slint::winit_030::winit::dpi::PhysicalSize;
use slint::winit_030::winit::event::WindowEvent as WinitEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_core::w;

/// 1.0 to 2.25. 1.0 when the setting has never been changed.
pub fn text_scale() -> f32 {
    let mut percent = 100u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: `percent` is as large as `size` says, and only a DWORD is accepted.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Accessibility"),
            w!("TextScaleFactor"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut percent).cast()),
            Some(&mut size),
        )
    };
    let percent = if read.is_ok() {
        percent.clamp(100, 225)
    } else {
        100
    };
    percent as f32 / 100.0
}

/// Sets the window's scale to the screen's times `zoom`, and lays it out again.
fn apply(window: &slint::Window, zoom: f32, smallest: slint::LogicalSize) {
    let Some(screen) = window.with_winit_window(|w| w.scale_factor() as f32) else {
        return;
    };
    let scale_factor = screen * zoom;
    window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor });
    let size = window.size().to_logical(scale_factor);
    window.dispatch_event(WindowEvent::Resized { size });
    // Slint gives winit the minimum in logical pixels, which winit converts at the screen's scale
    // alone. Without this the window can be dragged smaller than its layout allows.
    window.with_winit_window(|w| {
        w.set_min_inner_size(Some(PhysicalSize::new(
            smallest.width * scale_factor,
            smallest.height * scale_factor,
        )))
    });
}

/// Zooms a window that is already shown, keeping its logical size, and keeps the zoom when the
/// window moves to a screen with another scale.
///
/// `smallest` is the window's minimum, as its `min-width` and `min-height` have it. Slint sends its
/// own again when those change, so call this again then.
///
/// Takes the window's one winit event hook. Phase 5 has to share it with `dropin`.
pub fn follow<C: slint::ComponentHandle + 'static>(
    ui: &C,
    zoom: f32,
    smallest: slint::LogicalSize,
) {
    if zoom == 1.0 {
        return;
    }
    let window = ui.window();
    let logical = window.size().to_logical(window.scale_factor());
    apply(window, zoom, smallest);
    window.set_size(logical.to_physical(window.scale_factor()));
    let weak = ui.as_weak();
    window.on_winit_window_event(move |_, event| {
        if matches!(event, WinitEvent::ScaleFactorChanged { .. }) {
            // Slint sets the screen's scale after this returns, so ours goes on afterwards. The
            // size Windows chose for the new screen already includes the zoom.
            let weak = weak.clone();
            slint::Timer::single_shot(std::time::Duration::ZERO, move || {
                if let Some(ui) = weak.upgrade() {
                    apply(ui.window(), zoom, smallest);
                }
            });
        }
        EventResult::Propagate
    });
}
