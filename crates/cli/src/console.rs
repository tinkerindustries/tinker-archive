//! The one way out: standard output, standard error, the progress line and
//! questions, so that they never write over each other.

use std::io::{self, BufWriter, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use tinker_archive_core::CancelToken;

use crate::args::ColorWhen;
use crate::term::{self, Stream};

#[derive(Clone, Copy)]
pub enum Color {
    Red,
    Yellow,
    Cyan,
    Blue,
}

struct State {
    out: BufWriter<io::Stdout>,
    /// Columns of the progress line now showing.
    progress: usize,
    asking: bool,
    /// Lines that wait for a question to be answered.
    held: Vec<(Stream, String)>,
    failure: Option<io::Error>,
}

pub struct Console {
    state: Mutex<State>,
    /// Nothing reads standard output any more.
    closed: AtomicBool,
    /// Cancelled when that happens, for commands that only write there.
    cancel_on_close: Option<CancelToken>,
    color_out: bool,
    color_err: bool,
    flush_each_line: bool,
}

/// Whether `stream` gets colour.
pub fn wants_color(when: ColorWhen, stream: Stream) -> bool {
    let wanted = match when {
        ColorWhen::Always => true,
        ColorWhen::Never => false,
        ColorWhen::Auto => {
            term::is_terminal(stream)
                && std::env::var_os("TERM").is_none_or(|t| t != "dumb")
                && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
        }
    };
    wanted && term::enable_color(stream)
}

impl Console {
    pub fn new(color: ColorWhen, cancel_on_close: Option<CancelToken>) -> Self {
        Self {
            state: Mutex::new(State {
                out: BufWriter::with_capacity(64 * 1024, io::stdout()),
                progress: 0,
                asking: false,
                held: Vec::new(),
                failure: None,
            }),
            closed: AtomicBool::new(false),
            cancel_on_close,
            color_out: wants_color(color, Stream::Out),
            color_err: wants_color(color, Stream::Err),
            flush_each_line: term::is_terminal(Stream::Out),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn paint(&self, stream: Stream, color: Color, text: &str) -> String {
        let on = match stream {
            Stream::Out => self.color_out,
            Stream::Err => self.color_err,
        };
        if !on {
            return text.to_owned();
        }
        let code = match color {
            Color::Red => 31,
            Color::Yellow => 33,
            Color::Cyan => 36,
            Color::Blue => 34,
        };
        format!("\x1b[{code}m{text}\x1b[0m")
    }

    fn stdout_result(&self, state: &mut State, result: io::Result<()>) {
        let Err(error) = result else {
            return;
        };
        // Said once: everything after it is dropped.
        if !self.closed.swap(true, Ordering::Relaxed) {
            if error.kind() != io::ErrorKind::BrokenPipe {
                state.failure = Some(error);
            }
            if let Some(cancel) = &self.cancel_on_close {
                cancel.cancel();
            }
        }
    }

    pub fn closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }

    /// Whether standard output was closed on a command that has nothing else
    /// to do, so that it stops without a word.
    pub fn silenced(&self) -> bool {
        self.closed() && self.cancel_on_close.is_some()
    }

    /// For a writer that goes to standard output by another way.
    pub fn stdout_failed(&self, error: &io::Error) {
        let error = io::Error::new(error.kind(), error.to_string());
        let mut state = self.state();
        self.stdout_result(&mut state, Err(error));
    }

    fn write(&self, state: &mut State, stream: Stream, line: &str) {
        erase(state);
        match stream {
            Stream::Out if !self.closed() => {
                let mut result = writeln!(state.out, "{line}");
                if result.is_ok() && self.flush_each_line {
                    result = state.out.flush();
                }
                self.stdout_result(state, result);
            }
            Stream::Out => {}
            Stream::Err => {
                self.flush_state(state);
                let _ = writeln!(io::stderr(), "{line}");
            }
        }
    }

    fn line(&self, stream: Stream, line: &str) {
        let mut state = self.state();
        if state.asking {
            state.held.push((stream, line.to_owned()));
        } else {
            self.write(&mut state, stream, line);
        }
    }

    /// A line on standard output.
    pub fn out(&self, line: &str) {
        self.line(Stream::Out, line);
    }

    /// A line on standard error.
    pub fn err(&self, line: &str) {
        self.line(Stream::Err, line);
    }

    fn flush_state(&self, state: &mut State) {
        if !self.closed() {
            let result = state.out.flush();
            self.stdout_result(state, result);
        }
    }

    /// Flushes, and says what stopped standard output being written, unless
    /// it was only closed early.
    pub fn flush(&self) -> Option<io::Error> {
        let mut state = self.state();
        self.flush_state(&mut state);
        state.failure.take()
    }

    /// Draws the progress line over the one before.
    pub fn progress(&self, line: &str, columns: usize) {
        let mut state = self.state();
        if state.asking {
            return;
        }
        self.flush_state(&mut state);
        let padding = " ".repeat(state.progress.saturating_sub(columns));
        let mut stderr = io::stderr();
        let _ = write!(stderr, "\r{line}{padding}");
        let _ = stderr.flush();
        state.progress = columns;
    }

    pub fn erase(&self) {
        erase(&mut self.state());
    }

    /// Shows a question; other lines wait until [`end_question`](Self::end_question).
    pub fn question(&self, text: &str) {
        let mut state = self.state();
        erase(&mut state);
        self.flush_state(&mut state);
        state.asking = true;
        let mut stderr = io::stderr();
        let _ = write!(stderr, "{text}");
        let _ = stderr.flush();
    }

    /// `newline` if the terminal did not move on by itself.
    pub fn end_question(&self, newline: bool) {
        let mut state = self.state();
        state.asking = false;
        if newline {
            let _ = writeln!(io::stderr());
        }
        for (stream, line) in std::mem::take(&mut state.held) {
            self.write(&mut state, stream, &line);
        }
    }
}

fn erase(state: &mut State) {
    if state.progress > 0 {
        let mut stderr = io::stderr();
        let _ = write!(stderr, "\r{}\r", " ".repeat(state.progress));
        let _ = stderr.flush();
        state.progress = 0;
    }
}
