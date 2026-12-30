//! Dragging in and out on Wayland. The work is done in `crates/smithay-clipboard`, beside the clipboard.

use smithay_clipboard::drag::{self, End, Heard, Picture};

use super::system::ended;
use super::uris;
use crate::dragout::DragEnd;
use crate::drop::DropEvent;

pub use drag::available;
/// To be called before winit closes its connection.
pub use smithay_clipboard::disconnect;

/// Passes on what is heard to the windows.
pub fn listen() {
    // What this machine is called, as a list of files may name it.
    let host = rustix::system::uname().nodename().to_bytes().to_vec();
    drag::listen(move |heard| {
        let (surface, event) = match heard {
            Heard::Over { surface, list } => (surface, DropEvent::Hover(uris::read(&list, &host))),
            Heard::Left { surface } => (surface, DropEvent::Left),
            Heard::Dropped { surface, list } => {
                (surface, DropEvent::Dropped(uris::read(&list, &host)))
            }
            Heard::Ended { id, end } => {
                let end = match end {
                    End::Dropped => DragEnd::Dropped,
                    End::Cancelled => DragEnd::Cancelled,
                    End::Broken => DragEnd::Failed,
                };
                return ended(id, end);
            }
        };
        let _ = slint::invoke_from_event_loop(move || crate::app::dropped_on(surface, event));
    });
}

/// Starts dragging the files of `list` from the window with `surface`. `false` if the button is no longer down, and
/// Slint then hears of its release.
pub fn start(id: u64, surface: usize, list: Vec<u8>, picture: Option<&Picture>) -> bool {
    // SAFETY: the address is from the handle of a live window, asked for in the same callback on the windows' thread,
    // which is the only one that closes windows.
    let started = unsafe { drag::start(id, surface as *mut _, list, picture) };
    if !started {
        ended(id, DragEnd::Cancelled);
    }
    started
}
