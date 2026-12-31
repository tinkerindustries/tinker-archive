//! The windows' side: what is asked of the compositor.

use std::ffi::c_void;
use std::fs::File;
use std::io::{self, PipeWriter, Write};
use std::os::fd::AsFd;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use wayland_client::backend::{Backend, ObjectId};
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::wl_data_device_manager::{DndAction, WlDataDeviceManager};
use wayland_client::protocol::{
    wl_buffer::WlBuffer, wl_compositor::WlCompositor, wl_seat::WlSeat, wl_shm, wl_shm::WlShm,
    wl_surface::WlSurface,
};
use wayland_client::{Connection, Proxy, QueueHandle};
use wayland_protocols::wp::primary_selection::zv1::client::zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1;

use crate::drag::{FILES, Picture};
use crate::pipes::Arrival;
use crate::thread::{Drag, Given, Managers, Seat, Shared, State, TEXT};
use crate::{MOST_TEXT, lock};

/// The first version of the data device in which a source hears how a drag ended.
const ACTIONS: u32 = 3;

pub struct Link {
    connection: Connection,
    queue: QueueHandle<State>,
    managers: Managers,
    /// What shows the picture of a drag.
    canvas: Option<(WlCompositor, WlShm)>,
    shared: Arc<Mutex<Shared>>,
    /// Closing it ends the thread.
    stop: PipeWriter,
    thread: JoinHandle<()>,
}

impl Link {
    /// # Safety
    /// `display` must be a `wl_display` that exists until the link has ended.
    #[allow(unsafe_code)]
    pub unsafe fn new(display: *mut c_void) -> Option<Self> {
        // SAFETY: what the caller promises. `end` waits for the thread, which has the other copies of the connection.
        let backend = unsafe { Backend::from_foreign_display(display.cast()) };
        let connection = Connection::from_backend(backend);
        let (globals, events) = registry_queue_init::<State>(&connection).ok()?;
        let queue = events.handle();
        let managers = Managers {
            data: globals
                .bind::<WlDataDeviceManager, _, _>(&queue, 1..=ACTIONS, ())
                .ok(),
            primary: globals
                .bind::<ZwpPrimarySelectionDeviceManagerV1, _, _>(&queue, 1..=1, ())
                .ok(),
        };
        let compositor = globals.bind(&queue, 1..=4, ()).ok();
        let canvas = compositor.zip(globals.bind(&queue, 1..=1, ()).ok());
        let shared = Arc::default();
        let mut state = State::new(managers.clone(), Arc::clone(&shared));
        for global in globals.contents().clone_list() {
            if global.interface == WlSeat::interface().name {
                state.add_seat(globals.registry(), global.name, global.version, &queue);
            }
        }
        let (stopped, stop) = io::pipe().ok()?;
        let own = connection.clone();
        let thread = std::thread::Builder::new()
            .name("wayland data".to_owned())
            .spawn(move || {
                // It fails when the connection does, and the app ends with that.
                let _ = state.run(events, &own, &stopped);
            })
            .ok()?;
        Some(Self {
            connection,
            queue,
            managers,
            canvas,
            shared,
            stop,
            thread,
        })
    }

    pub fn end(self) {
        drop(self.stop);
        let _ = self.thread.join();
    }

    pub fn can_drag(&self) -> bool {
        let data = self.managers.data.as_ref();
        data.is_some_and(|manager| manager.version() >= ACTIONS)
    }

    /// Asks for what `wanted` finds on the seat that was used last.
    fn ask(&self, wanted: impl FnOnce(&Seat) -> Option<Arrival>) -> Option<Arrival> {
        let arrival = lock(&self.shared).seat().and_then(wanted);
        let _ = self.connection.flush();
        arrival
    }

    pub fn ask_clipboard(&self) -> Option<Arrival> {
        self.ask(|seat| {
            let (offer, kind) = seat.clipboard.as_ref()?;
            Arrival::new(MOST_TEXT, |pipe| {
                offer.receive((*kind).to_owned(), pipe);
            })
        })
    }

    pub fn ask_primary(&self) -> Option<Arrival> {
        self.ask(|seat| {
            let (offer, kind) = seat.selected.as_ref()?;
            Arrival::new(MOST_TEXT, |pipe| {
                offer.receive((*kind).to_owned(), pipe);
            })
        })
    }

    pub fn set_clipboard(&self, text: String) {
        let shared = lock(&self.shared);
        if let Some(manager) = &self.managers.data
            && let Some(seat) = shared.seat()
            && let (Some(device), Some(serial)) = (&seat.data, seat.serial)
        {
            let source = manager.create_data_source(&self.queue, Given::text(text));
            for kind in TEXT {
                source.offer(kind.to_owned());
            }
            device.set_selection(Some(&source), serial);
            let _ = self.connection.flush();
        }
    }

    pub fn set_primary(&self, text: String) {
        let shared = lock(&self.shared);
        if let Some(manager) = &self.managers.primary
            && let Some(seat) = shared.seat()
            && let (Some(device), Some(serial)) = (&seat.primary, seat.serial)
        {
            let source = manager.create_source(&self.queue, Given::text(text));
            for kind in TEXT {
                source.offer(kind.to_owned());
            }
            device.set_selection(Some(&source), serial);
            let _ = self.connection.flush();
        }
    }

    /// See [`crate::drag::start`].
    ///
    /// # Safety
    /// `surface` must be the `wl_surface` of a window that exists until this returns.
    #[allow(unsafe_code)]
    pub unsafe fn start_drag(
        &self,
        id: u64,
        surface: *mut c_void,
        list: Vec<u8>,
        picture: Option<&Picture>,
    ) -> Option<()> {
        let manager = self.managers.data.as_ref().filter(|_| self.can_drag())?;
        // SAFETY: what the caller promises.
        let surface = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.cast()) };
        let surface = WlSurface::from_id(&self.connection, surface.ok()?).ok()?;
        let icon = picture.and_then(|picture| self.icon(picture));
        // Held until the drag is known, so that the thread does not hear of its end before that.
        let mut shared = lock(&self.shared);
        let pressed = shared
            .seats
            .iter()
            .find_map(|seat| Some((seat.data.clone()?, seat.pressed?)));
        let Some((device, serial)) = pressed else {
            if let Some((surface, buffer)) = icon {
                surface.destroy();
                buffer.destroy();
            }
            return None;
        };
        let source = manager.create_data_source(&self.queue, Given::files(id, list));
        source.offer(FILES.to_owned());
        source.set_actions(DndAction::Copy);
        device.start_drag(
            Some(&source),
            &surface,
            icon.as_ref().map(|(icon, _)| icon),
            serial,
        );
        // A surface takes its picture once it is a drag's.
        let icon = icon.map(|(surface, buffer)| {
            surface.attach(Some(&buffer), 0, 0);
            surface.damage(0, 0, i32::MAX, i32::MAX);
            surface.commit();
            surface
        });
        shared.drags.push(Drag::new(id, source, icon));
        let _ = self.connection.flush();
        Some(())
    }

    fn icon(&self, picture: &Picture) -> Option<(WlSurface, WlBuffer)> {
        let (compositor, shm) = self.canvas.as_ref()?;
        let (width, height) = (i32::from(picture.width), i32::from(picture.height));
        let pixels = premultiplied(&picture.rgba);
        let size = i32::try_from(pixels.len()).ok()?;
        if size == 0 || width.checked_mul(height)?.checked_mul(4)? != size {
            return None;
        }
        let memory = rustix::fs::memfd_create("drag", rustix::fs::MemfdFlags::CLOEXEC).ok()?;
        let mut memory = File::from(memory);
        memory.write_all(&pixels).ok()?;
        let pool = shm.create_pool(memory.as_fd(), size, &self.queue, ());
        let format = wl_shm::Format::Argb8888;
        let buffer = pool.create_buffer(0, width, height, width * 4, format, &self.queue, ());
        pool.destroy();
        Some((compositor.create_surface(&self.queue, ()), buffer))
    }
}

/// In the order and with the alpha that `Argb8888` has.
fn premultiplied(rgba: &[u8]) -> Vec<u8> {
    rgba.as_chunks()
        .0
        .iter()
        .flat_map(|&[r, g, b, a]| {
            let times_alpha = |c: u8| (u16::from(c) * u16::from(a) / 255) as u8;
            [times_alpha(b), times_alpha(g), times_alpha(r), a]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_picture_is_turned_into_the_compositors_format() {
        let rgba = [1, 2, 3, 255, 200, 100, 50, 0, 200, 100, 50, 128, 9];
        assert_eq!(
            super::premultiplied(&rgba),
            [3, 2, 1, 255, 0, 0, 0, 0, 25, 50, 100, 128]
        );
    }
}
