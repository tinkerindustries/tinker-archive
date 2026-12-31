//! A window on one archive: listing it, asking what has to be asked, extracting, and saying how it went.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::SyncSender;
use std::time::{Duration, Instant};

use tinker_archive_core::{
    CancelToken, Destination, Discarded, EntryPath, Error, ErrorKind, Failure, IoOp, Journal,
    Limit, Limits, Password, PasswordReply, Placement, Progress as Counters, Resolution, Selection,
    archive_name,
};

mod drag;

use self::drag::Dragging;
use super::source::{Source, password_question};
use super::{Action, Outcome, PickFor, Shell};
use crate::settings::{After, ExtractTo};
use crate::single::Command;
use crate::state::{
    self, ClashQuestion, DragNote, Finished, JobQuestion, LimitQuestion, ListProblem, Listing,
    Name, PasswordQuestion, Phase, Preflight, Problems, Running, Stage, Taken,
};
use crate::strings as s;
use crate::text::{clean, clean_os, folder_text, path_text, split_name};
use crate::tree::Kind;
use crate::work::{
    About, Check, Checks, Done, Existing, Extract, Shortage, SideCommand, selection_of,
};
use crate::{errors, estimate, model, ui};

/// Listing that takes longer than this is said to be going on.
const SLOW_TO_OPEN: Duration = Duration::from_millis(150);
/// Reading that takes longer than this is something the reader need not wait for.
const SLOW_TO_READ: Duration = Duration::from_secs(1);
/// A cancel that takes longer than this is said to be going on.
const SLOW_TO_STOP: Duration = Duration::from_millis(300);
/// A job longer than this asks to be looked at when it ends.
const LONG: Duration = Duration::from_secs(10);
/// The most problems listed.
const MOST_PROBLEMS: usize = 1_000;

/// One extraction, as it was asked for, so that it can be asked for again.
#[derive(Clone)]
struct Spec {
    all: bool,
    entries: Option<BTreeSet<u64>>,
    relative_to: Option<EntryPath>,
    destination: Destination,
    /// The folder chosen, which `destination` puts things in.
    base: PathBuf,
    /// Where the mat says the files are going.
    to: state::Destination,
    /// Files it will write, if the listing was complete.
    total: Option<u64>,
    /// The name, when one file was asked for.
    single: Option<String>,
    journal: Arc<Journal>,
    existing: Existing,
    limits: Limits,
    memory: Option<u64>,
    checks: Checks,
}

impl Spec {
    fn request(&self, cancel: CancelToken) -> Extract {
        Extract {
            destination: self.destination.clone(),
            selection: self
                .entries
                .as_ref()
                .map_or(Selection::All, |entries| selection_of(entries.clone())),
            relative_to: self.relative_to.clone(),
            skip_metadata: self.all,
            journal: self.journal.clone(),
            existing: self.existing,
            limits: self.limits,
            memory: self.memory,
            checks: self.checks,
            cancel,
        }
    }
}

struct Ask {
    entry: Option<String>,
    reply: SyncSender<PasswordReply>,
    question: PasswordQuestion,
}

enum Question {
    Password(Ask),
    Clash {
        reply: SyncSender<Resolution>,
        question: ClashQuestion,
    },
}

struct Run {
    spec: Box<Spec>,
    cancel: CancelToken,
    counters: Option<Arc<Counters>>,
    estimate: estimate::Progress,
    shown: estimate::Shown,
    queued: bool,
    cancelled_at: Option<Instant>,
    question: Option<Question>,
    /// The window was closed, and asks before stopping.
    close_asked: bool,
    closing: bool,
    /// Cancelled from the password sheet.
    by_password: bool,
    started: Instant,
}

impl Run {
    fn new(spec: Box<Spec>, cancel: CancelToken) -> Self {
        let now = Instant::now();
        Self {
            spec,
            cancel,
            counters: None,
            estimate: estimate::Progress::new(now),
            shown: estimate::Shown {
                fraction: Some(0.0),
                entries_done: 0,
                entries_total: 0,
                left: None,
            },
            queued: false,
            cancelled_at: None,
            question: None,
            close_asked: false,
            closing: false,
            by_password: false,
            started: now,
        }
    }

    fn cancel(&mut self) {
        self.cancel.cancel();
        // Dropping a question's reply lets a waiting thread go.
        self.question = None;
        self.cancelled_at.get_or_insert_with(Instant::now);
    }

    /// Files done. The engine counts entries, folders and all; the mat counts files.
    fn done(&self) -> u64 {
        files_of(
            self.shown.entries_done,
            self.shown.entries_total,
            self.spec.total,
        )
    }

    fn state(&self) -> Running {
        let question = if self.close_asked {
            Some(JobQuestion::Close {
                folder: clean_os(
                    self.spec
                        .base
                        .file_name()
                        .unwrap_or(self.spec.base.as_os_str()),
                ),
            })
        } else {
            self.question.as_ref().map(|question| match question {
                Question::Password(ask) => JobQuestion::Password(ask.question.clone()),
                Question::Clash { question, .. } => JobQuestion::Clash(question.clone()),
            })
        };
        let stopping = self
            .cancelled_at
            .is_some_and(|at| at.elapsed() >= SLOW_TO_STOP);
        Running {
            done: self.done(),
            total: self.spec.total,
            left: self.shown.left,
            progress: self.shown.fraction,
            phase: if stopping {
                Phase::Stopping
            } else if self.queued {
                Phase::Waiting
            } else {
                Phase::Going
            },
            to: self.spec.to.clone(),
            question,
        }
    }
}

/// `entries_done` out of `entries_total`, as a number of the `files` there are.
pub(super) fn files_of(entries_done: u64, entries_total: u64, files: Option<u64>) -> u64 {
    match files {
        Some(files) if entries_total > 0 => {
            let part = u128::from(entries_done) * u128::from(files) / u128::from(entries_total);
            u64::try_from(part).unwrap_or(files).min(files)
        }
        _ => entries_done,
    }
}

struct Ended {
    stage: Stage,
    spec: Box<Spec>,
    /// What `Show in Explorer` selects.
    reveal: Option<PathBuf>,
    problems: Vec<Failure>,
    failed: u64,
    limit: Option<Limit>,
}

enum Job {
    Idle,
    /// Asked of the engine, which has not answered.
    Sent(Box<Spec>, CancelToken),
    /// A question before anything is written.
    Asking(Box<Spec>, Check),
    Running(Box<Run>),
    Ended(Box<Ended>),
}

#[derive(PartialEq)]
struct PlaceKey {
    base: PathBuf,
    items: Vec<(OsString, bool)>,
    complete: bool,
}

pub(crate) struct One {
    source: Source,
    selection: model::Selection,
    /// The folder chosen with `Change…`.
    chosen: Option<PathBuf>,
    /// `Use that one`.
    use_existing: bool,
    /// What the last placement request was for.
    planned: Option<PlaceKey>,
    asked: u64,
    placement: Option<Placement>,
    /// The request that `placement` answers.
    placement_for: u64,
    job: Job,
    /// A password asked for by the listing.
    listing_ask: Option<Ask>,
    drag: Dragging,
    /// The entry the last typed password was for.
    answered: Option<Option<String>>,
    slow_to_open: bool,
    slow_to_read: bool,
    /// What to run once what was extracted has been deleted.
    again: Option<Box<Spec>>,
    /// Files are being deleted. Until the answer, nothing new is written.
    removing: bool,
    /// `Extract` was pressed before the archive's default folder was known. Holds whether for all of it.
    waiting: Option<bool>,
    /// For a shell command: extraction starts by itself, once enough is known.
    start: bool,
}

impl One {
    pub fn open(shell: &mut Shell, path: PathBuf) -> Self {
        let source = Source::open(shell, path, true, shell.passwords.clone());
        let number = source.number;
        let later = |after, set: fn(&mut One)| {
            shell.after(after, move |controller| {
                if let super::Content::One(one) = &mut controller.content
                    && one.source.number == number
                {
                    set(one);
                }
            });
        };
        later(SLOW_TO_OPEN, |one| one.slow_to_open = true);
        later(SLOW_TO_READ, |one| one.slow_to_read = true);
        let mut source = source;
        if shell.command.is_some() {
            // The command said where: beside the archive, wherever that is.
            source.base = Some(source.own_base());
        }
        let mut one = Self {
            source,
            selection: model::Selection::default(),
            chosen: None,
            use_existing: false,
            planned: None,
            asked: 0,
            placement: None,
            placement_for: 0,
            job: Job::Idle,
            listing_ask: None,
            drag: Dragging::default(),
            answered: None,
            slow_to_open: false,
            slow_to_read: false,
            again: None,
            removing: false,
            waiting: None,
            start: shell.command.is_some(),
        };
        one.replan(shell);
        one
    }

    pub fn name(&self) -> Name {
        self.source.name.clone()
    }

    /// The listing is over, and the list has all of it.
    fn listed(&self, shell: &Shell) -> bool {
        self.source.listed.is_some() && shell.model.complete()
    }

    /// Where things go: the folder chosen for this window, the setting's, or the archive's own.
    fn base_folder(&self, shell: &Shell) -> PathBuf {
        if let Some(chosen) = &self.chosen {
            return chosen.clone();
        }
        if shell.command.is_some() {
            return self.source.own_base();
        }
        let settings = shell.app.settings.borrow();
        if settings.extract_to == ExtractTo::Fixed
            && let Some(fixed) = &settings.fixed_folder
        {
            return fixed.clone();
        }
        self.source.own_base()
    }

    /// Where `Change…` starts.
    pub fn base(&self) -> Option<PathBuf> {
        Some(
            self.chosen
                .clone()
                .unwrap_or_else(|| self.source.own_base()),
        )
    }

    fn asks_each_time(&self, shell: &Shell) -> bool {
        self.chosen.is_none()
            && shell.command.is_none()
            && shell.app.settings.borrow().extract_to == ExtractTo::Ask
    }

    /// The top-most things that would be extracted: their names, and whether each is a folder.
    fn top_items(&self, shell: &Shell) -> Vec<(OsString, bool)> {
        let tree = shell.model.tree();
        let all = self.selection.top.is_empty();
        let ids = if all {
            &tree.roots
        } else {
            &self.selection.top
        };
        ids.iter()
            .filter(|&&id| !all || !tree.left_out(id))
            .filter_map(|&id| tree.nodes.get(id as usize))
            .map(|node| (node.os_name.to_os_string(), node.kind == Kind::Folder))
            .collect()
    }

    /// Asks again what would appear in the base folder, if anything that decides it has changed.
    pub fn replan(&mut self, shell: &mut Shell) {
        let complete = self.listed(shell) || !self.selection.top.is_empty();
        let key = PlaceKey {
            base: self.base_folder(shell),
            items: if complete {
                self.top_items(shell)
            } else {
                Vec::new()
            },
            complete,
        };
        if self.planned.as_ref() == Some(&key) {
            return;
        }
        self.asked += 1;
        let _ = shell.side.send(SideCommand::Place {
            asked: self.asked,
            items: key.items.clone(),
            complete,
            base: key.base.clone(),
            folder: archive_name(&self.source.path),
            always: shell.command == Some(Command::ExtractTo),
        });
        self.planned = Some(key);
    }

    pub fn placed(&mut self, shell: &mut Shell, asked: u64, placement: Option<Placement>) {
        if asked == self.asked {
            self.placement = placement;
            self.placement_for = asked;
            if let Some(all) = self.waiting.take() {
                self.extract(shell, all);
            }
        }
    }

    pub fn base_found(&mut self, shell: &mut Shell, archive: u64, folder: PathBuf) {
        if archive == self.source.number && shell.command.is_none() {
            self.source.base = Some(folder);
            self.replan(shell);
            if let Some(all) = self.waiting.take() {
                self.extract(shell, all);
            }
        }
    }

    pub fn tree_changed(&mut self, shell: &mut Shell) {
        if shell.model.any_ticked() {
            self.selection = shell.model.selection();
        }
        self.replan(shell);
        self.start_if_ready(shell);
    }

    /// A shell command extracts as soon as the list is complete, which for an index is at once, so that it can say
    /// how far it is and ask about files that are there before writing any. What must be read to be listed starts
    /// when it is open, and is read once.
    fn start_if_ready(&mut self, shell: &mut Shell) {
        if !self.start {
            return;
        }
        let locked = matches!(
            &self.source.listed,
            Some(Err(error)) if matches!(
                error.kind(),
                ErrorKind::PasswordRequired | ErrorKind::WrongPassword
            )
        );
        if self.source.open_error.is_some() || locked {
            self.start = false;
            return;
        }
        let streaming = self.source.opened() && !self.source.cheap && self.source.listed.is_none();
        if self.listed(shell) || streaming {
            self.start = false;
            self.extract(shell, true);
        }
    }

    pub fn path(&self) -> &std::path::Path {
        &self.source.path
    }

    /// Nothing has been asked of it, so it can be opened again along with more.
    pub fn untouched(&self) -> bool {
        matches!(self.job, Job::Idle) && self.waiting.is_none()
    }

    /// How a shell command's job stands.
    pub fn outcome(&self) -> Outcome {
        if self.source.open_error.is_some() {
            return Outcome::Stays;
        }
        if self.start || self.removing || self.waiting.is_some() || self.listing_ask.is_some() {
            return Outcome::Working;
        }
        match &self.job {
            Job::Sent(..) | Job::Asking(..) | Job::Running(_) => Outcome::Working,
            Job::Ended(ended) => match &ended.stage {
                Stage::Finished(finished) if finished.links_refused == 0 => Outcome::Done,
                Stage::Cancelled { created: false, .. } => Outcome::Done,
                _ => Outcome::Stays,
            },
            // Idle with nothing to do: a question was turned down, or what was made has been deleted.
            Job::Idle if self.source.gone => Outcome::Stays,
            Job::Idle => Outcome::Done,
        }
    }

    /// There is a list of problems, which needs the ordinary window.
    pub fn has_details(&self) -> bool {
        matches!(&self.job, Job::Ended(ended) if matches!(ended.stage, Stage::Problems(_)))
    }

    pub fn selection_changed(&mut self, shell: &mut Shell) {
        self.selection = shell.model.selection();
        self.drag.note = None;
        // Any change of selection returns the label to its normal state.
        if matches!(self.job, Job::Ended(_)) {
            self.job = Job::Idle;
        }
        self.replan(shell);
    }

    /// The name that will appear in the base folder, and the one that was wanted if it is taken.
    fn placed_name(&self) -> (OsString, Option<(OsString, bool)>) {
        match &self.placement {
            Some(placement) => match &placement.taken {
                Some(wanted) if self.use_existing => (wanted.clone(), None),
                Some(wanted) => {
                    let is_file = !placement.is_directory && !placement.in_folder;
                    (placement.name.clone(), Some((wanted.clone(), is_file)))
                }
                None => (placement.name.clone(), None),
            },
            None => (archive_name(&self.source.path), None),
        }
    }

    /// The destination line before a job.
    fn planned_destination(&self, shell: &Shell, base: &std::path::Path) -> state::Destination {
        let (name, taken) = self.placed_name();
        // `Extract here` puts things in the folder itself.
        let here = shell.command == Some(Command::ExtractHere);
        let taken = taken.filter(|_| shell.command.is_none());
        state::Destination {
            path: path_text(base, (!here).then_some(&name), &shell.app.config.places),
            taken: taken.map(|(name, is_file)| Taken {
                name: clean_os(&name),
                is_file,
            }),
            ask: false,
        }
    }

    pub fn use_existing(&mut self, shell: &mut Shell) {
        self.use_existing = true;
        if matches!(self.job, Job::Ended(_)) {
            self.job = Job::Idle;
        }
        shell.focus_main();
    }

    fn listing(&self, shell: &Shell) -> Listing {
        let tree = shell.model.tree();
        let roots = || {
            tree.roots
                .iter()
                .filter(|&&id| !tree.left_out(id))
                .filter_map(|&id| tree.nodes.get(id as usize))
        };
        let problem = match &self.source.listed {
            Some(Err(Error::LimitExceeded(_))) => Some(ListProblem::Limit),
            Some(Err(error)) if error.kind() != ErrorKind::Cancelled => Some(ListProblem::Damaged),
            _ => None,
        };
        Listing {
            format: self.source.format,
            files: roots().map(|n| u64::from(n.files)).sum(),
            unpacked: tree.unpacked_known.then(|| roots().map(|n| n.total).sum()),
            locked: self.source.locked,
            unsafe_items: tree.nodes.iter().filter(|n| n.blocked.is_some()).count() as u64,
            empty: tree.nodes.is_empty(),
            problem,
        }
    }

    /// The stage of an archive that did not open, or of which nothing could be read.
    fn unopened(&self, error: &Error) -> Stage {
        match error.kind() {
            ErrorKind::PasswordRequired | ErrorKind::WrongPassword => Stage::Locked {
                format: self.source.format,
            },
            _ => errors::failed(error, &self.source.path),
        }
    }

    pub fn stage(&mut self, shell: &mut Shell) -> Stage {
        if let Some(error) = &self.source.open_error {
            return self.unopened(error);
        }
        match &self.job {
            Job::Running(run) => return Stage::Running(run.state()),
            Job::Ended(ended) => return ended.stage.clone(),
            _ => {}
        }
        if self.source.gone {
            return Stage::Removed;
        }
        let to = if self.asks_each_time(shell) {
            state::Destination {
                ask: true,
                ..state::Destination::default()
            }
        } else {
            self.planned_destination(shell, &self.base_folder(shell))
        };
        let selected = self.selection.selected;
        if !self.listed(shell) {
            let rows = !shell.model.tree().nodes.is_empty();
            return if rows && !self.source.cheap && self.listing_ask.is_none() {
                Stage::Reading {
                    files: self.source.files,
                    read: self.source.read,
                    slow: self.slow_to_read,
                    to,
                    selected,
                }
            } else {
                Stage::Opening {
                    slow: self.slow_to_open,
                    to,
                    password: self.listing_ask.as_ref().map(|ask| ask.question.clone()),
                }
            };
        }
        let listing = self.listing(shell);
        if let Some(Err(error)) = &self.source.listed
            && listing.empty
            && !matches!(
                error.kind(),
                ErrorKind::Cancelled | ErrorKind::LimitExceeded
            )
        {
            return self.unopened(error);
        }
        let question = match &self.job {
            Job::Asking(_, check) => preflight(shell, check),
            // Staging for a drag asks here, with no job.
            _ => self
                .listing_ask
                .as_ref()
                .map(|ask| Preflight::Password(ask.question.clone())),
        };
        Stage::Browsing {
            listing,
            to,
            selected,
            question,
            drag: self.drag.note,
        }
    }

    pub fn about(&mut self, shell: &mut Shell, number: u64, about: About) {
        // News of an archive that was here before. Dropping it answers any question it asked.
        if number != self.source.number {
            return;
        }
        let about = match about {
            About::Waiting | About::Started { .. } | About::Landing(_) if self.drag.pending > 0 => {
                return;
            }
            // Asked for something that has been given up: dropping the question lets it go.
            About::Password { .. } if self.drag.pending > 0 && self.drag.given_up() => return,
            About::Check(_) if self.drag.pending > 0 => return self.staged(shell, None),
            About::Done(done) if self.drag.pending > 0 => return self.staged(shell, Some(*done)),
            other => other,
        };
        let Some(about) = self.source.take(about) else {
            if self.source.listed.is_some() {
                self.replan(shell);
            }
            self.start_if_ready(shell);
            return;
        };
        match about {
            // Sent before the job was cancelled, and read after. Dropping it answers it, and no sheet comes up.
            About::Password { .. } | About::Clash { .. } if matches!(&self.job, Job::Running(run) if run.cancel.is_cancelled()) =>
                {}
            About::Password { asked, reply } => {
                let remembered = !shell
                    .passwords
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .is_empty();
                let question = password_question(
                    &self.source.title(),
                    &asked,
                    remembered,
                    self.answered.as_ref(),
                    false,
                );
                let ask = Ask {
                    entry: asked.entry,
                    reply,
                    question,
                };
                if let Job::Running(run) = &mut self.job {
                    run.question = Some(Question::Password(ask));
                } else {
                    self.listing_ask = Some(ask);
                }
            }
            About::Clash { file, reply } => {
                if let Job::Running(run) = &mut self.job {
                    let folder = file.parent().unwrap_or(&run.spec.base);
                    let name = file.file_name().unwrap_or_default();
                    let question = ClashQuestion::One {
                        file: clean_os(name),
                        folder: folder_text(folder, &shell.app.config.places),
                        example: numbered(&clean_os(name)),
                    };
                    run.question = Some(Question::Clash { reply, question });
                }
            }
            About::Check(check) => {
                if let Job::Sent(spec, _) = std::mem::replace(&mut self.job, Job::Idle) {
                    match check {
                        Check::NotWritable { folder } => {
                            let stage = Stage::NotWritable {
                                folder: folder_text(&folder, &shell.app.config.places),
                                to: spec.to.clone(),
                            };
                            self.end(stage, spec);
                        }
                        check => self.job = Job::Asking(spec, check),
                    }
                }
            }
            About::Waiting => self.start(None),
            About::Started { progress } => self.start(Some(progress)),
            About::Landing(placement) => {
                if shell.command != Some(Command::ExtractHere)
                    && let Job::Running(run) = &mut self.job
                {
                    let places = &shell.app.config.places;
                    run.spec.to.path = path_text(&run.spec.base, Some(&placement.name), places);
                }
            }
            About::Done(done) => self.finished(shell, *done),
            About::Gone => self.source.gone = true,
            _ => {}
        }
    }

    /// The engine has taken the job: it waits for a place, or runs.
    fn start(&mut self, counters: Option<Arc<Counters>>) {
        match std::mem::replace(&mut self.job, Job::Idle) {
            Job::Sent(spec, cancel) => {
                let mut run = Run::new(spec, cancel);
                run.queued = counters.is_none();
                run.counters = counters;
                self.job = Job::Running(Box::new(run));
            }
            Job::Running(mut run) => {
                run.queued = false;
                run.counters = counters;
                run.estimate.resume(Instant::now());
                self.job = Job::Running(run);
            }
            other => self.job = other,
        }
    }

    fn end(&mut self, stage: Stage, spec: Box<Spec>) {
        self.job = Job::Ended(Box::new(Ended {
            stage,
            spec,
            reveal: None,
            problems: Vec::new(),
            failed: 0,
            limit: None,
        }));
    }

    fn finished(&mut self, shell: &mut Shell, done: Done) {
        let run = match std::mem::replace(&mut self.job, Job::Idle) {
            Job::Running(run) => *run,
            // Cancelled before it began.
            Job::Sent(spec, cancel) => Run::new(spec, cancel),
            other => {
                self.job = other;
                return;
            }
        };
        if run.closing {
            shell.act(Action::Close);
            return;
        }
        if run.started.elapsed() >= LONG {
            shell.act(Action::Attention);
        }
        let spec = run.spec;
        let report = done.outcome.report;
        let files = report.kept();
        let created = spec.journal.has_created();
        // Where the files really are: the engine settles that at the end.
        let destination = report
            .destination
            .clone()
            .unwrap_or_else(|| spec.base.clone());
        let (folder, item) = match &report.top_level {
            Some(top) if destination == spec.base => (destination.clone(), Some(top.name.clone())),
            _ if destination == spec.base => (destination.clone(), None),
            _ => (
                destination
                    .parent()
                    .map_or_else(|| destination.clone(), PathBuf::from),
                destination.file_name().map(OsString::from),
            ),
        };
        let reveal = item
            .as_ref()
            .map_or_else(|| folder.clone(), |item| folder.join(item));
        let landed = state::Destination {
            path: path_text(&folder, item.as_deref(), &shell.app.config.places),
            taken: None,
            ask: false,
        };
        let total = spec.total;
        let damaged = matches!(
            done.outcome.error,
            Some(Error::Corrupt(_) | Error::Truncated)
        );
        let links_refused = report
            .failures
            .iter()
            .filter(|f| matches!(f.error, Error::LinkNotPermitted))
            .count() as u64;
        let only_links = report.failed > 0 && links_refused == report.failed;
        let problems = |damaged| {
            Stage::Problems(Problems {
                files,
                total: total.unwrap_or(0).max(files + report.failed),
                problems: report.failed,
                damaged,
                single: spec.single.as_ref().and_then(|_| {
                    report
                        .failures
                        .first()
                        .map(|f| errors::row_reason(&f.error))
                }),
                to: landed.clone(),
            })
        };
        let mut limit = None;
        let stage = match &done.outcome.error {
            None if report.failed == 0 || only_links => Stage::Finished(Finished {
                files,
                already_there: report.skipped,
                links_refused,
                single: spec.single.clone(),
                to: landed.clone(),
            }),
            None => problems(false),
            Some(Error::Cancelled) => {
                // `Cancel` in the password sheet before anything was extracted returns to the normal state.
                if run.by_password && !created {
                    return;
                }
                Stage::Cancelled {
                    done: files,
                    total,
                    created,
                    to: if created {
                        landed.clone()
                    } else {
                        spec.to.clone()
                    },
                }
            }
            Some(Error::LimitExceeded(hit)) => {
                limit = Some(*hit);
                let ahead = !created;
                let question = match *hit {
                    Limit::Ratio { output, input, .. } => LimitQuestion::Output {
                        input,
                        output,
                        ahead,
                    },
                    Limit::TotalBytes { output, .. } => LimitQuestion::Output {
                        input: self.source.input_size.unwrap_or(0),
                        output,
                        ahead,
                    },
                    Limit::Entries { max } => LimitQuestion::Entries { max },
                    Limit::Memory { needed, max } => LimitQuestion::Memory {
                        needed,
                        allowed: max,
                    },
                    _ => LimitQuestion::Records,
                };
                Stage::Limit {
                    done: files,
                    created,
                    question,
                    to: if created {
                        landed.clone()
                    } else {
                        spec.to.clone()
                    },
                }
            }
            Some(Error::NoSpace) => Stage::DiskFull {
                disk: done.disk.unwrap_or_else(|| clean_os(spec.base.as_os_str())),
                done: files,
                total,
                progress: run.shown.fraction,
                created,
                to: landed.clone(),
            },
            Some(Error::Io {
                op: IoOp::Remove,
                path,
                source,
            }) => Stage::RemoveFailed {
                path: clean_os(path.as_os_str()),
                message: errors::removal(source),
                to: landed.clone(),
            },
            Some(Error::PasswordRequired | Error::WrongPassword { .. }) if !created => return,
            Some(error) if files > 0 || report.failed > 0 => {
                if damaged {
                    problems(true)
                } else {
                    Stage::Problems(Problems {
                        files,
                        total: total.unwrap_or(files).max(files),
                        problems: report.failed,
                        damaged: false,
                        single: Some(errors::row_reason(error)),
                        to: landed.clone(),
                    })
                }
            }
            Some(_) if !done.archive_there => Stage::Removed,
            Some(error) => errors::failed(error, &self.source.path),
        };
        let clean_finish =
            matches!(&stage, Stage::Finished(f) if f.links_refused == 0) && report.failed == 0;
        // What happens at the end is not asked of the settings by a shell command.
        let show_and_close =
            shell.command.is_none() && shell.app.settings.borrow().after == After::ShowAndClose;
        if clean_finish && show_and_close {
            shell.act(Action::Reveal(reveal.clone()));
            shell.act(Action::Close);
        }
        self.job = Job::Ended(Box::new(Ended {
            stage,
            spec,
            reveal: (files > 0 || created).then_some(reveal),
            failed: report.failed,
            problems: report.failures,
            limit,
        }));
        // What is on the disk has changed, and with it which names are free.
        self.planned = None;
        self.replan(shell);
    }

    /// The rows of the problem list, while it is shown.
    pub fn problem_rows(&self) -> Option<Vec<ui::EntryRow>> {
        let Job::Ended(ended) = &self.job else {
            return None;
        };
        if !matches!(ended.stage, Stage::Problems(_)) || ended.problems.is_empty() {
            return None;
        }
        let mut rows: Vec<ui::EntryRow> = ended
            .problems
            .iter()
            .take(MOST_PROBLEMS)
            .map(problem_row)
            .collect();
        let others = ended.failed.saturating_sub(rows.len() as u64);
        if others > 0 {
            rows.push(plain_row(&s::and_more(others)));
        }
        Some(rows)
    }

    /// The text `Copy details` puts on the clipboard for a problem row.
    pub fn problem_details(&self, row: usize) -> Option<String> {
        let Job::Ended(ended) = &self.job else {
            return None;
        };
        let failure = ended.problems.get(row)?;
        Some(format!(
            "{}\n{}",
            clean(&failure.path).0,
            errors::row_reason(&failure.error)
        ))
    }

    /// Extracts everything, or what is selected.
    pub fn extract(&mut self, shell: &mut Shell, all: bool) {
        if self.source.open_error.is_some()
            || self.source.gone
            || self.removing
            || !matches!(self.job, Job::Idle | Job::Ended(_))
        {
            return;
        }
        if self.asks_each_time(shell) {
            let start = Some(self.source.own_base());
            shell.act(Action::PickFolder(PickFor::Extract { all }, start));
            return;
        }
        // The default is not always the archive's folder, and working out which takes a look at the disk, which a
        // worker does. Until it has, there is nowhere to write to.
        // `Use that one` is about a folder that the latest answer names: an older one may be about another.
        let unknown =
            self.source.base.is_none() && self.base_folder(shell) == self.source.own_base();
        if unknown || (self.use_existing && self.placement_for != self.asked) {
            self.waiting = Some(all);
            return;
        }
        let base = self.base_folder(shell);
        self.extract_into(shell, all, base);
    }

    fn extract_into(&mut self, shell: &mut Shell, all: bool, base: PathBuf) {
        let spec = self.spec(shell, all, base);
        // Extraction reads the archive itself: it need not wait for the list.
        if self.source.listed.is_none() {
            self.source.engine.stop_listing();
        }
        self.send(spec);
    }

    /// What extracting into `base` would be: everything, or the selection.
    fn spec(&mut self, shell: &mut Shell, all: bool, base: PathBuf) -> Box<Spec> {
        let listed = self.listed(shell) && matches!(self.source.listed, Some(Ok(())));
        let selection = if all {
            model::Selection::default()
        } else {
            shell.model.selection()
        };
        let all = selection.top.is_empty();
        let tree = shell.model.tree();
        let folder = archive_name(&self.source.path);
        let destination = match &self.placement {
            _ if shell.command == Some(Command::ExtractHere) => Destination::Folder(base.clone()),
            _ if shell.command == Some(Command::ExtractTo) => Destination::Unused {
                base: base.clone(),
                folder,
                always_folder: true,
            },
            Some(placement) if self.use_existing && placement.taken.is_some() => {
                if placement.in_folder {
                    Destination::Named {
                        base: base.clone(),
                        folder: placement.taken.clone().unwrap_or_else(|| folder.clone()),
                    }
                } else {
                    Destination::Folder(base.clone())
                }
            }
            _ => Destination::Unused {
                base: base.clone(),
                folder,
                always_folder: false,
            },
        };
        let merging = !matches!(destination, Destination::Unused { .. });
        let top_files = || {
            selection
                .top
                .iter()
                .filter_map(|&id| tree.nodes.get(id as usize))
        };
        let total = listed.then(|| {
            if all {
                self.listing(shell).files
            } else {
                top_files().map(|n| u64::from(n.files)).sum()
            }
        });
        let single = selection
            .selected
            .filter(|s| s.one_is_a_file)
            .and_then(|_| top_files().next())
            .map(|node| node.name.to_string());
        Box::new(Spec {
            all,
            entries: (!all).then_some(selection.entries),
            relative_to: selection.base,
            destination,
            to: self.planned_destination(shell, &base),
            base,
            total,
            single,
            journal: Journal::new(),
            existing: Existing::Ask,
            limits: Limits::default(),
            memory: None,
            checks: Checks {
                space: true,
                clashes: merging,
            },
        })
    }

    fn send(&mut self, spec: Box<Spec>) {
        self.drag.give_up();
        let cancel = CancelToken::new();
        self.source.engine.extract(spec.request(cancel.clone()));
        self.job = Job::Sent(spec, cancel);
    }

    /// The main button.
    pub fn primary(&mut self, shell: &mut Shell) {
        if self.removing {
            return;
        }
        if let Some(error) = &self.source.open_error {
            match error.kind() {
                ErrorKind::PasswordRequired
                | ErrorKind::WrongPassword
                | ErrorKind::MissingVolume => self.reopen(shell),
                _ => shell.act(Action::PickArchives),
            }
            return;
        }
        match &mut self.job {
            Job::Running(run) => run.cancel(),
            Job::Ended(ended) => match &ended.stage {
                Stage::Finished(_) | Stage::Problems(_) | Stage::RemoveFailed { .. } => {
                    if let Some(item) = &ended.reveal {
                        shell.act(Action::Reveal(item.clone()));
                    }
                }
                Stage::Cancelled { .. } => self.extract(shell, false),
                // What this job finished is not extracted again: the journal knows.
                Stage::DiskFull { .. } => {
                    let spec = ended.spec.clone();
                    self.send(spec);
                }
                Stage::NotWritable { .. } => {
                    let start = Some(ended.spec.base.clone());
                    shell.act(Action::PickFolder(PickFor::Elsewhere, start));
                }
                Stage::MissingPart { .. } => {
                    let spec = ended.spec.clone();
                    self.send(spec);
                }
                Stage::CantOpen(_) | Stage::Removed => shell.act(Action::PickArchives),
                _ => {}
            },
            Job::Sent(..) | Job::Asking(..) => {}
            Job::Idle if self.source.gone => shell.act(Action::PickArchives),
            Job::Idle => {
                if matches!(self.source.listed, Some(Err(Error::MissingVolume { .. })))
                    && shell.model.tree().nodes.is_empty()
                {
                    self.reopen(shell);
                } else {
                    self.extract(shell, false);
                }
            }
        }
    }

    /// Opens the archive again, to ask for the password again or to look for the missing part.
    fn reopen(&mut self, shell: &mut Shell) {
        let path = self.source.path.clone();
        shell.epoch += 1;
        shell.model.clear();
        let _ = shell
            .tree
            .send(crate::work::TreeCommand::Reset(shell.epoch));
        let chosen = self.chosen.take();
        *self = Self::open(shell, path);
        self.chosen = chosen;
    }

    /// Asks for what `journals` created to be deleted.
    fn discard(&mut self, shell: &Shell, journals: Vec<Arc<Journal>>) {
        self.removing = true;
        let _ = shell.side.send(SideCommand::Discard(journals));
    }

    pub fn secondary(&mut self, shell: &mut Shell) {
        if self.removing {
            return;
        }
        let Job::Ended(ended) = &self.job else { return };
        match &ended.stage {
            Stage::Cancelled { .. } | Stage::DiskFull { .. } => {
                let journals = vec![ended.spec.journal.clone()];
                self.discard(shell, journals);
            }
            Stage::Problems(_) => {
                self.job = Job::Idle;
                shell.focus_main();
            }
            _ => {}
        }
    }

    pub fn discarded(&mut self, shell: &mut Shell, _discarded: Option<Discarded>) {
        self.removing = false;
        match self.again.take() {
            Some(spec) => self.send(spec),
            None => {
                if matches!(self.job, Job::Ended(_)) {
                    self.job = Job::Idle;
                }
            }
        }
        self.planned = None;
        self.replan(shell);
    }

    pub fn folder_picked(&mut self, shell: &mut Shell, why: PickFor, folder: PathBuf) {
        match why {
            PickFor::Destination | PickFor::Elsewhere => {
                self.chosen = Some(folder);
                self.use_existing = false;
                self.job = match std::mem::replace(&mut self.job, Job::Idle) {
                    Job::Running(run) => Job::Running(run),
                    Job::Sent(spec, cancel) => Job::Sent(spec, cancel),
                    _ => Job::Idle,
                };
            }
            // `Ask me each time`: for this extraction only.
            PickFor::Extract { all } => {
                if matches!(self.job, Job::Idle | Job::Ended(_)) {
                    self.chosen = Some(folder.clone());
                    self.use_existing = false;
                    self.planned = None;
                    self.replan(shell);
                    self.placement = None;
                    self.extract_into(shell, all, folder);
                    self.chosen = None;
                }
                return;
            }
            PickFor::Fixed => {}
        }
        self.replan(shell);
        if why == PickFor::Elsewhere && shell.command.is_some() {
            self.extract(shell, true);
        }
    }

    pub fn password_given(&mut self, shell: &mut Shell, password: &str) {
        let ask = match &mut self.job {
            Job::Running(run) => {
                run.estimate.resume(Instant::now());
                match run.question.take() {
                    Some(Question::Password(ask)) => Some(ask),
                    other => {
                        run.question = other;
                        None
                    }
                }
            }
            _ => self.listing_ask.take(),
        };
        if let Some(ask) = ask {
            self.answered = Some(ask.entry);
            let _ = ask
                .reply
                .send(PasswordReply::Password(Password::new(password)));
            shell.focus_main();
        }
    }

    pub fn clash_answered(&mut self, shell: &mut Shell, resolution: Resolution) {
        match &mut self.job {
            Job::Asking(..) => {
                if let Job::Asking(mut spec, _) = std::mem::replace(&mut self.job, Job::Idle) {
                    spec.existing = Existing::Answered(resolution);
                    spec.checks = Checks::default();
                    self.send(spec);
                }
            }
            Job::Running(run) => match run.question.take() {
                Some(Question::Clash { reply, .. }) => {
                    let _ = reply.send(resolution);
                    run.estimate.resume(Instant::now());
                    shell.focus_list();
                }
                other => run.question = other,
            },
            _ => {}
        }
    }

    /// The sheet's main button.
    pub fn confirmed(&mut self, shell: &mut Shell) {
        match &mut self.job {
            Job::Running(run) if run.close_asked => run.close_asked = false,
            // The question stands until a folder is picked.
            Job::Asking(spec, Check::LowSpace(_)) => {
                let start = Some(spec.base.clone());
                shell.act(Action::PickFolder(PickFor::Elsewhere, start));
            }
            Job::Ended(ended) => {
                let Stage::Limit {
                    created, question, ..
                } = &ended.stage
                else {
                    return;
                };
                // `Delete the files`; or `Cancel`, where nothing was written or memory ran out.
                let delete = *created && !matches!(question, LimitQuestion::Memory { .. });
                if delete {
                    let journals = vec![ended.spec.journal.clone()];
                    self.discard(shell, journals);
                } else {
                    self.job = Job::Idle;
                }
                shell.focus_main();
            }
            _ => {}
        }
    }

    /// The sheet's second button.
    pub fn other(&mut self, shell: &mut Shell) {
        match &mut self.job {
            Job::Running(run) if run.close_asked => {
                run.closing = true;
                run.cancel();
            }
            Job::Asking(..) => {
                if let Job::Asking(mut spec, Check::LowSpace(_)) =
                    std::mem::replace(&mut self.job, Job::Idle)
                {
                    // `Try anyway`.
                    spec.checks.space = false;
                    self.send(spec);
                }
            }
            Job::Ended(ended) => {
                let (Some(hit), Stage::Limit { created, .. }) = (ended.limit, &ended.stage) else {
                    return;
                };
                // `Continue anyway`: without that one limit, from nothing.
                let mut spec = ended.spec.clone();
                match hit {
                    Limit::Memory { needed, .. } => spec.memory = Some(needed),
                    hit => spec.limits = spec.limits.lifted(&hit),
                }
                let old = std::mem::replace(&mut spec.journal, Journal::new());
                if *created {
                    self.again = Some(spec);
                    self.job = Job::Idle;
                    self.discard(shell, vec![old]);
                } else {
                    self.send(spec);
                }
            }
            _ => {}
        }
    }

    /// `Esc`, or the sheet's `Cancel`.
    pub fn dismissed(&mut self, shell: &mut Shell) {
        if let Some(ask) = self.listing_ask.take() {
            // The listing ends without a password, and the window says the names are locked.
            let _ = ask.reply.send(PasswordReply::GiveUp);
            shell.focus_main();
            return;
        }
        match &mut self.job {
            Job::Running(run) if run.close_asked => run.close_asked = false,
            Job::Running(run) => {
                if matches!(run.question, Some(Question::Password(_))) {
                    run.by_password = true;
                    run.cancel();
                }
            }
            Job::Asking(..) => {
                self.job = Job::Idle;
                shell.focus_main();
            }
            Job::Ended(ended) => {
                if let Stage::Limit {
                    done, created, to, ..
                } = &ended.stage
                {
                    ended.stage = Stage::Cancelled {
                        done: *done,
                        total: ended.spec.total,
                        created: *created,
                        to: to.clone(),
                    };
                    shell.focus_main();
                }
            }
            _ => {}
        }
    }

    pub fn removing(&self) -> bool {
        self.removing
    }

    /// Something is still being written or deleted. A window that closes waits for it before the program ends.
    pub fn unfinished(&self) -> bool {
        self.removing
            || self.drag.pending > 0
            || matches!(self.job, Job::Sent(..) | Job::Running(_))
    }

    /// Stops reading, for a window that has closed.
    pub fn abandon(&mut self) {
        // A thread that waits for a password is let go, or the engine would never answer.
        self.listing_ask = None;
        self.drag.give_up();
        self.source.engine.abandon();
    }

    /// Whether the window may close now. A job that writes is asked about first.
    pub fn may_close(&mut self, _shell: &mut Shell) -> bool {
        match &mut self.job {
            Job::Running(run) => {
                if !run.closing {
                    run.close_asked = true;
                }
                false
            }
            Job::Sent(_, cancel) => {
                cancel.cancel();
                true
            }
            _ => true,
        }
    }

    pub fn tick(&mut self) {
        if let Job::Running(run) = &mut self.job
            && let Some(counters) = &run.counters
            && run.question.is_none()
        {
            run.shown = run.estimate.update(Instant::now(), counters.snapshot());
        }
    }
}

pub(super) fn low_space(short: &Shortage) -> Preflight {
    Preflight::LowSpace {
        disk: clean(&short.disk).0,
        needed: short.needed,
        free: short.free,
    }
}

/// The question before writing, as the sheet puts it.
fn preflight(shell: &Shell, check: &Check) -> Option<Preflight> {
    match check {
        Check::LowSpace(short) => Some(low_space(short)),
        Check::Clash {
            files,
            others,
            folder,
            first,
        } => {
            let name = first.file_name().map(clean_os).unwrap_or_default();
            Some(Preflight::Clash(ClashQuestion::All {
                files: *files,
                others: *others,
                folder: folder_text(folder, &shell.app.config.places),
                example: numbered(&name),
            }))
        }
        Check::NotWritable { .. } => None,
    }
}

/// What `Keep both` would call a second `name`.
pub(super) fn numbered(name: &str) -> String {
    let (stem, ext) = split_name(name);
    // The engine numbers before the last extension only.
    match ext.rfind('.') {
        Some(last) if last > 0 => format!("{stem}{} (1){}", &ext[..last], &ext[last..]),
        _ => format!("{stem} (1){ext}"),
    }
}

fn plain_row(text: &str) -> ui::EntryRow {
    ui::EntryRow {
        stem: text.into(),
        kind: ui::EntryKind::File,
        spoken: text.into(),
        ..ui::EntryRow::default()
    }
}

fn problem_row(failure: &Failure) -> ui::EntryRow {
    let (path, _) = clean(&failure.path);
    let trimmed = path.trim_end_matches('/');
    let (location, name) = match trimmed.rsplit_once('/') {
        Some((above, name)) => (above.replace('/', " › "), name),
        None => (String::new(), trimmed),
    };
    let (stem, ext) = split_name(name);
    let reason = errors::row_reason(&failure.error);
    let flag = if matches!(failure.error, Error::Unsafe(_) | Error::UnsafeLink { .. }) {
        ui::EntryFlag::Blocked
    } else {
        ui::EntryFlag::Failed
    };
    let spoken = [name, &location, &reason]
        .iter()
        .filter(|part| !part.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(", ");
    ui::EntryRow {
        stem: stem.into(),
        ext: ext.into(),
        detail: reason.into(),
        kind: ui::EntryKind::File,
        flag,
        spoken: spoken.into(),
        ..ui::EntryRow::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_file_is_numbered_before_its_extension() {
        assert_eq!(numbered("Budget.xlsx"), "Budget (1).xlsx");
        assert_eq!(numbered("a.tar.gz"), "a.tar (1).gz");
        assert_eq!(numbered("LICENSE"), "LICENSE (1)");
    }

    #[test]
    fn entries_are_counted_as_files() {
        assert_eq!(files_of(50, 100, Some(80)), 40);
        assert_eq!(files_of(100, 100, Some(80)), 80);
        assert_eq!(files_of(7, 0, Some(80)), 7);
        assert_eq!(files_of(7, 100, None), 7);
    }
}
