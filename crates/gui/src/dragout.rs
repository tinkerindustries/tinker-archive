//! Dragging files out of a window (docs/design/gui.md, section 8), and the folder they are staged in.
//!
//! The system's drag is from spike tests 2 and 4 (docs/design/gui-spike.md). This is the file that should change when
//! Slint moves to a winit with drag and drop.
//!
//! On Windows `drag::start_drag` runs OLE's own message loop and only returns when the drag is over. Every line of the
//! app's code runs inside one of winit's event handlers, and winit holds back new events while one runs, so a drag
//! started from a Slint callback freezes the window. The way out is to post a message to our own window and start the
//! drag from a window subclass, outside winit's handler. OLE also eats the button release, so one is posted after it.

use std::cell::Cell;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use slint::ComponentHandle;

use crate::ui;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragEnd {
    /// Something accepted the files, or so the system says.
    Dropped,
    Cancelled,
    /// The system's call failed, which on Windows can still follow a drop.
    Failed,
}

/// The system's drag, or a test's.
pub trait DragOut {
    /// Whether it can be done now. Not where the compositor has no drag and drop.
    fn available(&self) -> bool {
        true
    }

    /// Starts dragging `files`, which exist, with `picture` (a PNG) under the pointer. To be called while the button is
    /// down. Returns at once; `done` runs on the windows' thread.
    fn start(
        &self,
        window: &slint::Window,
        files: Vec<PathBuf>,
        picture: Vec<u8>,
        done: Box<dyn FnOnce(DragEnd)>,
    );
}

/// What this system can drag out with.
pub fn system() -> Option<Rc<dyn DragOut>> {
    #[cfg(any(windows, target_os = "macos"))]
    return Some(Rc::new(platform::System));
    #[cfg(all(unix, not(target_os = "macos")))]
    return Some(Rc::new(crate::dnd::System));
    #[cfg(not(any(windows, unix)))]
    None
}

/// The size of the picture under the pointer, in logical pixels.
const PICTURE: (f32, f32) = (240.0, 36.0);

/// The item's icon with its name, as a PNG (docs/design/gui.md, section 8). A plain square if it cannot be drawn.
pub(crate) fn picture(name: &str, folder: bool) -> Vec<u8> {
    let drawn = ui::DragPicture::new().ok().and_then(|picture| {
        picture.set_name(name.into());
        picture.set_folder(folder);
        picture
            .window()
            .set_size(slint::LogicalSize::new(PICTURE.0, PICTURE.1));
        let pixels = picture.window().take_snapshot().ok()?;
        png(pixels.width(), pixels.height(), pixels.as_bytes())
    });
    drawn
        .or_else(|| png(24, 24, &[0x2e, 0x78, 0x5b, 0xff].repeat(24 * 24)))
        .unwrap_or_default()
}

fn png(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut encoder = ::png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(::png::ColorType::Rgba);
    encoder.set_depth(::png::BitDepth::Eight);
    encoder.write_header().ok()?.write_image_data(rgba).ok()?;
    Some(bytes)
}

const PREFIX: &str = "tinker-archive-";
/// Staged files that a file manager may still be copying are left, until they are this old.
const KEEP: Duration = Duration::from_secs(24 * 60 * 60);

fn is_staging_name(name: &str) -> bool {
    name.strip_prefix(PREFIX).is_some_and(|rest| {
        rest.len() == 16 && rest.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// Whether `path` is in a staging folder under `temporary`: our own files, dragged back in.
pub(crate) fn is_staged(path: &Path, temporary: &Path) -> bool {
    path.strip_prefix(temporary)
        .ok()
        .and_then(|rest| rest.components().next())
        .and_then(|first| first.as_os_str().to_str())
        .is_some_and(is_staging_name)
}

/// One window's staging folder. It is deleted with the window, unless something may still be reading from it.
pub(crate) struct Staging {
    path: PathBuf,
    made: Cell<u32>,
    /// A drag from here was not cancelled.
    pub handed: Cell<bool>,
    /// Drags from here that are not over.
    pub out: Cell<u32>,
}

impl Staging {
    /// Makes a folder of its own in `temporary`, which only this user can open.
    pub fn new(temporary: &Path) -> io::Result<Self> {
        for _ in 0..8 {
            let mut hasher = RandomState::new().build_hasher();
            hasher.write_u32(std::process::id());
            let path = temporary.join(format!("{PREFIX}{:016x}", hasher.finish()));
            #[cfg_attr(not(unix), allow(unused_mut))]
            let mut builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            // On Windows the temporary folder is in the user's profile, and private with it.
            match builder.create(&path) {
                Ok(()) => {
                    return Ok(Self {
                        path,
                        made: Cell::new(0),
                        handed: Cell::new(false),
                        out: Cell::new(0),
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }

    /// An empty folder for one selection.
    pub fn next(&self) -> io::Result<PathBuf> {
        let number = self.made.get();
        self.made.set(number + 1);
        let path = self.path.join(number.to_string());
        std::fs::create_dir(&path)?;
        Ok(path)
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.handed.get() && self.out.get() == 0 {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

/// Deletes the staging folders in `temporary` that are more than a day old. Reads the disk.
pub fn sweep(temporary: &Path) {
    let Ok(entries) = std::fs::read_dir(temporary) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        if !entry.file_name().to_str().is_some_and(is_staging_name) {
            continue;
        }
        // Not following a link: only a folder of ours is taken away.
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let old = metadata
            .modified()
            .ok()
            .and_then(|at| now.duration_since(at).ok())
            .is_some_and(|age| age > KEEP);
        if metadata.is_dir() && old {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod platform {
    use std::cell::{Cell, RefCell};
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, PoisonError};
    use std::time::Duration;

    use slint::winit_030::WinitWindowAccessor;
    use slint::winit_030::winit::raw_window_handle::{
        HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle,
    };
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP, WM_LBUTTONUP};

    use super::{DragEnd, DragOut};

    const WM_START_DRAG: u32 = WM_APP + 0x0D1;
    const SUBCLASS: usize = 0x746b61;

    type Job = Box<dyn FnOnce(HWND)>;

    thread_local! {
        static JOB: RefCell<Option<Job>> = const { RefCell::new(None) };
    }

    /// Posts an empty event every 30ms until dropped.
    struct Ticker(Arc<AtomicBool>);

    impl Ticker {
        fn start() -> Self {
            let stop = Arc::new(AtomicBool::new(false));
            let stopped = stop.clone();
            let _ = std::thread::Builder::new()
                .name("drag".to_owned())
                .spawn(move || {
                    while !stopped.load(Ordering::Relaxed)
                        && slint::invoke_from_event_loop(|| {}).is_ok()
                    {
                        std::thread::sleep(Duration::from_millis(30));
                    }
                });
            Self(stop)
        }
    }

    impl Drop for Ticker {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }

    /// The window as `drag` wants it, without holding a borrow of the winit window.
    struct Handle(HWND);

    impl HasWindowHandle for Handle {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            let hwnd =
                std::num::NonZeroIsize::new(self.0 as isize).ok_or(HandleError::Unavailable)?;
            let raw = RawWindowHandle::Win32(Win32WindowHandle::new(hwnd));
            // SAFETY: the handle is our live window's, used only for the length of the drag call.
            Ok(unsafe { WindowHandle::borrow_raw(raw) })
        }
    }

    unsafe extern "system" fn subclass(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        if message == WM_START_DRAG {
            // SAFETY: removes exactly the subclass added in `outside_winit`.
            unsafe { RemoveWindowSubclass(hwnd, Some(subclass), SUBCLASS) };
            if let Some(job) = JOB.take() {
                job(hwnd);
            }
            return 0;
        }
        // SAFETY: passes the message on unchanged.
        unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
    }

    /// Runs `job` from the window's message handler, outside winit's event handler. `false` if it could not be queued.
    fn outside_winit(window: &slint::Window, job: impl FnOnce(HWND) + 'static) -> bool {
        let hwnd = window
            .with_winit_window(|w| match w.window_handle().ok()?.as_raw() {
                RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as HWND),
                _ => None,
            })
            .flatten();
        let Some(hwnd) = hwnd else { return false };
        JOB.set(Some(Box::new(job)));
        // SAFETY: the window is ours and on this thread; `subclass` has the required signature and removes itself.
        let queued = unsafe {
            SetWindowSubclass(hwnd, Some(subclass), SUBCLASS, 0) != 0
                && PostMessageW(hwnd, WM_START_DRAG, 0, 0) != 0
        };
        if !queued {
            JOB.take();
        }
        queued
    }

    pub struct System;

    impl DragOut for System {
        fn start(
            &self,
            window: &slint::Window,
            files: Vec<PathBuf>,
            picture: Vec<u8>,
            done: Box<dyn FnOnce(DragEnd)>,
        ) {
            let done = Rc::new(Cell::new(Some(done)));
            let failed = done.clone();
            let queued = outside_winit(window, move |hwnd| {
                // `drag` wants a `Send` callback although it calls it before returning.
                let result = Arc::new(Mutex::new(DragEnd::Failed));
                let report = result.clone();
                // OLE's loop wakes winit only for messages, and Slint's timers and animations run only on a wake-up.
                let ticker = Ticker::start();
                let _ = drag::start_drag(
                    &Handle(hwnd),
                    drag::DragItem::Files(files),
                    drag::Image::Raw(picture),
                    move |outcome, _| {
                        *report.lock().unwrap_or_else(PoisonError::into_inner) = match outcome {
                            drag::DragResult::Dropped => DragEnd::Dropped,
                            drag::DragResult::Cancel => DragEnd::Cancelled,
                        };
                    },
                    drag::Options::default(),
                );
                drop(ticker);
                // SAFETY: posting to our own window, at a point far outside it, so that nothing is clicked.
                unsafe { PostMessageW(hwnd, WM_LBUTTONUP, 0, -1) };
                let end = *result.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(done) = done.take() {
                    done(end);
                }
            });
            if !queued && let Some(done) = failed.take() {
                done(DragEnd::Failed);
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::cell::RefCell;
    use std::path::PathBuf;

    use slint::winit_030::WinitWindowAccessor;

    use super::{DragEnd, DragOut};

    type Done = Option<Box<dyn FnOnce(DragEnd)>>;

    thread_local! {
        static DONE: RefCell<Done> = const { RefCell::new(None) };
    }

    fn finish(end: DragEnd) {
        if let Some(done) = DONE.take() {
            done(end);
        }
    }

    /// AppKit's drag session is asynchronous, so no detour is needed: the call returns at once and the callback comes
    /// later. The release is still eaten, so it is handed to Slint.
    pub struct System;

    impl DragOut for System {
        fn start(
            &self,
            window: &slint::Window,
            files: Vec<PathBuf>,
            picture: Vec<u8>,
            done: Box<dyn FnOnce(DragEnd)>,
        ) {
            DONE.set(Some(done));
            let started = window.with_winit_window(|w| {
                drag::start_drag(
                    w,
                    drag::DragItem::Files(files),
                    drag::Image::Raw(picture),
                    move |outcome, _| {
                        let end = match outcome {
                            drag::DragResult::Dropped => DragEnd::Dropped,
                            drag::DragResult::Cancel => DragEnd::Cancelled,
                        };
                        // On the main thread; finished on the next turn, outside AppKit's call.
                        let _ = slint::invoke_from_event_loop(move || finish(end));
                    },
                    drag::Options::default(),
                )
                .is_ok()
            });
            window.dispatch_event(slint::platform::WindowEvent::PointerExited);
            if started != Some(true) {
                finish(DragEnd::Failed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staged_files_are_known_by_their_path() {
        let temporary = Path::new("/tmp");
        let staged = temporary.join("tinker-archive-0123456789abcdef/0/a.txt");
        assert!(is_staged(&staged, temporary));
        for other in [
            "tinker-archive-0123456789abcde/a",
            "tinker-archive-0123456789ABCDEF/a",
            "other/tinker-archive-0123456789abcdef",
            "a.txt",
        ] {
            assert!(!is_staged(&temporary.join(other), temporary), "{other}");
        }
    }

    #[test]
    fn a_staging_folder_goes_with_its_window_unless_something_was_handed_over() {
        let temporary = tempfile::tempdir().unwrap();
        let staging = Staging::new(temporary.path()).unwrap();
        let folder = staging.next().unwrap();
        assert!(is_staged(&folder, temporary.path()));
        std::fs::write(folder.join("a"), "a").unwrap();
        drop(staging);
        assert!(!folder.exists());

        let staging = Staging::new(temporary.path()).unwrap();
        let folder = staging.next().unwrap();
        staging.out.set(1);
        drop(staging);
        assert!(folder.exists(), "a drag is still going on");

        let staging = Staging::new(temporary.path()).unwrap();
        let folder = staging.next().unwrap();
        staging.handed.set(true);
        drop(staging);
        assert!(folder.exists());
        // It is new, so the sweep leaves it too.
        sweep(temporary.path());
        assert!(folder.exists());
    }
}
