//! The thread's side: what the compositor and the other programs say.

use std::collections::VecDeque;
use std::io::{self, PipeReader};
use std::os::fd::OwnedFd;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags};
use wayland_client::backend::WaylandError;
use wayland_client::globals::GlobalListContents;
use wayland_client::protocol::wl_data_device_manager::{DndAction, WlDataDeviceManager};
use wayland_client::protocol::{
    wl_buffer, wl_buffer::WlBuffer, wl_compositor::WlCompositor, wl_data_device,
    wl_data_device::WlDataDevice, wl_data_offer, wl_data_offer::WlDataOffer, wl_data_source,
    wl_data_source::WlDataSource, wl_keyboard, wl_keyboard::WlKeyboard, wl_pointer,
    wl_pointer::WlPointer, wl_registry, wl_registry::WlRegistry, wl_seat, wl_seat::WlSeat,
    wl_shm::WlShm, wl_shm_pool::WlShmPool, wl_surface::WlSurface,
};
use wayland_client::{
    Connection, Dispatch, DispatchError, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop,
    event_created_child,
};
use wayland_protocols::wp::primary_selection::zv1::client::{
    zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1,
    zwp_primary_selection_device_v1::{self, ZwpPrimarySelectionDeviceV1},
    zwp_primary_selection_offer_v1::{self, ZwpPrimarySelectionOfferV1},
    zwp_primary_selection_source_v1::{self, ZwpPrimarySelectionSourceV1},
};

use crate::drag::{End, FILES, Heard, tell};
use crate::lock;
use crate::pipes::{Arrival, Giving, wait};

/// The types of plain text, best first.
pub const TEXT: [&str; 3] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];
/// The most that is read of a list of files.
const MOST_LIST: usize = 8 << 20;
/// How long a list may take to arrive once the files have been dropped.
const ARRIVE: Duration = Duration::from_secs(10);
/// How many programs may be slow to read or to give something at the same time.
const AT_ONCE: usize = 16;
/// `BTN_LEFT` of Linux's `input-event-codes.h`.
const LEFT: u32 = 0x110;

#[derive(Clone)]
pub struct Managers {
    pub data: Option<WlDataDeviceManager>,
    pub primary: Option<ZwpPrimarySelectionDeviceManagerV1>,
}

/// What both threads use.
#[derive(Default)]
pub struct Shared {
    /// The one that was used last is the first.
    pub seats: Vec<Seat>,
    pub drags: Vec<Drag>,
}

impl Shared {
    pub fn seat(&self) -> Option<&Seat> {
        self.seats.first()
    }

    fn known(&mut self, name: u32) -> Option<&mut Seat> {
        self.seats.iter_mut().find(|seat| seat.name == name)
    }

    /// A key or a button of seat `name` was pressed.
    fn used(&mut self, name: u32, serial: u32) -> Option<&mut Seat> {
        let at = self.seats.iter().position(|seat| seat.name == name)?;
        self.seats[..=at].rotate_right(1);
        let seat = self.seats.first_mut()?;
        seat.serial = Some(serial);
        Some(seat)
    }
}

pub struct Seat {
    name: u32,
    seat: WlSeat,
    pointer: Option<WlPointer>,
    keyboard: Option<WlKeyboard>,
    pub data: Option<WlDataDevice>,
    pub primary: Option<ZwpPrimarySelectionDeviceV1>,
    /// Of the last press, which setting the clipboard is a consequence of.
    pub serial: Option<u32>,
    /// Of the left button's press, while it is down.
    pub pressed: Option<u32>,
    /// The clipboard, and the type of text to ask for.
    pub clipboard: Option<(WlDataOffer, &'static str)>,
    /// The same for the text that is only selected.
    pub selected: Option<(ZwpPrimarySelectionOfferV1, &'static str)>,
}

impl Seat {
    fn leave(self) {
        if let Some(pointer) = self.pointer
            && pointer.version() >= 3
        {
            pointer.release();
        }
        if let Some(keyboard) = self.keyboard
            && keyboard.version() >= 3
        {
            keyboard.release();
        }
        if let Some(device) = self.data
            && device.version() >= 2
        {
            device.release();
        }
        if let Some(device) = self.primary {
            device.destroy();
        }
        if self.seat.version() >= 5 {
            self.seat.release();
        }
    }
}

/// What a source gives to those that ask.
pub struct Given {
    bytes: Arc<[u8]>,
    /// The number of the drag, if it is files.
    drag: Option<u64>,
}

impl Given {
    pub fn text(text: String) -> Self {
        Self {
            bytes: text.into_bytes().into(),
            drag: None,
        }
    }

    pub fn files(id: u64, list: Vec<u8>) -> Self {
        Self {
            bytes: list.into(),
            drag: Some(id),
        }
    }

    fn has(&self, kind: &str) -> bool {
        if self.drag.is_some() {
            kind == FILES
        } else {
            TEXT.contains(&kind)
        }
    }
}

/// Files being dragged out.
pub struct Drag {
    id: u64,
    source: WlDataSource,
    icon: Option<WlSurface>,
    fate: Fate,
}

/// What a source has heard of its drag.
#[derive(Clone, Copy, Default)]
struct Fate {
    accepted: bool,
    action: bool,
    dropped: bool,
}

impl Fate {
    /// What it means if the drag is called off now.
    fn cancelled(self) -> End {
        if self.dropped && self.accepted && self.action {
            End::Broken
        } else {
            End::Cancelled
        }
    }
}

impl Drag {
    pub fn new(id: u64, source: WlDataSource, icon: Option<WlSurface>) -> Self {
        Self {
            id,
            source,
            icon,
            fate: Fate::default(),
        }
    }

    fn over(self, end: End) {
        self.source.destroy();
        if let Some(icon) = self.icon {
            icon.destroy();
        }
        tell(Heard::Ended { id: self.id, end });
    }
}

/// Files held over a window, or just dropped on it.
struct Incoming {
    surface: usize,
    offer: WlDataOffer,
    list: Arrival,
    arrived: bool,
    /// When a dropped one is given up.
    until: Option<Instant>,
}

pub struct State {
    managers: Managers,
    shared: Arc<Mutex<Shared>>,
    over: Option<Incoming>,
    dropped: VecDeque<Incoming>,
    giving: VecDeque<Giving>,
}

impl State {
    pub fn new(managers: Managers, shared: Arc<Mutex<Shared>>) -> Self {
        Self {
            managers,
            shared,
            over: None,
            dropped: VecDeque::new(),
            giving: VecDeque::new(),
        }
    }

    /// Until the other end of `stopped` is closed.
    pub fn run(
        &mut self,
        mut events: EventQueue<Self>,
        connection: &Connection,
        stopped: &PipeReader,
    ) -> Result<(), DispatchError> {
        loop {
            events.dispatch_pending(self)?;
            self.exchange();
            unless_busy(connection.flush())?;
            // None if there is more to dispatch.
            let Some(guard) = events.prepare_read() else {
                continue;
            };
            let ready = {
                let display = guard.connection_fd();
                let mut on = vec![
                    PollFd::new(&display, PollFlags::IN),
                    PollFd::new(stopped, PollFlags::IN),
                ];
                let reading = self.over.iter().chain(&self.dropped);
                on.extend(
                    reading
                        .filter(|incoming| !incoming.arrived)
                        .map(|incoming| PollFd::new(&incoming.list.pipe, PollFlags::IN)),
                );
                on.extend(
                    self.giving
                        .iter()
                        .map(|giving| PollFd::new(&giving.pipe, PollFlags::OUT)),
                );
                let next = self.dropped.iter().filter_map(|one| one.until).min();
                let most = next.map(|at| at.saturating_duration_since(Instant::now()));
                wait(&mut on, most).map_err(WaylandError::Io)?;
                if !on[1].revents().is_empty() {
                    return Ok(());
                }
                !on[0].revents().is_empty()
            };
            if ready {
                // Winit's thread may have read it first.
                unless_busy(guard.read().map(drop))?;
            }
        }
    }

    /// Moves what can be moved to and from other programs.
    fn exchange(&mut self) {
        self.giving.retain_mut(|giving| !giving.write());
        if let Some(over) = &mut self.over
            && !over.arrived
            && over.list.read()
        {
            over.arrived = true;
            tell(Heard::Over {
                surface: over.surface,
                list: over.list.bytes.clone(),
            });
        }
        let now = Instant::now();
        for mut incoming in std::mem::take(&mut self.dropped) {
            incoming.arrived = incoming.arrived || incoming.list.read();
            if incoming.arrived {
                taken(incoming);
            } else if incoming.until.is_none_or(|until| until > now) {
                self.dropped.push_back(incoming);
            } else {
                refused(incoming);
            }
        }
    }

    pub fn add_seat(
        &mut self,
        registry: &WlRegistry,
        name: u32,
        version: u32,
        queue: &QueueHandle<Self>,
    ) {
        let seat: WlSeat = registry.bind(name, version.min(5), queue, name);
        let data = self.managers.data.as_ref();
        let primary = self.managers.primary.as_ref();
        let known = Seat {
            name,
            pointer: None,
            keyboard: None,
            data: data.map(|manager| manager.get_data_device(&seat, queue, name)),
            primary: primary.map(|manager| manager.get_device(&seat, queue, name)),
            serial: None,
            pressed: None,
            clipboard: None,
            selected: None,
            seat,
        };
        lock(&self.shared).seats.push(known);
    }

    fn entered(&mut self, serial: u32, surface: &WlSurface, offer: WlDataOffer) {
        self.left();
        let list = offered(&offer)
            .is_some_and(|offered| offered.files)
            .then(|| {
                Arrival::new(MOST_LIST, |pipe| {
                    offer.receive(FILES.to_owned(), pipe);
                })
            })
            .flatten();
        let Some(list) = list else {
            offer.accept(serial, None);
            offer.destroy();
            return;
        };
        offer.accept(serial, Some(FILES.to_owned()));
        offer.set_actions(DndAction::Copy, DndAction::Copy);
        self.over = Some(Incoming {
            surface: surface.id().as_ptr() as usize,
            offer,
            list,
            arrived: false,
            until: None,
        });
    }

    fn left(&mut self) {
        if let Some(over) = self.over.take() {
            refused(over);
        }
    }

    fn drop_over(&mut self) {
        let Some(mut over) = self.over.take() else {
            return;
        };
        over.until = Some(Instant::now() + ARRIVE);
        if self.dropped.len() == AT_ONCE
            && let Some(oldest) = self.dropped.pop_front()
        {
            refused(oldest);
        }
        self.dropped.push_back(over);
    }

    fn give(&mut self, given: &Given, kind: &str, pipe: OwnedFd) {
        if given.has(kind)
            && let Some(giving) = Giving::new(pipe, given.bytes.clone())
        {
            if self.giving.len() == AT_ONCE {
                self.giving.pop_front();
            }
            self.giving.push_back(giving);
        }
    }
}

/// Files were dropped, and their list is here.
fn taken(incoming: Incoming) {
    // Without an action the compositor would end the whole connection for `finish`.
    let agreed = offered(&incoming.offer).is_some_and(|offered| offered.action);
    if !agreed || incoming.list.bytes.is_empty() {
        refused(incoming);
        return;
    }
    incoming.offer.finish();
    incoming.offer.destroy();
    tell(Heard::Dropped {
        surface: incoming.surface,
        list: incoming.list.bytes,
    });
}

fn refused(incoming: Incoming) {
    incoming.offer.destroy();
    tell(Heard::Left {
        surface: incoming.surface,
    });
}

fn unless_busy(result: Result<(), WaylandError>) -> Result<(), WaylandError> {
    match result {
        Err(WaylandError::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => Ok(()),
        other => other,
    }
}

/// What is known of an offer.
#[derive(Clone, Copy, Debug, Default)]
struct Offered {
    files: bool,
    /// The best type of text, as a place in [`TEXT`].
    text: Option<usize>,
    /// The compositor has chosen an action.
    action: bool,
}

impl Offered {
    fn add(&mut self, kind: &str) {
        self.files |= kind == FILES;
        let new = TEXT.iter().position(|&text| text == kind);
        self.text = match (self.text, new) {
            (Some(old), Some(new)) => Some(old.min(new)),
            (old, new) => old.or(new),
        };
    }

    fn text(self) -> Option<&'static str> {
        TEXT.get(self.text?).copied()
    }
}

type Offers = Mutex<Offered>;

fn offered(offer: &WlDataOffer) -> Option<Offered> {
    offer.data::<Offers>().map(|offered| *lock(offered))
}

fn is_some_action(action: WEnum<DndAction>) -> bool {
    matches!(action, WEnum::Value(action) if !action.is_empty())
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } if interface == WlSeat::interface().name => {
                state.add_seat(registry, name, version, queue);
            }
            wl_registry::Event::GlobalRemove { name } => {
                let mut shared = lock(&state.shared);
                for seat in shared.seats.extract_if(.., |seat| seat.name == name) {
                    seat.leave();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlSeat, u32> for State {
    fn event(
        state: &mut Self,
        _: &WlSeat,
        event: wl_seat::Event,
        &name: &u32,
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(can),
        } = event
        else {
            return;
        };
        let mut shared = lock(&state.shared);
        let Some(known) = shared.known(name) else {
            return;
        };
        // One that is unplugged says nothing more, so a new one is asked for when it comes back.
        if !can.contains(wl_seat::Capability::Pointer) {
            known.pressed = None;
            if let Some(pointer) = known.pointer.take()
                && pointer.version() >= 3
            {
                pointer.release();
            }
        } else if known.pointer.is_none() {
            known.pointer = Some(known.seat.get_pointer(queue, name));
        }
        if !can.contains(wl_seat::Capability::Keyboard) {
            if let Some(keyboard) = known.keyboard.take()
                && keyboard.version() >= 3
            {
                keyboard.release();
            }
        } else if known.keyboard.is_none() {
            known.keyboard = Some(known.seat.get_keyboard(queue, name));
        }
    }
}

impl Dispatch<WlPointer, u32> for State {
    fn event(
        state: &mut Self,
        _: &WlPointer,
        event: wl_pointer::Event,
        &name: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let wl_pointer::Event::Button {
            serial,
            button,
            state: WEnum::Value(pressed),
            ..
        } = event
        else {
            return;
        };
        let pressed = pressed == wl_pointer::ButtonState::Pressed;
        let mut shared = lock(&state.shared);
        let Some(seat) = shared.used(name, serial) else {
            return;
        };
        if button != LEFT {
            return;
        }
        seat.pressed = pressed.then_some(serial);
        if !pressed {
            // During a drag the button is the compositor's. It did not start one that is followed by this.
            for drag in shared.drags.extract_if(.., |drag| !drag.fate.dropped) {
                drag.over(End::Cancelled);
            }
        }
    }
}

impl Dispatch<WlKeyboard, u32> for State {
    fn event(
        state: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        &name: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Key { serial, .. } = event {
            lock(&state.shared).used(name, serial);
        }
    }
}

impl Dispatch<WlDataDevice, u32> for State {
    fn event(
        state: &mut Self,
        _: &WlDataDevice,
        event: wl_data_device::Event,
        &name: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_device::Event::Enter {
                serial,
                surface,
                id: Some(offer),
                ..
            } if offer.version() >= 3 => state.entered(serial, &surface, offer),
            wl_data_device::Event::Leave => state.left(),
            wl_data_device::Event::Drop => state.drop_over(),
            wl_data_device::Event::Selection { id } => {
                let new = id.and_then(|offer| match offered(&offer).and_then(Offered::text) {
                    Some(kind) => Some((offer, kind)),
                    None => {
                        offer.destroy();
                        None
                    }
                });
                let mut shared = lock(&state.shared);
                let Some(seat) = shared.known(name) else {
                    return;
                };
                if let Some((old, _)) = std::mem::replace(&mut seat.clipboard, new) {
                    old.destroy();
                }
            }
            _ => {}
        }
    }

    event_created_child!(State, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, Offers::default()),
    ]);
}

impl Dispatch<WlDataOffer, Offers> for State {
    fn event(
        _: &mut Self,
        _: &WlDataOffer,
        event: wl_data_offer::Event,
        offered: &Offers,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_offer::Event::Offer { mime_type } => lock(offered).add(&mime_type),
            wl_data_offer::Event::Action { dnd_action } => {
                lock(offered).action = is_some_action(dnd_action);
            }
            _ => {}
        }
    }
}

impl Dispatch<WlDataSource, Given> for State {
    fn event(
        state: &mut Self,
        source: &WlDataSource,
        event: wl_data_source::Event,
        given: &Given,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_data_source::Event::Send { mime_type, fd } = event {
            state.give(given, &mime_type, fd);
            return;
        }
        let Some(id) = given.drag else {
            // The clipboard has something else now.
            if matches!(event, wl_data_source::Event::Cancelled) {
                source.destroy();
            }
            return;
        };
        let mut shared = lock(&state.shared);
        let Some(at) = shared.drags.iter().position(|drag| drag.id == id) else {
            return;
        };
        let fate = &mut shared.drags[at].fate;
        match event {
            wl_data_source::Event::Target { mime_type } => fate.accepted = mime_type.is_some(),
            wl_data_source::Event::Action { dnd_action } => {
                fate.action = is_some_action(dnd_action);
            }
            wl_data_source::Event::DndDropPerformed => fate.dropped = true,
            wl_data_source::Event::DndFinished => shared.drags.remove(at).over(End::Dropped),
            wl_data_source::Event::Cancelled => {
                let end = fate.cancelled();
                shared.drags.remove(at).over(end);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpPrimarySelectionDeviceV1, u32> for State {
    fn event(
        state: &mut Self,
        _: &ZwpPrimarySelectionDeviceV1,
        event: zwp_primary_selection_device_v1::Event,
        &name: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let zwp_primary_selection_device_v1::Event::Selection { id } = event else {
            return;
        };
        let new = id.and_then(|offer| {
            let kind = offer.data::<Offers>().and_then(|data| lock(data).text());
            if kind.is_none() {
                offer.destroy();
            }
            Some((offer, kind?))
        });
        let mut shared = lock(&state.shared);
        let Some(seat) = shared.known(name) else {
            return;
        };
        if let Some((old, _)) = std::mem::replace(&mut seat.selected, new) {
            old.destroy();
        }
    }

    event_created_child!(State, ZwpPrimarySelectionDeviceV1, [
        zwp_primary_selection_device_v1::EVT_DATA_OFFER_OPCODE =>
            (ZwpPrimarySelectionOfferV1, Offers::default()),
    ]);
}

impl Dispatch<ZwpPrimarySelectionOfferV1, Offers> for State {
    fn event(
        _: &mut Self,
        _: &ZwpPrimarySelectionOfferV1,
        event: zwp_primary_selection_offer_v1::Event,
        offered: &Offers,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_primary_selection_offer_v1::Event::Offer { mime_type } = event {
            lock(offered).add(&mime_type);
        }
    }
}

impl Dispatch<ZwpPrimarySelectionSourceV1, Given> for State {
    fn event(
        state: &mut Self,
        source: &ZwpPrimarySelectionSourceV1,
        event: zwp_primary_selection_source_v1::Event,
        given: &Given,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_primary_selection_source_v1::Event::Send { mime_type, fd } => {
                state.give(given, &mime_type, fd);
            }
            zwp_primary_selection_source_v1::Event::Cancelled => source.destroy(),
            _ => {}
        }
    }
}

impl Dispatch<WlBuffer, ()> for State {
    fn event(
        _: &mut Self,
        buffer: &WlBuffer,
        _: wl_buffer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // The compositor has done with it, and it is not used twice.
        buffer.destroy();
    }
}

delegate_noop!(State: ignore WlDataDeviceManager);
delegate_noop!(State: ignore ZwpPrimarySelectionDeviceManagerV1);
delegate_noop!(State: ignore WlCompositor);
delegate_noop!(State: ignore WlSurface);
delegate_noop!(State: ignore WlShm);
delegate_noop!(State: ignore WlShmPool);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_best_type_of_text_is_asked_for() {
        let mut offered = Offered::default();
        for (kind, best) in [
            ("image/png", None),
            ("text/plain", Some("text/plain")),
            ("text/plain;charset=utf-8", Some("text/plain;charset=utf-8")),
            ("UTF8_STRING", Some("text/plain;charset=utf-8")),
        ] {
            offered.add(kind);
            assert_eq!(offered.text(), best);
            assert!(!offered.files);
        }
        offered.add(FILES);
        assert!(offered.files);
    }

    #[test]
    fn a_source_gives_only_what_it_has() {
        let files = Given::files(1, b"file:///a\r\n".to_vec());
        assert!(files.has(FILES) && !files.has("text/plain"));
        let text = Given::text("a".to_owned());
        assert!(text.has("text/plain") && !text.has(FILES));
    }

    #[test]
    fn only_a_drop_that_was_taken_can_break() {
        let mut fate = Fate {
            accepted: true,
            action: true,
            dropped: false,
        };
        assert_eq!(fate.cancelled(), End::Cancelled);
        fate.dropped = true;
        assert_eq!(fate.cancelled(), End::Broken);
        fate.action = false;
        assert_eq!(fate.cancelled(), End::Cancelled, "let go over nothing");
    }
}
