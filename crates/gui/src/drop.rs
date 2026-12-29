//! Files dropped onto a window, and asking to be looked at: what goes past Slint to winit.
//!
//! Slint's `DropArea` gets no system drops on the winit backend, but winit reports one event per file and Slint lets
//! us see them. A group is complete one turn of the event loop after its first file: every platform's winit code
//! sends all the files of a drop from one native callback. This is from spike test 1 (docs/design/gui-spike.md), and
//! is the file that should change when Slint moves to a winit with drag and drop.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use slint::ComponentHandle;
use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::winit::window::UserAttentionType;
use slint::winit_030::{EventResult, WinitWindowAccessor};

use crate::ui;
use crate::window::Window;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum DropEvent {
    /// Files are held over the window.
    Hover(Vec<PathBuf>),
    /// They left again without being dropped.
    Left,
    /// The complete group.
    Dropped(Vec<PathBuf>),
}

#[derive(Default)]
struct Pending {
    hover: Vec<PathBuf>,
    dropped: Vec<PathBuf>,
}

/// Sends drops on `window` to it, and keeps its zoom when it moves to a screen with another scale. This takes the
/// window's one winit event hook.
pub(crate) fn watch(window: &Rc<Window>, zoom: f32) {
    let pending = Rc::new(RefCell::new(Pending::default()));
    let weak = Rc::downgrade(window);
    let tell = Rc::new(move |event| {
        if let Some(window) = weak.upgrade() {
            window.dropped(event);
        }
    });
    let weak_ui = window.ui.as_weak();
    window.ui.window().on_winit_window_event(move |_, event| {
        match event {
            WindowEvent::HoveredFile(path) => {
                let first = pending.borrow().hover.is_empty();
                pending.borrow_mut().hover.push(path.clone());
                if first {
                    let (pending, tell) = (pending.clone(), tell.clone());
                    slint::Timer::single_shot(Duration::ZERO, move || {
                        let files = pending.borrow().hover.clone();
                        if !files.is_empty() {
                            tell(DropEvent::Hover(files));
                        }
                    });
                }
            }
            WindowEvent::HoveredFileCancelled => {
                pending.borrow_mut().hover.clear();
                tell(DropEvent::Left);
            }
            WindowEvent::DroppedFile(path) => {
                let mut state = pending.borrow_mut();
                state.hover.clear();
                let first = state.dropped.is_empty();
                state.dropped.push(path.clone());
                drop(state);
                if first {
                    let (pending, tell) = (pending.clone(), tell.clone());
                    slint::Timer::single_shot(Duration::ZERO, move || {
                        let files = std::mem::take(&mut pending.borrow_mut().dropped);
                        tell(DropEvent::Dropped(files));
                    });
                }
            }
            WindowEvent::ScaleFactorChanged { .. } if zoom != 1.0 => {
                // Slint sets the screen's scale after this returns, so ours goes on afterwards.
                let weak = weak_ui.clone();
                slint::Timer::single_shot(Duration::ZERO, move || {
                    if let Some(ui) = weak.upgrade() {
                        crate::textsize::apply(&ui, zoom);
                    }
                });
            }
            _ => {}
        }
        EventResult::Propagate
    });
}

/// Flashes the taskbar button, or bounces the Dock icon, if the window is not in front.
pub(crate) fn attention(ui: &ui::AppWindow) {
    ui.window().with_winit_window(|window| {
        if !window.has_focus() {
            window.request_user_attention(Some(UserAttentionType::Informational));
        }
    });
}
