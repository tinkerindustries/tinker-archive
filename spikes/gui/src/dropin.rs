//! Files dropped onto a window. COPY THIS into phase 5.
//!
//! Slint's `DropArea` gets no system drops on the winit backend, but winit reports one event per
//! file and Slint lets us see them. A group is complete one turn of the event loop after its first
//! file: every platform's winit code sends all the files of a drop from one native callback.
//!
//! This is the only file that should change when Slint moves to a winit with drag and drop.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor};

#[derive(Debug, Clone, PartialEq)]
pub enum DropEvent {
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

/// Sends drops on `window` to `on_event`, on the UI thread.
///
/// Replaces any other winit event hook on the window.
pub fn watch(window: &slint::Window, on_event: impl FnMut(DropEvent) + 'static) {
    let pending = Rc::new(RefCell::new(Pending::default()));
    let on_event = Rc::new(RefCell::new(on_event));
    window.on_winit_window_event(move |_, event| {
        match event {
            WindowEvent::HoveredFile(path) => {
                let first = pending.borrow().hover.is_empty();
                pending.borrow_mut().hover.push(path.clone());
                if first {
                    let (pending, on_event) = (pending.clone(), on_event.clone());
                    slint::Timer::single_shot(Duration::ZERO, move || {
                        let files = pending.borrow().hover.clone();
                        if !files.is_empty() {
                            (on_event.borrow_mut())(DropEvent::Hover(files));
                        }
                    });
                }
            }
            WindowEvent::HoveredFileCancelled => {
                pending.borrow_mut().hover.clear();
                (on_event.borrow_mut())(DropEvent::Left);
            }
            WindowEvent::DroppedFile(path) => {
                let mut state = pending.borrow_mut();
                state.hover.clear();
                let first = state.dropped.is_empty();
                state.dropped.push(path.clone());
                drop(state);
                if first {
                    let (pending, on_event) = (pending.clone(), on_event.clone());
                    slint::Timer::single_shot(Duration::ZERO, move || {
                        let files = std::mem::take(&mut pending.borrow_mut().dropped);
                        (on_event.borrow_mut())(DropEvent::Dropped(files));
                    });
                }
            }
            _ => {}
        }
        EventResult::Propagate
    });
}
