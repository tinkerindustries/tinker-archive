//! Windows helpers for the spike's tests. None of this is for the app.
//!
//! Nothing here sends input. The cursor is only read, and a test window is moved under it so that
//! a real OLE drag, which drops at the cursor, lands on our own window.

use std::cell::Cell;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use slint::ComponentHandle;
use slint::winit_030::WinitWindowAccessor;
use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{
    DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, FILETIME, HWND, POINT, S_OK,
};
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::Ole::{
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE, DoDragDrop, IDropSource, IDropSource_Impl,
    OleInitialize,
};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::System::Threading::{GetCurrentThreadId, GetSystemTimes};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::Shell::{
    BHID_DataObject, ILCreateFromPathW, ILFree, IShellItemArray, SHCreateShellItemArrayFromIDLists,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GUITHREADINFO, GetCursorPos, GetGUIThreadInfo, GetWindowRect, GetWindowThreadProcessId,
    HWND_TOPMOST, PostMessageW, SWP_NOACTIVATE, SWP_NOSIZE, SetWindowPos, WM_MOUSEMOVE,
    WindowFromPoint,
};
use windows::core::{BOOL, HRESULT, PCWSTR, implement, w};

/// The processor's name and the Windows build, from the registry.
pub fn cpu_and_os() -> String {
    let read = |key: PCWSTR, value: PCWSTR| {
        let mut buffer = [0u16; 128];
        let mut size = std::mem::size_of_val(&buffer) as u32;
        // SAFETY: the buffer is writable for `size` bytes.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key,
                value,
                RRF_RT_REG_SZ,
                None,
                Some(buffer.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        if status.is_err() {
            return String::new();
        }
        let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
        String::from_utf16_lossy(&buffer[..len]).trim().to_string()
    };
    let cpu = read(
        w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"),
        w!("ProcessorNameString"),
    );
    let build = read(
        w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
        w!("CurrentBuildNumber"),
    );
    let threads = std::thread::available_parallelism().map_or(0, |n| n.get());
    format!("{cpu}, {threads} threads, Windows build {build}")
}

/// Percent of all cores busy over half a second.
pub fn cpu_load() -> f64 {
    let sample = || {
        let (mut idle, mut kernel, mut user) = Default::default();
        // SAFETY: three writable FILETIMEs.
        unsafe {
            let _ = GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user));
        }
        let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        (ticks(idle), ticks(kernel) + ticks(user))
    };
    let (idle, total) = sample();
    std::thread::sleep(Duration::from_millis(500));
    let (idle2, total2) = sample();
    100.0 * (1.0 - (idle2 - idle) as f64 / (total2 - total).max(1) as f64)
}

pub fn make_dpi_aware() {
    // SAFETY: no pointers; fails harmlessly if the awareness is already set.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

pub fn hwnd(window: &slint::Window) -> Option<HWND> {
    window
        .with_winit_window(|w| match w.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
            _ => None,
        })
        .flatten()
}

/// Calls `f` with the window's handle once the window exists.
pub fn when_shown(ui: slint::Weak<crate::AppWindow>, f: impl FnOnce(HWND) + 'static) {
    when_window(move || ui.upgrade().and_then(|ui| hwnd(ui.window())), f);
}

/// Calls `f` once `handle` returns a handle. Gives up after 5 seconds.
pub fn when_window(handle: impl Fn() -> Option<HWND> + 'static, f: impl FnOnce(HWND) + 'static) {
    let timer = Rc::new(slint::Timer::default());
    let started = Instant::now();
    let f = Cell::new(Some(f));
    let keep = timer.clone();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(20),
        move || {
            if let Some(h) = handle() {
                keep.stop();
                if let Some(f) = f.take() {
                    f(h);
                }
            } else if started.elapsed() > Duration::from_secs(5) {
                crate::report::fail("window", "no window after 5 s");
                keep.stop();
                let _ = slint::quit_event_loop();
            }
        },
    );
}

pub fn cursor() -> POINT {
    let mut p = POINT::default();
    // SAFETY: `p` is a valid, writable POINT. On failure it stays at 0,0.
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    p
}

/// False in a disconnected or locked session, which has no cursor and only a stand-in screen.
pub fn has_input_desktop() -> bool {
    let mut p = POINT::default();
    // SAFETY: as above.
    unsafe { GetCursorPos(&mut p).is_ok() }
}

pub fn session_note() -> &'static str {
    if has_input_desktop() {
        "session active"
    } else {
        "session disconnected or locked"
    }
}

pub fn buttons_down() -> bool {
    // SAFETY: takes a key code and returns a state; no pointers.
    unsafe {
        GetAsyncKeyState(VK_LBUTTON.0.into()) < 0 || GetAsyncKeyState(VK_RBUTTON.0.into()) < 0
    }
}

/// The process that owns the window under the cursor.
pub fn pid_under_cursor() -> u32 {
    let mut pid = 0;
    // SAFETY: `pid` is writable; a null window gives 0.
    unsafe {
        GetWindowThreadProcessId(WindowFromPoint(cursor()), Some(&mut pid));
    }
    pid
}

/// Centres the window on the cursor, above everything, without giving it focus.
pub fn place_under_cursor(hwnd: HWND) {
    let p = cursor();
    let mut r = Default::default();
    // SAFETY: `hwnd` is our own live window and `r` is writable.
    unsafe {
        let _ = GetWindowRect(hwnd, &mut r);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            p.x - w / 2,
            p.y - h / 2,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// The data object Explorer itself would hand out for these files.
pub fn shell_data_object(paths: &[PathBuf]) -> windows::core::Result<IDataObject> {
    let ids: Vec<_> = paths
        .iter()
        .map(|p: &PathBuf| {
            let wide: Vec<u16> = Path::new(p).as_os_str().encode_wide().chain([0]).collect();
            // SAFETY: `wide` is NUL-terminated and lives for the call.
            unsafe { ILCreateFromPathW(PCWSTR(wide.as_ptr())).cast_const() }
        })
        .collect();
    // SAFETY: every id came from ILCreateFromPathW and is freed once, after the array has
    // copied it.
    unsafe {
        let array: windows::core::Result<IShellItemArray> = SHCreateShellItemArrayFromIDLists(&ids);
        let object = array.and_then(|a| a.BindToHandler(None, &BHID_DataObject));
        for id in ids {
            ILFree(Some(id));
        }
        object
    }
}

/// How a spike drag source ends the drag.
#[derive(Clone, Copy)]
pub enum SourceEnd {
    /// Drop at the first chance.
    DropNow,
    /// Keep dragging for this long, then cancel. Never drops.
    CancelAfter(Duration),
}

#[implement(IDropSource)]
struct Source {
    end: SourceEnd,
    started: Instant,
    calls: Rc<Cell<u32>>,
}

impl IDropSource_Impl for Source_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, _keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        self.calls.set(self.calls.get() + 1);
        if escape.as_bool() {
            return DRAGDROP_S_CANCEL;
        }
        match self.end {
            SourceEnd::DropNow => DRAGDROP_S_DROP,
            SourceEnd::CancelAfter(time) if self.started.elapsed() >= time => DRAGDROP_S_CANCEL,
            SourceEnd::CancelAfter(_) => S_OK,
        }
    }

    fn GiveFeedback(&self, _effect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

pub struct DragOutcome {
    pub result: HRESULT,
    pub effect: DROPEFFECT,
    pub queries: u32,
    pub took: Duration,
}

/// OLE's drag loop only looks at the drag source when a mouse or key message arrives. With no
/// real input there are none, so this posts `WM_MOUSEMOVE` to the window that holds this thread's
/// mouse capture, which is OLE's own. It sends no input and moves nothing.
pub struct Nudger(Arc<AtomicBool>);

impl Nudger {
    pub fn start(every: Duration) -> Nudger {
        // SAFETY: returns the caller's thread id.
        let thread = unsafe { GetCurrentThreadId() };
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        std::thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                std::thread::sleep(every);
                let mut info = GUITHREADINFO {
                    cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                    ..Default::default()
                };
                // SAFETY: `info` is writable and carries its size; posting to a window handle
                // that has gone away only fails.
                unsafe {
                    if GetGUIThreadInfo(thread, &mut info).is_ok() && !info.hwndCapture.is_invalid()
                    {
                        let _ = PostMessageW(
                            Some(info.hwndCapture),
                            WM_MOUSEMOVE,
                            Default::default(),
                            Default::default(),
                        );
                    }
                }
            }
        });
        Nudger(stop)
    }
}

impl Drop for Nudger {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Runs a real OLE drag of `paths` from this thread. Blocks in OLE's own message loop.
pub fn drag(paths: &[PathBuf], end: SourceEnd) -> windows::core::Result<DragOutcome> {
    // SAFETY: initialising OLE on the calling thread; a second call is harmless.
    unsafe { OleInitialize(None)? };
    let object = shell_data_object(paths)?;
    let calls = Rc::new(Cell::new(0));
    let started = Instant::now();
    let source: IDropSource = Source {
        end,
        started,
        calls: calls.clone(),
    }
    .into();
    let mut effect = DROPEFFECT_NONE;
    let _nudger = Nudger::start(Duration::from_millis(30));
    // SAFETY: both interfaces are live for the call and `effect` is writable.
    let result = unsafe { DoDragDrop(&object, &source, DROPEFFECT_COPY, &mut effect) };
    Ok(DragOutcome {
        result,
        effect,
        queries: calls.get(),
        took: started.elapsed(),
    })
}
