//! A whole run: the archives one after another, and what is said at the end.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use tinker_archive_core::{
    self as engine, Archive, CancelToken, Error, ErrorKind, Format, JobContext, Limits, Password,
    Warning,
};

use crate::args::{self, Action, ColorWhen, Mode, Options, Parsed, Terminal, Usage};
use crate::ask::{self, Resolver};
use crate::console::{Color, Console};
use crate::input::Stdin;
use crate::json::Object;
use crate::password::{Provider, read_list};
use crate::pattern::Matcher;
use crate::progress::Ticker;
use crate::report::{About, Log, Problem, exit};
use crate::resolve::{self, Input, Missing};
use crate::seen::Seen;
use crate::term::{self, Stream};
use crate::text::{self, hint_word, safe, safe_os};

/// Ctrl+C, Ctrl+Break, SIGTERM and SIGHUP so far.
static INTERRUPTS: AtomicU32 = AtomicU32::new(0);

pub fn main(typed: Vec<OsString>) -> u8 {
    let (stdin_console, stderr_console) = term::can_ask();
    let terminal = Terminal {
        stdin: io::IsTerminal::is_terminal(&io::stdin()),
        ask: stdin_console && stderr_console,
    };
    match args::parse(typed, terminal) {
        Err(usage) => print_usage(&usage),
        Ok(Parsed::Print {
            text,
            to_stderr,
            code,
        }) => {
            let _ = if to_stderr {
                io::stderr().write_all(text.as_bytes())
            } else {
                io::stdout().write_all(text.as_bytes())
            };
            code
        }
        Ok(Parsed::Completions(shell)) => {
            let mut script = Vec::new();
            let mut command = args::completion_command();
            clap_complete::generate(shell, &mut command, "tka", &mut script);
            let _ = io::stdout().write_all(&script);
            exit::OK
        }
        Ok(Parsed::Run(options)) => run(*options),
    }
}

/// Usage errors are plain text on stderr, even with `--json`.
fn print_usage(usage: &Usage) -> u8 {
    let console = Console::new(ColorWhen::Auto, None);
    let label = console.paint(Stream::Err, Color::Red, "error:");
    console.err(&format!("{label} {}", usage.message));
    if let Some(hint) = &usage.hint {
        let label = console.paint(Stream::Err, Color::Cyan, "hint:");
        console.err(&format!("  {label} {hint}"));
    }
    exit::USAGE
}

fn passwords(options: &Options) -> Result<Vec<Password>, Usage> {
    let list = if let Some(path) = &options.password_file {
        File::open(path)
            .map_err(|e| format!("cannot be read ({e})"))
            .and_then(read_list)
            .map_err(|why| format!("the password file {} {why}", safe_os(path.as_os_str())))
    } else if options.password_stdin {
        read_list(io::stdin().lock()).map_err(|why| format!("standard input {why}"))
    } else {
        Ok(Vec::new())
    };
    list.map_err(|message| Usage {
        message,
        hint: None,
    })
}

/// How an archive ended, worst last.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    #[default]
    Ok,
    Partial,
    Failed,
    Cancelled,
}

impl Status {
    fn name(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Partial => "partial",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

/// What came of one archive.
#[derive(Default)]
pub struct Done {
    pub status: Status,
    pub files: u64,
    pub directories: u64,
    pub links: u64,
    /// `None` if a listed size is not known.
    pub bytes: Option<u64>,
    pub skipped: u64,
    pub renamed: u64,
    pub metadata_skipped: u64,
    pub failed: u64,
    pub destination: Option<PathBuf>,
    pub top_level: Option<String>,
    pub verified: Option<bool>,
    /// The result line, printed after the errors.
    pub line: Option<String>,
    /// Where the files went, as a person would name it.
    pub place: String,
}

/// What every archive of a run shares.
pub struct Session {
    pub options: Options,
    pub console: Arc<Console>,
    pub cancel: CancelToken,
    pub matcher: Arc<Matcher>,
    pub resolver: Arc<Resolver>,
    /// Every archive named, none of which is ever replaced.
    pub protected: Vec<PathBuf>,
    passwords: Arc<Vec<Password>>,
    remembered: Arc<Mutex<Vec<Password>>>,
    terminal: Arc<ask::Terminal>,
}

/// One archive being worked on.
pub struct Current<'a> {
    pub number: u64,
    /// The argument, made safe.
    pub name: String,
    pub job: JobContext,
    pub log: &'a Arc<Log>,
    pub provider: Arc<Provider>,
    pub seen: Arc<Seen>,
    pub started: Instant,
    /// How many archives the run has.
    pub of: usize,
}

impl Current<'_> {
    /// The wording of `error`, knowing whether the person gave up on the
    /// password.
    pub fn problem(&self, error: &Error, ends_archive: bool) -> Problem {
        problem(&self.provider, error, ends_archive)
    }

    /// Says what the job warned of.
    pub fn warnings(&self, disk: &str) {
        for warning in self.job.take_warnings() {
            match warning {
                Warning::TrailingData => self.log.warning(
                    "trailing_data",
                    "ignored extra data after the end of the archive",
                ),
                Warning::LowSpace { needed, free } => self.log.warning(
                    "low_space",
                    &format!(
                        "this needs {}, and {disk} has {} free",
                        text::size(needed),
                        text::size(free)
                    ),
                ),
                _ => {}
            }
        }
    }

    pub fn elapsed(&self) -> String {
        text::duration(self.started.elapsed())
    }
}

pub fn problem(provider: &Provider, error: &Error, ends_archive: bool) -> Problem {
    let password = matches!(
        error.kind(),
        ErrorKind::PasswordRequired | ErrorKind::WrongPassword
    );
    if password && provider.declined() {
        return Problem::new(
            ErrorKind::PasswordRequired,
            Error::PasswordRequired.to_string(),
            None,
            exit::PASSWORD,
        );
    }
    Problem::of(error, ends_archive)
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_owned())
}

fn absolute_text(path: &Path) -> String {
    absolute(path).to_string_lossy().into_owned()
}

/// The formats a file name promises.
fn expected(name: &str) -> &'static [Format] {
    let name = name.to_ascii_lowercase();
    let ends = |suffix: &str| name.ends_with(suffix);
    if ends(".tar.gz") || ends(".tgz") {
        &[Format::TarGz]
    } else if ends(".gz") {
        &[Format::Gzip, Format::TarGz]
    } else if ends(".tar") {
        &[Format::Tar]
    } else if ends(".zip") {
        &[Format::Zip]
    } else if ends(".7z") {
        &[Format::SevenZ]
    } else if ends(".rar") {
        &[Format::Rar]
    } else {
        &[]
    }
}

fn described(format: Format) -> &'static str {
    match format {
        Format::Zip => "a ZIP archive",
        Format::SevenZ => "a 7z archive",
        Format::Rar => "a RAR archive",
        Format::Tar => "a tar archive",
        Format::TarGz => "a tar.gz archive",
        Format::Gzip => "a gzip file",
        _ => "another kind of archive",
    }
}

impl Session {
    pub fn limits(&self) -> Limits {
        Limits {
            max_total_bytes: self.options.max_size,
            max_entries: self.options.max_entries,
            max_ratio: self.options.max_ratio,
            ..Limits::default()
        }
    }

    pub fn overwrite(&self) -> engine::Overwrite {
        match self.options.overwrite {
            Mode::Ask => engine::Overwrite::Ask(self.resolver.clone()),
            Mode::Fail => engine::Overwrite::Fail,
            Mode::Skip => engine::Overwrite::Skip,
            Mode::Replace => engine::Overwrite::Replace,
            Mode::Rename => engine::Overwrite::Rename,
        }
    }

    fn log(&self, archive: Option<u64>, name: String) -> Arc<Log> {
        let options = &self.options;
        Arc::new(Log::new(
            self.console.clone(),
            options.json,
            options.verbose,
            archive,
            name,
        ))
    }

    /// Whether the user stopped the run, as opposed to whoever read its output.
    fn interrupted(&self) -> bool {
        self.cancel.is_cancelled()
            && (INTERRUPTS.load(Ordering::SeqCst) > 0 || !self.console.silenced())
    }

    fn archive_line(&self, number: u64, path: &str, format: Option<Format>, volumes: &[String]) {
        if self.options.json {
            let line = Object::new("archive")
                .number("archive", number)
                .text("path", path)
                .maybe_text("format", format.map(Format::name))
                .texts("volumes", volumes)
                .finish();
            self.console.out(&line);
        }
    }

    fn done_line(&self, number: u64, done: &Done, started: Instant) {
        if !self.options.json {
            return;
        }
        let destination = done.destination.as_deref().map(absolute_text);
        let line = Object::new("done")
            .number("archive", number)
            .text("status", done.status.name())
            .maybe_text("destination", destination.as_deref())
            .maybe_text("top_level", done.top_level.as_deref())
            .number("files", done.files)
            .number("dirs", done.directories)
            .number("links", done.links)
            .maybe_number("bytes", done.bytes)
            .number("skipped", done.skipped)
            .number("renamed", done.renamed)
            .number("failed", done.failed)
            .number("metadata_skipped", done.metadata_skipped)
            .maybe_flag("verified", done.verified)
            .number("duration_ms", started.elapsed().as_millis() as u64)
            .finish();
        self.console.out(&line);
    }

    /// Opens one archive and does the command to it.
    fn archive(
        &self,
        number: u64,
        of: usize,
        input: &Input,
        sets: &mut Vec<PathBuf>,
    ) -> (Done, u8) {
        let started = Instant::now();
        let options = &self.options;
        let name = resolve::shown(input);
        let log = self.log(Some(number), name.clone());
        let ask = options
            .interactive
            .then(|| self.terminal.clone() as Arc<dyn ask::Ask>);
        let provider = Arc::new(Provider::new(
            self.remembered.clone(),
            self.passwords.clone(),
            ask,
            name.clone(),
        ));
        let mut job = JobContext::new()
            .with_cancel(self.cancel.clone())
            .with_password_provider(provider.clone());
        if let Some(threads) = options.threads {
            job = job.with_threads(threads);
        }
        if let Some(memory) = options.max_memory {
            job = job.with_memory_budget(memory);
        }

        let mut format = None;
        let opened = match &input.path {
            Some(path) => engine::detect(path).and_then(|found| {
                format = Some(found);
                engine::open(path, &job)
            }),
            None => engine::open_stream(Box::new(Stdin::new(self.cancel.clone())), &job),
        };
        match &opened {
            Ok(archive) => format = Some(archive.format()),
            Err(Error::NeedsSeek { format: found }) => format = Some(*found),
            Err(_) => {}
        }
        let volumes: Vec<PathBuf> = match &opened {
            Ok(archive) => archive.volumes(),
            Err(_) => input.path.iter().cloned().collect(),
        };
        let shown_path = input
            .path
            .as_deref()
            .map_or_else(|| "-".to_owned(), absolute_text);
        let shown_volumes: Vec<String> = volumes.iter().map(|v| absolute_text(v)).collect();
        self.archive_line(number, &shown_path, format, &shown_volumes);

        let current = Current {
            number,
            name,
            job,
            log: &log,
            provider,
            seen: Arc::new(Seen::new(options.verbose)),
            started,
            of,
        };
        let done = match opened {
            Ok(mut archive) => {
                self.note_format(input, archive.as_ref());
                if volumes.len() > 1 {
                    sets.extend(volumes.iter().filter_map(|v| fs::canonicalize(v).ok()));
                }
                match options.action {
                    Action::Extract => self.extract(&current, archive.as_mut()),
                    Action::Test => self.test(&current, archive.as_mut()),
                    Action::List => self.list(&current, archive.as_mut()),
                }
            }
            Err(Error::Cancelled) => Done {
                status: Status::Cancelled,
                ..Done::default()
            },
            Err(error) => {
                log.error(&current.problem(&error, true), None);
                Done {
                    status: Status::Failed,
                    bytes: Some(0),
                    verified: (options.action == Action::Test).then_some(false),
                    ..Done::default()
                }
            }
        };
        log.close();
        if let Some(line) = &done.line
            && !options.quiet
            && !options.json
        {
            self.console.out(line);
        }
        self.done_line(number, &done, started);
        (done, log.exit())
    }

    /// With `-v`, says when the contents are not what the name promises.
    fn note_format(&self, input: &Input, archive: &dyn Archive) {
        let format = archive.format();
        let Some(path) = input.path.as_deref() else {
            return;
        };
        let promised = expected(&path.to_string_lossy());
        if self.options.verbose
            && !self.options.json
            && !promised.is_empty()
            && !promised.contains(&format)
        {
            let name = resolve::shown(input);
            self.console
                .err(&format!("note: {name} is {}", described(format)));
        }
    }

    /// The progress line for one archive, where one is wanted.
    pub fn ticker(&self, current: &Current<'_>, stdin: bool) -> Option<Ticker> {
        let options = &self.options;
        let shown = !options.quiet
            && !options.json
            && !options.verbose
            && term::is_terminal(Stream::Err)
            && std::env::var_os("TERM").is_none_or(|t| t != "dumb");
        shown.then(|| {
            let prefix = if current.of > 1 {
                format!("[{}/{}] ", current.number + 1, current.of)
            } else {
                String::new()
            };
            Ticker::start(
                self.console.clone(),
                &current.job,
                prefix,
                current.name.clone(),
                stdin,
            )
        })
    }
}

fn run(options: Options) -> u8 {
    let started = Instant::now();
    let passwords = match passwords(&options) {
        Ok(passwords) => Arc::new(passwords),
        Err(usage) => return print_usage(&usage),
    };
    let cancel = CancelToken::new();
    // Listing, testing and `-O` have nothing to finish once nobody reads them.
    let only_prints = options.action != Action::Extract || options.stdout;
    let console = Arc::new(Console::new(
        options.color,
        only_prints.then(|| cancel.clone()),
    ));
    let token = cancel.clone();
    // Without a handler Ctrl+C ends the process at once, which is no worse.
    let _ = ctrlc::set_handler(move || {
        if INTERRUPTS.fetch_add(1, Ordering::SeqCst) == 0 {
            token.cancel();
        } else {
            term::restore_echo();
            std::process::exit(i32::from(exit::INTERRUPTED));
        }
    });

    let terminal = Arc::new(ask::Terminal {
        console: console.clone(),
        cancel: cancel.clone(),
        busy: Mutex::default(),
    });
    let matcher = Arc::new(Matcher::new(
        &options.include,
        &options.exclude,
        options.ignore_case,
        cfg!(windows),
    ));
    let mut session = Session {
        console,
        cancel,
        matcher,
        resolver: Arc::new(Resolver {
            ask: terminal.clone(),
            for_all: Mutex::default(),
        }),
        protected: Vec::new(),
        passwords,
        remembered: Arc::default(),
        terminal,
        options,
    };
    if session.options.json {
        let line = Object::new("start")
            .number("schema", 1)
            .text("version", env!("CARGO_PKG_VERSION"))
            .text("command", session.options.action.name())
            .finish();
        session.console.out(&line);
    }
    let summary = match resolve::resolve(&session.options) {
        Ok(inputs) => {
            session.protected = inputs.iter().filter_map(|i| i.path.clone()).collect();
            session.all(&inputs)
        }
        Err(missing) => session.none(&missing),
    };
    session.end(summary, started)
}

#[derive(Default)]
struct Summary {
    status: Status,
    exit: u8,
    archives: u64,
    troubled: u64,
    /// Files, as JSON counts them.
    files: u64,
    /// Files and links, as a person counts them.
    kept: u64,
    bytes: u64,
    /// An argument named no archive, so nothing was done.
    refused: bool,
}

impl Summary {
    fn add(&mut self, done: &Done, code: u8) {
        self.status = self.status.max(done.status);
        self.exit = self.exit.max(code);
        self.archives += 1;
        self.troubled += u64::from(done.status != Status::Ok);
        self.files += done.files;
        self.kept += done.files + done.links;
        self.bytes = self.bytes.saturating_add(done.bytes.unwrap_or(0));
    }
}

impl Session {
    /// Works through the archives.
    fn all(&self, inputs: &[Input]) -> Summary {
        let mut summary = Summary::default();
        let mut sets: Vec<PathBuf> = Vec::new();
        let mut broken = false;
        let mut last = Done::default();
        for input in inputs {
            if self.cancel.is_cancelled() {
                break;
            }
            // Another part of a set that has been done.
            let part = input.path.as_ref().and_then(|p| fs::canonicalize(p).ok());
            if part.is_some_and(|part| sets.contains(&part)) {
                continue;
            }
            let (done, code) = self.archive(summary.archives, inputs.len(), input, &mut sets);
            broken |= done.status >= Status::Failed;
            summary.add(&done, code);
            last = done;
        }
        if self.interrupted() {
            self.stopped(&summary, &last);
            summary.status = Status::Cancelled;
        } else if !broken && !self.console.silenced() {
            self.unmatched(inputs, &mut summary);
        }
        summary
    }

    /// Reports the arguments that name no archive. Nothing else is done.
    fn none(&self, missing: &[Missing]) -> Summary {
        let mut summary = Summary {
            refused: true,
            ..Summary::default()
        };
        for wrong in missing {
            let started = Instant::now();
            let number = summary.archives;
            let path = absolute_text(Path::new(&wrong.shown));
            self.archive_line(number, &path, None, &[]);
            let log = self.log(Some(number), safe_os(&wrong.shown));
            log.error(&wrong.problem, None);
            log.close();
            let done = Done {
                status: Status::Failed,
                bytes: Some(0),
                verified: (self.options.action == Action::Test).then_some(false),
                ..Done::default()
            };
            self.done_line(number, &done, started);
            summary.add(&done, log.exit());
        }
        summary
    }

    /// The `-i` patterns that matched nothing anywhere.
    fn unmatched(&self, inputs: &[Input], summary: &mut Summary) {
        let log = self.log(None, String::new());
        let archive = inputs
            .first()
            .map_or_else(|| "ARCHIVE".to_owned(), |i| hint_word(&i.shown));
        for (pattern, near) in self.matcher.unmatched() {
            let hint = if pattern.len() > 1 && pattern.starts_with('\'') && pattern.ends_with('\'')
            {
                "use double quotes in cmd".to_owned()
            } else if let Some(near) = near {
                format!(
                    "{} does. Matching is case-sensitive; add --ignore-case, or run: tka l {archive}",
                    safe(&near)
                )
            } else {
                format!("run: tka l {archive}")
            };
            let shown = if self.options.json {
                pattern.to_owned()
            } else {
                safe(pattern)
            };
            let problem = Problem {
                kind: "no_match",
                message: format!("no entry matches {shown}"),
                hint: Some(hint),
                exit: exit::ENTRIES_FAILED,
            };
            let about = About {
                index: None,
                shown: "",
                path: pattern,
            };
            log.error(&problem, Some(&about));
            summary.status = summary.status.max(Status::Partial);
        }
        log.close();
        summary.exit = summary.exit.max(log.exit());
    }

    /// The one line that says what a stopped run left behind.
    fn stopped(&self, summary: &Summary, last: &Done) {
        if self.options.json {
            return;
        }
        let kept = last.files + last.links;
        let line = if self.options.action != Action::Extract || self.options.stdout {
            "Stopped".to_owned()
        } else if last.status == Status::Cancelled && kept > 0 {
            let were = if kept == 1 { "was" } else { "were" };
            format!(
                "Stopped. {} {were} extracted to {} before that",
                text::count(kept, "file"),
                last.place
            )
        } else if summary.kept == 0 {
            "Stopped. Nothing was extracted".to_owned()
        } else {
            "Stopped".to_owned()
        };
        self.console.err(&line);
    }

    fn end(&self, mut summary: Summary, started: Instant) -> u8 {
        let options = &self.options;
        if self.interrupted() {
            summary.exit = exit::INTERRUPTED;
        } else if summary.archives > 1
            && !summary.refused
            && options.action != Action::List
            && !options.quiet
            && !options.json
            && !options.stdout
        {
            let troubled = if summary.troubled > 0 {
                format!(", {} with problems", text::number(summary.troubled))
            } else {
                String::new()
            };
            self.console.out(&format!(
                "{}{troubled} ({}, {}, {})",
                text::count(summary.archives, "archive"),
                text::count(summary.kept, "file"),
                text::size(summary.bytes),
                text::duration(started.elapsed()),
            ));
        }
        if options.json {
            let line = Object::new("summary")
                .text("status", summary.status.name())
                .number("exit_code", summary.exit.into())
                .number("archives", summary.archives)
                .number("archives_with_problems", summary.troubled)
                .number("files", summary.files)
                .number("bytes", summary.bytes)
                .number("duration_ms", started.elapsed().as_millis() as u64)
                .finish();
            self.console.out(&line);
        }
        if let Some(error) = self.console.flush() {
            let label = self.console.paint(Stream::Err, Color::Red, "error:");
            self.console.err(&format!(
                "{label} cannot write to standard output ({error})"
            ));
            summary.exit = summary.exit.max(exit::UNREADABLE);
        }
        summary.exit
    }
}
