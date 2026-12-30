//! The clipboard and drag and drop on Wayland, on winit's own connection.
//!
//! This is not the crate of the same name on crates.io, which has only the clipboard. Slint calls that one, and the
//! workspace's Cargo.toml puts this one in its place. [`Clipboard`] is what Slint uses. [`drag`] is what the app uses.
//!
//! Both need the program's data device, and there can be only one that works everywhere: of several, GNOME tells the
//! newest about a drag and KDE the oldest, and GNOME takes the clipboard from the others.
//!
//! A drag reaches the program that owns the surface, so a connection of our own would hear nothing. A connection may
//! have several event queues, and ours has a seat, a pointer and a keyboard of its own. A thread reads it. What the
//! windows' thread asks for is sent from there at once.

#![cfg(all(unix, not(target_os = "macos")))]

use std::ffi::c_void;
use std::io;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

mod link;
mod pipes;
mod thread;

use link::Link;
use pipes::Arrival;

/// How long the windows wait for the clipboard's text, and the most of it that is read.
const PASTE: Duration = Duration::from_secs(2);
const MOST_TEXT: usize = 8 << 20;

static LINK: Mutex<Option<Link>> = Mutex::new(None);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Lets go of the connection. To be called before winit closes it. The clipboard is empty from then on.
pub fn disconnect() {
    let link = lock(&LINK).take();
    if let Some(link) = link {
        link.end();
    }
}

/// What Slint uses, with the names and types of the original.
#[derive(Debug)]
pub struct Clipboard(());

impl Clipboard {
    /// Joins the connection of `display`.
    ///
    /// # Safety
    /// `display` must be a `wl_display` that exists until this is dropped or [`disconnect`] is called.
    #[allow(unsafe_code)]
    pub unsafe fn new(display: *mut c_void) -> Self {
        // SAFETY: what the caller promises. Ending the link drops everything that was made from the display.
        let link = unsafe { Link::new(display) };
        *lock(&LINK) = link;
        Self(())
    }

    pub fn load(&self) -> io::Result<String> {
        load(Link::ask_clipboard)
    }

    pub fn store<T: Into<String>>(&self, text: T) {
        if let Some(link) = &*lock(&LINK) {
            link.set_clipboard(text.into());
        }
    }

    pub fn load_primary(&self) -> io::Result<String> {
        load(Link::ask_primary)
    }

    pub fn store_primary<T: Into<String>>(&self, text: T) {
        if let Some(link) = &*lock(&LINK) {
            link.set_primary(text.into());
        }
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        disconnect();
    }
}

fn load(ask: impl FnOnce(&Link) -> Option<Arrival>) -> io::Result<String> {
    let text = lock(&LINK).as_ref().and_then(ask);
    let mut text = text.ok_or_else(|| io::Error::other("the clipboard has no text"))?;
    let until = Instant::now() + PASTE;
    while text.wait(until) {
        if text.read() {
            let text = String::from_utf8_lossy(&text.bytes);
            return Ok(text.replace("\r\n", "\n").replace('\r', "\n"));
        }
    }
    Err(io::ErrorKind::TimedOut.into())
}

/// Files dragged in and out. They are lists of type `text/uri-list`, which the app reads and writes.
pub mod drag {
    use std::ffi::c_void;
    use std::sync::OnceLock;

    use super::{LINK, lock};

    pub(crate) const FILES: &str = "text/uri-list";

    /// How a drag out ended.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum End {
        Dropped,
        Cancelled,
        /// It was dropped and then given up. The other program may have begun to read the files.
        Broken,
    }

    /// A window is named by the address of its `wl_surface`.
    #[derive(Debug)]
    pub enum Heard {
        /// Files are held over a window. Not told if the other program gives the list only at the drop.
        Over {
            surface: usize,
            list: Vec<u8>,
        },
        /// They left without being dropped, or their list did not come.
        Left {
            surface: usize,
        },
        Dropped {
            surface: usize,
            list: Vec<u8>,
        },
        /// The drag that [`start`] gave this number is over.
        Ended {
            id: u64,
            end: End,
        },
    }

    /// Pixels with straight alpha, four bytes each.
    #[derive(Debug)]
    pub struct Picture {
        pub width: u16,
        pub height: u16,
        pub rgba: Vec<u8>,
    }

    static LISTENER: OnceLock<Box<dyn Fn(Heard) + Send + Sync>> = OnceLock::new();

    /// Says what to call, on this crate's thread or the caller's of [`start`]. Only the first counts.
    pub fn listen(listener: impl Fn(Heard) + Send + Sync + 'static) {
        let _ = LISTENER.set(Box::new(listener));
    }

    pub(crate) fn tell(heard: Heard) {
        if let Some(listener) = LISTENER.get() {
            listener(heard);
        }
    }

    /// Whether files can be dragged in and out: not without a compositor that has drag and drop.
    pub fn available() -> bool {
        lock(&LINK).as_ref().is_some_and(super::Link::can_drag)
    }

    /// Starts dragging the files of `list` from the window with `surface`. `false` if the button is not down there, and
    /// nothing is told of this drag then. Otherwise the compositor keeps the button's release to itself.
    ///
    /// # Safety
    /// `surface` must be the `wl_surface` of a window that exists until this returns.
    #[allow(unsafe_code)]
    pub unsafe fn start(
        id: u64,
        surface: *mut c_void,
        list: Vec<u8>,
        picture: Option<&Picture>,
    ) -> bool {
        lock(&LINK).as_ref().is_some_and(|link| {
            // SAFETY: what the caller promises.
            unsafe { link.start_drag(id, surface, list, picture) }.is_some()
        })
    }
}
