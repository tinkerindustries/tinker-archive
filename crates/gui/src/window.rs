//! One window. [`Controller`] holds what the window is showing and reacts to the person and to the threads that
//! work for it; [`Window`] owns it and the Slint window, and wires the two together.
//!
//! The controller runs on the UI thread only. It never calls the engine and never touches the disk: it sends commands
//! ([`crate::work`]) and reads the answers. What it cannot do while it is borrowed, such as opening another window or
//! a system dialog, it puts on a list of [`Action`]s that are done afterwards.

mod many;
mod one;
mod source;

use std::cell::RefCell;
use std::ffi::OsStr;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use tinker_archive_core::Resolution;

use crate::app::Inner;
use crate::dragout::DragEnd;
use crate::drop::DropEvent;
use crate::integrate::Switch;
use crate::model::{Move, RowsModel};
use crate::settings::{After, ExtractTo};
use crate::single::Command;
use crate::state::{BatchStage, Stage, WindowState};
use crate::strings as s;
use crate::text::clean_os;
use crate::tree::Sort;
use crate::work::{
    About, Inbox, Message, Outbox, Remembered, SideCommand, TreeCommand, mailbox, side_thread,
    tree_thread,
};
use crate::{errors, fonts, label, ui};

use self::many::Many;
use self::one::One;

/// A button that has just changed its meaning ignores the press that was meant for the old one.
const GUARD: Duration = Duration::from_millis(400);
/// How often a running job's counters are read.
pub(crate) const POLL: Duration = Duration::from_millis(100);
/// A search result count is spoken once typing stops.
const SPEAK_AFTER: Duration = Duration::from_millis(500);
/// A shell command's job that is still going after this shows its window.
const SHOW_AFTER: Duration = Duration::from_millis(500);
/// A window that was shown stays at least this long, so that it does not flash past.
const STAY_AT_LEAST: Duration = Duration::from_millis(800);
/// The size of that window.
pub(crate) const JOB_SIZE: (f32, f32) = (440.0, 150.0);

/// How the job of a shell command stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Still to start, going, or waiting for an answer.
    Working,
    /// Done, or given up, and there is nothing to read.
    Done,
    /// Something has to be seen.
    Stays,
}

/// The window of a shell command (docs/design/gui.md, section 6), which is often never seen.
#[derive(Default)]
struct Small {
    /// It has been put on the screen.
    shown: bool,
    /// It has been there long enough to go.
    may_go: bool,
    /// A sheet has made it taller.
    grown: bool,
}

/// Why a folder picker was opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PickFor {
    /// `Change…`: the base for this window.
    Destination,
    /// The setting `Always {folder}`.
    Fixed,
    /// `Ask me each time`: then extract, everything or the selection.
    Extract { all: bool },
    /// The answer to a question before writing.
    Elsewhere,
}

#[derive(Debug)]
pub(crate) enum Action {
    OpenWindow(Vec<PathBuf>),
    /// Close this window.
    Close,
    Quit,
    PickArchives,
    PickFolder(PickFor, Option<PathBuf>),
    Reveal(PathBuf),
    ShowLicences,
    /// Ask to be looked at, if the window is not in front.
    Attention,
    /// Put the window on the screen.
    Show,
    /// Start the system's drag with these files.
    Drag {
        files: Vec<PathBuf>,
        name: String,
        folder: bool,
    },
}

/// Everything of a window that is not the archive or archives in it.
pub(crate) struct Shell {
    pub app: Rc<Inner>,
    me: Weak<Window>,
    pub ui: ui::AppWindow,
    pub outbox: Outbox,
    pub side: Sender<SideCommand>,
    pub tree: Sender<TreeCommand>,
    pub model: Rc<RowsModel>,
    pub passwords: Remembered,
    /// One answer about files that are there, for every archive in the window.
    pub clash_answer: Arc<Mutex<Option<Resolution>>>,
    actions: Vec<Action>,
    /// The shell command of a job window, which says where things go. `None` in an ordinary window.
    pub command: Option<Command>,
    /// The height the label asks for, which a job window takes.
    label_height: f32,
    /// Which tree the list is for.
    pub epoch: u64,
    archives: u64,
    /// The main button ignores presses until this passes.
    pub guard: bool,
    guards: u64,
}

impl Shell {
    pub fn next_archive(&mut self) -> u64 {
        self.archives += 1;
        self.archives
    }

    pub fn act(&mut self, action: Action) {
        self.actions.push(action);
    }

    /// Runs `then` on this window later, if it is still there.
    pub fn after(&self, delay: Duration, then: impl FnOnce(&mut Controller) + 'static) {
        let me = self.me.clone();
        slint::Timer::single_shot(delay, move || {
            if let Some(window) = me.upgrade() {
                window.with(then);
            }
        });
    }

    /// Starts the 400ms in which the main button does not listen.
    pub fn guard_main_button(&mut self) {
        self.guard = true;
        self.guards += 1;
        let this = self.guards;
        self.after(GUARD, move |controller| {
            if controller.shell.guards == this {
                controller.shell.guard = false;
            }
        });
    }

    pub fn focus_list(&self) {
        self.ui.invoke_focus_list();
    }

    pub fn focus_main(&self) {
        self.ui.invoke_focus_main();
    }
}

enum Content {
    Empty,
    One(Box<One>),
    Many(Box<Many>),
}

impl Content {
    fn removing(&self) -> bool {
        match self {
            Content::Empty => false,
            Content::One(one) => one.removing(),
            Content::Many(many) => many.removing(),
        }
    }

    /// How a shell command's job stands.
    fn outcome(&self) -> Outcome {
        match self {
            Content::Empty => Outcome::Done,
            Content::One(one) => one.outcome(),
            Content::Many(many) => many.outcome(),
        }
    }

    /// There is something to see that only the ordinary window shows.
    fn has_details(&self) -> bool {
        match self {
            Content::Empty => false,
            Content::One(one) => one.has_details(),
            Content::Many(many) => many.has_details(),
        }
    }
}

pub(crate) struct Controller {
    pub shell: Shell,
    content: Content,
    inbox: Inbox,
    /// Settings or About, over whatever else there is.
    overlay: Option<ui::SheetKind>,
    /// The file manager's boxes as last set: Open, Here, Folder.
    boxes: [bool; 3],
    /// Changes to them that have not come back yet.
    switching: u32,
    /// Why the last of them failed, until the sheet is opened again.
    switch_failure: Option<String>,
    dropping: Option<String>,
    folder_dropped: bool,
    sort: Sort,
    query: String,
    /// Counts the searches, so that only the last is spoken.
    typed: u64,
    /// The current row of the problem list.
    problem_row: i32,
    state: WindowState,
    /// What was last spoken about, to speak only when it changes.
    spoken: (std::mem::Discriminant<WindowState>, u64),
    /// Reads a running job's counters.
    poll: slint::Timer,
    /// This is the window of a shell command.
    small: Option<Small>,
    /// A row whose press waits for the release to select it alone.
    click: Option<usize>,
}

pub(crate) struct Window {
    pub id: u64,
    pub ui: ui::AppWindow,
    controller: RefCell<Controller>,
}

impl Window {
    pub fn new(app: &Rc<Inner>, id: u64) -> Result<Rc<Self>, slint::PlatformError> {
        let ui = ui::AppWindow::new()?;
        let (outbox, inbox) = mailbox(app.waker(id));
        let model = Rc::new(RowsModel::new());
        ui.set_rows(ModelRc::from(model.clone()));
        crate::strings::fill(ui.global::<ui::Words>());
        // The same font and format for every window, so it is measured once.
        let widest_date = app.widest_date.get_or_init(|| {
            crate::model::widest_date(crate::platform::format_time, |line| {
                ui.set_date_probe(line.into());
                ui.get_date_probe_width()
            })
        });
        ui.global::<ui::Dates>().set_widest(*widest_date);
        ui.set_can_drop(crate::platform::can_drop());
        let window = Rc::new_cyclic(|me| {
            let shell = Shell {
                app: app.clone(),
                me: me.clone(),
                ui: ui.clone_strong(),
                side: side_thread(outbox.clone(), app.config.downloads.clone()),
                tree: tree_thread(outbox.clone()),
                outbox,
                model,
                passwords: Remembered::default(),
                clash_answer: Arc::default(),
                actions: Vec::new(),
                command: None,
                label_height: 0.0,
                epoch: 0,
                archives: 0,
                guard: false,
                guards: 0,
            };
            let state = WindowState::Empty {
                folder_dropped: false,
            };
            Window {
                id,
                ui: ui.clone_strong(),
                controller: RefCell::new(Controller {
                    shell,
                    content: Content::Empty,
                    inbox,
                    overlay: None,
                    boxes: [false; 3],
                    switching: 0,
                    switch_failure: None,
                    dropping: None,
                    folder_dropped: false,
                    sort: Sort::default(),
                    query: String::new(),
                    typed: 0,
                    problem_row: 0,
                    spoken: (std::mem::discriminant(&state), 0),
                    state,
                    poll: slint::Timer::default(),
                    small: None,
                    click: None,
                }),
            }
        });
        crate::drop::watch(&window, app);
        window.wire();
        window.with(|c| c.shell.focus_main());
        Ok(window)
    }

    /// Does something to the controller, shows the result, then does what had to wait.
    pub fn with<R>(self: &Rc<Self>, change: impl FnOnce(&mut Controller) -> R) -> R {
        let (result, actions) = {
            let mut controller = self.controller.borrow_mut();
            let result = change(&mut controller);
            controller.show();
            (result, std::mem::take(&mut controller.shell.actions))
        };
        // A closed window finishes its work and does nothing else.
        let leaving = self.controller.borrow().shell.app.is_leaving(self.id);
        for action in actions.into_iter().filter(|_| !leaving) {
            self.perform(action);
        }
        result
    }

    fn perform(self: &Rc<Self>, action: Action) {
        let app = self.controller.borrow().shell.app.clone();
        match action {
            Action::OpenWindow(paths) => app.open_window(paths),
            Action::Close => app.close(self.id),
            Action::Quit => app.quit(),
            Action::PickArchives => {
                let window = Rc::downgrade(self);
                app.config.pickers.clone().archives(
                    &self.ui,
                    Box::new(move |paths| {
                        if let Some(window) = window.upgrade()
                            && !paths.is_empty()
                        {
                            window.open(paths);
                        }
                    }),
                );
            }
            Action::PickFolder(why, start) => {
                let window = Rc::downgrade(self);
                let title = if why == PickFor::Fixed {
                    s::PICK_FIXED_FOLDER
                } else {
                    s::PICK_FOLDER
                };
                app.config.pickers.clone().folder(
                    &self.ui,
                    title,
                    start,
                    Box::new(move |folder| {
                        if let (Some(window), Some(folder)) = (window.upgrade(), folder) {
                            window.with(|c| c.folder_picked(why, folder));
                        }
                    }),
                );
            }
            Action::Reveal(path) => (app.config.reveal)(&path),
            Action::ShowLicences => app.show_licences(),
            Action::Attention => crate::drop::attention(&self.ui),
            Action::Show => app.show_window(self),
            Action::Drag {
                files,
                name,
                folder,
            } => {
                // Slint may be in the middle of the move that this began with. A press that ends before it has done
                // with that is not over for it.
                let window = Rc::downgrade(self);
                slint::Timer::single_shot(Duration::ZERO, move || {
                    if let Some(window) = window.upgrade() {
                        window.start_drag(&app, files, &name, folder);
                    }
                });
            }
        }
    }

    fn start_drag(self: &Rc<Self>, app: &Rc<Inner>, files: Vec<PathBuf>, name: &str, folder: bool) {
        let Some(dragger) = &app.config.dragger else {
            return;
        };
        let window = Rc::downgrade(self);
        dragger.start(
            self.ui.window(),
            files,
            crate::dragout::picture(name, folder),
            Box::new(move |end| {
                if let Some(window) = window.upgrade() {
                    window.with(|c| c.drag_ended(end));
                }
            }),
        );
    }

    /// Opens one archive here, or several.
    pub fn open(self: &Rc<Self>, paths: Vec<PathBuf>) {
        self.with(|c| c.open(paths));
    }

    /// Takes more files from a launch that came with the one that opened this window. `false` if it has gone too
    /// far to take them.
    pub fn join(self: &Rc<Self>, paths: Vec<PathBuf>) -> bool {
        self.with(|c| c.join(paths))
    }

    /// Runs a shell command in this window, which is not shown yet.
    pub fn start_job(self: &Rc<Self>, command: Command, paths: Vec<PathBuf>) {
        self.with(|c| {
            c.shell.command = Some(command);
            c.small = Some(Small::default());
            c.open(paths);
            c.shell.after(SHOW_AFTER, |controller| {
                if controller.content.outcome() == Outcome::Working {
                    controller.show_job_window();
                }
            });
        });
    }

    /// Whether this is still the small window of a shell command.
    pub fn is_job(&self) -> bool {
        self.controller.borrow().small.is_some()
    }

    /// Reads what the threads have sent.
    pub fn pump(self: &Rc<Self>) {
        self.with(|c| {
            for message in c.inbox.take() {
                c.receive(message);
            }
        });
    }

    pub fn dropped(self: &Rc<Self>, event: DropEvent) {
        self.with(|c| c.dropped(event));
    }

    pub fn state(&self) -> WindowState {
        self.controller.borrow().state.clone()
    }

    /// Something is still being written or deleted.
    pub fn unfinished(&self) -> bool {
        match &self.controller.borrow().content {
            Content::Empty => false,
            Content::One(one) => one.unfinished(),
            Content::Many(many) => many.unfinished(),
        }
    }

    /// Stops reading, for a window that has closed.
    pub fn abandon(&self) {
        match &mut self.controller.borrow_mut().content {
            Content::Empty => {}
            Content::One(one) => one.abandon(),
            Content::Many(many) => many.abandon(),
        }
    }

    /// The close button of the title bar. `true` if the window may go.
    pub fn may_close(self: &Rc<Self>) -> bool {
        self.with(Controller::may_close)
    }

    /// Connects the Slint window's callbacks to the controller.
    fn wire(self: &Rc<Self>) {
        let ui = &self.ui;
        macro_rules! on {
            ($register:ident, |$c:ident $(, $arg:ident)*| $body:expr) => {{
                let window = Rc::downgrade(self);
                ui.$register(move |$($arg),*| {
                    if let Some(window) = window.upgrade() {
                        window.with(|$c| $body);
                    }
                });
            }};
        }
        on!(on_open, |c| c.shell.act(Action::PickArchives));
        on!(on_quit_requested, |c| c.shell.act(Action::Quit));
        on!(on_close_requested, |c| c.close_asked());
        on!(on_extract_all, |c| c.extract(true));
        on!(on_extract_selected, |c| c.extract(false));
        on!(on_select_all, |c| c.select_all());
        on!(on_open_settings, |c| c
            .open_overlay(ui::SheetKind::Settings));
        on!(on_open_about, |c| c.open_overlay(ui::SheetKind::About));
        on!(on_primary, |c| c.primary());
        on!(on_secondary, |c| c.secondary());
        on!(on_change_destination, |c| c.change_destination());
        on!(on_use_existing_folder, |c| c.use_existing());
        on!(on_clear_selection, |c| c.clear_selection());
        on!(on_find, |c, text| c.find(&text));
        on!(on_sort, |c, column| c.sort_by(column));
        on!(on_row_pressed, |c, row, control, shift| c
            .row_pressed(row, control, shift));
        on!(on_row_toggled, |c, row| c.row_toggled(row));
        on!(on_row_dragged, |c, row| c.row_dragged(row));
        on!(on_row_released, |c, row, dragged| c
            .row_released(row, dragged));
        on!(on_row_expanded, |c, row| c.row_expanded(row));
        on!(on_row_activated, |c, row| c.row_activated(row));
        on!(on_row_menu, |c, row| c.row_menu_opening(row));
        on!(on_row_command, |c, command| c.row_command(command));
        on!(on_archive_opened, |c, id| c.archive_opened(id));
        on!(on_archive_removed, |c, id| c.archive_removed(id));
        on!(on_password_given, |c, text, all| c
            .password_given(&text, all));
        on!(on_archive_skipped, |c| c.archive_skipped());
        on!(on_conflict_answered, |c, answer| c
            .conflict_answered(answer));
        on!(on_sheet_confirmed, |c| c.sheet_confirmed());
        on!(on_sheet_other_clicked, |c| c.sheet_other());
        on!(on_sheet_dismissed, |c| c.sheet_dismissed());
        on!(on_choose_fixed_folder, |c| c
            .shell
            .act(Action::PickFolder(PickFor::Fixed, None)));
        on!(on_show_licences, |c| c.shell.act(Action::ShowLicences));
        on!(on_setting_changed, |c, extract_to, after| c
            .setting_changed(extract_to, after));
        on!(on_shell_changed, |c| c.shell_changed());
        on!(on_open_default_apps, |c| c.open_default_apps());

        // Sent while a sheet is being made, so it does not touch the controller at once.
        let window = Rc::downgrade(self);
        ui.on_sheet_wants(move |height| {
            let window = window.clone();
            slint::Timer::single_shot(Duration::ZERO, move || {
                if let Some(window) = window.upgrade() {
                    grow(window.ui.window(), 0.0, height);
                }
            });
        });
        let window = Rc::downgrade(self);
        ui.on_label_wants(move |height| {
            let window = window.clone();
            slint::Timer::single_shot(Duration::ZERO, move || {
                if let Some(window) = window.upgrade() {
                    window.with(|c| c.label_wants(height));
                }
            });
        });
        let window = Rc::downgrade(self);
        ui.on_list_key(move |text, control, shift, alt, rows_shown| {
            window.upgrade().is_some_and(|window| {
                window.with(|c| c.list_key(&text, control, shift, alt, rows_shown))
            })
        });
        let window = Rc::downgrade(self);
        ui.window().on_close_requested(move || {
            let Some(window) = window.upgrade() else {
                return slint::CloseRequestResponse::HideWindow;
            };
            if !window.may_close() {
                return slint::CloseRequestResponse::KeepWindowShown;
            }
            let app = window.controller.borrow().shell.app.clone();
            app.close(window.id);
            slint::CloseRequestResponse::HideWindow
        });
    }
}

impl Controller {
    fn receive(&mut self, message: Message) {
        match message {
            Message::Tree(snapshot) => {
                if snapshot.epoch != self.shell.epoch {
                    return;
                }
                self.shell.model.show(snapshot);
                if let Content::One(one) = &mut self.content {
                    one.tree_changed(&mut self.shell);
                }
            }
            Message::Archive(number, about) => match &mut self.content {
                Content::One(one) => one.about(&mut self.shell, number, about),
                Content::Many(many) => many.about(&mut self.shell, number, about),
                Content::Empty => discard_question(about),
            },
            Message::Placed { asked, placement } => match &mut self.content {
                Content::One(one) => one.placed(&mut self.shell, asked, placement),
                Content::Many(many) => many.placed(asked, placement),
                Content::Empty => {}
            },
            Message::Base { archive, folder } => match &mut self.content {
                Content::One(one) => one.base_found(&mut self.shell, archive, folder),
                Content::Many(many) => many.base_found(&mut self.shell, archive, folder),
                Content::Empty => {}
            },
            Message::Space { asked, short } => {
                if let Content::Many(many) = &mut self.content {
                    many.space_checked(&mut self.shell, asked, short);
                }
            }
            Message::Switched(done) => self.switched(done),
            Message::Discarded(discarded) => match &mut self.content {
                Content::One(one) => one.discarded(&mut self.shell, discarded),
                Content::Many(many) => many.discarded(&mut self.shell, discarded),
                Content::Empty => {}
            },
        }
    }

    fn open(&mut self, mut paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        // A window with a job keeps it, as does the small window of a shell command; the archives get their own.
        let small = self.small.is_some() && !matches!(self.content, Content::Empty);
        if self.state.running() || small {
            self.shell.act(Action::OpenWindow(paths));
            return;
        }
        self.folder_dropped = false;
        self.overlay = None;
        self.query.clear();
        self.shell.ui.set_query(SharedString::new());
        self.shell.epoch += 1;
        self.shell.model.clear();
        let _ = self.shell.tree.send(TreeCommand::Reset(self.shell.epoch));
        self.shell.clash_answer = Arc::default();
        let names = paths.iter().filter_map(|path| path.file_name());
        fonts::read_as(names.filter_map(OsStr::to_str).find_map(fonts::language_of));
        self.content = if paths.len() == 1 {
            Content::One(Box::new(One::open(&mut self.shell, paths.remove(0))))
        } else {
            Content::Many(Box::new(Many::open(&mut self.shell, paths)))
        };
        if self.small.is_none() {
            let (width, height) = self.shell.app.archive_size();
            grow(self.shell.ui.window(), width as f32, height as f32);
        }
        self.shell.focus_main();
    }

    fn join(&mut self, paths: Vec<PathBuf>) -> bool {
        let mut all = match &self.content {
            _ if self.small.is_some() || self.state.running() => return false,
            Content::Empty => Vec::new(),
            Content::One(one) if one.untouched() => vec![one.path().to_owned()],
            Content::Many(many) if many.untouched() => many.paths(),
            _ => return false,
        };
        let before = all.len();
        for path in paths {
            if !all.contains(&path) {
                all.push(path);
            }
        }
        // Opening them again costs little this early, and there is one way in.
        if all.len() != before {
            self.open(all);
        }
        true
    }

    /// Puts the small window on the screen, and notes when it may go again.
    fn show_job_window(&mut self) {
        let Some(small) = &mut self.small else { return };
        if small.shown {
            return;
        }
        small.shown = true;
        self.shell.act(Action::Show);
        self.shell.after(STAY_AT_LEAST, |controller| {
            if let Some(small) = &mut controller.small {
                small.may_go = true;
            }
        });
    }

    /// Makes the small window an ordinary one, on the same archives.
    fn become_ordinary(&mut self) {
        let Some(small) = self.small.take() else {
            return;
        };
        self.shell.command = None;
        let (width, height) = self.shell.app.archive_size();
        grow(self.shell.ui.window(), width as f32, height as f32);
        crate::textsize::follow(&self.shell.ui, self.shell.app.zoom());
        if !small.shown {
            self.shell.act(Action::Show);
        }
    }

    /// Shows, keeps or closes the small window, by how its job stands.
    fn follow_job(&mut self) {
        let asks = label::sheet(&self.state).is_some();
        // A page of explanation needs the room of an ordinary window.
        if label::page(&self.state).is_some() {
            self.become_ordinary();
            return;
        }
        let outcome = self.content.outcome();
        let Some(small) = &mut self.small else { return };
        if outcome == Outcome::Done && !asks {
            if !small.shown || small.may_go {
                self.shell.act(Action::Close);
            }
            return;
        }
        // A window made taller for a question goes back to its size once that is answered.
        let shrink = std::mem::replace(&mut small.grown, asks) && !asks;
        if asks || outcome == Outcome::Stays {
            self.show_job_window();
        }
        if shrink {
            self.size_job_window();
        }
    }

    /// The small window's own size: the label and nothing else.
    fn size_job_window(&self) {
        let window = self.shell.ui.window();
        let height = self.shell.label_height.max(JOB_SIZE.1);
        crate::textsize::resize(window, JOB_SIZE.0, height);
    }

    fn label_wants(&mut self, height: f32) {
        self.shell.label_height = height;
        if self.small.as_ref().is_some_and(|small| !small.grown) {
            self.size_job_window();
        }
    }

    fn dropped(&mut self, event: DropEvent) {
        // Rows dragged out and let go over one of our own windows carry the staged files: nothing to open.
        let temporary = &self.shell.app.config.temporary;
        let event = match event {
            DropEvent::Hover(paths) => DropEvent::Hover(not_staged(paths, temporary)),
            DropEvent::Dropped(paths) => DropEvent::Dropped(not_staged(paths, temporary)),
            DropEvent::Left => DropEvent::Left,
        };
        match event {
            DropEvent::Hover(paths) => {
                self.dropping = match paths.as_slice() {
                    [] => None,
                    [one] => Some(format!(
                        "Open {}",
                        one.file_name().map(clean_os).unwrap_or_default()
                    )),
                    several => Some(format!("Open {}", s::archives(several.len() as u64))),
                };
            }
            DropEvent::Left => self.dropping = None,
            DropEvent::Dropped(paths) => {
                self.dropping = None;
                // Which are folders is read from the disk, which the UI thread may do for names just dropped:
                // the engine is not asked.
                let (folders, files): (Vec<_>, Vec<_>) =
                    paths.into_iter().partition(|p| p.is_dir());
                if files.is_empty() {
                    self.folder_dropped = !folders.is_empty();
                    return;
                }
                self.open(files);
            }
        }
    }

    /// Anything the person does ends the note about a dropped folder.
    fn acted(&mut self) {
        self.folder_dropped = false;
    }

    fn may_close(&mut self) -> bool {
        match &mut self.content {
            Content::Empty => true,
            Content::One(one) => one.may_close(&mut self.shell),
            Content::Many(many) => many.may_close(&mut self.shell),
        }
    }

    fn close_asked(&mut self) {
        if self.may_close() {
            self.shell.act(Action::Close);
        }
    }

    fn asking(&self) -> bool {
        self.overlay.is_some() || label::sheet(&self.state).is_some()
    }

    fn open_overlay(&mut self, kind: ui::SheetKind) {
        if label::sheet(&self.state).is_none() {
            let settings = self.shell.app.settings.borrow().clone();
            if kind == ui::SheetKind::Settings {
                self.shell.ui.set_setting_where(match settings.extract_to {
                    ExtractTo::ArchiveFolder => 0,
                    ExtractTo::Ask => 1,
                    ExtractTo::Fixed => 2,
                });
                self.shell
                    .ui
                    .set_setting_after(i32::from(settings.after == After::ShowAndClose));
                self.switch_failure = None;
                self.show_switches();
            }
            self.overlay = Some(kind);
        }
    }

    /// Sets the file manager's part of Settings from what is on the system now.
    fn show_switches(&mut self) {
        let ui = &self.shell.ui;
        let status = self
            .shell
            .app
            .switches
            .borrow()
            .as_ref()
            .map(|switches| switches.entries.status());
        let Some(status) = status else {
            ui.set_shell_heading(SharedString::new());
            return;
        };
        let commands = status.here.is_some() || status.folder.is_some();
        let heading = match (status.open.is_some() || commands, status.explorer) {
            (false, _) => "",
            (true, true) => s::IN_EXPLORER,
            (true, false) => s::IN_FILE_MANAGER,
        };
        self.boxes = [status.open, status.here, status.folder].map(|on| on == Some(true));
        let [open, here, folder] = self.boxes;
        ui.set_shell_offer(status.open.is_some());
        ui.set_shell_commands(commands);
        ui.set_shell_open(open);
        ui.set_shell_here(here);
        ui.set_shell_folder(folder);
        ui.set_shell_defaults(status.default_apps);
        let note = match &self.switch_failure {
            Some(failure) => s::could_not_change(failure),
            None => s::shell_note(&status.note),
        };
        ui.set_shell_note(note.into());
        ui.set_shell_heading(heading.into());
    }

    /// A box was ticked or unticked: it is changed on the switches' thread.
    fn shell_changed(&mut self) {
        let ui = &self.shell.ui;
        let now = [
            ui.get_shell_open(),
            ui.get_shell_here(),
            ui.get_shell_folder(),
        ];
        let switches = self.shell.app.switches.borrow();
        let Some(switches) = switches.as_ref() else {
            return;
        };
        let asked = [Switch::Open, Switch::Here, Switch::Folder]
            .into_iter()
            .zip(now)
            .zip(self.boxes);
        for ((switch, on), before) in asked {
            if on != before {
                self.switching += 1;
                switches.change(switch, on, self.shell.outbox.clone());
            }
        }
        self.boxes = now;
    }

    fn switched(&mut self, done: std::io::Result<()>) {
        self.switching = self.switching.saturating_sub(1);
        if let Err(error) = done {
            self.switch_failure = Some(errors::system_message(&error));
        }
        // The boxes go back to what the system has once nothing more is on its way.
        if self.switching == 0 {
            self.show_switches();
        }
    }

    fn open_default_apps(&self) {
        if let Some(switches) = self.shell.app.switches.borrow().as_ref() {
            switches.entries.open_default_apps();
        }
    }

    fn setting_changed(&mut self, extract_to: i32, after: i32) {
        let needs_folder = {
            let mut settings = self.shell.app.settings.borrow_mut();
            settings.after = if after == 1 {
                After::ShowAndClose
            } else {
                After::Stay
            };
            match extract_to {
                2 if settings.fixed_folder.is_none() => true,
                2 => {
                    settings.extract_to = ExtractTo::Fixed;
                    false
                }
                1 => {
                    settings.extract_to = ExtractTo::Ask;
                    false
                }
                _ => {
                    settings.extract_to = ExtractTo::ArchiveFolder;
                    false
                }
            }
        };
        if needs_folder {
            // Until a folder is picked, the choice is what it was.
            let chosen = match self.shell.app.settings.borrow().extract_to {
                ExtractTo::ArchiveFolder => 0,
                ExtractTo::Ask => 1,
                ExtractTo::Fixed => 2,
            };
            self.shell.ui.set_setting_where(chosen);
            self.shell.act(Action::PickFolder(PickFor::Fixed, None));
        } else {
            self.shell.app.save_settings();
            self.destination_changed();
        }
    }

    fn folder_picked(&mut self, why: PickFor, folder: PathBuf) {
        if why == PickFor::Fixed {
            {
                let mut settings = self.shell.app.settings.borrow_mut();
                settings.fixed_folder = Some(folder);
                settings.extract_to = ExtractTo::Fixed;
            }
            self.shell.app.save_settings();
            self.shell.ui.set_setting_where(2);
            self.destination_changed();
            return;
        }
        match &mut self.content {
            Content::One(one) => one.folder_picked(&mut self.shell, why, folder),
            Content::Many(many) => many.folder_picked(&mut self.shell, why, folder),
            Content::Empty => {}
        }
        self.shell.focus_main();
    }

    fn destination_changed(&mut self) {
        match &mut self.content {
            Content::One(one) => one.replan(&mut self.shell),
            Content::Many(many) => many.replan(&mut self.shell),
            Content::Empty => {}
        }
    }

    fn primary(&mut self) {
        self.acted();
        if self.shell.guard || self.overlay.is_some() {
            return;
        }
        match &mut self.content {
            Content::Empty => self.shell.act(Action::PickArchives),
            Content::One(one) => one.primary(&mut self.shell),
            Content::Many(many) => many.primary(&mut self.shell),
        }
    }

    fn secondary(&mut self) {
        self.acted();
        // `Details`, in a job window.
        if self.small.is_some() && self.content.has_details() {
            self.become_ordinary();
            return;
        }
        match &mut self.content {
            Content::One(one) => one.secondary(&mut self.shell),
            Content::Many(many) => many.secondary(&mut self.shell),
            Content::Empty => {}
        }
    }

    fn extract(&mut self, all: bool) {
        self.acted();
        if self.asking() || self.shell.guard {
            return;
        }
        match &mut self.content {
            Content::One(one) => one.extract(&mut self.shell, all),
            Content::Many(many) if all => many.extract(&mut self.shell),
            _ => {}
        }
    }

    fn change_destination(&mut self) {
        self.acted();
        if self.asking() || self.state.running() {
            return;
        }
        let start = match &self.content {
            Content::One(one) => one.base(),
            Content::Many(many) => many.base(),
            Content::Empty => return,
        };
        self.shell
            .act(Action::PickFolder(PickFor::Destination, start));
    }

    fn use_existing(&mut self) {
        self.acted();
        if let Content::One(one) = &mut self.content {
            one.use_existing(&mut self.shell);
        }
    }

    fn selection_changed(&mut self) {
        self.folder_dropped = false;
        if let Content::One(one) = &mut self.content {
            one.selection_changed(&mut self.shell);
        }
    }

    /// Ticking is off while a job runs or a sheet is open.
    fn may_select(&self) -> bool {
        !self.state.running()
            && !self.asking()
            && !self.problems_shown()
            && matches!(self.content, Content::One(_))
    }

    /// The list shows what went wrong, in place of the archive's contents.
    fn problems_shown(&self) -> bool {
        matches!(
            &self.state,
            WindowState::Archive {
                stage: Stage::Problems(problems),
                ..
            } if problems.single.is_none()
        )
    }

    fn clear_selection(&mut self) {
        if self.may_select() {
            self.shell.model.select_none();
            self.selection_changed();
        }
    }

    fn select_all(&mut self) {
        // Also the menu's `Select all`, which the list does not otherwise hear.
        if self.may_select() {
            self.shell.model.select_all();
            self.selection_changed();
        }
    }

    fn row(row: i32) -> Option<usize> {
        usize::try_from(row).ok()
    }

    fn row_pressed(&mut self, row: i32, control: bool, shift: bool) {
        let Some(row) = Self::row(row) else { return };
        self.click = None;
        // A press on one of several selected rows may be the start of a drag of all of them: it selects the row alone
        // only when the button is let go without one.
        if self.shell.app.config.dragger.is_some()
            && !control
            && !shift
            && self.may_select()
            && self.shell.model.ticked(row)
            && self.shell.model.selection().top.len() > 1
        {
            self.shell.model.move_to(row, Move::Keep);
            self.click = Some(row);
            return;
        }
        if self.may_select() {
            self.shell.model.press(row, control, shift);
            self.selection_changed();
        } else {
            self.shell.model.move_to(row, Move::Keep);
        }
    }

    /// The pointer moved away from a pressed row.
    fn row_dragged(&mut self, row: i32) {
        let Some(row) = Self::row(row) else { return };
        self.click = None;
        let dragger = self.shell.app.config.dragger.as_ref();
        if dragger.is_none_or(|dragger| !dragger.available()) || !self.may_select() {
            return;
        }
        if !self.shell.model.ticked(row) {
            self.shell.model.press(row, false, false);
            self.selection_changed();
        }
        // A blocked row is not selected by a press, and there is nothing of it to drag.
        if !self.shell.model.ticked(row) {
            return;
        }
        if let Content::One(one) = &mut self.content {
            one.drag(&mut self.shell);
        }
    }

    fn row_released(&mut self, row: i32, dragged: bool) {
        if let Content::One(one) = &mut self.content {
            one.released();
        }
        let Some(row) = Self::row(row) else { return };
        if self.click.take() == Some(row) && !dragged && self.may_select() {
            self.shell.model.press(row, false, false);
            self.selection_changed();
        }
    }

    fn staging_is_slow(&mut self, folder: &std::path::Path) {
        if let Content::One(one) = &mut self.content {
            one.staging_is_slow(folder);
        }
    }

    fn drag_ended(&mut self, end: DragEnd) {
        if let Content::One(one) = &mut self.content {
            one.drag_ended(end);
        }
    }

    fn row_toggled(&mut self, row: i32) {
        let Some(row) = Self::row(row) else { return };
        if self.may_select() {
            self.shell.model.toggle(row);
            self.selection_changed();
        }
    }

    fn row_expanded(&mut self, row: i32) {
        if let Some(row) = Self::row(row) {
            self.shell.model.toggle_open(row);
        }
    }

    /// A double click, or `Enter`: a folder opens; a file is extracted, never started.
    fn row_activated(&mut self, row: i32) {
        let Some(row) = Self::row(row) else { return };
        let Some(id) = self.shell.model.node(row) else {
            return;
        };
        let tree = self.shell.model.tree();
        let Some(node) = tree.nodes.get(id as usize) else {
            return;
        };
        if node.is_folder() && node.blocked.is_none() {
            self.shell.model.toggle_open(row);
        } else if node.blocked.is_none() && self.may_select() {
            self.shell.model.select_if_not(row);
            self.selection_changed();
            self.extract(false);
        }
    }

    fn row_menu_opening(&mut self, row: i32) {
        if self.problems_shown() {
            self.problem_row = row;
            return;
        }
        let Some(row) = Self::row(row) else { return };
        if self.may_select() {
            self.shell.model.select_if_not(row);
            self.selection_changed();
        }
    }

    /// The row menu: 0 extract, 1 select all, 2 open all inside, 3 close all folders, 4 copy details.
    fn row_command(&mut self, command: i32) {
        match command {
            0 => self.extract(false),
            1 => self.select_all(),
            2 => {
                if let Some(row) = self.shell.model.current() {
                    self.shell.model.open_all_inside(row);
                }
            }
            3 => self.shell.model.close_all(),
            4 => self.copy_details(),
            _ => {}
        }
    }

    /// `Copy details`, of a problem row.
    fn copy_details(&mut self) {
        let Content::One(one) = &self.content else {
            return;
        };
        if let Some(row) = Self::row(self.problem_row)
            && let Some(details) = one.problem_details(row)
        {
            self.shell.ui.set_clipboard_text(details.into());
            self.shell.ui.invoke_copy_clipboard();
        }
    }

    /// The keys that move in the problem list, which has nothing to open or tick.
    fn problem_key(&mut self, text: &str, shift: bool) -> bool {
        use slint::platform::Key;
        let is = |key: Key| text == SharedString::from(key).as_str();
        let count = slint::Model::row_count(&self.shell.ui.get_rows());
        let last = i32::try_from(count).unwrap_or(i32::MAX).saturating_sub(1);
        let target = if is(Key::UpArrow) {
            self.problem_row - 1
        } else if is(Key::DownArrow) {
            self.problem_row + 1
        } else if is(Key::Home) {
            0
        } else if is(Key::End) {
            last
        } else if is(Key::Menu) || (is(Key::F10) && shift) {
            self.shell.ui.invoke_show_row_menu();
            return true;
        } else {
            return false;
        };
        self.problem_row = target.clamp(0, last.max(0));
        self.shell.ui.invoke_reveal(self.problem_row);
        true
    }

    fn find(&mut self, text: &str) {
        self.acted();
        if self.query == text {
            return;
        }
        text.clone_into(&mut self.query);
        let _ = self
            .shell
            .tree
            .send(TreeCommand::Search(self.query.clone()));
        self.typed += 1;
        let this = self.typed;
        self.shell.after(SPEAK_AFTER, move |controller| {
            if controller.typed == this
                && let Some(found) = controller.shell.model.found()
            {
                controller.shell.ui.set_announce(s::found(found).into());
            }
        });
    }

    fn sort_by(&mut self, column: ui::SortColumn) {
        self.sort = if self.sort.column == column {
            Sort {
                column,
                descending: !self.sort.descending,
            }
        } else {
            // Size and date start with the largest and the newest.
            Sort {
                column,
                descending: column != ui::SortColumn::Name,
            }
        };
        let _ = self.shell.tree.send(TreeCommand::Sort(self.sort));
    }

    /// A key in the list (docs/design/gui.md, section 14). `true` if it was used.
    fn list_key(
        &mut self,
        text: &str,
        control: bool,
        shift: bool,
        alt: bool,
        rows_shown: i32,
    ) -> bool {
        use slint::platform::Key;
        if self.problems_shown() {
            return self.problem_key(text, shift);
        }
        let is = |key: Key| text == SharedString::from(key).as_str();
        let count = slint::Model::row_count(&*self.shell.model);
        let current = self.shell.model.current();
        let page = Self::row(rows_shown).unwrap_or(1).saturating_sub(1).max(1);
        let last = count.saturating_sub(1);
        let target = if is(Key::UpArrow) {
            Some(current.map_or(0, |c| c.saturating_sub(1)))
        } else if is(Key::DownArrow) {
            Some(current.map_or(0, |c| (c + 1).min(last)))
        } else if is(Key::Home) {
            Some(0)
        } else if is(Key::End) {
            Some(last)
        } else if is(Key::PageUp) {
            Some(current.map_or(0, |c| c.saturating_sub(page)))
        } else if is(Key::PageDown) {
            Some(current.map_or(0, |c| (c + page).min(last)))
        } else {
            None
        };
        if let Some(target) = target {
            if count == 0 {
                return true;
            }
            let how = if !self.may_select() || control {
                Move::Keep
            } else if shift {
                Move::Extend
            } else {
                Move::Select
            };
            self.shell.model.move_to(target, how);
            if how != Move::Keep {
                self.selection_changed();
            }
            self.reveal_current();
            return true;
        }
        if is(Key::RightArrow) {
            // `⌥→` on macOS opens everything inside.
            match current {
                Some(row) if alt => self.shell.model.open_all_inside(row),
                Some(_) => {
                    self.shell.model.right();
                    self.selection_changed();
                }
                None => {}
            }
            self.reveal_current();
        } else if is(Key::LeftArrow) {
            self.shell.model.left();
            self.selection_changed();
            self.reveal_current();
        } else if is(Key::Return) {
            match current.and_then(|row| Some((row, self.shell.model.node(row)?))) {
                Some((row, id)) => {
                    let folder = self
                        .shell
                        .model
                        .tree()
                        .nodes
                        .get(id as usize)
                        .is_some_and(|n| n.is_folder() && n.blocked.is_none());
                    if folder {
                        self.shell.model.toggle_open(row);
                    } else if self.shell.model.any_ticked() {
                        self.extract(false);
                    } else {
                        self.row_activated(i32::try_from(row).unwrap_or(-1));
                    }
                }
                None => return false,
            }
        } else if is(Key::Menu) || (is(Key::F10) && shift) {
            if let Some(row) = current {
                let row = i32::try_from(row).unwrap_or(0);
                self.row_menu_opening(row);
                self.shell.ui.invoke_show_row_menu();
            }
        } else if text == " " && !control {
            if let Some(row) = current.or((count > 0).then_some(0)) {
                self.row_toggled(i32::try_from(row).unwrap_or(0));
            }
        } else if text == "*" && !control {
            if let Some(row) = current {
                self.shell.model.open_all_inside(row);
            }
        } else if control && text.eq_ignore_ascii_case("a") {
            self.select_all();
        } else if !control && !alt && text.chars().next().is_some_and(char::is_alphanumeric) {
            // Typing goes to Find, with what was typed.
            let typed = format!("{}{text}", self.query);
            self.shell.ui.set_query(typed.as_str().into());
            self.find(&typed);
            self.shell.ui.invoke_focus_find();
        } else {
            return false;
        }
        true
    }

    fn reveal_current(&mut self) {
        if let Some(row) = self.shell.model.current() {
            self.shell.ui.set_current(i32::try_from(row).unwrap_or(-1));
            self.shell.ui.invoke_reveal(i32::try_from(row).unwrap_or(0));
        }
    }

    fn archive_opened(&mut self, id: i32) {
        if let Content::Many(many) = &mut self.content {
            many.opened(&mut self.shell, id);
        }
    }

    fn archive_removed(&mut self, id: i32) {
        if let Content::Many(many) = &mut self.content
            && many.removed(id)
        {
            self.content = Content::Empty;
        }
    }

    fn password_given(&mut self, password: &str, for_all: bool) {
        match &mut self.content {
            Content::One(one) => one.password_given(&mut self.shell, password),
            Content::Many(many) => many.password_given(&mut self.shell, password, for_all),
            Content::Empty => {}
        }
    }

    fn archive_skipped(&mut self) {
        if let Content::Many(many) = &mut self.content {
            many.skip(&mut self.shell);
        }
    }

    fn conflict_answered(&mut self, answer: i32) {
        let resolution = match answer {
            0 => Resolution::Rename,
            1 => Resolution::Replace,
            _ => Resolution::Skip,
        };
        match &mut self.content {
            Content::One(one) => one.clash_answered(&mut self.shell, resolution),
            Content::Many(many) => many.clash_answered(&mut self.shell, resolution),
            Content::Empty => {}
        }
    }

    fn sheet_confirmed(&mut self) {
        match &mut self.content {
            Content::One(one) => one.confirmed(&mut self.shell),
            Content::Many(many) => many.confirmed(&mut self.shell),
            Content::Empty => {}
        }
    }

    fn sheet_other(&mut self) {
        match &mut self.content {
            Content::One(one) => one.other(&mut self.shell),
            Content::Many(many) => many.other(&mut self.shell),
            Content::Empty => {}
        }
    }

    /// `Esc` or `Cancel` in a sheet.
    fn sheet_dismissed(&mut self) {
        if self.overlay.take().is_some() {
            return;
        }
        match &mut self.content {
            Content::One(one) => one.dismissed(&mut self.shell),
            Content::Many(many) => many.dismissed(&mut self.shell),
            Content::Empty => {}
        }
    }

    /// Reads the counters of the running jobs.
    fn tick(&mut self) {
        match &mut self.content {
            Content::One(one) => one.tick(),
            Content::Many(many) => many.tick(),
            Content::Empty => {}
        }
    }

    fn compose(&mut self) -> WindowState {
        let folder_dropped = self.folder_dropped;
        match &mut self.content {
            Content::Empty => WindowState::Empty { folder_dropped },
            Content::One(one) => WindowState::Archive {
                name: one.name(),
                stage: one.stage(&mut self.shell),
                folder_dropped,
            },
            Content::Many(many) => many.state(&mut self.shell),
        }
    }

    /// Puts the state on the screen.
    fn show(&mut self) {
        let was_running = self.state.running();
        self.state = self.compose();
        let running = self.state.running();
        if running != was_running {
            self.shell.guard_main_button();
            if running {
                // A second `Enter` must not cancel.
                self.shell.focus_list();
                let me = self.shell.me.clone();
                self.poll.start(slint::TimerMode::Repeated, POLL, move || {
                    if let Some(window) = me.upgrade() {
                        window.with(Controller::tick);
                    }
                });
            } else {
                self.poll.stop();
                self.shell.focus_main();
            }
        }
        if self.small.is_some() {
            self.follow_job();
        }
        let ui = self.shell.ui.clone_strong();
        let state = &self.state;

        let label = label::label(state);
        let page = label::page(state);
        let small = self.small.is_some();
        let view = match state {
            _ if small => ui::View::Job,
            WindowState::Empty { .. } => ui::View::Empty,
            WindowState::Batch { .. } => ui::View::Batch,
            WindowState::Archive { .. } if page.is_some() => ui::View::Message,
            WindowState::Archive { .. } => ui::View::Archive,
        };
        ui.set_view(view);
        let spoken = label.spoken.clone();
        let removing = self.content.removing();
        let mut shown = label.clone();
        if small && self.content.has_details() {
            shown.secondary = s::DETAILS.into();
        }
        if removing {
            // The buttons stay where they are and do not listen until the files are gone.
            shown.primary_enabled = false;
            shown.secondary = SharedString::new();
        }
        ui.set_label(shown);
        ui.set_notice(if self.folder_dropped {
            s::DROP_FOLDERS.into()
        } else {
            SharedString::new()
        });
        if let Some(page) = page {
            ui.set_message_heading(page.heading.into());
            ui.set_message_body(page.body.into());
            ui.set_message_hint(page.hint.into());
        }

        ui.set_dropping(self.dropping.is_some());
        ui.set_drop_text(self.dropping.as_deref().unwrap_or_default().into());

        let asked = label::sheet(state);
        match &asked {
            Some(sheet) => {
                ui.set_sheet_heading(sheet.heading.as_str().into());
                ui.set_sheet_body(sheet.body.as_str().into());
                ui.set_sheet_example(sheet.example.as_str().into());
                ui.set_sheet_wrong_text(sheet.wrong.as_str().into());
                ui.set_sheet_confirm(sheet.confirm.as_str().into());
                ui.set_sheet_other(sheet.other.as_str().into());
                ui.set_sheet_cancel(sheet.cancel.as_str().into());
                ui.set_sheet_several(sheet.several);
                if sheet.kind == ui::SheetKind::Password {
                    crate::wipe::start();
                }
                ui.set_sheet(sheet.kind);
            }
            None => ui.set_sheet(self.overlay.unwrap_or(ui::SheetKind::None)),
        }
        if let Some(folder) = &self.shell.app.settings.borrow().fixed_folder {
            ui.set_fixed_folder(clean_os(folder.as_os_str()).into());
        }

        let problems = match &self.content {
            Content::One(one) => one.problem_rows(),
            _ => None,
        };
        let showing_problems = problems.is_some();
        if showing_problems != !ui.get_dates() {
            match problems {
                Some(rows) => {
                    self.problem_row = 0;
                    ui.set_rows(ModelRc::new(VecModel::from(rows)));
                }
                None => ui.set_rows(ModelRc::from(self.shell.model.clone())),
            }
            ui.set_dates(!showing_problems);
        }

        let current = self
            .shell
            .model
            .current()
            .and_then(|row| i32::try_from(row).ok())
            .unwrap_or(-1);
        ui.set_current(if showing_problems {
            self.problem_row
        } else {
            current
        });
        ui.set_ticks_on(self.shell.model.any_ticked() && !showing_problems);
        ui.set_sort_by(self.sort.column);
        ui.set_descending(self.sort.descending);
        ui.set_list_dimmed(matches!(
            state,
            WindowState::Archive {
                stage: Stage::Removed,
                ..
            }
        ));
        let (found, empty) = match self.shell.model.found() {
            Some(0) => (s::found(0), s::no_match(&self.query)),
            Some(found) => (s::found(found), String::new()),
            None => (String::new(), label::empty_text(state).to_owned()),
        };
        ui.set_found_text(found.into());
        ui.set_empty_text(empty.into());

        let idle = !running && asked.is_none() && self.overlay.is_none();
        let can_extract = idle
            && match state {
                WindowState::Archive { stage, .. } => matches!(
                    stage,
                    Stage::Opening { .. }
                        | Stage::Reading { .. }
                        | Stage::Browsing { .. }
                        | Stage::Finished(_)
                        | Stage::Cancelled { .. }
                        | Stage::Problems(_)
                ),
                WindowState::Batch { stage, .. } => !matches!(stage, BatchStage::Running { .. }),
                WindowState::Empty { .. } => false,
            };
        ui.set_can_extract(can_extract && !removing && !small);
        ui.set_has_selection(self.shell.model.any_ticked());
        ui.set_menus_enabled(asked.is_none() && self.overlay.is_none());

        // Facts change ten times a second, and each change of a live region is announced, so they are not one.
        // What is spoken changes when the state does, and at each quarter of a job.
        let quarter = match &label.progress {
            p if running && *p >= 0.0 => (*p * 4.0) as u64,
            _ => 0,
        };
        let key = (
            std::mem::discriminant(state),
            stage_key(state) * 8 + quarter,
        );
        if key != self.spoken {
            self.spoken = key;
            let mut facts = label.facts.to_string();
            if !spoken.is_empty() && running && quarter > 0 {
                facts = format!("{facts}. {spoken}");
            }
            ui.set_announce(facts.into());
        }
    }
}

/// Drops the files that were dragged out of a window of ours.
fn not_staged(mut paths: Vec<PathBuf>, temporary: &std::path::Path) -> Vec<PathBuf> {
    paths.retain(|path| !crate::dragout::is_staged(path, temporary));
    paths
}

/// Makes `window` at least this large, as far as its screen allows, keeping its top left corner. Never smaller.
fn grow(window: &slint::Window, width: f32, height: f32) {
    if window.is_maximized() {
        return;
    }
    let size = window.size().to_logical(window.scale_factor());
    let (most_wide, most_high) = window
        .with_winit_window(|w| {
            w.current_monitor().map(|monitor| {
                // In the window's units, which the text size makes larger than the monitor's own.
                let screen = monitor
                    .size()
                    .to_logical::<f32>(f64::from(window.scale_factor()));
                // Room for the title bar and the task bar.
                (screen.width, screen.height - 80.0)
            })
        })
        .flatten()
        .unwrap_or((f32::MAX, f32::MAX));
    let wide = size.width.max(width.min(most_wide));
    let high = size.height.max(height.min(most_high));
    if wide > size.width || high > size.height {
        crate::textsize::resize(window, wide, high);
    }
}

/// Which row of the table this is, for telling one from the next.
fn stage_key(state: &WindowState) -> u64 {
    match state {
        WindowState::Empty { .. } => 0,
        WindowState::Archive { stage, .. } => match stage {
            Stage::Opening { slow, .. } => 1 + u64::from(*slow),
            Stage::Reading { .. } => 3,
            Stage::Browsing { .. } => 4,
            Stage::Locked { .. } => 5,
            Stage::Running(running) => 6 + u64::from(running.question.is_some()),
            Stage::Finished(_) => 8,
            Stage::Cancelled { .. } => 9,
            Stage::Problems(_) => 10,
            Stage::DiskFull { .. } => 11,
            Stage::Limit { .. } => 12,
            Stage::NotWritable { .. } => 13,
            Stage::RemoveFailed { .. } => 14,
            Stage::CantOpen(_) => 15,
            Stage::MissingPart { .. } => 16,
            Stage::Removed => 17,
        },
        WindowState::Batch { stage, .. } => match stage {
            BatchStage::Ready { .. } => 20,
            BatchStage::Running { current, .. } => 21 + current * 2,
            BatchStage::Done { .. } => 18,
            BatchStage::Cancelled { .. } => 19,
        },
    }
}

/// A question for a window that has nothing: dropping it lets the thread go on.
fn discard_question(about: About) {
    drop(about);
}
