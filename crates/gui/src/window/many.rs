//! A window on several archives (docs/design/gui.md, section 11). They are extracted one after another; one that
//! waits for a password lets the next go on.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use slint::{Model, ModelRc, VecModel};
use tinker_archive_core::{
    CancelToken, Destination, Discarded, Error, ErrorKind, Journal, Limits, Password,
    PasswordReply, Placement, Progress as Counters, Resolution, Selection, archive_name,
};

use super::one::{files_of, numbered};
use super::source::{Source, password_question};
use super::{Action, Outcome, PickFor, Shell};
use crate::settings::{After, ExtractTo};
use crate::single::Command;
use crate::state::{
    self, BatchStage, ClashQuestion, JobQuestion, PasswordQuestion, Phase, Preflight, Stage,
    WindowState,
};
use crate::strings as s;
use crate::text::{clean, clean_os, folder_text, path_text};
use crate::work::{
    About, Check, Checks, Done, Existing, Extract, Remembered, Shortage, SideCommand,
};
use crate::{errors, ui};

/// A cancel that takes longer than this is said to be going on.
const SLOW_TO_STOP: Duration = Duration::from_millis(300);
/// A job longer than this asks to be looked at when it ends.
const LONG: Duration = Duration::from_secs(10);

/// An archive whose extraction has been asked of its engine.
struct Active {
    cancel: CancelToken,
    counters: Option<Arc<Counters>>,
    /// Other windows have the threads.
    queued: bool,
    fraction: f64,
    entries: (u64, u64),
}

enum State {
    /// Not part of a job; the row says what the listing found.
    Idle,
    /// Waits its turn.
    Queued,
    Active(Active),
    Done {
        files: u64,
        already_there: u64,
        failed: u64,
    },
    Failed(String),
    NeedsPassword,
    Cancelled {
        files: u64,
    },
}

struct Item {
    source: Source,
    placement: Option<Placement>,
    state: State,
    journal: Option<Arc<Journal>>,
    /// Where its files went.
    landed: Option<state::Destination>,
    /// Opened again to ask for its password.
    ask_listing: bool,
    /// The entry the last typed password was for.
    answered: Option<Option<String>>,
    /// `Skip this archive`.
    skipped: bool,
    /// The passwords to try for this one without asking.
    remembered: Remembered,
}

impl Item {
    fn number(&self) -> u64 {
        self.source.number
    }

    /// The file names are encrypted and nothing gave the password.
    fn names_locked(&self) -> bool {
        let locked = |error: &Error| {
            matches!(
                error.kind(),
                ErrorKind::PasswordRequired | ErrorKind::WrongPassword
            )
        };
        self.source.open_error.as_ref().is_some_and(locked)
            || matches!(&self.source.listed, Some(Err(error)) if locked(error))
    }

    fn can_extract(&self) -> bool {
        self.source.open_error.is_none() && !self.source.gone && !self.names_locked()
    }

    fn done_cleanly(&self) -> bool {
        matches!(self.state, State::Done { failed: 0, .. })
    }

    fn weight(&self) -> f64 {
        self.source.input_size.unwrap_or(0).max(1) as f64
    }
}

enum Question {
    Password {
        entry: Option<String>,
        reply: SyncSender<PasswordReply>,
        question: PasswordQuestion,
    },
    Clash {
        reply: SyncSender<Resolution>,
        question: ClashQuestion,
    },
}

/// A question one of the archives has asked. They are put to the reader one at a time.
struct Ask {
    archive: u64,
    question: Question,
}

struct Run {
    order: Vec<u64>,
    /// The folder chosen for this job only.
    base: Option<PathBuf>,
    cancelled_at: Option<Instant>,
    close_asked: bool,
    closing: bool,
    files: u64,
    /// The first thing that arrived, for `Show in Explorer`.
    reveal: Option<PathBuf>,
    started: Instant,
}

struct Ended {
    cancelled: bool,
    files: u64,
    created: bool,
    reveal: Option<PathBuf>,
    base: Option<PathBuf>,
}

/// A job that has been asked for, and not begun until the disks are known to have room.
struct Space {
    asked: u64,
    only: Option<u64>,
    base: Option<PathBuf>,
    /// The question, once there is one.
    short: Option<Shortage>,
    /// The job before, which stays the last one if this one is not begun.
    before: Option<Ended>,
}

pub(crate) struct Many {
    items: Vec<Item>,
    rows: Rc<VecModel<ui::ArchiveRow>>,
    /// The folder chosen with `Change…`, for all of them.
    chosen: Option<PathBuf>,
    run: Option<Run>,
    ended: Option<Ended>,
    asks: VecDeque<Ask>,
    /// A job asked for before the default folder of each of its archives was known: which one, if only one.
    waiting: Option<Option<u64>>,
    space: Option<Space>,
    /// Files are being deleted. Until the answer, nothing new is written.
    removing: bool,
    /// For a shell command: the job starts by itself, once every archive is open and split ones are one row.
    start: bool,
    /// What a job made has been deleted.
    cleared: bool,
}

impl Many {
    pub fn open(shell: &mut Shell, paths: Vec<PathBuf>) -> Self {
        let rows = Rc::new(VecModel::default());
        shell.ui.set_archives(ModelRc::from(rows.clone()));
        let mut many = Self {
            items: Vec::new(),
            rows,
            chosen: None,
            run: None,
            ended: None,
            asks: VecDeque::new(),
            waiting: None,
            space: None,
            removing: false,
            start: shell.command.is_some(),
            cleared: false,
        };
        for path in paths {
            if many.items.iter().any(|item| item.source.path == path) {
                continue;
            }
            let remembered = copy_of(&shell.passwords);
            let mut item = new_item(shell, path, remembered);
            if shell.command.is_some() {
                // The command said where: beside each archive, wherever that is.
                item.source.base = Some(item.source.own_base());
            }
            many.items.push(item);
        }
        many
    }

    fn index(&self, archive: u64) -> Option<usize> {
        self.items.iter().position(|item| item.number() == archive)
    }

    fn asking(&self, archive: u64) -> bool {
        self.asks.iter().any(|ask| ask.archive == archive)
    }

    /// The folder chosen for all, if there is one.
    fn common_base(&self, shell: &Shell) -> Option<PathBuf> {
        let job = self
            .run
            .as_ref()
            .and_then(|run| run.base.clone())
            .or_else(|| self.ended.as_ref().and_then(|ended| ended.base.clone()));
        if job.is_some() || self.chosen.is_some() {
            return job.or_else(|| self.chosen.clone());
        }
        let settings = shell.app.settings.borrow();
        (shell.command.is_none() && settings.extract_to == ExtractTo::Fixed)
            .then(|| settings.fixed_folder.clone())
            .flatten()
    }

    fn base_for(&self, shell: &Shell, index: usize) -> PathBuf {
        self.common_base(shell)
            .unwrap_or_else(|| self.items[index].source.own_base())
    }

    /// Where `Change…` starts.
    pub fn base(&self) -> Option<PathBuf> {
        self.chosen
            .clone()
            .or_else(|| self.items.first().map(|item| item.source.own_base()))
    }

    fn place(&mut self, shell: &mut Shell, index: usize) {
        let base = self.base_for(shell, index);
        let item = &self.items[index];
        if item.source.listed.is_none() {
            return;
        }
        let _ = shell.side.send(SideCommand::Place {
            asked: item.number(),
            items: item.source.top.clone(),
            complete: true,
            base,
            folder: archive_name(&item.source.path),
            always: shell.command == Some(Command::ExtractTo),
        });
    }

    pub fn replan(&mut self, shell: &mut Shell) {
        for index in 0..self.items.len() {
            self.place(shell, index);
        }
    }

    pub fn placed(&mut self, asked: u64, placement: Option<Placement>) {
        if let Some(index) = self.index(asked) {
            self.items[index].placement = placement;
        }
    }

    pub fn base_found(&mut self, shell: &mut Shell, archive: u64, folder: PathBuf) {
        if let Some(index) = self.index(archive)
            && shell.command.is_none()
        {
            self.items[index].source.base = Some(folder);
            self.place(shell, index);
            if let Some(only) = self.waiting.take() {
                self.start(shell, only, None);
            }
        }
    }

    pub fn about(&mut self, shell: &mut Shell, number: u64, about: About) {
        let Some(index) = self.index(number) else {
            return;
        };
        let opened = matches!(about, About::Opened { .. });
        let listed = matches!(about, About::Listed { .. });
        let failed = matches!(about, About::OpenFailed(_));
        let item = &mut self.items[index];
        // A question sent before the job was cancelled, and read after. Dropping it answers it.
        if matches!(about, About::Password { .. } | About::Clash { .. })
            && matches!(&item.state, State::Active(active) if active.cancel.is_cancelled())
        {
            return;
        }
        match item.source.take(about) {
            None => {
                if opened {
                    self.merge_volumes(number);
                } else if listed {
                    self.place(shell, index);
                } else if failed && matches!(self.items[index].state, State::Active(_)) {
                    // The engine's thread has ended: the extraction asked of it will not be heard.
                    self.items[index].state = State::Idle;
                    self.advance(shell);
                }
            }
            Some(About::Password { asked, reply }) => {
                if matches!(item.state, State::Active(_)) || item.ask_listing {
                    let remembered = !item
                        .remembered
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .is_empty();
                    let question = password_question(
                        &item.source.title(),
                        &asked,
                        remembered,
                        item.answered.as_ref(),
                        true,
                    );
                    self.asks.push_back(Ask {
                        archive: number,
                        question: Question::Password {
                            entry: asked.entry,
                            reply,
                            question,
                        },
                    });
                    // The others carry on while it waits.
                    self.advance(shell);
                } else {
                    // Nobody has asked to open it yet.
                    let _ = reply.send(PasswordReply::GiveUp);
                }
            }
            Some(About::Clash { file, reply }) => {
                let name = clean_os(file.file_name().unwrap_or_default());
                let folder = file.parent().unwrap_or(&file);
                let question = ClashQuestion::One {
                    example: numbered(&name),
                    folder: folder_text(folder, &shell.app.config.places),
                    file: name,
                };
                self.asks.push_back(Ask {
                    archive: number,
                    question: Question::Clash { reply, question },
                });
            }
            Some(About::Check(check)) => {
                if matches!(item.state, State::Active(_)) {
                    item.state = State::Failed(match check {
                        Check::NotWritable { folder } => {
                            s::not_writable(&folder_text(&folder, &shell.app.config.places))
                        }
                        Check::LowSpace(short) => s::low_space_heading(&clean(&short.disk).0),
                        Check::Clash { .. } => s::ROW_FILE_IN_THE_WAY.to_owned(),
                    });
                    self.advance(shell);
                }
            }
            Some(About::Waiting) => {
                if let State::Active(active) = &mut item.state {
                    active.queued = true;
                }
            }
            Some(About::Started { progress }) => {
                if let State::Active(active) = &mut item.state {
                    active.queued = false;
                    active.counters = Some(progress);
                }
            }
            Some(About::Done(done)) => self.finished(shell, index, *done),
            Some(About::Gone) => {
                if matches!(item.state, State::Active(_)) {
                    item.state = State::Failed(s::MOVED_OR_DELETED.to_owned());
                    self.advance(shell);
                }
            }
            Some(_) => {}
        }
        self.start_if_ready(shell);
    }

    fn start_if_ready(&mut self, shell: &mut Shell) {
        // An index is read at once, and says how much room is needed. What must be read to be listed is read once.
        let ready = |item: &Item| {
            let source = &item.source;
            source.open_error.is_some()
                || source.listed.is_some()
                || (source.opened() && !source.cheap)
        };
        if self.start && self.items.iter().all(ready) {
            self.start = false;
            self.start(shell, None, None);
        }
    }

    pub fn paths(&self) -> Vec<PathBuf> {
        self.items
            .iter()
            .map(|item| item.source.path.clone())
            .collect()
    }

    /// Nothing has been asked of them, so they can be opened again along with more.
    pub fn untouched(&self) -> bool {
        self.run.is_none() && self.ended.is_none() && self.waiting.is_none() && self.space.is_none()
    }

    /// How a shell command's job stands.
    pub fn outcome(&self) -> Outcome {
        let busy = self.removing || self.run.is_some();
        if self.start || busy || self.waiting.is_some() || self.space.is_some() {
            return Outcome::Working;
        }
        match &self.ended {
            _ if self.cleared => Outcome::Done,
            Some(ended) if ended.cancelled && ended.created => Outcome::Stays,
            Some(ended) if ended.cancelled => Outcome::Done,
            _ if self.items.iter().all(Item::done_cleanly) => Outcome::Done,
            _ => Outcome::Stays,
        }
    }

    /// Something went wrong, and the rows say what.
    pub fn has_details(&self) -> bool {
        self.outcome() == Outcome::Stays && !self.ended.as_ref().is_some_and(|e| e.cancelled)
    }

    /// The parts of one archive are one row: the first volume's, if it has one.
    fn merge_volumes(&mut self, opened: u64) {
        if self.run.is_some() {
            return;
        }
        let Some(index) = self.index(opened) else {
            return;
        };
        let volumes: Vec<PathBuf> = self.items[index]
            .source
            .volumes
            .iter()
            .map(|path| absolute(path))
            .collect();
        if volumes.len() < 2 {
            return;
        }
        let parts: Vec<u64> = self
            .items
            .iter()
            .filter(|item| volumes.contains(&absolute(&item.source.path)))
            .map(Item::number)
            .collect();
        let keep = self
            .items
            .iter()
            .find(|item| absolute(&item.source.path) == volumes[0])
            .map_or_else(|| parts.first().copied(), |item| Some(item.number()));
        self.items
            .retain(|item| Some(item.number()) == keep || !parts.contains(&item.number()));
    }

    /// The one named, or everything that is not done.
    fn order(&self, only: Option<u64>) -> Vec<u64> {
        let pick = |wanted: &dyn Fn(&Item) -> bool| -> Vec<u64> {
            self.items
                .iter()
                .filter(|item| item.can_extract() && wanted(item))
                .map(Item::number)
                .collect()
        };
        let mut order = match only {
            Some(only) => pick(&|item| item.number() == only),
            None => pick(&|item| !item.done_cleanly()),
        };
        if order.is_empty() && only.is_none() {
            order = pick(&|_| true);
        }
        order
    }

    /// Extracts the one named, or everything that is not done.
    fn start(&mut self, shell: &mut Shell, only: Option<u64>, base: Option<PathBuf>) {
        if self.run.is_some() || self.removing || self.space.is_some() {
            return;
        }
        let order = self.order(only);
        if order.is_empty() {
            return;
        }
        let asks = base.is_none()
            && self.chosen.is_none()
            && shell.command.is_none()
            && shell.app.settings.borrow().extract_to == ExtractTo::Ask;
        if asks {
            let start = self.base();
            shell.act(Action::PickFolder(PickFor::Extract { all: true }, start));
            return;
        }
        // As for one archive: a default folder that is not known yet is waited for.
        if base.is_none()
            && self.common_base(shell).is_none()
            && self
                .items
                .iter()
                .any(|item| order.contains(&item.number()) && item.source.base.is_none())
        {
            self.waiting = Some(only);
            return;
        }
        // What is not listed yet, or does not say how large it is, is not counted.
        let wanted: Vec<(PathBuf, u64)> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| order.contains(&item.number()))
            .filter_map(|(index, item)| {
                let bytes = item.source.unpacked.filter(|&bytes| bytes > 0)?;
                let folder = base.clone().unwrap_or_else(|| self.base_for(shell, index));
                Some((folder, bytes))
            })
            .collect();
        if wanted.is_empty() {
            self.begin(shell, only, base);
            return;
        }
        let asked = shell.next_archive();
        self.space = Some(Space {
            asked,
            only,
            base,
            short: None,
            before: self.ended.take(),
        });
        let _ = shell.side.send(SideCommand::Space { asked, wanted });
    }

    pub fn space_checked(&mut self, shell: &mut Shell, asked: u64, short: Option<Shortage>) {
        let Some(space) = self.space.as_mut().filter(|space| space.asked == asked) else {
            return;
        };
        if short.is_some() {
            space.short = short;
        } else if let Some(Space { only, base, .. }) = self.space.take() {
            self.begin(shell, only, base);
        }
    }

    /// The question about room is being asked.
    fn short(&self) -> Option<&Shortage> {
        self.space.as_ref()?.short.as_ref()
    }

    fn begin(&mut self, shell: &mut Shell, only: Option<u64>, base: Option<PathBuf>) {
        let order = self.order(only);
        if order.is_empty() {
            return;
        }
        for item in &mut self.items {
            if order.contains(&item.number()) {
                item.state = State::Queued;
                item.journal = Some(Journal::new());
                item.landed = None;
                item.skipped = false;
            } else {
                item.journal = None;
            }
        }
        self.ended = None;
        self.cleared = false;
        self.run = Some(Run {
            order,
            base,
            cancelled_at: None,
            close_asked: false,
            closing: false,
            files: 0,
            reveal: None,
            started: Instant::now(),
        });
        self.advance(shell);
    }

    /// Starts the next archive if none is going, and ends the job if there is nothing left.
    fn advance(&mut self, shell: &mut Shell) {
        loop {
            let Some(run) = &self.run else { return };
            let going = self
                .items
                .iter()
                .any(|item| matches!(item.state, State::Active(_)) && !self.asking(item.number()));
            if going {
                return;
            }
            let next = run.order.iter().find_map(|&number| {
                let index = self.index(number)?;
                matches!(self.items[index].state, State::Queued).then_some(index)
            });
            match next {
                Some(index) => self.send(shell, index),
                None => break,
            }
        }
        if !self
            .items
            .iter()
            .any(|item| matches!(item.state, State::Active(_)))
        {
            self.end(shell);
        }
    }

    fn send(&mut self, shell: &mut Shell, index: usize) {
        let base = self.base_for(shell, index);
        let command = shell.command;
        let item = &mut self.items[index];
        if item.names_locked() {
            item.state = State::NeedsPassword;
            return;
        }
        if item.source.open_error.is_some() || item.source.gone {
            item.state = State::Idle;
            return;
        }
        // Extraction reads the archive itself: it need not wait for the list.
        if item.source.listed.is_none() {
            item.source.engine.stop_listing();
        }
        let cancel = CancelToken::new();
        item.source.engine.extract(Extract {
            destination: match command {
                Some(Command::ExtractHere) => Destination::Folder(base),
                command => Destination::Unused {
                    base,
                    folder: archive_name(&item.source.path),
                    always_folder: command == Some(Command::ExtractTo),
                },
            },
            selection: Selection::All,
            relative_to: None,
            skip_metadata: true,
            journal: item.journal.get_or_insert_with(Journal::new).clone(),
            existing: Existing::Ask,
            limits: Limits::default(),
            memory: None,
            checks: Checks::default(),
            cancel: cancel.clone(),
        });
        item.state = State::Active(Active {
            cancel,
            counters: None,
            queued: false,
            fraction: 0.0,
            entries: (0, 0),
        });
    }

    fn finished(&mut self, shell: &mut Shell, index: usize, done: Done) {
        let base = self.base_for(shell, index);
        let item = &mut self.items[index];
        if !matches!(item.state, State::Active(_)) {
            return;
        }
        let report = done.outcome.report;
        let files = report.kept();
        item.state = match &done.outcome.error {
            None => State::Done {
                files,
                already_there: report.skipped,
                failed: report.failed,
            },
            Some(Error::Cancelled) => State::Cancelled { files },
            Some(Error::PasswordRequired | Error::WrongPassword { .. }) => State::NeedsPassword,
            Some(_) if !done.archive_there => State::Failed(s::MOVED_OR_DELETED.to_owned()),
            Some(error) if files > 0 => State::Failed(errors::row_reason(error)),
            Some(error) => State::Failed(match errors::failed(error, &item.source.path) {
                Stage::CantOpen(page) => page.heading,
                Stage::MissingPart { part, file } => s::batch_part_missing(part, &file),
                _ => errors::row_reason(error),
            }),
        };
        if item.skipped && matches!(item.state, State::Done { failed: 1.., .. }) {
            item.state = State::NeedsPassword;
        }
        let landed = (files > 0).then(|| {
            let destination = report.destination.clone().unwrap_or_else(|| base.clone());
            match &report.top_level {
                Some(top) if destination == base => base.join(&top.name),
                _ => destination,
            }
        });
        if let Some(landed) = &landed {
            item.landed = Some(state::Destination {
                path: path_text(
                    landed.parent().unwrap_or(landed),
                    landed.file_name(),
                    &shell.app.config.places,
                ),
                taken: None,
                ask: false,
            });
        }
        let number = item.number();
        self.asks.retain(|ask| ask.archive != number);
        if let Some(run) = &mut self.run {
            run.files += files;
            if run.reveal.is_none() {
                run.reveal = landed;
            }
        }
        self.advance(shell);
    }

    fn end(&mut self, shell: &mut Shell) {
        let Some(run) = self.run.take() else { return };
        if run.closing {
            shell.act(Action::Close);
            return;
        }
        if run.started.elapsed() >= LONG {
            shell.act(Action::Attention);
        }
        let cancelled = run.cancelled_at.is_some();
        let created = self
            .items
            .iter()
            .filter_map(|item| item.journal.as_ref())
            .any(|journal| journal.has_created());
        let all_clean = self.items.iter().all(Item::done_cleanly);
        let show_and_close =
            shell.command.is_none() && shell.app.settings.borrow().after == After::ShowAndClose;
        if !cancelled
            && all_clean
            && show_and_close
            && let Some(item) = &run.reveal
        {
            shell.act(Action::Reveal(item.clone()));
            shell.act(Action::Close);
        }
        self.ended = Some(Ended {
            cancelled,
            files: run.files,
            created,
            reveal: run.reveal,
            base: run.base,
        });
        // What is on the disk has changed, and with it which names are free.
        self.replan(shell);
    }

    fn cancel_all(&mut self, shell: &mut Shell) {
        let Some(run) = &mut self.run else { return };
        run.cancelled_at.get_or_insert_with(Instant::now);
        // Dropping the replies lets the threads that asked go on.
        self.asks.clear();
        for item in &mut self.items {
            match &item.state {
                State::Active(active) => active.cancel.cancel(),
                State::Queued => item.state = State::Idle,
                _ => {}
            }
        }
        self.advance(shell);
    }

    pub fn extract(&mut self, shell: &mut Shell) {
        self.start(shell, None, None);
    }

    /// The main button.
    pub fn primary(&mut self, shell: &mut Shell) {
        if self.run.is_some() {
            self.cancel_all(shell);
        } else if let Some(Ended {
            cancelled: false,
            reveal,
            ..
        }) = &self.ended
        {
            if let Some(item) = reveal {
                shell.act(Action::Reveal(item.clone()));
            }
        } else {
            self.start(shell, None, None);
        }
    }

    /// `Delete those files`.
    pub fn secondary(&mut self, shell: &mut Shell) {
        if self.run.is_none() && self.ended.as_ref().is_some_and(|ended| ended.cancelled) {
            let journals = self
                .items
                .iter()
                .filter_map(|item| item.journal.clone())
                .collect();
            self.removing = true;
            let _ = shell.side.send(SideCommand::Discard(journals));
        }
    }

    pub fn removing(&self) -> bool {
        self.removing
    }

    /// Something is still being written or deleted. A window that closes waits for it before the program ends.
    pub fn unfinished(&self) -> bool {
        self.removing || self.run.is_some()
    }

    /// Stops reading, for a window that has closed.
    pub fn abandon(&self) {
        for item in &self.items {
            item.source.engine.abandon();
        }
    }

    pub fn discarded(&mut self, shell: &mut Shell, _discarded: Option<Discarded>) {
        self.removing = false;
        if self.run.is_some() {
            return;
        }
        self.ended = None;
        self.cleared = true;
        for item in &mut self.items {
            item.journal = None;
            item.landed = None;
            item.state = State::Idle;
        }
        self.replan(shell);
    }

    pub fn folder_picked(&mut self, shell: &mut Shell, why: PickFor, folder: PathBuf) {
        match why {
            PickFor::Destination | PickFor::Elsewhere => {
                if self.run.is_none() {
                    self.space = None;
                    self.chosen = Some(folder);
                    self.ended = None;
                    for item in &mut self.items {
                        item.landed = None;
                        item.state = State::Idle;
                    }
                }
            }
            // `Ask me each time`: for this job only.
            PickFor::Extract { .. } => self.start(shell, None, Some(folder)),
            PickFor::Fixed => {}
        }
        self.replan(shell);
        if why == PickFor::Elsewhere && shell.command.is_some() {
            self.start(shell, None, None);
        }
    }

    /// A double click, or `Enter`, on a row.
    pub fn opened(&mut self, shell: &mut Shell, id: i32) {
        let Some(index) = u64::try_from(id).ok().and_then(|id| self.index(id)) else {
            return;
        };
        let item = &self.items[index];
        if self.run.is_none() && item.names_locked() {
            self.reopen(shell, index, true);
        } else if self.run.is_none() && matches!(item.state, State::NeedsPassword) {
            let number = item.number();
            self.start(shell, Some(number), None);
        } else {
            let path = item.source.path.clone();
            shell.act(Action::OpenWindow(vec![path]));
        }
    }

    /// Opens a row's archive again, to ask for its password or to try one that worked elsewhere.
    fn reopen(&mut self, shell: &mut Shell, index: usize, ask: bool) {
        let path = self.items[index].source.path.clone();
        let remembered = self.items[index].remembered.clone();
        let mut item = new_item(shell, path, remembered);
        item.ask_listing = ask;
        self.items[index] = item;
        self.ended = None;
    }

    /// `Delete`: the row goes, the file stays. `true` if none is left.
    pub fn removed(&mut self, id: i32) -> bool {
        if self.run.is_none()
            && let Ok(id) = u64::try_from(id)
        {
            self.items.retain(|item| item.number() != id);
            self.asks.retain(|ask| ask.archive != id);
        }
        self.items.is_empty()
    }

    pub fn password_given(&mut self, shell: &mut Shell, password: &str, for_all: bool) {
        let Some(Ask { archive, question }) = self.asks.pop_front() else {
            return;
        };
        let Question::Password {
            entry,
            reply,
            question,
        } = question
        else {
            self.asks.push_front(Ask { archive, question });
            return;
        };
        drop(question);
        let password = Password::new(password);
        if let Some(index) = self.index(archive) {
            self.items[index].answered = Some(entry);
        }
        if for_all {
            self.share(shell, archive, &password);
        }
        let _ = reply.send(PasswordReply::Password(password));
        self.advance(shell);
    }

    /// `Try this password on the other archives`.
    fn share(&mut self, shell: &mut Shell, from: u64, password: &Password) {
        let mut locked = Vec::new();
        for (index, item) in self.items.iter().enumerate() {
            if item.number() == from {
                continue;
            }
            remember(&item.remembered, password);
            if self.run.is_none() && item.names_locked() {
                locked.push(index);
            }
        }
        // Those already waiting for an answer get this one.
        let waiting = std::mem::take(&mut self.asks);
        for Ask { archive, question } in waiting {
            match question {
                Question::Password { reply, .. } => {
                    let _ = reply.send(PasswordReply::Password(password.clone()));
                }
                question => self.asks.push_back(Ask { archive, question }),
            }
        }
        for index in locked {
            self.reopen(shell, index, false);
        }
    }

    /// `Skip this archive`.
    pub fn skip(&mut self, shell: &mut Shell) {
        let Some(Ask { archive, question }) = self.asks.pop_front() else {
            return;
        };
        match question {
            Question::Password { reply, .. } => {
                if let Some(index) = self.index(archive) {
                    self.items[index].skipped = true;
                }
                let _ = reply.send(PasswordReply::GiveUp);
                self.advance(shell);
            }
            question => self.asks.push_front(Ask { archive, question }),
        }
    }

    pub fn clash_answered(&mut self, shell: &mut Shell, resolution: Resolution) {
        let Some(Ask { archive, question }) = self.asks.pop_front() else {
            return;
        };
        match question {
            Question::Clash { reply, .. } => {
                let _ = reply.send(resolution);
                shell.focus_list();
            }
            question => self.asks.push_front(Ask { archive, question }),
        }
    }

    /// `Keep going`, or `Choose another folder…`.
    pub fn confirmed(&mut self, shell: &mut Shell) {
        if let Some(run) = &mut self.run {
            run.close_asked = false;
        } else if let Some(space) = self.space.as_ref().filter(|space| space.short.is_some()) {
            // The question stands until a folder is picked.
            let start = space.base.clone().or_else(|| self.base());
            shell.act(Action::PickFolder(PickFor::Elsewhere, start));
        }
    }

    /// `Stop and close`, or `Try anyway`.
    pub fn other(&mut self, shell: &mut Shell) {
        if self.short().is_some()
            && let Some(Space { only, base, .. }) = self.space.take()
        {
            self.begin(shell, only, base);
        } else if let Some(run) = &mut self.run
            && run.close_asked
        {
            run.closing = true;
            self.cancel_all(shell);
        }
    }

    /// `Esc`, or the sheet's `Cancel`.
    pub fn dismissed(&mut self, shell: &mut Shell) {
        if let Some(run) = &mut self.run
            && run.close_asked
        {
            run.close_asked = false;
            return;
        }
        if self.short().is_some()
            && let Some(space) = self.space.take()
        {
            // A shell command that was turned down has nothing more to show.
            self.cleared = space.before.is_none();
            self.ended = space.before;
            shell.focus_main();
            return;
        }
        if self.run.is_some() {
            if matches!(
                self.asks.front(),
                Some(Ask {
                    question: Question::Password { .. },
                    ..
                })
            ) {
                self.cancel_all(shell);
            }
        } else if let Some(Ask {
            question: Question::Password { reply, .. },
            ..
        }) = self.asks.pop_front()
        {
            let _ = reply.send(PasswordReply::GiveUp);
            shell.focus_main();
        }
    }

    pub fn may_close(&mut self, _shell: &mut Shell) -> bool {
        match &mut self.run {
            Some(run) if !run.closing => {
                run.close_asked = true;
                false
            }
            Some(_) => false,
            None => true,
        }
    }

    pub fn tick(&mut self) {
        let asking: Vec<u64> = self.asks.iter().map(|ask| ask.archive).collect();
        for item in &mut self.items {
            let number = item.number();
            if let State::Active(active) = &mut item.state
                && let Some(counters) = &active.counters
                && !asking.contains(&number)
            {
                let now = counters.snapshot();
                active.entries = (now.entries_done, now.entries_total);
                active.fraction = if now.output_total > 0 {
                    now.output_done as f64 / now.output_total as f64
                } else if now.input_total > 0 {
                    now.input_done as f64 / now.input_total as f64
                } else {
                    0.0
                };
            }
        }
    }

    fn destination(&self, shell: &Shell) -> Option<state::Destination> {
        match self.common_base(shell) {
            Some(base) => Some(state::Destination {
                path: path_text(&base, None, &shell.app.config.places),
                taken: None,
                ask: false,
            }),
            None => (shell.app.settings.borrow().extract_to == ExtractTo::Ask).then(|| {
                state::Destination {
                    ask: true,
                    ..state::Destination::default()
                }
            }),
        }
    }

    /// The part of the job done, each archive counting for its size.
    fn progress(&self, run: &Run) -> f32 {
        let mut all = 0.0;
        let mut done = 0.0;
        for item in self
            .items
            .iter()
            .filter(|i| run.order.contains(&i.number()))
        {
            let weight = item.weight();
            all += weight;
            done += weight
                * match &item.state {
                    State::Queued => 0.0,
                    State::Active(active) => active.fraction.clamp(0.0, 1.0),
                    _ => 1.0,
                };
        }
        if all > 0.0 { (done / all) as f32 } else { 0.0 }
    }

    fn stage(&self, shell: &Shell) -> BatchStage {
        let to = self.destination(shell);
        let password = |ask: &Ask| match &ask.question {
            Question::Password { question, .. } => Some(question.clone()),
            Question::Clash { .. } => None,
        };
        if let Some(run) = &self.run {
            let finished = self
                .items
                .iter()
                .filter(|item| run.order.contains(&item.number()))
                .filter(|item| !matches!(item.state, State::Queued | State::Active(_)))
                .count() as u64;
            let total = run.order.len() as u64;
            let mut active = self.items.iter().filter_map(|item| match &item.state {
                State::Active(active) => Some(active),
                _ => None,
            });
            let phase = if run
                .cancelled_at
                .is_some_and(|at| at.elapsed() >= SLOW_TO_STOP)
            {
                Phase::Stopping
            } else if active.next().is_some_and(|first| first.queued) && active.all(|a| a.queued) {
                Phase::Waiting
            } else {
                Phase::Going
            };
            let question = if run.close_asked {
                Some(JobQuestion::Close {
                    folder: self.common_base(shell).map_or_else(
                        || s::THEIR_FOLDERS.to_owned(),
                        |base| folder_text(&base, &shell.app.config.places),
                    ),
                })
            } else {
                self.asks.front().map(|ask| match &ask.question {
                    Question::Password { question, .. } => JobQuestion::Password(question.clone()),
                    Question::Clash { question, .. } => JobQuestion::Clash(question.clone()),
                })
            };
            return BatchStage::Running {
                current: (finished + 1).min(total),
                total,
                progress: Some(self.progress(run)),
                phase,
                to,
                question,
            };
        }
        match &self.ended {
            Some(ended) if ended.cancelled => BatchStage::Cancelled {
                done: ended.files,
                created: ended.created,
                to,
            },
            Some(_) => {
                let extracted = self.items.iter().filter(|item| {
                    matches!(
                        item.state,
                        State::Done { files, failed, .. } if files > 0 || failed == 0
                    )
                });
                let problems = self.items.iter().filter(|item| {
                    matches!(
                        item.state,
                        State::Failed(_) | State::NeedsPassword | State::Done { failed: 1.., .. }
                    ) || (matches!(item.state, State::Idle) && !item.can_extract())
                });
                BatchStage::Done {
                    extracted: extracted.count() as u64,
                    total: self.items.len() as u64,
                    problems: problems.count() as u64,
                    to,
                }
            }
            None => {
                let listed = || {
                    self.items.iter().filter(|item| {
                        item.can_extract() && matches!(item.source.listed, Some(Ok(())))
                    })
                };
                BatchStage::Ready {
                    files: listed().map(|item| item.source.files).sum(),
                    unpacked: listed().map(|item| item.source.unpacked).sum(),
                    to,
                    question: match self.short() {
                        Some(short) => Some(super::one::low_space(short)),
                        None => self
                            .asks
                            .front()
                            .and_then(password)
                            .map(Preflight::Password),
                    },
                }
            }
        }
    }

    fn row(&self, shell: &Shell, index: usize) -> ui::ArchiveRow {
        let item = &self.items[index];
        let source = &item.source;
        let mut progress = 0.0;
        let (detail, state, goes) = match &item.state {
            State::Active(active) => {
                progress = active.fraction.clamp(0.0, 1.0) as f32;
                let total = matches!(source.listed, Some(Ok(()))).then_some(source.files);
                let done = files_of(active.entries.0, active.entries.1, total);
                (s::files_of(done, total), 1, true)
            }
            State::Done {
                files,
                already_there,
                failed: 0,
            } => (s::extracted(*files, *already_there), 2, true),
            State::Done { files, failed, .. } => (
                s::extracted_with_problems(*files, files + failed, *failed),
                4,
                true,
            ),
            State::Failed(reason) => (reason.clone(), 4, false),
            State::NeedsPassword => (s::NEEDS_PASSWORD.to_owned(), 3, true),
            State::Cancelled { files } => (s::cancelled(*files, None), 0, true),
            State::Idle | State::Queued => listing_row(item),
        };
        let goes_to = if !goes {
            String::new()
        } else {
            let text = match &item.landed {
                Some(landed) => landed.path.clone(),
                None => {
                    let name = item.placement.as_ref().map_or_else(
                        || archive_name(&source.path),
                        |placement| placement.name.clone(),
                    );
                    let base = self.base_for(shell, index);
                    path_text(&base, Some(&name), &shell.app.config.places)
                }
            };
            format!("{} › {}", text.parent, text.leaf)
        };
        ui::ArchiveRow {
            id: i32::try_from(item.number()).unwrap_or(i32::MAX),
            stem: source.name.stem.as_str().into(),
            ext: source.name.ext.as_str().into(),
            detail: detail.into(),
            goes_to: goes_to.into(),
            state,
            progress,
        }
    }

    /// What the window shows. The rows are brought up to date as a part of it.
    pub fn state(&mut self, shell: &mut Shell) -> WindowState {
        while self.rows.row_count() > self.items.len() {
            self.rows.remove(self.rows.row_count() - 1);
        }
        for index in 0..self.items.len() {
            let row = self.row(shell, index);
            match self.rows.row_data(index) {
                None => self.rows.push(row),
                Some(old) if old != row => self.rows.set_row_data(index, row),
                Some(_) => {}
            }
        }
        WindowState::Batch {
            archives: self.items.len() as u64,
            stage: self.stage(shell),
        }
    }
}

/// What the row of an archive that has no job says, its mark, and whether it says where it would go.
fn listing_row(item: &Item) -> (String, i32, bool) {
    let source = &item.source;
    let failed = |error: &Error| match errors::failed(error, &source.path) {
        Stage::CantOpen(page) => page.heading,
        Stage::MissingPart { part, file } => s::batch_part_missing(part, &file),
        _ => errors::row_reason(error),
    };
    if source.gone {
        return (s::MOVED_OR_DELETED.to_owned(), 4, false);
    }
    if item.names_locked() {
        return (s::NEEDS_PASSWORD.to_owned(), 3, true);
    }
    if let Some(error) = &source.open_error {
        return (failed(error), 4, false);
    }
    match &source.listed {
        None if source.files > 0 => (s::reading(source.files), 0, true),
        None => (s::OPENING.to_owned(), 0, true),
        Some(Ok(())) => (s::batch_totals(source.files, source.unpacked), 0, true),
        // Stopped by the job that now extracts it.
        Some(Err(Error::Cancelled)) => (s::reading(source.files), 0, true),
        Some(Err(_)) if source.files > 0 => (s::damaged_after(source.files), 0, true),
        Some(Err(error)) => (failed(error), 4, false),
    }
}

fn new_item(shell: &mut Shell, path: PathBuf, remembered: Remembered) -> Item {
    Item {
        source: Source::open(shell, path, false, remembered.clone()),
        placement: None,
        state: State::Idle,
        journal: None,
        landed: None,
        ask_listing: false,
        answered: None,
        skipped: false,
        remembered,
    }
}

fn copy_of(passwords: &Remembered) -> Remembered {
    let known = passwords
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    Arc::new(Mutex::new(known))
}

fn remember(passwords: &Remembered, password: &Password) {
    let mut known = passwords.lock().unwrap_or_else(PoisonError::into_inner);
    if known.iter().all(|p| p.expose() != password.expose()) {
        known.push(password.clone());
    }
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_owned())
}
