//! The app: its windows and what they share, which is the settings and the pool that shares threads and memory
//! between jobs.
//!
//! Everything here runs on the UI thread. Tests make an [`App`] with their own [`Config`] and drive its windows.

use std::cell::{Cell, OnceCell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use slint::ComponentHandle;
use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor};
use tinker_archive_core as engine;
use tinker_archive_core::{JobPool, default_memory_budget};

use crate::dragout::{self, DragOut};
use crate::drop::DropEvent;
use crate::integrate::Integration;
use crate::look::Look;
use crate::settings::Settings;
use crate::single::{Command, Primary, Request};
use crate::state::WindowState;
use crate::switcher::Switcher;
use crate::text::Places;
use crate::window::Window;
use crate::work::{Opener, Waker};
use crate::{licences, platform, strings as s, ui};

/// The first size of a window with an archive in it, and of an empty one.
const ARCHIVE_SIZE: (u32, u32) = (720, 540);
const EMPTY_SIZE: (u32, u32) = (560, 400);
/// Jobs that run at the same time, over all windows.
const JOBS: usize = 2;
/// The longest a closed window is waited for while it stops a job or deletes files.
const LEAVE_WITHIN: Duration = Duration::from_secs(60);
/// Launches with the same command that come this close together share a window.
const JOINS_WITHIN: Duration = Duration::from_millis(400);
/// And no more join it after this, however close they keep coming.
const JOINS_FOR: Duration = Duration::from_secs(2);
/// How long a Mac app that was started without arguments waits to hear what it was started for.
const LAUNCH_SAID_WITHIN: Duration = Duration::from_secs(3);
/// The window of a shell command, which has the label and nothing under it.
const JOB_SIZE: (u32, u32) = (440, 150);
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
    /// Drags files out of a window. `None` where that cannot be done, and nothing then says it can.
    pub dragger: Option<Rc<dyn DragOut>>,
    /// The system's temporary folder, where what is dragged out is staged.
    pub temporary: PathBuf,
    /// How the system wants it to look at the start. [`App::watch_look`] hears of changes.
    pub look: Look,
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
            dragger: dragout::system(),
            temporary: std::env::temp_dir(),
            look: Look::system(),
        }
    }
}

/// What later launches ask for, between the thread that hears them and the thread of the windows.
#[derive(Clone, Default)]
pub struct Mailbox(Arc<Mutex<Vec<Request>>>);

impl Mailbox {
    /// Leaves a request, and wakes the windows' thread.
    pub fn deliver(&self, request: Request) {
        self.lock().push(request);
        // Before there is an event loop this fails, and `App::run` reads the mailbox when it starts.
        let _ = slint::invoke_from_event_loop(|| {
            if let Some(app) = CURRENT.with(|current| current.borrow().upgrade()) {
                app.take_requests();
            }
        });
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Request>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The window that launches arriving now may still join.
struct Burst {
    window: u64,
    /// Which burst, so that the two-second limit of an older one does not end it.
    serial: u64,
    /// How many have joined, so that only the latest 400ms counts.
    joined: u64,
}

/// Files of a shell command that is waiting for more of them.
struct Group {
    command: Command,
    paths: Vec<PathBuf>,
    serial: u64,
    joined: u64,
}

/// Runs `then` on the app after `delay`, if it is still there.
fn later(delay: Duration, then: impl FnOnce(&Rc<Inner>) + 'static) {
    slint::Timer::single_shot(delay, move || {
        if let Some(app) = CURRENT.with(|current| current.borrow().upgrade()) {
            then(&app);
        }
    });
}

/// Not dropped where it is closed: that may be in a callback of the window itself.
fn drop_later(window: Rc<Window>) {
    slint::Timer::single_shot(Duration::ZERO, move || drop(window));
}

pub(crate) struct Inner {
    pub config: Config,
    look: Cell<Look>,
    pub pool: JobPool,
    pub settings: RefCell<Settings>,
    windows: RefCell<Vec<Rc<Window>>>,
    /// Closed windows that are still writing or deleting. The program does not end while there are any.
    leaving: RefCell<Vec<Rc<Window>>>,
    /// [`App::run`] is running the event loop, so ending it is ours to do.
    running: Cell<bool>,
    /// The pipe or socket, if this is the instance that stays.
    primary: RefCell<Option<Primary>>,
    pub mailbox: Mailbox,
    /// How wide the list's widest date is, once a window has measured it.
    pub widest_date: OnceCell<f32>,
    burst: RefCell<Option<Burst>>,
    groups: RefCell<Vec<Group>>,
    /// Some launch has asked for files, so a start that is still waiting needs no empty window.
    asked_for_files: Cell<bool>,
    serials: Cell<u64>,
    last: Cell<u64>,
    /// The first error of making a window, for the program to report.
    failed: RefCell<Option<slint::PlatformError>>,
    /// The file manager's switches, where Settings offers them.
    pub switches: RefCell<Option<Switcher>>,
}

impl Inner {
    fn window(&self, id: u64) -> Option<Rc<Window>> {
        let open = self.windows.borrow().iter().find(|w| w.id == id).cloned();
        open.or_else(|| self.leaving.borrow().iter().find(|w| w.id == id).cloned())
    }

    /// Whether window `id` has closed, and is only finishing up.
    pub fn is_leaving(&self, id: u64) -> bool {
        self.leaving.borrow().iter().any(|w| w.id == id)
    }

    /// Lets window `id` go if it was only waiting for its work, which is done.
    fn settle_leaving(&self, id: u64) {
        let done = {
            let mut leaving = self.leaving.borrow_mut();
            let at = leaving.iter().position(|w| w.id == id && !w.unfinished());
            at.map(|at| leaving.remove(at))
        };
        if let Some(window) = done {
            drop_later(window);
            self.quit_if_idle();
        }
    }

    /// Ends the event loop once nothing is left to do.
    fn quit_if_idle(&self) {
        if !self.running.get()
            || !self.windows.borrow().is_empty()
            || !self.leaving.borrow().is_empty()
            || !self.groups.borrow().is_empty()
        {
            return;
        }
        // A launch that is half-way through handing over is waited for.
        let free = self
            .primary
            .borrow()
            .as_ref()
            .is_none_or(|primary| primary.try_close(|| self.mailbox.lock().is_empty()));
        if free {
            let _ = slint::quit_event_loop();
        } else {
            later(Duration::from_millis(50), |app| app.quit_if_idle());
        }
    }

    fn serial(&self) -> u64 {
        self.serials.set(self.serials.get() + 1);
        self.serials.get()
    }

    fn take_requests(self: &Rc<Self>) {
        let requests = std::mem::take(&mut *self.mailbox.lock());
        for request in requests {
            self.request(request);
        }
    }

    /// What a launch asked for: this one's own, one handed over, or files from the Finder.
    pub fn request(self: &Rc<Self>, request: Request) {
        if !request.paths.is_empty() {
            self.asked_for_files.set(true);
        }
        match request.command {
            _ if request.paths.is_empty() => self.show_empty(),
            Command::Open => self.open_joining(request.paths),
            command => self.group(command, request.paths),
        }
    }

    fn empty_window(&self) -> Option<Rc<Window>> {
        self.windows
            .borrow()
            .iter()
            .find(|w| matches!(w.state(), WindowState::Empty { .. }))
            .cloned()
    }

    fn launched(self: &Rc<Self>, plain: bool) {
        if plain {
            self.show_first();
        }
    }

    /// The empty window of a start that turned out to be for nothing else.
    fn show_first(self: &Rc<Self>) {
        if !self.asked_for_files.get() && self.windows.borrow().is_empty() {
            self.show_empty();
        }
    }

    fn show_empty(self: &Rc<Self>) {
        match self.empty_window() {
            Some(window) => to_front(&window),
            None => self.open_window(Vec::new()),
        }
    }

    /// Opens `paths` in the window that launches are still joining, or in an empty one, or in a new one.
    fn open_joining(self: &Rc<Self>, paths: Vec<PathBuf>) {
        let burst = self.burst.borrow().as_ref().map(|burst| burst.window);
        let joined = burst
            .and_then(|id| self.windows.borrow().iter().find(|w| w.id == id).cloned())
            .filter(|window| window.join(paths.clone()));
        if let Some(window) = joined {
            let next = self.serial();
            if let Some(burst) = self.burst.borrow_mut().as_mut() {
                burst.joined = next;
            }
            later(JOINS_WITHIN, move |app| {
                app.burst.borrow_mut().take_if(|burst| burst.joined == next);
            });
            to_front(&window);
            return;
        }
        let window = match self.empty_window() {
            Some(window) => {
                window.open(paths);
                to_front(&window);
                window.id
            }
            None => {
                self.open_window(paths);
                self.last.get()
            }
        };
        let serial = self.serial();
        *self.burst.borrow_mut() = Some(Burst {
            window,
            serial,
            joined: serial,
        });
        later(JOINS_WITHIN, move |app| {
            app.burst
                .borrow_mut()
                .take_if(|burst| burst.joined == serial);
        });
        later(JOINS_FOR, move |app| {
            app.burst
                .borrow_mut()
                .take_if(|burst| burst.serial == serial);
        });
    }

    /// Explorer starts a process for each selected file: a command waits a moment for the others.
    fn group(self: &Rc<Self>, command: Command, paths: Vec<PathBuf>) {
        let next = self.serial();
        let new = {
            let mut groups = self.groups.borrow_mut();
            match groups.iter_mut().find(|group| group.command == command) {
                Some(group) => {
                    group.paths.extend(paths);
                    group.joined = next;
                    None
                }
                None => {
                    groups.push(Group {
                        command,
                        paths,
                        serial: next,
                        joined: next,
                    });
                    Some(next)
                }
            }
        };
        later(JOINS_WITHIN, move |app| app.run_group(|g| g.joined == next));
        if let Some(serial) = new {
            later(JOINS_FOR, move |app| app.run_group(|g| g.serial == serial));
        }
    }

    fn run_group(self: &Rc<Self>, wanted: impl Fn(&Group) -> bool) {
        let group = {
            let mut groups = self.groups.borrow_mut();
            let at = groups.iter().position(wanted);
            at.map(|at| groups.remove(at))
        };
        if let Some(group) = group {
            self.open_job(group.command, group.paths);
        }
    }

    /// The window of a shell command. It is not shown until there is a reason to.
    fn open_job(self: &Rc<Self>, command: Command, paths: Vec<PathBuf>) {
        if let Some(window) = self.new_window(JOB_SIZE) {
            window.start_job(command, paths);
        }
        self.quit_if_idle();
    }

    /// A window that is made and sized, and not yet shown.
    fn new_window(self: &Rc<Self>, (width, height): (u32, u32)) -> Option<Rc<Window>> {
        let id = self.last.get() + 1;
        self.last.set(id);
        let window = match Window::new(self, id) {
            Ok(window) => window,
            Err(error) => {
                self.failed.borrow_mut().get_or_insert(error);
                return None;
            }
        };
        window
            .ui
            .window()
            .set_size(slint::LogicalSize::new(width as f32, height as f32));
        window
            .ui
            .global::<ui::Theme>()
            .set_reduce_motion(REDUCE_MOTION.load(Ordering::Relaxed));
        self.look.get().paint(&window.ui);
        self.windows.borrow_mut().push(window.clone());
        Some(window)
    }

    pub fn show_window(&self, window: &Window) {
        if let Err(error) = window.ui.show() {
            self.failed.borrow_mut().get_or_insert(error);
        }
        crate::textsize::follow(&window.ui, self.zoom());
        #[cfg(target_os = "macos")]
        if crate::backend::renderer() == "femtovg" {
            once_created(&window.ui, |ui| crate::macos::use_srgb(ui.window()));
        }
        to_front(window);
    }

    /// How much larger than the screen's scale everything is drawn.
    pub fn zoom(&self) -> f32 {
        self.look.get().text_scale
    }

    /// Whether the colours are the system's, and light and dark mean nothing.
    pub fn has_contrast(&self) -> bool {
        self.look.get().contrast.is_some()
    }

    fn restyle(&self, look: Look) {
        let before = self.look.replace(look);
        if before == look {
            return;
        }
        for window in self.windows.borrow().iter() {
            look.paint(&window.ui);
            // One that is not on the screen yet is zoomed when it is shown.
            if before.text_scale != look.text_scale && window.ui.window().is_visible() {
                crate::textsize::change(&window.ui, look.text_scale);
            }
        }
    }

    pub fn waker(&self, id: u64) -> Waker {
        Arc::new(move || {
            // Without an event loop, as in tests, the windows are pumped by hand.
            let _ = slint::invoke_from_event_loop(move || {
                let Some(app) = CURRENT.with(|current| current.borrow().upgrade()) else {
                    return;
                };
                if let Some(window) = app.window(id) {
                    window.pump();
                    app.settle_leaving(id);
                }
            });
        })
    }

    pub fn open_window(self: &Rc<Self>, paths: Vec<PathBuf>) {
        let size = if paths.is_empty() {
            EMPTY_SIZE
        } else {
            self.archive_size()
        };
        let Some(window) = self.new_window(size) else {
            return;
        };
        self.show_window(&window);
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
        if !matches!(window.state(), WindowState::Empty { .. })
            && !window.is_job()
            && !shown.is_maximized()
        {
            let size = shown.size().to_logical(shown.scale_factor());
            self.settings.borrow_mut().window = Some((size.width as u32, size.height as u32));
            self.save_settings();
        }
        let _ = window.ui.hide();
        if window.unfinished() {
            // Deleting half of something, or leaving an unfinished file behind, is worse than staying a moment.
            window.abandon();
            let id = window.id;
            self.leaving.borrow_mut().push(window);
            slint::Timer::single_shot(LEAVE_WITHIN, move || {
                if let Some(app) = CURRENT.with(|current| current.borrow().upgrade()) {
                    app.leaving.borrow_mut().retain(|w| w.id != id);
                    app.quit_if_idle();
                }
            });
        } else {
            drop_later(window);
            self.quit_if_idle();
        }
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

/// Runs `then` once the system's window exists. A window made while the app is running has none yet when it is shown,
/// nor by the next turn of the event loop.
pub(crate) fn once_created(ui: &ui::AppWindow, then: impl FnOnce(&ui::AppWindow) + 'static) {
    let ui = ui.clone_strong();
    // Without an event loop, or on a backend that is not winit, there is nothing to do it to.
    let _ = slint::spawn_local(async move {
        if ui.window().winit_window().await.is_ok() {
            then(&ui);
        }
    });
}

/// Brings a window to the front, as far as the system allows: the launch that asked has passed the right on.
fn to_front(window: &Window) {
    once_created(&window.ui, |ui| {
        ui.window().with_winit_window(|w| {
            w.set_minimized(false);
            w.focus_window();
        });
    });
}

/// Files over or on the window that has the Wayland `surface`.
#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) fn dropped_on(surface: usize, event: DropEvent) {
    let Some(app) = CURRENT.with(|current| current.borrow().upgrade()) else {
        return;
    };
    let windows = app.windows.borrow().clone();
    let window = windows
        .iter()
        .find(|window| crate::dnd::has_surface(window.ui.window(), surface));
    if let Some(window) = window {
        window.dropped(event);
    }
}

impl App {
    pub fn new(config: Config) -> Self {
        Self::with_mailbox(config, Mailbox::default())
    }

    /// With the mailbox that the pipe or socket already delivers to.
    pub fn with_mailbox(config: Config, mailbox: Mailbox) -> Self {
        let settings = Settings::load(config.settings_dir.as_deref());
        let threads = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
        let inner = Rc::new(Inner {
            pool: JobPool::new(JOBS, threads, default_memory_budget()),
            settings: RefCell::new(settings),
            look: Cell::new(config.look),
            config,
            windows: RefCell::new(Vec::new()),
            leaving: RefCell::new(Vec::new()),
            running: Cell::new(false),
            primary: RefCell::new(None),
            mailbox,
            widest_date: OnceCell::new(),
            burst: RefCell::new(None),
            groups: RefCell::new(Vec::new()),
            asked_for_files: Cell::new(false),
            serials: Cell::new(0),
            last: Cell::new(0),
            failed: RefCell::new(None),
            switches: RefCell::new(None),
        });
        CURRENT.with(|current| *current.borrow_mut() = Rc::downgrade(&inner));
        Self(inner)
    }

    /// Gives Settings its tick boxes for the file manager: see [`crate::integrate::system`]. Without this there are
    /// none, as on macOS.
    pub fn offer_switches(&self, entries: Arc<dyn Integration>) {
        *self.0.switches.borrow_mut() = Some(Switcher::new(entries));
    }

    /// Keeps the pipe or socket for as long as there is something to do.
    pub fn stay(&self, primary: Primary) {
        *self.0.primary.borrow_mut() = Some(primary);
    }

    /// What a launch asked for.
    pub fn request(&self, request: Request) {
        self.0.request(request);
    }

    /// What this program's own start asked for. A Mac app that is started for files or for a service gets no
    /// arguments, and hears what it was started for a moment later, so there the empty window waits.
    pub fn start(&self, request: Request) {
        if cfg!(target_os = "macos") && request.paths.is_empty() {
            self.await_launch();
        } else {
            self.request(request);
        }
    }

    /// Waits to hear what the system started the app for. The empty window appears after a few seconds whatever
    /// happens, so that the app is never left with nothing to show.
    pub fn await_launch(&self) {
        later(LAUNCH_SAID_WITHIN, Inner::show_first);
    }

    /// The system has started the app. `plain` is whether it was started only to be opened, not for files or for a
    /// service.
    pub fn launched(&self, plain: bool) {
        self.0.launched(plain);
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
        let mut windows = self.0.windows.borrow().clone();
        windows.extend(self.0.leaving.borrow().iter().cloned());
        for window in windows {
            window.pump();
            self.0.settle_leaving(window.id);
        }
    }

    /// How many closed windows are still finishing a job or a deletion.
    pub fn leaving(&self) -> usize {
        self.0.leaving.borrow().len()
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

    /// Takes what the system asks of a Mac app: the files that the Finder, the Dock or `open` hand over, and the two
    /// services. `heard` is told of each. Call before [`App::run`].
    pub fn watch_opened_files(&self, heard: impl Fn(&Request) + 'static) {
        #[cfg(target_os = "macos")]
        {
            let app = Rc::downgrade(&self.0);
            let watching = crate::macos::watch(move |told| {
                let Some(inner) = app.upgrade() else { return };
                match told {
                    crate::macos::Heard::Asked(request) => {
                        heard(&request);
                        inner.request(request);
                    }
                    crate::macos::Heard::Launched { plain } => inner.launched(plain),
                }
            });
            if let Err(why) = watching {
                eprintln!("tinker-archive: files from the Finder will not arrive: {why}");
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = heard;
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

    /// Follows the system's text size and contrast theme.
    pub fn watch_look(&self) {
        platform::watch_look(|| {
            let look = Look::system();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(app) = CURRENT.with(|current| current.borrow().upgrade()) {
                    app.restyle(look);
                }
            });
        });
    }

    /// The system wants this look now.
    pub fn restyle(&self, look: Look) {
        self.0.restyle(look);
    }

    /// Runs until the last window has closed and its work is done.
    pub fn run(&self) -> Result<(), slint::PlatformError> {
        if let Some(error) = self.0.failed.borrow_mut().take() {
            return Err(error);
        }
        self.0.running.set(true);
        // What arrived before there was an event loop to tell.
        later(Duration::ZERO, |app| app.take_requests());
        let ran = slint::run_event_loop_until_quit();
        // A change to the file manager's entries that is under way is finished first.
        self.0.switches.borrow_mut().take();
        ran
    }
}
