//! Questions on the terminal.

use std::io;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use tinker_archive_core::{CancelToken, Conflict, ConflictResolver, Resolution};
use zeroize::Zeroizing;

use crate::console::Console;
use crate::term;
use crate::text::{local_time, safe_os, size};

/// Whoever answers questions.
pub trait Ask: Send + Sync {
    /// Shows `question` and reads one line, without echo if it is a `secret`.
    /// `None` if input ended or the job was cancelled.
    fn ask(&self, question: &str, secret: bool) -> Option<Zeroizing<String>>;
}

/// The person at the terminal.
pub struct Terminal {
    pub console: Arc<Console>,
    pub cancel: CancelToken,
    /// One question at a time.
    pub busy: Mutex<()>,
}

impl Ask for Terminal {
    fn ask(&self, question: &str, secret: bool) -> Option<Zeroizing<String>> {
        let _busy = self.busy.lock().unwrap_or_else(|p| p.into_inner());
        if self.cancel.is_cancelled() {
            return None;
        }
        if secret {
            term::hide_echo();
        }
        self.console.question(question);
        // Read on another thread, so that Ctrl+C is not left waiting for a
        // line.
        let (answer, answered) = mpsc::channel();
        thread::spawn(move || {
            let mut line = Zeroizing::new(String::new());
            let read = io::stdin().read_line(&mut line);
            let _ = answer.send(matches!(read, Ok(n) if n > 0).then_some(line));
        });
        let line = loop {
            match answered.recv_timeout(Duration::from_millis(50)) {
                Ok(line) => break line,
                Err(RecvTimeoutError::Timeout) if !self.cancel.is_cancelled() => {}
                Err(_) => break None,
            }
        };
        term::restore_echo();
        self.console
            .end_question(line.is_none() || secret && term::ENTER_IS_SILENT);
        line.filter(|_| !self.cancel.is_cancelled())
            .map(|mut line| {
                let length = line.trim_end_matches(['\r', '\n']).len();
                line.truncate(length);
                line
            })
    }
}

const CHOICES: &str = "Replace it? [y]es, [n]o, [a]ll, [s]kip all, [r]ename all, [q]uit: ";

/// Asks what to do about a file that exists, and remembers an answer for all.
pub struct Resolver {
    pub ask: Arc<dyn Ask>,
    pub for_all: Mutex<Option<Resolution>>,
}

impl ConflictResolver for Resolver {
    fn resolve(&self, conflict: &Conflict<'_>) -> Resolution {
        let mut for_all = self.for_all.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(answer) = *for_all {
            return answer;
        }
        let shown = conflict
            .path
            .strip_prefix(".")
            .unwrap_or(conflict.path)
            .components()
            .collect::<std::path::PathBuf>();
        let when = |time: Option<std::time::SystemTime>| {
            time.and_then(|t| local_time(t, false))
                .unwrap_or_else(|| "?".to_owned())
        };
        let mut question = format!(
            "{} already exists.\n  on disk:     {}  {}\n  in archive:  {}  {}\n{CHOICES}",
            safe_os(shown.as_os_str()),
            size(conflict.existing_size),
            when(conflict.existing_modified),
            conflict.entry_size.map_or_else(|| "?".to_owned(), size),
            when(conflict.entry_modified),
        );
        loop {
            // The end of input counts as quitting.
            let Some(answer) = self.ask.ask(&question, false) else {
                return Resolution::Cancel;
            };
            let (now, later) = match answer.to_ascii_lowercase().as_str() {
                "y" => (Resolution::Replace, None),
                "n" => (Resolution::Skip, None),
                "a" => (Resolution::Replace, Some(Resolution::Replace)),
                "s" => (Resolution::Skip, Some(Resolution::Skip)),
                "r" => (Resolution::Rename, Some(Resolution::Rename)),
                "q" => (Resolution::Cancel, None),
                _ => {
                    CHOICES.clone_into(&mut question);
                    continue;
                }
            };
            *for_all = later;
            return now;
        }
    }
}

#[cfg(test)]
pub mod tests {
    use std::collections::VecDeque;
    use std::path::Path;

    use super::*;

    /// Answers from a list, and keeps what it was asked.
    #[derive(Default)]
    pub struct Script {
        answers: Mutex<VecDeque<Option<String>>>,
        pub asked: Mutex<Vec<(String, bool)>>,
    }

    impl Script {
        pub fn new(answers: &[Option<&str>]) -> Arc<Self> {
            Arc::new(Self {
                answers: Mutex::new(answers.iter().map(|a| a.map(str::to_owned)).collect()),
                asked: Mutex::default(),
            })
        }

        pub fn questions(&self) -> Vec<String> {
            self.asked
                .lock()
                .unwrap()
                .iter()
                .map(|(question, _)| question.clone())
                .collect()
        }
    }

    impl Ask for Script {
        fn ask(&self, question: &str, secret: bool) -> Option<Zeroizing<String>> {
            self.asked
                .lock()
                .unwrap()
                .push((question.to_owned(), secret));
            let answer = self.answers.lock().unwrap().pop_front();
            answer.expect("no more answers").map(Zeroizing::new)
        }
    }

    fn resolve(answers: &[Option<&str>], times: usize) -> (Vec<Resolution>, Vec<String>) {
        let script = Script::new(answers);
        let resolver = Resolver {
            ask: script.clone(),
            for_all: Mutex::default(),
        };
        let conflict = Conflict {
            path: Path::new("photos/img_001.jpg"),
            existing_size: 4_100_000,
            existing_modified: None,
            entry_path: "photos/img_001.jpg",
            entry_size: Some(4_200_000),
            entry_modified: None,
        };
        let answers = (0..times).map(|_| resolver.resolve(&conflict)).collect();
        (answers, script.questions())
    }

    #[test]
    fn row29_each_answer_does_what_it_says() {
        for (typed, once) in [("y", Resolution::Replace), ("N", Resolution::Skip)] {
            let (answers, asked) = resolve(&[Some(typed), Some(typed)], 2);
            assert_eq!(answers, [once, once]);
            assert_eq!(asked.len(), 2, "{typed} decides one file");
        }
        for (typed, always) in [
            ("a", Resolution::Replace),
            ("S", Resolution::Skip),
            ("r", Resolution::Rename),
        ] {
            let (answers, asked) = resolve(&[Some(typed)], 3);
            assert_eq!(answers, [always; 3]);
            assert_eq!(asked.len(), 1, "{typed} is asked once");
        }
        assert_eq!(resolve(&[Some("q")], 1).0, [Resolution::Cancel]);
        assert_eq!(resolve(&[None], 1).0, [Resolution::Cancel]);
    }

    #[test]
    fn row29_anything_else_asks_again() {
        let (answers, asked) = resolve(&[Some(""), Some("yes"), Some("y")], 1);
        assert_eq!(answers, [Resolution::Replace]);
        let separator = std::path::MAIN_SEPARATOR;
        assert_eq!(
            asked[0],
            format!(
                "photos{separator}img_001.jpg already exists.\n  on disk:     4.1 MB  ?\n  \
                 in archive:  4.2 MB  ?\n{CHOICES}"
            )
        );
        assert_eq!(asked[1..], [CHOICES, CHOICES]);
    }
}
