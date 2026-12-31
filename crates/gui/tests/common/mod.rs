//! What the app's tests share: real windows on Slint's testing backend, a real engine, and answers in place of the
//! system's dialogs.

// Each test program uses its own part of this.
#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::fs;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use slint::ComponentHandle;
use slint::platform::{Key, WindowEvent};
use tinker_archive_core::{
    Archive, Entry, Error, Format, JobContext, Limit, Result, Selection, Sink,
};
use tinker_archive_gui::app::{App, Config, Pickers};
use tinker_archive_gui::dragout::{DragEnd, DragOut};
use tinker_archive_gui::look::Look;
use tinker_archive_gui::state::{BatchStage, Stage, WindowState};
use tinker_archive_gui::text::Places;
use tinker_archive_gui::{Opener, ui};

/// Longer than anything here takes, on a slow machine too.
const PATIENCE: Duration = Duration::from_secs(30);

/// What the dialogs answer, and what was asked of the file manager.
#[derive(Default)]
pub struct Answers {
    pub archives: RefCell<Vec<PathBuf>>,
    pub folder: RefCell<Option<PathBuf>>,
    pub revealed: RefCell<Vec<PathBuf>>,
    /// What was dragged out, and how each of those drags is told to have ended.
    pub dragged: RefCell<Vec<Vec<PathBuf>>>,
    pub drag_end: Cell<Option<DragEnd>>,
}

struct Drags(Rc<Answers>);

impl DragOut for Drags {
    fn start(
        &self,
        window: &slint::Window,
        files: Vec<PathBuf>,
        picture: Vec<u8>,
        done: Box<dyn FnOnce(DragEnd)>,
    ) {
        assert!(picture.starts_with(b"\x89PNG"), "no picture");
        self.0.dragged.borrow_mut().push(files);
        // The system keeps the release to itself.
        window.dispatch_event(WindowEvent::PointerExited);
        // As the system does, not before this returns.
        let end = self.0.drag_end.get().unwrap_or(DragEnd::Dropped);
        slint::Timer::single_shot(Duration::ZERO, move || done(end));
    }
}

struct Picks(Rc<Answers>);

impl Pickers for Picks {
    fn archives(&self, _: &ui::AppWindow, done: Box<dyn FnOnce(Vec<PathBuf>)>) {
        done(self.0.archives.borrow().clone());
    }

    fn folder(
        &self,
        _: &ui::AppWindow,
        _: &str,
        _: Option<PathBuf>,
        done: Box<dyn FnOnce(Option<PathBuf>)>,
    ) {
        done(self.0.folder.borrow().clone());
    }
}

pub struct Harness {
    /// Archives are made here, and by default extracted here.
    pub folder: tempfile::TempDir,
    config: tempfile::TempDir,
    pub answers: Rc<Answers>,
    pub app: App,
}

pub fn real_opener() -> Opener {
    Arc::new(tinker_archive_core::open)
}

impl Harness {
    /// Call once in each test: every test thread has a backend of its own.
    pub fn new() -> Self {
        Self::with_opener(real_opener())
    }

    pub fn with_opener(opener: Opener) -> Self {
        Self::with(opener, None)
    }

    /// `downloads` is where an archive in a temporary folder goes. Every archive here is in one, so it is off unless a
    /// test is about that.
    pub fn with(opener: Opener, downloads: Option<PathBuf>) -> Self {
        i_slint_backend_testing::init_no_event_loop();
        let folder = tempfile::tempdir().expect("a temporary folder");
        let config = tempfile::tempdir().expect("a temporary folder");
        fs::create_dir(config.path().join("temporary")).expect("a folder to stage in");
        let answers = Rc::new(Answers::default());
        let app = app(&answers, config.path(), opener, downloads);
        Self {
            folder,
            config,
            answers,
            app,
        }
    }

    pub fn settings_folder(&self) -> &Path {
        self.config.path()
    }

    pub fn file(&self, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let path = self.folder.path().join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("folders made");
        }
        fs::write(&path, content).expect("written");
        path
    }

    pub fn read(&self, name: &str) -> String {
        let path = self.folder.path().join(name);
        fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    pub fn exists(&self, name: &str) -> bool {
        self.folder.path().join(name).exists()
    }

    /// Opens a window on these.
    pub fn open(&self, paths: &[&Path]) -> ui::AppWindow {
        self.app
            .open(paths.iter().map(|p| p.to_path_buf()).collect());
        self.window(0)
    }

    pub fn window(&self, index: usize) -> ui::AppWindow {
        self.app
            .windows()
            .get(index)
            .expect("a window")
            .clone_strong()
    }

    /// Lets time pass until window `index` shows what `done` wants.
    pub fn wait_at(&self, index: usize, what: &str, done: impl Fn(&WindowState) -> bool) {
        let start = Instant::now();
        loop {
            self.turn();
            let state = self.app.state(index);
            if state.as_ref().is_some_and(&done) {
                // Lets the handlers that watch properties run.
                self.turn();
                return;
            }
            assert!(
                start.elapsed() < PATIENCE,
                "waited for {what}; the window shows {state:?}"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    pub fn wait(&self, what: &str, done: impl Fn(&WindowState) -> bool) {
        self.wait_at(0, what, done);
    }

    pub fn wait_stage(&self, what: &str, done: impl Fn(&Stage) -> bool) {
        self.wait(
            what,
            |state| matches!(state, WindowState::Archive { stage, .. } if done(stage)),
        );
    }

    pub fn wait_batch(&self, what: &str, done: impl Fn(&BatchStage) -> bool) {
        self.wait(
            what,
            |state| matches!(state, WindowState::Batch { stage, .. } if done(stage)),
        );
    }

    /// Waits for a complete list.
    pub fn listed(&self) {
        self.wait_stage("the list", |stage| matches!(stage, Stage::Browsing { .. }));
    }

    pub fn finished(&self) {
        self.wait_stage("the job to finish", |stage| {
            matches!(stage, Stage::Finished(_))
        });
    }

    /// Turns until every closed window has done with its work.
    pub fn wait_until_gone(&self) {
        let start = Instant::now();
        while self.app.leaving() > 0 {
            self.turn();
            assert!(start.elapsed() < PATIENCE);
            std::thread::sleep(Duration::from_millis(2));
        }
        self.turn();
    }

    /// One turn of what an event loop would do.
    pub fn turn(&self) {
        self.app.pump();
        // Longer than the button ignores presses for after changing, in a few turns.
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(100));
    }

    /// Past the moment in which a button that has just changed ignores presses.
    pub fn settle(&self) {
        for _ in 0..6 {
            self.turn();
        }
    }
}

fn app(answers: &Rc<Answers>, settings: &Path, opener: Opener, downloads: Option<PathBuf>) -> App {
    let revealed = answers.clone();
    App::new(Config {
        opener,
        pickers: Rc::new(Picks(answers.clone())),
        reveal: Box::new(move |path| revealed.revealed.borrow_mut().push(path.to_owned())),
        places: Places::default(),
        downloads,
        settings_dir: Some(settings.to_owned()),
        look: Look::default(),
        dragger: Some(Rc::new(Drags(answers.clone()))),
        temporary: settings.join("temporary"),
    })
}

pub fn press(window: &ui::AppWindow, key: impl Into<slint::SharedString>) {
    let text = key.into();
    window
        .window()
        .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    window
        .window()
        .dispatch_event(WindowEvent::KeyReleased { text });
}

pub fn type_text(window: &ui::AppWindow, text: &str) {
    for character in text.chars() {
        press(window, character.to_string().as_str());
    }
}

/// `keys` with `Control` held, and `Shift` if `shift`.
pub fn shortcut(window: &ui::AppWindow, shift: bool, key: &str) {
    let held: &[Key] = if shift {
        &[Key::Control, Key::Shift]
    } else {
        &[Key::Control]
    };
    for &modifier in held {
        window.window().dispatch_event(WindowEvent::KeyPressed {
            text: modifier.into(),
        });
    }
    press(window, key);
    for &modifier in held.iter().rev() {
        window.window().dispatch_event(WindowEvent::KeyReleased {
            text: modifier.into(),
        });
    }
}

/// Holds extractions back until it is opened.
#[derive(Default)]
pub struct Gate {
    open: Mutex<bool>,
    opened: Condvar,
}

impl Gate {
    pub fn open(&self) {
        *self.open.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.opened.notify_all();
    }

    fn pass(&self) {
        let open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = self
            .opened
            .wait_timeout_while(open, PATIENCE, |open| !*open);
    }
}

/// A real archive whose extraction waits at `gate`, and the first time ends by saying that `limit` was hit.
struct Gated {
    inner: Box<dyn Archive>,
    gate: Arc<Gate>,
    limit: Arc<Mutex<Option<Limit>>>,
    /// The list waits here, if at all.
    listing: Option<Arc<Gate>>,
    /// What each entry says its size is the first time, in place of the truth. The engine lists again to extract, and
    /// would refuse an archive that promises this much.
    claimed: Option<u64>,
}

impl Archive for Gated {
    fn format(&self) -> Format {
        self.inner.format()
    }

    fn path(&self) -> Option<&Path> {
        self.inner.path()
    }

    fn volumes(&self) -> Vec<PathBuf> {
        self.inner.volumes()
    }

    fn input_size(&self) -> Option<u64> {
        self.inner.input_size()
    }

    fn lists_cheaply(&self) -> bool {
        self.inner.lists_cheaply()
    }

    fn list(
        &mut self,
        job: &JobContext,
        visit: &mut dyn FnMut(&Entry) -> ControlFlow<()>,
    ) -> Result<()> {
        if let Some(gate) = &self.listing {
            gate.pass();
        }
        let Some(claimed) = self.claimed.take() else {
            return self.inner.list(job, visit);
        };
        self.inner.list(job, &mut |entry| {
            let mut entry = entry.clone();
            entry.size = Some(claimed);
            visit(&entry)
        })
    }

    fn extract(&mut self, job: &JobContext, selection: &Selection, sink: &Sink) -> Result<()> {
        self.gate.pass();
        self.inner.extract(job, selection, sink)?;
        match self
            .limit
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            Some(limit) => Err(Error::LimitExceeded(limit)),
            None => Ok(()),
        }
    }
}

pub fn gated_opener(gate: &Arc<Gate>, limit: Option<Limit>) -> Opener {
    gated(gate, limit, None, None)
}

/// A real archive whose entries each say, in the first list, that they are this many bytes.
pub fn claiming_opener(claimed: u64) -> Opener {
    let gate = Arc::new(Gate::default());
    gate.open();
    gated(&gate, None, None, Some(claimed))
}

/// A real archive whose list waits at `listing` and whose extraction waits at `gate`.
pub fn slow_list_opener(listing: &Arc<Gate>, gate: &Arc<Gate>) -> Opener {
    gated(gate, None, Some(listing.clone()), None)
}

fn gated(
    gate: &Arc<Gate>,
    limit: Option<Limit>,
    listing: Option<Arc<Gate>>,
    claimed: Option<u64>,
) -> Opener {
    let gate = gate.clone();
    let limit = Arc::new(Mutex::new(limit));
    Arc::new(move |path, job| {
        Ok(Box::new(Gated {
            inner: tinker_archive_core::open(path, job)?,
            gate: gate.clone(),
            limit: limit.clone(),
            listing: listing.clone(),
            claimed,
        }) as Box<dyn Archive>)
    })
}
