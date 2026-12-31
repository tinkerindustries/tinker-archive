//! Tinker Archive, the desktop app. The design is docs/design/gui.md.
//!
//! A library with a thin binary over it, so that tests can drive real windows. The interface is Slint and holds no
//! logic: [`label`] turns a [`state::WindowState`] into what the mat says, [`model::RowsModel`] is the list, and
//! [`app::App`] owns the windows and passes work to the engine on other threads.

/// What Slint generates from `ui/app-window.slint`. Its code is not ours to lint.
#[allow(
    unsafe_code,
    clippy::all,
    clippy::undocumented_unsafe_blocks,
    missing_debug_implementations
)]
pub mod ui {
    slint::include_modules!();
}

pub mod app;
pub mod backend;
pub mod fonts;
pub mod integrate;
pub mod label;
pub mod launch;
pub mod licences;
pub mod look;
#[cfg(target_os = "macos")]
mod macos;
pub mod model;
pub mod platform;
pub mod settings;
pub mod single;
mod spoken;
pub mod state;
pub mod strings;
pub mod text;
mod textsize;
pub mod tree;

#[cfg(all(unix, any(not(target_os = "macos"), test)))]
mod dnd;
pub mod dragout;
mod drop;
mod errors;
mod estimate;
mod switcher;
mod window;
mod wipe;
mod work;

pub use work::Opener;
