//! Dragging existing files out of a window. COPY THIS into phase 5.
//!
//! On Windows `drag::start_drag` runs OLE's own message loop and only returns when the drag is
//! over. Every line of app code runs inside one of winit's event handlers, and winit holds back
//! new events while a handler is running, so starting a drag from a Slint callback or timer
//! freezes the window. The way out is to post a message to our own window and start the drag
//! from a window subclass, outside winit's handler.
//!
//! OLE also eats the button release. winit still counts the button as down and Slint still has a
//! pressed `TouchArea`, so a release is posted once the drag ends.
//!
//! This is the only file that should change when Slint moves to a winit with drag and drop.

#[cfg(any(windows, target_os = "macos"))]
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragEnd {
    /// Something accepted the files, or so the platform says.
    Dropped,
    Cancelled,
    /// The platform call failed. On Windows that can still follow a drop: `drag` asks for the
    /// cursor after the drag and returns an error instead of calling back if that fails (seen in
    /// a disconnected session). Treat it as "may have been dropped".
    Failed,
}

/// Starts dragging `files`, which must exist, with `icon` (PNG bytes) under the cursor.
///
/// Call while the button is still down. Returns at once; `done` runs on the UI thread.
#[cfg(any(windows, target_os = "macos"))]
pub fn start(
    window: &slint::Window,
    files: Vec<PathBuf>,
    icon: Vec<u8>,
    done: impl FnOnce(DragEnd) + 'static,
) {
    platform::start(window, files, icon, Box::new(done));
}

#[cfg(windows)]
pub use platform::{Ticker, outside_winit};

#[cfg(windows)]
mod platform {
    use std::cell::Cell;
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use slint::winit_030::WinitWindowAccessor;
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP, WM_LBUTTONUP};

    use super::DragEnd;

    const WM_START_DRAG: u32 = WM_APP + 0x0D1;
    const SUBCLASS: usize = 0x746b61; // "tka"

    type Job = Box<dyn FnOnce(HWND)>;

    thread_local! {
        static JOB: RefCell<Option<Job>> = const { RefCell::new(None) };
    }

    /// Posts an empty event every 30 ms until dropped.
    pub struct Ticker(Arc<AtomicBool>);

    impl Ticker {
        pub fn start() -> Ticker {
            let stop = Arc::new(AtomicBool::new(false));
            let stopped = stop.clone();
            std::thread::spawn(move || {
                while !stopped.load(Ordering::Relaxed)
                    && slint::invoke_from_event_loop(|| {}).is_ok()
                {
                    std::thread::sleep(Duration::from_millis(30));
                }
            });
            Ticker(stop)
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
        fn window_handle(
            &self,
        ) -> Result<
            slint::winit_030::winit::raw_window_handle::WindowHandle<'_>,
            slint::winit_030::winit::raw_window_handle::HandleError,
        > {
            let hwnd = std::num::NonZeroIsize::new(self.0.0 as isize)
                .ok_or(slint::winit_030::winit::raw_window_handle::HandleError::Unavailable)?;
            let raw = RawWindowHandle::Win32(
                slint::winit_030::winit::raw_window_handle::Win32WindowHandle::new(hwnd),
            );
            // SAFETY: the handle is our live window, used only for the length of the drag call.
            Ok(
                unsafe {
                    slint::winit_030::winit::raw_window_handle::WindowHandle::borrow_raw(raw)
                },
            )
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
            // SAFETY: removes exactly the subclass added in `start`.
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(subclass), SUBCLASS);
            }
            if let Some(job) = JOB.take() {
                job(hwnd);
            }
            return LRESULT(0);
        }
        // SAFETY: passes the message on unchanged.
        unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
    }

    /// Runs `job` from the window's message handler, outside winit's event handler, so that a
    /// modal loop inside it does not stop events. Returns false if it could not be queued.
    pub fn outside_winit(window: &slint::Window, job: impl FnOnce(HWND) + 'static) -> bool {
        let hwnd = window
            .with_winit_window(|w| match w.window_handle().ok()?.as_raw() {
                RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
                _ => None,
            })
            .flatten();
        let Some(hwnd) = hwnd else { return false };
        JOB.set(Some(Box::new(job)));
        // SAFETY: `subclass` matches the required signature and removes itself when it runs.
        let queued = unsafe {
            SetWindowSubclass(hwnd, Some(subclass), SUBCLASS, 0).as_bool()
                && PostMessageW(Some(hwnd), WM_START_DRAG, WPARAM(0), LPARAM(0)).is_ok()
        };
        if !queued {
            JOB.take();
        }
        queued
    }

    pub fn start(
        window: &slint::Window,
        files: Vec<PathBuf>,
        icon: Vec<u8>,
        done: Box<dyn FnOnce(DragEnd)>,
    ) {
        let done = Rc::new(Cell::new(Some(done)));
        let failed = done.clone();
        let queued = outside_winit(window, move |hwnd| {
            // `drag` wants a Send callback although it calls it before returning.
            let result = Arc::new(Mutex::new(DragEnd::Failed));
            let report = result.clone();
            // OLE's loop wakes winit only for messages, and Slint's timers and animations only
            // run on a wake-up. Keep some coming until the drag ends.
            let _ticker = Ticker::start();
            let _ = drag::start_drag(
                &Handle(hwnd),
                drag::DragItem::Files(files),
                drag::Image::Raw(icon),
                move |outcome, _| {
                    *report.lock().unwrap() = match outcome {
                        drag::DragResult::Dropped => DragEnd::Dropped,
                        drag::DragResult::Cancel => DragEnd::Cancelled,
                    };
                },
                drag::Options::default(),
            );
            // SAFETY: posting to our own window. Far outside it, so nothing is clicked.
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_LBUTTONUP, WPARAM(0), LPARAM(-1));
            }
            let end = *result.lock().unwrap();
            if let Some(done) = done.take() {
                done(end);
            }
        });
        if !queued && let Some(done) = failed.take() {
            done(DragEnd::Failed);
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    use slint::winit_030::WinitWindowAccessor;

    use super::DragEnd;

    /// AppKit's drag session is asynchronous, so no detour is needed; the call returns at once
    /// and the callback comes later. The release is still eaten, so it is handed to Slint.
    pub fn start(
        window: &slint::Window,
        files: Vec<PathBuf>,
        icon: Vec<u8>,
        done: Box<dyn FnOnce(DragEnd)>,
    ) {
        type Done = Option<Box<dyn FnOnce(DragEnd)>>;
        thread_local! {
            static DONE: std::cell::RefCell<Done> = const { std::cell::RefCell::new(None) };
        }
        DONE.set(Some(done));
        let ended = Arc::new(Mutex::new(None));
        let report = ended.clone();
        let started = window.with_winit_window(|w| {
            drag::start_drag(
                w,
                drag::DragItem::Files(files),
                drag::Image::Raw(icon),
                move |outcome, _| {
                    let end = match outcome {
                        drag::DragResult::Dropped => DragEnd::Dropped,
                        drag::DragResult::Cancel => DragEnd::Cancelled,
                    };
                    *report.lock().unwrap() = Some(end);
                    // The callback is on the main thread; finish on the next turn.
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(done) = DONE.take() {
                            done(end);
                        }
                    });
                },
                drag::Options::default(),
            )
            .is_ok()
        });
        window.dispatch_event(slint::platform::WindowEvent::PointerExited);
        if started != Some(true)
            && let Some(done) = DONE.take()
        {
            done(DragEnd::Failed);
        }
    }
}
