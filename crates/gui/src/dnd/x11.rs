//! Dragging out on X11, on a connection and a thread of its own.
//!
//! winit's connection holds the pointer for as long as the button is down, so it cannot be grabbed here. The pointer is
//! asked for instead, many times a second. winit hears of the release as of any other.

use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::errors::{ReplyError, ReplyOrIdError};
use x11rb::protocol::Event;
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, CLIENT_MESSAGE_EVENT, ChangeWindowAttributesAux, ClientMessageEvent,
    ClipOrdering, ConfigureWindowAux, ConnectionExt as _, CreateGCAux, CreateWindowAux, EventMask,
    GrabMode, ImageFormat, ImageOrder, KeyButMask, ModMask, PropMode, Rectangle,
    SELECTION_NOTIFY_EVENT, SelectionNotifyEvent, SelectionRequestEvent, StackMode, Window,
    WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use super::system::{Picture, ended};
use super::xdnd::{Drag, OLDEST, Say, Source, Target, VERSION};
use crate::dragout::DragEnd;

/// How often the pointer is looked at.
const LOOK: Duration = Duration::from_millis(10);
/// How often the time limits are looked at, once the button is up.
const WAIT: Duration = Duration::from_secs(1);
/// How deep windows are looked into.
const DEPTH: usize = 32;
/// The picture's place from the pointer.
const BESIDE: i16 = 12;
const ESCAPE: u32 = 0xff1b;

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        XdndAware,
        XdndProxy,
        XdndSelection,
        XdndEnter,
        XdndPosition,
        XdndStatus,
        XdndLeave,
        XdndDrop,
        XdndFinished,
        XdndActionCopy,
        TARGETS,
        TIMESTAMP,
        FILES: b"text/uri-list",
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_DND,
    }
}

/// Starts dragging the files of `list` from `window`, while the button is down.
pub fn start(id: u64, window: Window, list: Vec<u8>, picture: Option<Picture>) {
    let spawned = std::thread::Builder::new()
        .name("drag".to_owned())
        .spawn(move || {
            let end = run(window, &list, picture.as_ref()).unwrap_or(DragEnd::Failed);
            ended(id, end);
        });
    if spawned.is_err() {
        ended(id, DragEnd::Failed);
    }
}

fn run(
    window: Window,
    list: &[u8],
    picture: Option<&Picture>,
) -> Result<DragEnd, Box<dyn std::error::Error>> {
    let (connection, _) = x11rb::connect(None)?;
    // The list goes in one piece: this server takes no larger one.
    if list.len() + 64 > connection.maximum_request_bytes() {
        return Ok(DragEnd::Failed);
    }
    let root = connection.get_geometry(window)?.reply()?.root;
    let atoms = Atoms::new(&connection)?.reply()?;
    let own = connection.generate_id()?;
    connection.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        own,
        root,
        -1,
        -1,
        1,
        1,
        0,
        WindowClass::INPUT_OUTPUT,
        x11rb::COPY_FROM_PARENT,
        &CreateWindowAux::new()
            .override_redirect(1)
            .event_mask(EventMask::PROPERTY_CHANGE),
    )?;
    let clock = Clock::read(&connection, own)?;
    connection.set_selection_owner(own, atoms.XdndSelection, clock.start)?;
    if connection
        .get_selection_owner(atoms.XdndSelection)?
        .reply()?
        .owner
        != own
    {
        return Ok(DragEnd::Failed);
    }
    let session = Session {
        source: Source {
            window: own,
            files: atoms.FILES,
            copy: atoms.XdndActionCopy,
        },
        connection,
        root,
        atoms,
        clock,
        list,
    };
    session.watch_escape()?;
    // A drag without its picture is still a drag.
    let shown = picture.and_then(|picture| session.show(picture).ok().flatten());
    session.run(shown)
}

/// The server's time, which other clients compare.
struct Clock {
    start: u32,
    read: Instant,
}

impl Clock {
    /// A change to a property of our own `window` is reported with the time.
    fn read(connection: &RustConnection, window: Window) -> Result<Self, ReplyOrIdError> {
        connection.change_property8(
            PropMode::APPEND,
            window,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            &[],
        )?;
        connection.flush()?;
        loop {
            if let Event::PropertyNotify(event) = connection.wait_for_event()? {
                return Ok(Self {
                    start: event.time,
                    read: Instant::now(),
                });
            }
        }
    }

    /// Never later than the server's own.
    fn now(&self) -> u32 {
        self.start
            .wrapping_add(self.read.elapsed().as_millis() as u32)
    }
}

struct Session<'a> {
    connection: RustConnection,
    root: Window,
    atoms: Atoms,
    source: Source,
    clock: Clock,
    list: &'a [u8],
}

impl Session<'_> {
    fn run(&self, picture: Option<Window>) -> Result<DragEnd, Box<dyn std::error::Error>> {
        let mut drag = Drag::default();
        let mut last = None;
        loop {
            if !drag.is_released() {
                let pointer = self.connection.query_pointer(self.root)?.reply()?;
                let at = (pointer.root_x, pointer.root_y);
                if !pointer.same_screen {
                    drag.moved(None, at);
                } else if pointer.child == x11rb::NONE {
                    drag.moved(self.aware(self.root)?, at);
                } else {
                    drag.moved(self.target(pointer.child)?, at);
                }
                if let Some(picture) = picture
                    && last.replace(at) != Some(at)
                {
                    self.connection.configure_window(
                        picture,
                        &ConfigureWindowAux::new()
                            .x(i32::from(at.0.saturating_add(BESIDE)))
                            .y(i32::from(at.1.saturating_add(BESIDE)))
                            .stack_mode(StackMode::ABOVE),
                    )?;
                    self.connection.map_window(picture)?;
                }
                if !pointer.mask.contains(KeyButMask::BUTTON1) {
                    drag.released();
                    if let Some(picture) = picture {
                        self.connection.unmap_window(picture)?;
                    }
                }
            }
            while let Some((target, say)) = drag.next(Instant::now()) {
                self.say(target, say)?;
            }
            self.connection.flush()?;
            if let Some(end) = drag.end() {
                return Ok(end);
            }
            // The connection keeps events that came with a reply, which `sleep` would not notice.
            let mut quiet = true;
            while let Some(event) = self.connection.poll_for_event()? {
                self.heard(&event, &mut drag)?;
                quiet = false;
            }
            if quiet {
                self.sleep(if drag.is_released() { WAIT } else { LOOK })?;
            }
        }
    }

    /// Until something is heard, or for `most`.
    fn sleep(&self, most: Duration) -> Result<(), rustix::io::Errno> {
        let time = Timespec {
            tv_sec: most.as_secs().cast_signed(),
            tv_nsec: most.subsec_nanos().into(),
        };
        match poll(
            &mut [PollFd::new(self.connection.stream(), PollFlags::IN)],
            Some(&time),
        ) {
            Ok(_) | Err(rustix::io::Errno::INTR) => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn heard(&self, event: &Event, drag: &mut Drag) -> Result<(), ReplyOrIdError> {
        match event {
            // An answer from a target, which may be from any program: only the drag's own target is believed.
            Event::ClientMessage(event) if event.format == 32 => {
                let [from, flags, ..] = event.data.as_data32();
                if event.type_ == self.atoms.XdndStatus {
                    drag.status(from, flags & 1 != 0);
                } else if event.type_ == self.atoms.XdndFinished {
                    drag.finished(from, flags & 1 != 0);
                }
            }
            Event::SelectionRequest(event) => self.give(event)?,
            // Only Escape is grabbed.
            Event::KeyPress(_) => drag.cancel(),
            _ => {}
        }
        Ok(())
    }

    /// Hands over the list, or says what there is.
    fn give(&self, request: &SelectionRequestEvent) -> Result<(), ReplyOrIdError> {
        let atoms = &self.atoms;
        // An old client names no property.
        let property = if request.property == x11rb::NONE {
            request.target
        } else {
            request.property
        };
        let (to, replace) = (request.requestor, PropMode::REPLACE);
        let ours = request.selection == atoms.XdndSelection;
        let given = ours
            && if request.target == atoms.FILES {
                self.connection
                    .change_property8(replace, to, property, atoms.FILES, self.list)?;
                true
            } else if request.target == atoms.TARGETS {
                let all = [atoms.TARGETS, atoms.TIMESTAMP, atoms.FILES];
                self.connection
                    .change_property32(replace, to, property, AtomEnum::ATOM, &all)?;
                true
            } else if request.target == atoms.TIMESTAMP {
                self.connection.change_property32(
                    replace,
                    to,
                    property,
                    AtomEnum::INTEGER,
                    &[self.clock.start],
                )?;
                true
            } else {
                false
            };
        self.connection.send_event(
            false,
            to,
            EventMask::NO_EVENT,
            SelectionNotifyEvent {
                response_type: SELECTION_NOTIFY_EVENT,
                sequence: 0,
                time: request.time,
                requestor: to,
                selection: request.selection,
                target: request.target,
                property: if given { property } else { x11rb::NONE },
            },
        )?;
        Ok(())
    }

    fn say(&self, target: Target, say: Say) -> Result<(), ReplyOrIdError> {
        let kind = match say {
            Say::Enter => self.atoms.XdndEnter,
            Say::Position(..) => self.atoms.XdndPosition,
            Say::Leave => self.atoms.XdndLeave,
            Say::Drop => self.atoms.XdndDrop,
        };
        let numbers = self.source.message(target, say, self.clock.now());
        self.connection.send_event(
            false,
            target.hears,
            EventMask::NO_EVENT,
            ClientMessageEvent {
                response_type: CLIENT_MESSAGE_EVENT,
                format: 32,
                sequence: 0,
                window: target.window,
                type_: kind,
                data: numbers.into(),
            },
        )?;
        Ok(())
    }

    /// The first window under the pointer, from `window` inwards, that takes drops.
    fn target(&self, mut window: Window) -> Result<Option<Target>, ReplyOrIdError> {
        for _ in 0..DEPTH {
            if let Some(target) = self.aware(window)? {
                return Ok(Some(target));
            }
            let inner = self.connection.query_pointer(window)?.reply();
            window = match there(inner)? {
                Some(pointer) if pointer.child != x11rb::NONE => pointer.child,
                _ => return Ok(None),
            };
        }
        Ok(None)
    }

    fn aware(&self, window: Window) -> Result<Option<Target>, ReplyOrIdError> {
        let atoms = &self.atoms;
        // A window may name another to hear for it. That one names itself, or it is left over from a program that ended.
        let hears = match self.number(window, atoms.XdndProxy, AtomEnum::WINDOW.into())? {
            Some(proxy)
                if self.number(proxy, atoms.XdndProxy, AtomEnum::WINDOW.into())? == Some(proxy) =>
            {
                proxy
            }
            _ => window,
        };
        let version = self.number(hears, atoms.XdndAware, AtomEnum::ANY.into())?;
        Ok(version
            .filter(|&version| version >= OLDEST)
            .map(|version| Target {
                window,
                hears,
                version: version.min(VERSION),
            }))
    }

    /// The first number of a property.
    fn number(
        &self,
        window: Window,
        property: Atom,
        kind: Atom,
    ) -> Result<Option<u32>, ReplyOrIdError> {
        let reply = self
            .connection
            .get_property(false, window, property, kind, 0, 1)?
            .reply();
        Ok(there(reply)?.and_then(|reply| reply.value32()?.next()))
    }

    /// Hears Escape, and keeps it from the window that has the keyboard, until the connection closes.
    fn watch_escape(&self) -> Result<(), ReplyOrIdError> {
        let setup = self.connection.setup();
        let (first, count) = (
            setup.min_keycode,
            setup.max_keycode.saturating_sub(setup.min_keycode),
        );
        let map = self
            .connection
            .get_keyboard_mapping(first, count.saturating_add(1))?
            .reply()?;
        let row = usize::from(map.keysyms_per_keycode).max(1);
        for (code, symbols) in (first..=u8::MAX).zip(map.keysyms.chunks(row)) {
            if symbols.first() == Some(&ESCAPE) {
                // By name, because a window manager that has Alt+Escape makes the server refuse `ANY`. Caps Lock and Num
                // Lock do not count.
                let none = ModMask::from(0_u16);
                for locks in [
                    none,
                    ModMask::LOCK,
                    ModMask::M2,
                    ModMask::LOCK | ModMask::M2,
                ] {
                    let asynchronous = GrabMode::ASYNC;
                    self.connection.grab_key(
                        false,
                        self.root,
                        locks,
                        code,
                        asynchronous,
                        asynchronous,
                    )?;
                }
            }
        }
        Ok(())
    }

    /// Makes the window that shows the picture. `None` on a screen that cannot show it simply.
    fn show(&self, picture: &Picture) -> Result<Option<Window>, ReplyOrIdError> {
        let connection = &self.connection;
        let setup = connection.setup();
        let Some(screen) = setup.roots.iter().find(|screen| screen.root == self.root) else {
            return Ok(None);
        };
        let plain = setup.pixmap_formats.iter().any(|format| {
            format.depth == screen.root_depth
                && format.bits_per_pixel == 32
                && format.scanline_pad == 32
        }) && screen
            .allowed_depths
            .iter()
            .flat_map(|depth| &depth.visuals)
            .any(|visual| {
                visual.visual_id == screen.root_visual
                    && (visual.red_mask, visual.green_mask, visual.blue_mask)
                        == (0xff_0000, 0xff00, 0xff)
            });
        // Without shapes the picture would be what is under the pointer.
        let shapes = connection
            .extension_information(shape::X11_EXTENSION_NAME)?
            .is_some();
        if !plain || !shapes || picture.rgba.len() + 64 > connection.maximum_request_bytes() {
            return Ok(None);
        }
        let little = setup.image_byte_order == ImageOrder::LSB_FIRST;
        let pixels: Vec<u8> = picture
            .rgba
            .as_chunks()
            .0
            .iter()
            .flat_map(|&[r, g, b, _]| if little { [b, g, r, 0] } else { [0, r, g, b] })
            .collect();

        let (width, height) = (picture.width, picture.height);
        let pixmap = connection.generate_id()?;
        connection.create_pixmap(screen.root_depth, pixmap, self.root, width, height)?;
        let context = connection.generate_id()?;
        connection.create_gc(context, pixmap, &CreateGCAux::new())?;
        connection.put_image(
            ImageFormat::Z_PIXMAP,
            pixmap,
            context,
            width,
            height,
            0,
            0,
            0,
            screen.root_depth,
            &pixels,
        )?;
        let window = connection.generate_id()?;
        connection.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            window,
            self.root,
            0,
            0,
            width,
            height,
            0,
            WindowClass::INPUT_OUTPUT,
            x11rb::COPY_FROM_PARENT,
            &CreateWindowAux::new().override_redirect(1).save_under(1),
        )?;
        connection.change_window_attributes(
            window,
            &ChangeWindowAttributesAux::new().background_pixmap(pixmap),
        )?;
        connection.change_property32(
            PropMode::REPLACE,
            window,
            self.atoms._NET_WM_WINDOW_TYPE,
            AtomEnum::ATOM,
            &[self.atoms._NET_WM_WINDOW_TYPE_DND],
        )?;
        let shapes = [
            (shape::SK::BOUNDING, solid(picture)),
            (shape::SK::INPUT, Vec::new()),
        ];
        for (kind, parts) in shapes {
            connection.shape_rectangles(
                shape::SO::SET,
                kind,
                ClipOrdering::YX_BANDED,
                window,
                0,
                0,
                &parts,
            )?;
        }
        Ok(Some(window))
    }
}

/// The runs of a picture that are more than half solid, row by row.
fn solid(picture: &Picture) -> Vec<Rectangle> {
    let mut parts = Vec::new();
    let row = usize::from(picture.width) * 4;
    for (y, pixels) in picture.rgba.chunks_exact(row).enumerate() {
        let mut x = 0;
        for run in pixels
            .as_chunks::<4>()
            .0
            .chunk_by(|a, b| (a[3] > 127) == (b[3] > 127))
        {
            if run[0][3] > 127 {
                parts.push(Rectangle {
                    x: x as i16,
                    y: y as i16,
                    width: run.len() as u16,
                    height: 1,
                });
            }
            x += run.len();
        }
    }
    parts
}

/// Another program's window may be gone by the time it is asked about.
fn there<T>(reply: Result<T, ReplyError>) -> Result<Option<T>, ReplyOrIdError> {
    match reply {
        Ok(reply) => Ok(Some(reply)),
        Err(ReplyError::X11Error(_)) => Ok(None),
        Err(ReplyError::ConnectionError(error)) => Err(error.into()),
    }
}
