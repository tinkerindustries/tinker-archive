//! Which renderer draws the windows. Both are compiled in, and this is the one place that chooses
//! (docs/design/gui.md, section 21).

use crate::platform;

/// Overrides the choice, for tests and support. Not shown to users.
const OVERRIDE: &str = "TKA_RENDERER";
/// Above this many pixels on a Mac's screen, software rendering falls well below 60 frames a second.
const VERY_LARGE: u64 = 7_000_000;

/// The name of the renderer to use.
pub fn renderer() -> &'static str {
    match std::env::var(OVERRIDE).as_deref() {
        Ok("software") => "software",
        Ok("femtovg") => "femtovg",
        _ => default(),
    }
}

fn default() -> &'static str {
    // macOS only: on Windows FemtoVG was the one that dropped frames, and on Linux it started more slowly.
    let very_large = cfg!(target_os = "macos")
        && platform::largest_screen_pixels().is_some_and(|pixels| pixels > VERY_LARGE);
    if very_large { "femtovg" } else { "software" }
}

/// Selects the winit backend with that renderer. Call before the first window.
pub fn select() -> Result<(), slint::PlatformError> {
    crate::spoken::start();
    let selector = slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name(renderer().into());
    #[cfg(all(unix, not(target_os = "macos")))]
    let selector = selector.with_winit_custom_application_handler(crate::dnd::Leaving::new());
    selector.select()
}
