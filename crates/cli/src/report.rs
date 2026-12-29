//! Errors and warnings: their wording, their hints, their exit codes and how
//! they are printed.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use tinker_archive_core::{Damage, Error, ErrorKind, Existing, Guess, Limit, UnsafeReason};

use crate::console::{Color, Console};
use crate::json::Object;
use crate::term::Stream;
use crate::text::{self, safe};

/// Exit codes. When several apply, the highest wins.
pub mod exit {
    pub const OK: u8 = 0;
    pub const ENTRIES_FAILED: u8 = 1;
    pub const USAGE: u8 = 2;
    pub const UNREADABLE: u8 = 3;
    pub const PASSWORD: u8 = 4;
    pub const LIMIT: u8 = 5;
    pub const INTERRUPTED: u8 = 130;
}

/// What is said about one problem.
#[derive(Debug)]
pub struct Problem {
    pub kind: &'static str,
    pub message: String,
    pub hint: Option<String>,
    pub exit: u8,
}

impl Problem {
    pub fn new(
        kind: ErrorKind,
        message: impl Into<String>,
        hint: Option<String>,
        exit: u8,
    ) -> Self {
        Self {
            kind: kind.as_str(),
            message: message.into(),
            hint,
            exit,
        }
    }

    /// The design's wording of `error`, which ended the archive or only an
    /// entry.
    pub fn of(error: &Error, ends_archive: bool) -> Self {
        let kind = error.kind();
        let failed = if ends_archive {
            exit::UNREADABLE
        } else {
            exit::ENTRIES_FAILED
        };
        let say = |message: String, hint: &str, exit| {
            let hint = (!hint.is_empty()).then(|| hint.to_owned());
            Self::new(kind, message, hint, exit)
        };
        let other_tool = "use another tool for this one";
        let choose = "choose with --overwrite replace, skip or rename";
        let move_away = "move it away, or choose another folder with -o";
        let never = "tka never extracts these. If you trust the archive, use another tool";
        match error {
            Error::NotFound => say(
                "no such file".into(),
                "check the name and folder",
                exit::UNREADABLE,
            ),
            Error::IsDirectory => say(
                error.to_string(),
                "name the archive file inside it",
                exit::UNREADABLE,
            ),
            Error::NotAnArchive { looks_like } => {
                let hint = match looks_like.and_then(guess) {
                    Some(guess) => format!("it looks like {guess}"),
                    None => "it may be damaged or only partly downloaded".to_owned(),
                };
                say(error.to_string(), &hint, exit::UNREADABLE)
            }
            Error::UnsupportedFormat { .. } => say(error.to_string(), other_tool, exit::UNREADABLE),
            Error::NeedsSeek { .. } => say(
                error.to_string(),
                "save it to a file first, then run tka on that",
                exit::UNREADABLE,
            ),
            Error::UnsupportedMethod { .. } | Error::UnsupportedEntry { .. } => {
                say(error.to_string(), other_tool, failed)
            }
            Error::Corrupt(damage) => {
                let message = match damage {
                    Damage::Checksum => "the data is damaged (checksum does not match)".to_owned(),
                    _ => error.to_string(),
                };
                say(message, "download or copy the archive again", failed)
            }
            Error::Truncated => say(
                error.to_string(),
                "it is probably only partly downloaded. Download it again",
                exit::UNREADABLE,
            ),
            Error::MissingVolume { .. } => say(
                error.to_string(),
                "put all parts in one folder and run tka again",
                exit::UNREADABLE,
            ),
            Error::PasswordRequired => say(
                error.to_string(),
                "run tka in a terminal to be asked, or use --password-file or --password-stdin",
                exit::PASSWORD,
            ),
            Error::WrongPassword { .. } => say(
                error.to_string(),
                "check the password, including capital letters",
                exit::PASSWORD,
            ),
            Error::LimitExceeded(limit) => {
                let (message, hint) = limit_exceeded(*limit);
                say(message, &hint, exit::LIMIT)
            }
            Error::Unsafe(reason) => {
                let reason = match reason {
                    // On Windows the only characters a name cannot have.
                    UnsafeReason::InvalidCharacter if cfg!(windows) => {
                        "it contains a character Windows does not allow".to_owned()
                    }
                    _ => reason.to_string(),
                };
                say(
                    format!("unsafe name, not extracted ({reason})"),
                    never,
                    failed,
                )
            }
            Error::UnsafeLink { reason, target } => {
                let why = match reason {
                    UnsafeReason::AbsoluteLinkTarget | UnsafeReason::LinkOutsideDestination => {
                        "it leads outside the folder".to_owned()
                    }
                    _ => reason.to_string(),
                };
                say(
                    format!("link to {target} not created ({why})"),
                    never,
                    failed,
                )
            }
            Error::LinkNotPermitted => say(
                error.to_string(),
                "turn on Developer Mode in Windows settings, or run as administrator",
                failed,
            ),
            Error::Exists(Existing::File) => say(error.to_string(), choose, failed),
            Error::Exists(_) => say(error.to_string(), move_away, failed),
            Error::NoSpace => say(
                error.to_string(),
                "free some space, or choose another disk with -o",
                exit::UNREADABLE,
            ),
            Error::Io { op, source, .. } => {
                // Another folder on the same disk would refuse the name too.
                let hint = if source.kind() == std::io::ErrorKind::InvalidFilename {
                    "this disk cannot hold that name. Leave the file out with -e, \
                     or use -o on a disk with another file system"
                } else if source.kind() == std::io::ErrorKind::PermissionDenied {
                    "check that you have access"
                } else if op.verb() == "create" {
                    "choose another folder with -o"
                } else {
                    ""
                };
                say(error.to_string(), hint, failed)
            }
            _ => say(error.to_string(), "", failed),
        }
    }
}

fn guess(guess: Guess) -> Option<&'static str> {
    Some(match guess {
        Guess::WebPage => {
            "a web page. The download may have needed a login; open the link in a browser"
        }
        Guess::Pdf => "a PDF document",
        Guess::Empty => "an empty file",
        Guess::GitLfs => "a Git LFS pointer. Run git lfs pull",
        Guess::Program => "a program",
        Guess::Text => "a text file",
        _ => return None,
    })
}

fn limit_exceeded(limit: Limit) -> (String, String) {
    let trust = |option| format!("if you trust it, run again with {option} none");
    match limit {
        Limit::TotalBytes { max, .. } => (
            format!("stopped: more than {} of output", text::size(max)),
            trust("--max-size"),
        ),
        Limit::Ratio { max, .. } => (
            format!("stopped: it expands more than {max} times, like an archive bomb"),
            trust("--max-ratio"),
        ),
        Limit::Entries { max } => (
            format!("stopped: more than {} entries", text::number(max)),
            trust("--max-entries"),
        ),
        Limit::Memory { needed, max } => (
            format!(
                "it needs {} of memory, more than the {} allowed",
                text::size(needed),
                text::size(max)
            ),
            // Rounded up, so that the value given is enough.
            format!(
                "run again with --max-memory {}MB",
                needed.div_ceil(1_000_000)
            ),
        ),
        Limit::Metadata { max } => (
            format!("stopped: a header record larger than {}", text::size(max)),
            "use another tool for this one".to_owned(),
        ),
        _ => ("stopped at a safety limit".to_owned(), String::new()),
    }
}

/// The entry a problem is about.
pub struct About<'a> {
    pub index: Option<u64>,
    /// As it is printed, or empty to print no name.
    pub shown: &'a str,
    /// As JSON has it.
    pub path: &'a str,
}

/// A line of JSON that waits for the destination to be settled.
enum Held {
    Line(String),
    Result {
        index: u64,
        path: String,
        status: &'static str,
        output: Option<PathBuf>,
    },
}

/// Most entry errors, and most entry warnings, printed for one archive.
const MOST: u32 = 20;

#[derive(Default)]
struct State {
    printed: u32,
    unprinted: u64,
    warned: u32,
    unwarned: u64,
    /// The hint the errors just printed share, to be printed after the last.
    pending: Option<(&'static str, String)>,
    exit: u8,
    held: Option<Vec<Held>>,
}

/// The problems of one archive, or of the run.
pub struct Log {
    console: Arc<Console>,
    json: bool,
    /// Never leave any out.
    all: bool,
    archive: Option<u64>,
    /// The archive as typed, made safe.
    name: String,
    state: Mutex<State>,
}

impl Log {
    pub fn new(
        console: Arc<Console>,
        json: bool,
        all: bool,
        archive: Option<u64>,
        name: String,
    ) -> Self {
        Self {
            console,
            json,
            all,
            archive,
            name,
            state: Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The exit code that the problems so far call for.
    pub fn exit(&self) -> u8 {
        self.state().exit
    }

    fn label(&self, color: Color, label: &str) -> String {
        self.console.paint(Stream::Err, color, label)
    }

    /// One line of JSON for an `error` or a `warning`.
    pub fn line(&self, kind: &str, problem: &Problem, about: Option<&About<'_>>) -> String {
        Object::new(kind)
            .maybe_number("archive", self.archive)
            .maybe_number("index", about.and_then(|a| a.index))
            .maybe_text("path", about.map(|a| a.path))
            .text("kind", problem.kind)
            .text("message", &problem.message)
            .maybe_text("hint", problem.hint.as_deref())
            .finish()
    }

    /// Notes the exit code without printing anything.
    pub fn note(&self, code: u8) {
        let mut state = self.state();
        state.exit = state.exit.max(code);
    }

    /// Keeps JSON lines back until [`settle`](Self::settle), because the
    /// paths in them depend on where the archive ends up.
    pub fn hold(&self) {
        self.state().held = Some(Vec::new());
    }

    fn json_line(&self, line: Held, destination: Option<&Path>) {
        let line = match line {
            Held::Line(line) => line,
            Held::Result {
                index,
                path,
                status,
                output,
            } => {
                let output = output
                    .zip(destination)
                    .map(|(relative, destination)| destination.join(relative));
                Object::new("result")
                    .maybe_number("archive", self.archive)
                    .number("index", index)
                    .text("path", &path)
                    .text("status", status)
                    .maybe_text("output", output.as_deref().and_then(Path::to_str))
                    .finish()
            }
        };
        self.console.out(&line);
    }

    fn emit(&self, line: Held, destination: Option<&Path>) {
        let mut state = self.state();
        match &mut state.held {
            Some(held) => held.push(line),
            None => {
                drop(state);
                self.json_line(line, destination);
            }
        }
    }

    /// A `result` line. `output` is relative to `destination`, which is `None`
    /// while the lines are being held.
    pub fn result(
        &self,
        index: u64,
        path: String,
        status: &'static str,
        output: Option<PathBuf>,
        destination: Option<&Path>,
    ) {
        let result = Held::Result {
            index,
            path,
            status,
            output,
        };
        self.emit(result, destination);
    }

    /// Writes the lines that were held, now that `destination` is known.
    pub fn settle(&self, destination: Option<&Path>) {
        let held = self.state().held.take();
        for line in held.into_iter().flatten() {
            self.json_line(line, destination);
        }
    }

    pub fn error(&self, problem: &Problem, about: Option<&About<'_>>) {
        // A closed pipe ends a listing without a word.
        if self.console.silenced() {
            return;
        }
        self.note(problem.exit);
        if self.json {
            self.emit(Held::Line(self.line("error", problem, about)), None);
            return;
        }
        let mut state = self.state();
        if about.is_some() {
            if !self.all && state.printed >= MOST {
                state.unprinted += 1;
                return;
            }
            state.printed += 1;
        }
        let next = problem.hint.clone().map(|hint| (problem.kind, hint));
        if state.pending != next {
            self.print_hint(&mut state);
        }
        state.pending = next;
        let mut line = self.label(Color::Red, "error:");
        if !self.name.is_empty() {
            line.push_str(&format!(" {}:", self.name));
        }
        if let Some(about) = about.filter(|a| !a.shown.is_empty()) {
            line.push_str(&format!(" {}:", about.shown));
        }
        self.console
            .err(&format!("{line} {}", safe(&problem.message)));
    }

    fn print_hint(&self, state: &mut State) {
        if let Some((_, hint)) = state.pending.take() {
            let label = self.label(Color::Cyan, "hint:");
            self.console.err(&format!("  {label} {}", safe(&hint)));
        }
    }

    pub fn warning(&self, kind: &'static str, message: &str) {
        if self.json {
            let problem = Problem {
                kind,
                message: message.to_owned(),
                hint: None,
                exit: exit::OK,
            };
            self.emit(Held::Line(self.line("warning", &problem, None)), None);
            return;
        }
        self.print_hint(&mut self.state());
        let label = self.label(Color::Yellow, "warning:");
        let name = if self.name.is_empty() {
            String::new()
        } else {
            format!(" {}:", self.name)
        };
        self.console
            .err(&format!("{label}{name} {}", safe(message)));
    }

    /// A warning about one entry.
    pub fn entry_warning(&self, kind: &'static str, message: &str, about: &About<'_>) {
        if self.json {
            let problem = Problem {
                kind,
                message: message.to_owned(),
                hint: None,
                exit: exit::OK,
            };
            let line = self.line("warning", &problem, Some(about));
            self.emit(Held::Line(line), None);
            return;
        }
        {
            let mut state = self.state();
            if !self.all && state.warned >= MOST {
                state.unwarned += 1;
                return;
            }
            state.warned += 1;
        }
        self.warning(kind, &format!("{}: {message}", about.shown));
    }

    /// Prints what is owed: the counts of what was left out, and the last hint.
    pub fn close(&self) {
        let mut state = self.state();
        let unwarned = std::mem::take(&mut state.unwarned);
        if unwarned > 0 {
            self.console.err(&format!(
                "and {} more warnings. Use -v or --json to see them all",
                text::number(unwarned)
            ));
        }
        let unprinted = std::mem::take(&mut state.unprinted);
        if unprinted > 0 {
            self.console.err(&format!(
                "and {} more. Use -v or --json to see them all",
                text::number(unprinted)
            ));
        }
        self.print_hint(&mut state);
    }

    /// A warning about what was just listed, which needs no archive name.
    pub fn footnote(&self, kind: &'static str, message: &str) {
        if self.json {
            self.warning(kind, message);
            return;
        }
        let label = self.label(Color::Yellow, "warning:");
        self.console.err(&format!("{label} {}", safe(message)));
    }

    /// Forgets what was counted, for an archive that is being started again.
    pub fn restart(&self) {
        let mut state = self.state();
        let held = state.held.as_ref().map(|_| Vec::new());
        *state = State {
            held,
            ..State::default()
        };
    }
}
