//! A second X11 client acts as the file manager: it speaks XDND to the window, serving the
//! `text/uri-list` as real file managers do. No pointer is moved and nothing is grabbed.

use std::error::Error;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use gui_spike::AppWindow;
use slint::ComponentHandle;
use slint::winit_030::WinitWindowAccessor;
use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use x11rb::CURRENT_TIME;
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageEvent, ConnectionExt, CreateWindowAux, EventMask, PropMode,
    SELECTION_NOTIFY_EVENT, SelectionNotifyEvent, WindowClass,
};
use x11rb::wrapper::ConnectionExt as _;

pub const NAME: &str = "second X11 client speaking XDND 5";

pub fn inject(ui: &AppWindow, files: &[PathBuf]) -> Result<(), String> {
    let target = ui
        .window()
        .with_winit_window(|w| match w.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Xlib(h)) => Some(h.window as u32),
            Ok(RawWindowHandle::Xcb(h)) => Some(h.window.get()),
            _ => None,
        })
        .flatten()
        .ok_or("not an X11 window; run with WAYLAND_DISPLAY unset")?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut source = Command::new(exe)
        .args(["drop", "--source"])
        .arg(target.to_string())
        .args(files)
        .spawn()
        .map_err(|e| e.to_string())?;
    // The window has to keep running while the source drags, so wait elsewhere.
    std::thread::spawn(move || source.wait());
    Ok(())
}

fn uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) {
            uri.push(byte as char);
        } else {
            uri += &format!("%{byte:02X}");
        }
    }
    uri
}

/// The child process: `drop --source <window> <files>...`
pub fn source_process(args: &[String]) {
    // The program name, `drop`, `--source` and the window come first.
    let files: Vec<PathBuf> = std::env::args_os().skip(4).map(PathBuf::from).collect();
    let target: u32 = args.first().and_then(|a| a.parse().ok()).unwrap_or(0);
    if let Err(e) = drag(target, &files) {
        println!("FAIL        drop source: {e}");
    }
}

fn drag(target: u32, files: &[PathBuf]) -> Result<(), Box<dyn Error>> {
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let atom = |name: &str| -> Result<u32, Box<dyn Error>> {
        Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
    };
    let (aware, enter, position) = (
        atom("XdndAware")?,
        atom("XdndEnter")?,
        atom("XdndPosition")?,
    );
    let (status, drop, finished) = (
        atom("XdndStatus")?,
        atom("XdndDrop")?,
        atom("XdndFinished")?,
    );
    let (selection, copy, uri_list) = (
        atom("XdndSelection")?,
        atom("XdndActionCopy")?,
        atom("text/uri-list")?,
    );

    let version = conn
        .get_property(false, target, aware, AtomEnum::ANY, 0, 1)?
        .reply()?;
    if version.value.is_empty() {
        return Err("the window does not say XdndAware".into());
    }
    let source = conn.generate_id()?;
    conn.create_window(
        0,
        source,
        root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new(),
    )?;
    conn.set_selection_owner(source, selection, CURRENT_TIME)?;
    let send = |kind: u32, data: [u32; 5]| -> Result<(), Box<dyn Error>> {
        let message = ClientMessageEvent::new(32, target, kind, data);
        conn.send_event(false, target, EventMask::NO_EVENT, message)?;
        conn.flush()?;
        Ok(())
    };
    let list: String = files.iter().map(|f| uri(f) + "\r\n").collect();

    send(enter, [source, 5 << 24, uri_list, 0, 0])?;
    send(position, [source, 0, (100 << 16) | 100, CURRENT_TIME, copy])?;

    let deadline = Instant::now() + Duration::from_secs(3);
    let (mut served_at, mut dropped, mut accepted) = (None::<Instant>, false, false);
    while Instant::now() < deadline {
        match conn.poll_for_event()? {
            Some(Event::SelectionRequest(request)) => {
                conn.change_property8(
                    PropMode::REPLACE,
                    request.requestor,
                    request.property,
                    request.target,
                    list.as_bytes(),
                )?;
                let notify = SelectionNotifyEvent {
                    response_type: SELECTION_NOTIFY_EVENT,
                    sequence: 0,
                    time: request.time,
                    requestor: request.requestor,
                    selection: request.selection,
                    target: request.target,
                    property: request.property,
                };
                conn.send_event(false, request.requestor, EventMask::NO_EVENT, notify)?;
                conn.flush()?;
                served_at = Some(Instant::now());
            }
            Some(Event::ClientMessage(message)) if message.type_ == status => {
                accepted = message.data.as_data32()[1] & 1 == 1;
            }
            Some(Event::ClientMessage(message)) if message.type_ == finished => {
                println!("INFO        drag source: XdndFinished, position accepted {accepted}");
                return Ok(());
            }
            Some(_) => {}
            None => std::thread::sleep(Duration::from_millis(5)),
        }
        // A moment for the window to read the list, as a pointer hovering would give it.
        if !dropped && served_at.is_some_and(|t| t.elapsed() > Duration::from_millis(100)) {
            send(drop, [source, 0, CURRENT_TIME, 0, 0])?;
            dropped = true;
        }
    }
    Err(format!(
        "timed out; list asked for: {}, dropped: {dropped}",
        served_at.is_some()
    )
    .into())
}
