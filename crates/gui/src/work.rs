//! Everything that reads an archive or the disk, on threads of its own. The UI thread only sends commands and reads
//! messages; no engine function is called on it.
//!
//! Each archive has one engine thread that owns it: it opens, lists, and then extracts as often as it is asked. A
//! window has one tree thread, which builds, sorts and searches the list, and one thread for the small questions
//! that read the disk.

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tinker_archive_core as engine;
use tinker_archive_core::{
    Archive, CancelToken, Conflict, ConflictResolver, Destination, DestinationInfo, Discarded,
    Entry, EntryKind, EntryPath, Error, Format, JobContext, JobPool, Journal, Limits, Outcome,
    Overwrite, Password, PasswordProvider, PasswordReply, PasswordRequest, Placement, Progress,
    Rejection, Resolution, Selection, SinkOptions, TopItems,
};

use crate::fonts;
use crate::tree::{Builder, Found, Item, Kind, Snapshot, Sort, TreeData, planning_options};

/// How an archive is opened: the engine's own way, or a test's.
pub type Opener = Arc<dyn Fn(&Path, &JobContext) -> engine::Result<Box<dyn Archive>> + Send + Sync>;

/// Tells the UI thread that messages are waiting.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// How often rows are sent while a listing runs.
const BATCH_EVERY: Duration = Duration::from_millis(100);
const BATCH_MOST: usize = 5_000;
/// How often an idle engine thread looks whether its archive is still there.
const LOOK_EVERY: Duration = Duration::from_secs(2);

/// What a thread tells its window. `u64` is the number of the archive it is about.
pub enum Message {
    /// A tree, or new results.
    Tree(Snapshot),
    Archive(u64, About),
    /// The answer to a placement request.
    Placed {
        asked: u64,
        placement: Option<Placement>,
    },
    /// Where files go by default.
    Base {
        archive: u64,
        folder: PathBuf,
    },
    Discarded(Option<Discarded>),
    /// The first disk without room for what was asked about.
    Space {
        asked: u64,
        short: Option<Shortage>,
    },
    /// How ticking or unticking a box of the file manager went.
    Switched(std::io::Result<()>),
}

/// News about one archive.
pub enum About {
    /// What the file looks like, before it is opened.
    Detected(Format),
    Opened {
        format: Format,
        volumes: Vec<PathBuf>,
        input_size: Option<u64>,
        /// The listing is an index, which is read at once.
        cheap: bool,
    },
    OpenFailed(Error),
    Listing {
        files: u64,
        /// The part of the archive's file read so far.
        read: Option<f32>,
    },
    Listed {
        /// `Err` if the listing stopped part-way. What was read stays.
        result: engine::Result<()>,
        /// Bytes that `Extract all` would write, if the archive says.
        unpacked: Option<u64>,
        /// Some of it needs a password.
        locked: bool,
        /// The first two top-level names, and whether each is a folder: enough to say where things will land.
        top: Vec<(OsString, bool)>,
    },
    Password {
        asked: Asked,
        reply: SyncSender<PasswordReply>,
    },
    Clash {
        file: PathBuf,
        reply: SyncSender<Resolution>,
    },
    /// Something to ask before writing. Nothing was written.
    Check(Check),
    /// Waiting for a place among the jobs.
    Waiting,
    Started {
        progress: Arc<Progress>,
    },
    /// Where the job that is about to write will put things, worked out from the list before it has made anything.
    Landing(Placement),
    Done(Box<Done>),
    /// The archive's file is no longer there.
    Gone,
}

pub struct Asked {
    pub entry: Option<String>,
    pub previous: Option<Rejection>,
}

/// A disk with too little room.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortage {
    pub disk: String,
    pub needed: u64,
    pub free: u64,
}

#[derive(Debug)]
pub enum Check {
    NotWritable {
        folder: PathBuf,
    },
    LowSpace(Shortage),
    Clash {
        files: u64,
        /// Files of the selection that are not there yet.
        others: u64,
        folder: PathBuf,
        first: PathBuf,
    },
}

pub struct Done {
    pub outcome: Outcome,
    /// The disk's name, for a message about it being full.
    pub disk: Option<String>,
    /// The archive was still there at the end.
    pub archive_there: bool,
}

/// The sending end of a window's messages.
#[derive(Clone)]
pub struct Outbox {
    sender: Sender<Message>,
    waiting: Arc<AtomicBool>,
    wake: Waker,
}

pub struct Inbox {
    receiver: Receiver<Message>,
    waiting: Arc<AtomicBool>,
}

pub fn mailbox(wake: Waker) -> (Outbox, Inbox) {
    let (sender, receiver) = channel();
    let waiting = Arc::new(AtomicBool::new(false));
    (
        Outbox {
            sender,
            waiting: waiting.clone(),
            wake,
        },
        Inbox { receiver, waiting },
    )
}

impl Outbox {
    /// Sends, and wakes the UI thread if it has not been woken already. A window that has closed hears nothing.
    pub fn send(&self, message: Message) {
        if self.sender.send(message).is_ok() && !self.waiting.swap(true, Ordering::AcqRel) {
            (self.wake)();
        }
    }
}

impl Inbox {
    pub fn take(&self) -> Vec<Message> {
        self.waiting.store(false, Ordering::Release);
        self.receiver.try_iter().collect()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The passwords that have worked in a window, to be tried without asking. Each is wiped when the window goes.
pub type Remembered = Arc<Mutex<Vec<Password>>>;

struct Asker {
    archive: u64,
    outbox: Outbox,
    remembered: Remembered,
}

impl PasswordProvider for Asker {
    fn password(&self, request: &PasswordRequest<'_>) -> PasswordReply {
        // The engine has already tried what it was given before, so question n is for password n.
        let known = lock(&self.remembered)
            .get((request.attempt as usize).saturating_sub(1))
            .cloned();
        if let Some(password) = known {
            return PasswordReply::Password(password);
        }
        let (reply, answer) = sync_channel(1);
        self.outbox.send(Message::Archive(
            self.archive,
            About::Password {
                asked: Asked {
                    entry: request.entry.map(str::to_owned),
                    previous: request.previous,
                },
                reply,
            },
        ));
        // A window that closes drops its end.
        answer.recv().unwrap_or(PasswordReply::Cancel)
    }

    fn accepted(&self, password: &Password) {
        let mut remembered = lock(&self.remembered);
        if remembered.iter().all(|p| p.expose() != password.expose()) {
            remembered.push(password.clone());
        }
    }
}

/// Asks what to do about files that are there, once, and remembers it.
pub struct Resolver {
    archive: u64,
    outbox: Outbox,
    /// One answer for every file, also of the other archives in the window.
    answer: Arc<Mutex<Option<Resolution>>>,
}

impl ConflictResolver for Resolver {
    fn resolve(&self, conflict: &Conflict<'_>) -> Resolution {
        // Held while the question is open, so that it is asked once.
        let mut answer = lock(&self.answer);
        if let Some(answer) = *answer {
            return answer;
        }
        let (reply, received) = sync_channel(1);
        self.outbox.send(Message::Archive(
            self.archive,
            About::Clash {
                file: conflict.path.to_owned(),
                reply,
            },
        ));
        let resolution = received.recv().unwrap_or(Resolution::Cancel);
        if resolution != Resolution::Cancel {
            *answer = Some(resolution);
        }
        resolution
    }
}

/// What to do about files that are there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Existing {
    /// Ask when the first is found.
    #[default]
    Ask,
    Answered(Resolution),
}

/// Which questions to ask before writing.
#[derive(Clone, Copy, Debug, Default)]
pub struct Checks {
    pub space: bool,
    pub clashes: bool,
}

pub struct Extract {
    pub destination: Destination,
    pub selection: Selection,
    pub relative_to: Option<EntryPath>,
    /// Leave out what macOS adds. Off when the reader said which entries to take.
    pub skip_metadata: bool,
    pub journal: Arc<Journal>,
    pub existing: Existing,
    pub limits: Limits,
    /// More memory than the app allows itself, when the reader said to go on.
    pub memory: Option<u64>,
    pub checks: Checks,
    pub cancel: CancelToken,
}

enum Command {
    Extract(Box<Extract>),
}

/// What decides whether a listing may be stopped to let an extraction go.
#[derive(Default)]
struct Hurry {
    /// Known once the archive is open: its list is an index, read in one piece.
    cheap: Option<bool>,
    wanted: bool,
}

/// The thread that owns one archive. Dropping this ends the thread once what it is doing has stopped.
pub struct Engine {
    commands: Sender<Command>,
    /// Cancels the listing, and the opening before it.
    listing: CancelToken,
    hurry: Arc<Mutex<Hurry>>,
    /// Cancels whatever extraction was last asked for.
    job: Mutex<Option<CancelToken>>,
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.abandon();
    }
}

pub struct EngineSetup {
    pub archive: u64,
    pub path: PathBuf,
    pub opener: Opener,
    pub pool: JobPool,
    pub outbox: Outbox,
    pub rows: Option<Sender<TreeCommand>>,
    pub passwords: Remembered,
    pub clash_answer: Arc<Mutex<Option<Resolution>>>,
}

impl Engine {
    pub fn start(setup: EngineSetup) -> Self {
        let (commands, received) = channel();
        let listing = JobContext::new().with_password_provider(Arc::new(Asker {
            archive: setup.archive,
            outbox: setup.outbox.clone(),
            remembered: setup.passwords.clone(),
        }));
        let cancel = listing.cancel_token().clone();
        let hurry = Arc::new(Mutex::new(Hurry::default()));
        let shared = hurry.clone();
        let outbox = setup.outbox.clone();
        let archive = setup.archive;
        let spawned = std::thread::Builder::new()
            .name("engine".to_owned())
            .spawn(move || engine_thread(setup, listing, &shared, received));
        if let Err(error) = spawned {
            let error = Error::io(engine::IoOp::Read, "", error);
            outbox.send(Message::Archive(archive, About::OpenFailed(error)));
        }
        Self {
            commands,
            listing: cancel,
            hurry,
            job: Mutex::new(None),
        }
    }

    /// An extraction wants to go. An archive that must be read to be listed stops listing, so that it is read once;
    /// what has been listed stays. One with an index is listed in a moment, and an archive that is still being opened
    /// goes on being opened.
    pub fn stop_listing(&self) {
        let mut hurry = lock(&self.hurry);
        hurry.wanted = true;
        if hurry.cheap == Some(false) {
            self.listing.cancel();
        }
    }

    /// Stops the listing and whatever extraction was asked for: the window has closed.
    pub fn abandon(&self) {
        self.listing.cancel();
        if let Some(job) = &*lock(&self.job) {
            job.cancel();
        }
    }

    /// Extracts when the thread is free. A listing still running has to be stopped first.
    pub fn extract(&self, extract: Extract) {
        *lock(&self.job) = Some(extract.cancel.clone());
        let _ = self.commands.send(Command::Extract(Box::new(extract)));
    }
}

/// The archive and what has been read of it.
struct Open {
    archive: Box<dyn Archive>,
    path: PathBuf,
    entries: Vec<Entry>,
    complete: bool,
}

fn engine_thread(
    setup: EngineSetup,
    job: JobContext,
    hurry: &Mutex<Hurry>,
    commands: Receiver<Command>,
) {
    let EngineSetup {
        archive: number,
        path,
        opener,
        pool,
        outbox,
        rows,
        passwords: _,
        clash_answer,
    } = setup;
    let tell = |about| outbox.send(Message::Archive(number, about));
    if let Ok(format) = engine::detect(&path) {
        tell(About::Detected(format));
    }
    let archive = match opener(&path, &job) {
        Ok(archive) => archive,
        Err(error) => {
            tell(About::OpenFailed(error));
            return;
        }
    };
    tell(About::Opened {
        format: archive.format(),
        volumes: archive.volumes(),
        input_size: archive.input_size(),
        cheap: archive.lists_cheaply(),
    });
    {
        let mut hurry = lock(hurry);
        hurry.cheap = Some(archive.lists_cheaply());
        if hurry.wanted && !archive.lists_cheaply() {
            job.cancel_token().cancel();
        }
    }
    let mut open = Open {
        archive,
        path,
        entries: Vec::new(),
        complete: false,
    };
    let result = list(&mut open, &job, rows.as_ref(), &tell);
    open.complete = result.is_ok();
    let wanted = || open.entries.iter().filter(|e| !e.macos_metadata);
    let unpacked = wanted()
        .filter(|e| e.kind == EntryKind::File)
        .try_fold(0u64, |sum, e| e.size.map(|size| sum.saturating_add(size)));
    let locked = wanted().any(|e| e.encrypted);
    let top = top_names(wanted());
    tell(About::Listed {
        result,
        unpacked,
        locked,
        top,
    });

    loop {
        match commands.recv_timeout(LOOK_EVERY) {
            Ok(Command::Extract(request)) => {
                let resolver = Resolver {
                    archive: number,
                    outbox: outbox.clone(),
                    answer: clash_answer.clone(),
                };
                extract(&mut open, &job, &pool, *request, resolver, &tell);
            }
            Err(RecvTimeoutError::Timeout) => {
                if !open.path.exists() {
                    tell(About::Gone);
                    return;
                }
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn list(
    open: &mut Open,
    job: &JobContext,
    rows: Option<&Sender<TreeCommand>>,
    tell: &dyn Fn(About),
) -> engine::Result<()> {
    let options = planning_options();
    let progress = job.progress().clone();
    let mut batch = Vec::new();
    let mut files = 0u64;
    let mut sent = Instant::now();
    let entries = &mut open.entries;
    let cheap = open.archive.lists_cheaply();
    let result = engine::list(&mut *open.archive, job, &Limits::default(), &mut |entry| {
        if !matches!(entry.kind, EntryKind::Directory) && !entry.macos_metadata {
            files += 1;
        }
        batch.push(Item::new(entry, &options));
        entries.push(entry.clone());
        // An index is read in one piece: sending it in parts would only build the list several times.
        if !cheap && (sent.elapsed() >= BATCH_EVERY || batch.len() >= BATCH_MOST) {
            if let Some(rows) = rows {
                let _ = rows.send(TreeCommand::Add(std::mem::take(&mut batch)));
            }
            let snapshot = progress.snapshot();
            let read = (snapshot.input_total > 0)
                .then(|| (snapshot.input_done as f64 / snapshot.input_total as f64) as f32);
            tell(About::Listing { files, read });
            sent = Instant::now();
        }
        ControlFlow::Continue(())
    });
    if let Some(rows) = rows {
        let _ = rows.send(TreeCommand::Add(batch));
        let _ = rows.send(TreeCommand::Complete);
    }
    tell(About::Listing { files, read: None });
    result
}

/// The first language that one of the names shows itself to be in.
fn language_of(items: &[Item]) -> Option<&'static str> {
    items
        .iter()
        .flat_map(|item| &item.components)
        .find_map(|name| fonts::language_of(&name.to_string_lossy()))
}

/// Two names are enough: with more than one, everything goes into a folder.
fn top_names<'a>(entries: impl Iterator<Item = &'a Entry>) -> Vec<(OsString, bool)> {
    let options = planning_options();
    let mut names: Vec<(OsString, bool)> = Vec::new();
    for entry in entries {
        let item = Item::new(entry, &options);
        let Some(first) = item.components.first().filter(|_| item.blocked.is_none()) else {
            continue;
        };
        let folder = item.components.len() > 1 || item.kind == Kind::Folder;
        match names.iter().position(|(name, _)| name == first) {
            Some(at) => names[at].1 |= folder,
            None if names.len() < 2 => names.push((first.clone(), folder)),
            None => {}
        }
    }
    names
}

/// The folder a destination puts its files under.
fn base_of(destination: &Destination) -> &Path {
    match destination {
        Destination::Folder(folder) => folder,
        Destination::Named { base, .. }
        | Destination::Auto { base, .. }
        | Destination::Unused { base, .. } => base,
    }
}

fn chosen<'a>(open: &'a Open, selection: &'a Selection) -> impl Iterator<Item = &'a Entry> {
    open.entries.iter().filter(|e| selection.contains(e))
}

fn options_for(open: &Open, request: &Extract) -> SinkOptions {
    let mut options = SinkOptions::for_archive(&*open.archive);
    options.relative_to.clone_from(&request.relative_to);
    options.skip_macos_metadata = request.skip_metadata;
    options.limits = request.limits;
    options
}

fn check(open: &Open, request: &Extract) -> Option<Check> {
    let base = base_of(&request.destination);
    let info = engine::check_destination(base);
    if !info.writable {
        return Some(Check::NotWritable {
            folder: base.to_owned(),
        });
    }
    if !open.complete {
        return None;
    }
    let options = options_for(open, request);
    if request.checks.space
        && let Some(free) = info.free
    {
        let needed = chosen(open, &request.selection)
            .filter(|e| options.target_of(e).is_some())
            .filter_map(|e| e.size)
            .fold(0u64, u64::saturating_add);
        if needed > free {
            return Some(Check::LowSpace(Shortage {
                disk: disk_name(info.volume, base),
                needed,
                free,
            }));
        }
    }
    // Only a folder that may already hold files can clash.
    let folder = match &request.destination {
        Destination::Folder(folder) => folder.clone(),
        Destination::Named { base, folder } => base.join(folder),
        _ => return None,
    };
    if !request.checks.clashes {
        return None;
    }
    let found = engine::clashes(&folder, chosen(open, &request.selection), &options);
    let first = found.first?;
    let files = chosen(open, &request.selection)
        .filter(|e| e.kind != EntryKind::Directory && options.target_of(e).is_some())
        .count() as u64;
    Some(Check::Clash {
        files: found.existing,
        others: files.saturating_sub(found.existing),
        folder,
        first,
    })
}

fn extract(
    open: &mut Open,
    listed: &JobContext,
    pool: &JobPool,
    request: Extract,
    resolver: Resolver,
    tell: &dyn Fn(About),
) {
    if request.cancel.is_cancelled() {
        tell(About::Done(Box::new(cancelled(open))));
        return;
    }
    if let Some(question) = check(open, &request) {
        tell(About::Check(question));
        return;
    }
    let mut job = listed.again().with_cancel(request.cancel.clone());
    let mut place = None;
    match request.memory {
        // A pool gives its own budget, so a job that needs more stands outside it.
        Some(memory) => job = job.with_memory_budget(memory),
        None => {
            if pool.is_full() {
                tell(About::Waiting);
            }
            match pool.admit(job) {
                Ok((admitted, given)) => {
                    job = admitted;
                    place = Some(given);
                }
                Err(_) => {
                    tell(About::Done(Box::new(cancelled(open))));
                    return;
                }
            }
        }
    }
    tell(About::Started {
        progress: job.progress().clone(),
    });
    let mut options = options_for(open, &request);
    options.journal = Some(request.journal.clone());
    options.overwrite = match request.existing {
        Existing::Ask => Overwrite::Ask(Arc::new(resolver)),
        Existing::Answered(Resolution::Replace) => Overwrite::Replace,
        Existing::Answered(Resolution::Rename) => Overwrite::Rename,
        Existing::Answered(_) => Overwrite::Skip,
    };
    if let Some(placement) = landing(open, &request, &options) {
        tell(About::Landing(placement));
    }
    let outcome = engine::extract(
        &mut *open.archive,
        &request.destination,
        &request.selection,
        options,
        &job,
    );
    drop(place);
    let disk = matches!(outcome.error, Some(Error::NoSpace))
        .then(|| engine::check_destination(base_of(&request.destination)).volume)
        .flatten();
    tell(About::Done(Box::new(Done {
        outcome,
        disk,
        archive_there: open.path.exists(),
    })));
}

/// The name the engine is about to give what this job makes. Extract may be pressed before the list has ended, when
/// the window can only guess. `None` without a whole list, as for a stream, where the engine itself learns at the end.
fn landing(open: &Open, request: &Extract, options: &SinkOptions) -> Option<Placement> {
    let Destination::Unused {
        base,
        folder,
        always_folder,
    } = &request.destination
    else {
        return None;
    };
    if !open.complete {
        return None;
    }
    let mut top = TopItems::new();
    for entry in chosen(open, &request.selection) {
        top.add(options, entry);
    }
    top.placement(base, folder, *always_folder, true)
}

fn cancelled(open: &Open) -> Done {
    Done {
        outcome: Outcome {
            report: Default::default(),
            error: Some(Error::Cancelled),
        },
        disk: None,
        archive_there: open.path.exists(),
    }
}

/// What the tree thread is told.
pub enum TreeCommand {
    /// Start over, for another archive. Snapshots made afterwards carry this number.
    Reset(u64),
    Add(Vec<Item>),
    /// No more entries are coming.
    Complete,
    Sort(Sort),
    Search(String),
}

/// Builds, sorts and searches the list on its own thread.
pub fn tree_thread(outbox: Outbox) -> Sender<TreeCommand> {
    let (commands, received) = channel::<TreeCommand>();
    let spawned = std::thread::Builder::new()
        .name("tree".to_owned())
        .spawn(move || {
            let mut builder = Builder::default();
            let mut sort = Sort::default();
            let mut query = String::new();
            let mut tree: Arc<TreeData> = Arc::default();
            let mut complete = false;
            // Whether a name has shown which language the archive is in.
            let mut told = false;
            let mut epoch = 0;
            while let Ok(first) = received.recv() {
                let mut rebuild = false;
                // Everything that is waiting goes into one snapshot.
                for command in std::iter::once(first).chain(received.try_iter()) {
                    match command {
                        TreeCommand::Reset(next) => {
                            epoch = next;
                            builder = Builder::default();
                            query.clear();
                            complete = false;
                            rebuild = true;
                            told = false;
                        }
                        TreeCommand::Add(items) => {
                            rebuild |= !items.is_empty();
                            if !told && let Some(language) = language_of(&items) {
                                fonts::read_as(Some(language));
                                told = true;
                            }
                            for item in items {
                                builder.add(item);
                            }
                        }
                        TreeCommand::Complete => {
                            complete = true;
                            rebuild = true;
                        }
                        TreeCommand::Sort(by) => {
                            sort = by;
                            rebuild = true;
                        }
                        TreeCommand::Search(text) => query = text,
                    }
                }
                if rebuild {
                    tree = Arc::new(builder.build(sort));
                }
                let found = (!query.trim().is_empty()).then(|| Found {
                    query: query.clone(),
                    ids: Arc::new(tree.search(&query)),
                });
                outbox.send(Message::Tree(Snapshot {
                    tree: tree.clone(),
                    found,
                    complete,
                    epoch,
                }));
            }
        });
    // Without the thread the list stays empty, and the rest still works.
    drop(spawned);
    commands
}

/// Questions about the disk that are no archive's.
pub enum SideCommand {
    /// Where files go by default for the archive at `path`.
    Base {
        archive: u64,
        path: PathBuf,
    },
    /// What would appear in `base`.
    Place {
        asked: u64,
        /// The top-level names, and whether each is a folder.
        items: Vec<(OsString, bool)>,
        complete: bool,
        base: PathBuf,
        folder: OsString,
        /// Everything goes into `folder`, even a single item.
        always: bool,
    },
    Discard(Vec<Arc<Journal>>),
    /// Whether there is room for this many bytes in each of these folders.
    Space {
        asked: u64,
        wanted: Vec<(PathBuf, u64)>,
    },
}

pub fn side_thread(outbox: Outbox, downloads: Option<PathBuf>) -> Sender<SideCommand> {
    let (commands, received) = channel::<SideCommand>();
    let spawned = std::thread::Builder::new()
        .name("disk".to_owned())
        .spawn(move || {
            while let Ok(command) = received.recv() {
                match command {
                    SideCommand::Base { archive, path } => {
                        let folder = default_base(&path, downloads.as_deref());
                        outbox.send(Message::Base { archive, folder });
                    }
                    SideCommand::Place {
                        asked,
                        items,
                        complete,
                        base,
                        folder,
                        always,
                    } => outbox.send(Message::Placed {
                        asked,
                        placement: place(&items, complete, &base, &folder, always),
                    }),
                    SideCommand::Discard(journals) => {
                        let mut all: Option<Discarded> = None;
                        for journal in journals {
                            if let Some(one) = journal.discard(&CancelToken::new()) {
                                match &mut all {
                                    None => all = Some(one),
                                    Some(all) => {
                                        all.files += one.files;
                                        all.folders += one.folders;
                                        all.kept.extend(one.kept);
                                    }
                                }
                            }
                        }
                        outbox.send(Message::Discarded(all));
                    }
                    SideCommand::Space { asked, wanted } => outbox.send(Message::Space {
                        asked,
                        short: shortage(wanted, engine::check_destination),
                    }),
                }
            }
        });
    drop(spawned);
    commands
}

fn disk_name(volume: Option<String>, folder: &Path) -> String {
    volume.unwrap_or_else(|| folder.to_string_lossy().into_owned())
}

/// The first disk without room for everything that is to go to it. One that does not say how much is free is trusted.
fn shortage(
    wanted: Vec<(PathBuf, u64)>,
    look: impl Fn(&Path) -> DestinationInfo,
) -> Option<Shortage> {
    struct Disk {
        file_system: Option<u64>,
        folder: PathBuf,
        needed: u64,
        info: DestinationInfo,
    }
    let mut folders: Vec<(PathBuf, u64)> = Vec::new();
    for (folder, bytes) in wanted {
        match folders.iter_mut().find(|(known, _)| *known == folder) {
            Some((_, needed)) => *needed = needed.saturating_add(bytes),
            None => folders.push((folder, bytes)),
        }
    }
    let mut disks: Vec<Disk> = Vec::new();
    for (folder, needed) in folders {
        let info = look(&folder);
        let same =
            |disk: &&mut Disk| info.file_system.is_some() && disk.file_system == info.file_system;
        match disks.iter_mut().find(same) {
            Some(disk) => disk.needed = disk.needed.saturating_add(needed),
            None => disks.push(Disk {
                file_system: info.file_system,
                folder,
                needed,
                info,
            }),
        }
    }
    disks.into_iter().find_map(|disk| {
        let free = disk.info.free.filter(|&free| disk.needed > free)?;
        Some(Shortage {
            disk: disk_name(disk.info.volume, &disk.folder),
            needed: disk.needed,
            free,
        })
    })
}

/// The archive's folder, unless it cannot be written to or is where browsers put what they "open".
fn default_base(archive: &Path, downloads: Option<&Path>) -> PathBuf {
    let absolute = std::path::absolute(archive).unwrap_or_else(|_| archive.to_owned());
    let folder = absolute
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_owned);
    let usable = !crate::platform::in_temporary_folder(&folder)
        && engine::check_destination(&folder).writable;
    match downloads {
        Some(downloads) if !usable => downloads.to_owned(),
        _ => folder,
    }
}

/// The engine's rule for where items land, from their names.
fn place(
    items: &[(OsString, bool)],
    complete: bool,
    base: &Path,
    folder: &OsStr,
    always: bool,
) -> Option<Placement> {
    let options = SinkOptions::default();
    let mut top = TopItems::new();
    for (name, is_folder) in items {
        let kind = if *is_folder {
            EntryKind::Directory
        } else {
            EntryKind::File
        };
        let path = EntryPath::from_bytes(name.as_encoded_bytes());
        top.add(&options, &Entry::new(0, path, kind));
    }
    top.placement(base, folder, always, complete)
}

/// The set of entries, as the engine takes it.
pub fn selection_of(entries: BTreeSet<u64>) -> Selection {
    Selection::Indices(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gigabytes(n: u64) -> u64 {
        n * 1_000_000_000
    }

    /// `/a…` and `/b…` are two disks with 10 GB free each. Nothing is known about the others.
    fn look(folder: &Path) -> DestinationInfo {
        let (volume, file_system) = if folder.starts_with("/a") {
            ("Alpha", 1)
        } else if folder.starts_with("/b") {
            ("Beta", 2)
        } else {
            return DestinationInfo::default();
        };
        DestinationInfo {
            writable: true,
            free: Some(gigabytes(10)),
            volume: Some(volume.to_owned()),
            file_system: Some(file_system),
        }
    }

    fn short(wanted: &[(&str, u64)]) -> Option<Shortage> {
        let wanted = wanted
            .iter()
            .map(|&(folder, bytes)| (PathBuf::from(folder), bytes))
            .collect();
        shortage(wanted, look)
    }

    #[test]
    fn what_goes_to_one_disk_is_counted_together() {
        let six = gigabytes(6);
        assert_eq!(short(&[("/a/x", six), ("/b/x", six)]), None);
        assert_eq!(short(&[("/a/x", six), ("/a/x", gigabytes(4))]), None);
        let expected = Some(Shortage {
            disk: "Alpha".to_owned(),
            needed: gigabytes(12),
            free: gigabytes(10),
        });
        assert_eq!(short(&[("/a/x", six), ("/a/x", six)]), expected);
        assert_eq!(
            short(&[("/a/x", six), ("/b/x", six), ("/a/y", six)]),
            expected
        );
    }

    #[test]
    fn a_disk_that_does_not_say_is_trusted() {
        assert_eq!(short(&[("/c", u64::MAX), ("/d", u64::MAX)]), None);
        assert!(short(&[("/b", u64::MAX), ("/b", u64::MAX)]).is_some());
    }
}
