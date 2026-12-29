//! The app: its windows and what they share, which is the settings and the pool that shares threads and memory
//! between jobs.
//!
//! Everything here runs on the UI thread. Tests make an [`App`] with their own [`Config`] and drive its windows.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use slint::ComponentHandle;
use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor};
use tinker_archive_core as engine;
use tinker_archive_core::{JobPool, default_memory_budget};

use crate::drop::DropEvent;
use crate::settings::Settings;
use crate::state::WindowState;
use crate::text::Places;
use crate::window::Window;
use crate::work::{Opener, Waker};
use crate::{licences, platform, strings as s, ui};

/// The first size of a window with an archive in it, and of an empty one.
const ARCHIVE_SIZE: (u32, u32) = (720, 540);
const EMPTY_SIZE: (u32, u32) = (560, 400);
/// Jobs that run at the same time, over all windows.
const JOBS: usize = 2;
/// What the file picker offers as archives. The content decides what a file is, so `All files` is there too.
const EXTENSIONS: [&str; 8] = ["zip", "7z", "rar", "tar", "gz", "tgz", "001", "jar"];

/// Set once, when the system says it wants less motion.
static REDUCE_MOTION: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// The app of this thread, for the threads that wake a window.
    static CURRENT: RefCell<Weak<Inner>> = const { RefCell::new(Weak::new()) };
}

/// The system's dialogs, or a test's answers.
pub trait Pickers {
    fn archives(&self, parent: &ui::AppWindow, done: Box<dyn FnOnce(Vec<PathBuf>)>);
    fn folder(
        &self,
        parent: &ui::AppWindow,
        title: &str,
        start: Option<PathBuf>,
        done: Box<dyn FnOnce(Option<PathBuf>)>,
    );
}

struct SystemPickers;

impl Pickers for SystemPickers {
    fn archives(&self, parent: &ui::AppWindow, done: Box<dyn FnOnce(Vec<PathBuf>)>) {
        let dialog = rfd::AsyncFileDialog::new()
            .add_filter(s::FILTER_ARCHIVES, &EXTENSIONS)
            .add_filter(s::FILTER_ALL, &["*"])
            .set_parent(&parent.window().window_handle());
        // Without an event loop there is nothing to show a dialog in.
        let _ = slint::spawn_local(async move {
            let files = dialog.pick_files().await.unwrap_or_default();
            done(files.iter().map(|file| file.path().to_owned()).collect());
        });
    }

    fn folder(
        &self,
        parent: &ui::AppWindow,
        title: &str,
        start: Option<PathBuf>,
        done: Box<dyn FnOnce(Option<PathBuf>)>,
    ) {
        let mut dialog = rfd::AsyncFileDialog::new()
            .set_title(title)
            .set_parent(&parent.window().window_handle());
        if let Some(start) = start {
            dialog = dialog.set_directory(start);
        }
        let _ = slint::spawn_local(async move {
            let folder = dialog.pick_folder().await;
            done(folder.map(|folder| folder.path().to_owned()));
        });
    }
}

/// What the app takes from the system.
pub struct Config {
    pub opener: Opener,
    pub pickers: Rc<dyn Pickers>,
    /// Opens the file manager with an item selected.
    pub reveal: Box<dyn Fn(&Path)>,
    pub places: Places,
    pub downloads: Option<PathBuf>,
    /// Where the settings and the licence notices are kept.
    pub settings_dir: Option<PathBuf>,
}

impl Config {
    pub fn system() -> Self {
        Self {
            opener: Arc::new(engine::open),
            pickers: Rc::new(SystemPickers),
            reveal: Box::new(platform::reveal),
            places: Places {
                known: platform::known_folders(),
                home: platform::home(),
            },
            downloads: platform::downloads(),
            settings_dir: platform::config_dir(),
        }
    }
}

pub(crate) struct Inner {
    pub config: Config,
    pub pool: JobPool,
    pub settings: RefCell<Settings>,
    windows: RefCell<Vec<Rc<Window>>>,
    last: Cell<u64>,
    /// The first error of making a window, for the program to report.
    failed: RefCell<Option<slint::PlatformError>>,
}

impl Inner {
    fn window(&self, id: u64) -> Option<Rc<Window>> {
        self.windows.borrow().iter().find(|w| w.id == id).cloned()
    }

    pub fn waker(&self, id: u64) -> Waker {
        Arc::new(move || {
            // Without an event loop, as in tests, the windows are pumped by hand.
            let _ = slint::invoke_from_event_loop(move || {
                let app = CURRENT.with(|current| current.borrow().upgrade());
                if let Some(window) = app.and_then(|app| app.window(id)) {
                    window.pump();
                }
            });
        })
    }

    pub fn open_window(self: &Rc<Self>, paths: Vec<PathBuf>) {
        let id = self.last.get() + 1;
        self.last.set(id);
        let window = match Window::new(self, id) {
            Ok(window) => window,
            Err(error) => {
                self.failed.borrow_mut().get_or_insert(error);
                return;
            }
        };
        let (width, height) = if paths.is_empty() {
            EMPTY_SIZE
        } else {
            self.archive_size()
        };
        window
            .ui
            .window()
            .set_size(slint::LogicalSize::new(width as f32, height as f32));
        window
            .ui
            .global::<ui::Theme>()
            .set_reduce_motion(REDUCE_MOTION.load(Ordering::Relaxed));
        self.windows.borrow_mut().push(window.clone());
        if let Err(error) = window.ui.show() {
            self.failed.borrow_mut().get_or_insert(error);
        }
        if !paths.is_empty() {
            window.open(paths);
        }
    }

    /// The size of a window with an archive in it: the last one used.
    pub fn archive_size(&self) -> (u32, u32) {
        self.settings.borrow().window.unwrap_or(ARCHIVE_SIZE)
    }

    pub fn close(&self, id: u64) {
        let removed = {
            let mut windows = self.windows.borrow_mut();
            let at = windows.iter().position(|w| w.id == id);
            at.map(|at| windows.remove(at))
        };
        let Some(window) = removed else { return };
        let shown = window.ui.window();
        if !matches!(window.state(), WindowState::Empty { .. }) && !shown.is_maximized() {
            let size = shown.size().to_logical(shown.scale_factor());
            self.settings.borrow_mut().window = Some((size.width as u32, size.height as u32));
            self.save_settings();
        }
        let _ = window.ui.hide();
        // Not dropped here: this may be a callback of the window itself.
        slint::Timer::single_shot(Duration::ZERO, move || drop(window));
    }

    /// Closes every window that may close; one with a job asks first.
    pub fn quit(&self) {
        let windows = self.windows.borrow().clone();
        for window in windows {
            if window.may_close() {
                self.close(window.id);
            }
        }
    }

    pub fn save_settings(&self) {
        self.settings
            .borrow()
            .save(self.config.settings_dir.as_deref());
    }

    pub fn show_licences(&self) {
        licences::show(self.config.settings_dir.as_deref());
    }
}

/// The app. Its windows go when it does.
pub struct App(Rc<Inner>);

impl App {
    pub fn new(config: Config) -> Self {
        let settings = Settings::load(config.settings_dir.as_deref());
        let threads = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
        let inner = Rc::new(Inner {
            pool: JobPool::new(JOBS, threads, default_memory_budget()),
            settings: RefCell::new(settings),
            config,
            windows: RefCell::new(Vec::new()),
            last: Cell::new(0),
            failed: RefCell::new(None),
        });
        CURRENT.with(|current| *current.borrow_mut() = Rc::downgrade(&inner));
        Self(inner)
    }

    /// Opens a window on `paths`: an empty one for none, a list for several.
    pub fn open(&self, paths: Vec<PathBuf>) {
        self.0.open_window(paths);
    }

    /// The windows, oldest first.
    pub fn windows(&self) -> Vec<ui::AppWindow> {
        self.0
            .windows
            .borrow()
            .iter()
            .map(|w| w.ui.clone_strong())
            .collect()
    }

    fn nth(&self, index: usize) -> Option<Rc<Window>> {
        self.0.windows.borrow().get(index).cloned()
    }

    /// What window `index` is showing.
    pub fn state(&self, index: usize) -> Option<WindowState> {
        self.nth(index).map(|window| window.state())
    }

    /// Reads what the worker threads have sent. The event loop does this by itself.
    pub fn pump(&self) {
        let windows = self.0.windows.borrow().clone();
        for window in windows {
            window.pump();
        }
    }

    /// Files dropped on window `index`, or held over it if `held`.
    pub fn drop_files(&self, index: usize, paths: Vec<PathBuf>, held: bool) {
        if let Some(window) = self.nth(index) {
            window.dropped(if held {
                DropEvent::Hover(paths)
            } else {
                DropEvent::Dropped(paths)
            });
        }
    }

    /// The close button of window `index`. `true` if it closed.
    pub fn close(&self, index: usize) -> bool {
        let Some(window) = self.nth(index) else {
            return false;
        };
        let may = window.may_close();
        if may {
            self.0.close(window.id);
        }
        may
    }

    /// Runs `then` once the first window has drawn its first frame, for the measurement of start-up time. It takes
    /// that window's winit hook, so drops on it are no longer heard.
    pub fn on_first_frame(&self, then: impl FnOnce() + Send + 'static) {
        let Some(window) = self.nth(0) else { return };
        let mut then = Some(then);
        window.ui.window().on_winit_window_event(move |_, event| {
            if matches!(event, WindowEvent::RedrawRequested)
                && let Some(then) = then.take()
            {
                // Runs once this frame has been drawn and presented.
                let _ = slint::invoke_from_event_loop(then);
            }
            EventResult::Propagate
        });
    }

    /// Asks the system about reduced motion, on a thread of its own, and tells the windows.
    pub fn watch_motion(&self) {
        let spawned = std::thread::Builder::new()
            .name("motion".to_owned())
            .spawn(|| {
                if !platform::reduce_motion() {
                    return;
                }
                REDUCE_MOTION.store(true, Ordering::Relaxed);
                let _ = slint::invoke_from_event_loop(|| {
                    let app = CURRENT.with(|current| current.borrow().upgrade());
                    if let Some(app) = app {
                        for window in app.windows.borrow().iter() {
                            window.ui.global::<ui::Theme>().set_reduce_motion(true);
                        }
                    }
                });
            });
        drop(spawned);
    }

    /// Runs until the last window closes.
    pub fn run(&self) -> Result<(), slint::PlatformError> {
        if let Some(error) = self.0.failed.borrow_mut().take() {
            return Err(error);
        }
        slint::run_event_loop()
    }
}
