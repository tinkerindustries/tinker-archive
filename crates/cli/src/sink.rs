//! Extracting and testing: what goes through the engine's sink.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use tinker_archive_core::{
    self as engine, Archive, Destination, EntryEvent, EntryStatus, Error, ErrorKind, Merged,
    Observer, Outcome, Report, Sink, SinkOptions,
};

use crate::args::Folder;
use crate::console::Console;
use crate::report::{About, Log, Problem, exit};
use crate::run::{self, Current, Done, Session, Status};
use crate::seen::{Seen, json_path};
use crate::term;
use crate::text::{self, safe_os};

/// Hears what became of each entry.
struct Events {
    log: Arc<Log>,
    console: Arc<Console>,
    seen: Arc<Seen>,
    provider: Arc<crate::password::Provider>,
    verbose: bool,
    json: bool,
    test: bool,
    /// Where paths are relative to, if that is known before the end.
    destination: Option<PathBuf>,
}

impl Events {
    fn done(&self, event: &EntryEvent<'_>, status: &'static str, output: Option<&Path>) {
        if self.json {
            self.log.result(
                event.index,
                json_path(event.path),
                status,
                output.map(Path::to_owned),
                self.destination.as_deref(),
            );
            return;
        }
        if !self.verbose {
            return;
        }
        let mut name = self.seen.shown(event.index, event.path);
        if self.seen.is_directory(event.index) && !name.ends_with('/') {
            name.push('/');
        }
        let line = match status {
            "renamed" => {
                let output = output.map(|o| safe_os(o.as_os_str())).unwrap_or_default();
                let output = if cfg!(windows) {
                    output.replace('\\', "/")
                } else {
                    output
                };
                format!("{name} -> {output}")
            }
            "skipped" => format!("{name} (skipped, already exists)"),
            _ if self.test => format!("{name}: OK"),
            _ => name,
        };
        self.console.out(&line);
    }
}

impl Observer for Events {
    fn entry(&self, event: &EntryEvent<'_>) {
        match event.status {
            EntryStatus::Failed(error) => {
                let shown = self.seen.shown(event.index, event.path);
                let path = json_path(event.path);
                let about = About {
                    // A folder that no entry named has no index.
                    index: (event.index != u64::MAX).then_some(event.index),
                    shown: &shown,
                    path: &path,
                };
                let problem = run::problem(&self.provider, error, false);
                self.log.error(&problem, Some(&about));
            }
            EntryStatus::Done { output } => {
                let status = if self.test { "ok" } else { "extracted" };
                self.done(event, status, output);
            }
            EntryStatus::Renamed { output } => self.done(event, "renamed", Some(output)),
            EntryStatus::Skipped => self.done(event, "skipped", None),
        }
    }

    fn wants_all(&self) -> bool {
        self.verbose
    }

    fn merged(&self, merged: &Merged<'_>) {
        let shown = self.seen.shown(merged.index, merged.path);
        let path = json_path(merged.path);
        let about = About {
            index: Some(merged.index),
            shown: &shown,
            path: &path,
        };
        let earlier = merged.earlier.map(|earlier| {
            let names: Vec<_> = earlier.iter().map(|name| name.to_string_lossy()).collect();
            names.join("/")
        });
        let earlier = earlier.as_deref().unwrap_or("an entry spelled differently");
        let message = format!("replaced {earlier}: this disk takes the two names for one");
        self.log.entry_warning("merged_names", &message, &about);
    }

    fn restarted(&self) {
        self.log.restart();
    }
}

/// Standard output as the sink's writer, for `-O`.
struct Pipe {
    file: File,
    console: Arc<Console>,
}

impl Write for Pipe {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.file
            .write(bytes)
            .inspect_err(|e| self.console.stdout_failed(e))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file
            .flush()
            .inspect_err(|e| self.console.stdout_failed(e))
    }
}

/// `path` as the user would name it: relative if it is inside the current
/// folder, with the platform's separator, ending in one if it is a folder.
fn place(path: &Path, folder: bool) -> String {
    let mut clean: PathBuf = path
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .collect();
    if let (Ok(absolute), Ok(current)) = (std::path::absolute(&clean), std::env::current_dir())
        && let Ok(relative) = absolute.strip_prefix(current)
    {
        clean = relative.to_owned();
    }
    let mut shown = safe_os(clean.as_os_str());
    if shown.is_empty() {
        shown.push('.');
    }
    if folder && !shown.ends_with(std::path::is_separator) {
        shown.push(std::path::MAIN_SEPARATOR);
    }
    shown
}

fn status(report: &Report, error: Option<&Error>) -> Status {
    match error {
        Some(Error::Cancelled) => Status::Cancelled,
        Some(_) => Status::Failed,
        None if report.failed > 0 => Status::Partial,
        None => Status::Ok,
    }
}

fn counted(outcome: &Outcome) -> Done {
    let report = &outcome.report;
    let fatal = outcome
        .error
        .as_ref()
        .is_some_and(|e| e.kind() != ErrorKind::Cancelled);
    Done {
        status: status(report, outcome.error.as_ref()),
        files: report.files,
        directories: report.directories,
        links: report.symlinks + report.hardlinks,
        bytes: Some(report.bytes),
        skipped: report.skipped,
        renamed: report.renamed,
        metadata_skipped: report.metadata_skipped,
        failed: report.failed + u64::from(fatal),
        ..Done::default()
    }
}

/// Says that nothing matched what was asked for.
fn no_match(log: &Log, done: &mut Done, message: String, hint: Option<&str>) {
    let problem = Problem::new(
        // `no_match` is the command line's own kind.
        ErrorKind::NotFound,
        message,
        hint.map(str::to_owned),
        exit::ENTRIES_FAILED,
    );
    let problem = Problem {
        kind: "no_match",
        ..problem
    };
    log.error(&problem, None);
    done.status = done.status.max(Status::Partial);
}

/// `212 files, 8.1 MB, 0.1 s`
fn totals(current: &Current<'_>, done: &Done) -> String {
    format!(
        "{}, {}, {}",
        text::count(done.files + done.links, "file"),
        text::size(done.bytes.unwrap_or(0)),
        current.elapsed()
    )
}

fn problems(count: u64) -> String {
    text::count(count, "problem")
}

impl Session {
    fn sink_options(&self, current: &Current<'_>, archive: &dyn Archive) -> SinkOptions {
        let mut options = SinkOptions::for_archive(archive);
        options.limits = self.limits();
        // Saying which entries to extract brings back what is otherwise left out.
        options.skip_macos_metadata &= self.options.include.is_empty();
        options.protected.extend(self.protected.iter().cloned());
        options.observer = Some(Arc::new(self.events(current, None, false)));
        options
    }

    fn events(&self, current: &Current<'_>, destination: Option<PathBuf>, test: bool) -> Events {
        Events {
            log: current.log.clone(),
            console: self.console.clone(),
            seen: current.seen.clone(),
            provider: current.provider.clone(),
            verbose: self.options.verbose,
            json: self.options.json,
            test,
            destination,
        }
    }

    pub fn extract(&self, current: &Current<'_>, archive: &mut dyn Archive) -> Done {
        let options = &self.options;
        let destination = (!options.stdout).then(|| {
            let base = options.output.clone().unwrap_or_else(|| ".".into());
            let named = |base: &Path| {
                let archive = archive.path().unwrap_or(Path::new("stdin"));
                engine::folder_name(archive, base)
            };
            match options.folder {
                Folder::Never => Destination::Folder(base),
                Folder::Always => Destination::Named {
                    folder: named(&base),
                    base,
                },
                Folder::Auto => Destination::Auto {
                    folder: named(&base),
                    base,
                },
            }
        });
        let known = match &destination {
            Some(Destination::Folder(folder)) => std::path::absolute(folder).ok(),
            Some(Destination::Named { base, folder }) => {
                std::path::absolute(base.join(folder)).ok()
            }
            _ => None,
        };
        if options.json && matches!(destination, Some(Destination::Auto { .. })) {
            current.log.hold();
        }
        let mut sink = self.sink_options(current, archive);
        sink.overwrite = self.overwrite();
        sink.strip_components = options.strip;
        sink.observer = Some(Arc::new(self.events(current, known, false)));
        let selection = current.seen.selection(&self.matcher);
        let stdin = archive.path().is_none();

        let ticker = self.ticker(current, stdin);
        let outcome = match &destination {
            Some(destination) => {
                engine::extract(archive, destination, &selection, sink, &current.job)
            }
            None => match term::raw_stdout() {
                Ok(file) => {
                    let pipe = Pipe {
                        file,
                        console: self.console.clone(),
                    };
                    let sink = Sink::stream(Box::new(pipe), sink, &current.job);
                    engine::run(archive, &current.job, &selection, sink)
                }
                Err(e) => Outcome {
                    report: Report::default(),
                    error: Some(Error::io(engine::IoOp::Write, "standard output", e)),
                },
            },
        };
        drop(ticker);

        let report = &outcome.report;
        let base = options.output.clone().unwrap_or_else(|| ".".into());
        current.warnings(&place(&base, true));
        current.log.settle(
            report
                .destination
                .as_deref()
                .and_then(|d| std::path::absolute(d).ok())
                .as_deref(),
        );
        if let Some(error) = &outcome.error
            && error.kind() != ErrorKind::Cancelled
        {
            current.log.error(&current.problem(error, true), None);
        }

        let mut done = counted(&outcome);
        done.destination = report.destination.clone();
        done.top_level = report
            .top_level
            .as_ref()
            .map(|top| top.name.to_string_lossy().into_owned());
        if let Some(destination) = &report.destination {
            done.place = match &report.top_level {
                Some(top) => place(&destination.join(&top.name), top.is_directory),
                None => place(destination, true),
            };
        }
        if done.status == Status::Cancelled {
            return done;
        }

        let kept = report.kept();
        let nothing_happened = kept == 0 && done.failed == 0 && report.skipped == 0;
        if options.strip > 0 && report.left_out > 0 && nothing_happened && report.directories == 0 {
            let folders = if options.strip == 1 {
                "folder"
            } else {
                "folders"
            };
            let message = format!(
                "nothing is left after removing {} leading {folders}",
                options.strip
            );
            let hint = Some("use a smaller --strip-components");
            no_match(current.log, &mut done, message, hint);
            return done;
        }
        if options.stdout {
            if nothing_happened && self.matcher.unmatched().is_empty() && !self.console.closed() {
                no_match(current.log, &mut done, "no file is selected".into(), None);
            }
            return done;
        }
        let name = &current.name;
        done.line = if current.seen.nothing_selected() && done.failed == 0 {
            None
        } else if kept == 0 && done.failed > 0 {
            Some(format!("Nothing was extracted from {name}"))
        } else if current.seen.is_empty() && done.failed == 0 {
            Some(format!("Extracted {name} (it is empty)"))
        } else {
            let with = if done.failed > 0 {
                format!(" with {}", problems(done.failed))
            } else {
                String::new()
            };
            let mut extra = Vec::new();
            if report.skipped > 0 {
                extra.push(format!("{} skipped", text::number(report.skipped)));
            }
            if report.renamed > 0 {
                extra.push(format!("{} renamed", text::number(report.renamed)));
            }
            if report.metadata_skipped > 0 {
                extra.push(format!(
                    "{} left out",
                    text::count(report.metadata_skipped, "macOS metadata file")
                ));
            }
            let extra = if extra.is_empty() {
                String::new()
            } else {
                format!("; {}", extra.join(", "))
            };
            Some(format!(
                "Extracted {name} to {}{with} ({}{extra})",
                done.place,
                totals(current, &done)
            ))
        };
        done
    }

    pub fn test(&self, current: &Current<'_>, archive: &mut dyn Archive) -> Done {
        let mut sink = self.sink_options(current, archive);
        sink.observer = Some(Arc::new(self.events(current, None, true)));
        let selection = current.seen.selection(&self.matcher);
        let ticker = self.ticker(current, archive.path().is_none());
        let outcome = engine::test(archive, &selection, sink, &current.job);
        drop(ticker);

        current.warnings("");
        if let Some(error) = &outcome.error
            && error.kind() != ErrorKind::Cancelled
        {
            current.log.error(&current.problem(error, true), None);
        }
        let mut done = counted(&outcome);
        let verifies = archive.verifies_content();
        done.verified = Some(verifies && done.status == Status::Ok);
        if done.status == Status::Cancelled {
            return done;
        }
        if outcome.report.unsafe_entries > 0 {
            current.log.footnote(
                "unsafe_entries",
                &unsafe_warning(outcome.report.unsafe_entries, !self.options.json),
            );
        }
        let name = &current.name;
        done.line = if current.seen.nothing_selected() && done.failed == 0 {
            None
        } else if done.failed > 0 {
            Some(format!(
                "{name}: FAILED, {} ({})",
                problems(done.failed),
                totals(current, &done)
            ))
        } else if verifies {
            Some(format!("{name}: OK ({})", totals(current, &done)))
        } else {
            Some(format!(
                "{name}: readable, but {} has no checksums to verify ({})",
                archive.format().name(),
                totals(current, &done)
            ))
        };
        done
    }
}

/// The warning for entries that extraction would refuse. `advice` says how to
/// find them.
pub fn unsafe_warning(entries: u64, advice: bool) -> String {
    let mut warning = if entries == 1 {
        "1 entry has an unsafe name or link and would not be extracted".to_owned()
    } else {
        format!(
            "{} entries have unsafe names or links and would not be extracted",
            text::number(entries)
        )
    };
    if advice {
        warning.push_str(". Run with -v to see which");
    }
    warning
}
