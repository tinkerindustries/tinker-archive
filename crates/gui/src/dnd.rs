//! Dragging in and out on Linux, for what winit lacks: both on Wayland, and dragging out on X11 (docs/design/gui.md,
//! sections 3 and 8). Everything here should go when Slint moves to a winit with drag and drop.
//!
//! [`uris`] and [`xdnd`] have no system calls in them, so they are tested on macOS too.

#[cfg_attr(target_os = "macos", allow(dead_code))]
mod uris;
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod xdnd;

#[cfg(not(target_os = "macos"))]
#[allow(unsafe_code)]
mod wayland;
#[cfg(not(target_os = "macos"))]
mod x11;

#[cfg(not(target_os = "macos"))]
pub(crate) use self::system::{Leaving, System, can_drop, has_surface};

#[cfg(not(target_os = "macos"))]
mod system {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::path::PathBuf;

    use slint::winit_030::winit::event_loop::ActiveEventLoop;
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use slint::winit_030::{CustomApplicationHandler, EventResult, WinitWindowAccessor};
    pub(super) use smithay_clipboard::drag::Picture;

    use super::{uris, wayland, x11};
    use crate::dragout::{DragEnd, DragOut};

    type Done = Box<dyn FnOnce(DragEnd)>;

    thread_local! {
        /// The drags that are not over, which the other threads know by number.
        static DONE: RefCell<HashMap<u64, Done>> = RefCell::default();
        static LAST: Cell<u64> = const { Cell::new(0) };
    }

    fn begun(done: Done) -> u64 {
        let id = LAST.get() + 1;
        LAST.set(id);
        DONE.with_borrow_mut(|all| all.insert(id, done));
        id
    }

    /// A drag is over. From any thread.
    pub(super) fn ended(id: u64, end: DragEnd) {
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(done) = DONE.with_borrow_mut(|all| all.remove(&id)) {
                done(end);
            }
        });
    }

    /// Whether winit chooses Wayland: it asks the same.
    fn on_wayland() -> bool {
        ["WAYLAND_DISPLAY", "WAYLAND_SOCKET"]
            .iter()
            .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
    }

    /// Whether files can be dropped on a window.
    pub(crate) fn can_drop() -> bool {
        !on_wayland() || wayland::available()
    }

    /// What Slint's event loop is to call: it lets go of winit's connection in time.
    pub(crate) struct Leaving;

    impl Leaving {
        /// To be called once, before the first window.
        pub(crate) fn new() -> Self {
            wayland::listen();
            Self
        }
    }

    impl CustomApplicationHandler for Leaving {
        fn exiting(&mut self, _: &ActiveEventLoop) -> EventResult {
            wayland::disconnect();
            EventResult::Propagate
        }
    }

    enum Handle {
        /// A pointer to the window's `wl_proxy`.
        Wayland(usize),
        X11(u32),
    }

    fn handle(window: &slint::Window) -> Option<Handle> {
        window
            .with_winit_window(|w| match w.window_handle().ok()?.as_raw() {
                RawWindowHandle::Wayland(handle) => {
                    Some(Handle::Wayland(handle.surface.as_ptr() as usize))
                }
                RawWindowHandle::Xlib(handle) => u32::try_from(handle.window).ok().map(Handle::X11),
                RawWindowHandle::Xcb(handle) => Some(Handle::X11(handle.window.get())),
                _ => None,
            })
            .flatten()
    }

    /// Whether a window has the Wayland `surface`.
    pub(crate) fn has_surface(window: &slint::Window, surface: usize) -> bool {
        matches!(handle(window), Some(Handle::Wayland(own)) if own == surface)
    }

    pub(crate) struct System;

    impl DragOut for System {
        fn available(&self) -> bool {
            can_drop()
        }

        fn start(&self, window: &slint::Window, files: Vec<PathBuf>, picture: Vec<u8>, done: Done) {
            let id = begun(done);
            let list = uris::write(&files);
            let picture = pixels(&picture);
            match handle(window) {
                Some(Handle::Wayland(surface)) => {
                    if wayland::start(id, surface, list, picture.as_ref()) {
                        // The compositor keeps the release to itself.
                        window.dispatch_event(slint::platform::WindowEvent::PointerExited);
                    }
                }
                // winit goes on hearing about the button, and tells Slint.
                Some(Handle::X11(window)) => x11::start(id, window, list, picture),
                None => ended(id, DragEnd::Failed),
            }
        }
    }

    /// Reads a picture that `dragout::picture` made.
    fn pixels(bytes: &[u8]) -> Option<Picture> {
        let mut reader = ::png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .ok()?;
        let mut rgba = vec![0; reader.output_buffer_size()?];
        let frame = reader.next_frame(&mut rgba).ok()?;
        let (width, height) = (
            u16::try_from(frame.width).ok()?,
            u16::try_from(frame.height).ok()?,
        );
        let whole = rgba.len() == usize::from(width) * usize::from(height) * 4;
        (whole && width > 0 && height > 0).then_some(Picture {
            width,
            height,
            rgba,
        })
    }
}
