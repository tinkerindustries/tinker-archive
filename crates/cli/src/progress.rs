//! The progress line.

use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use tinker_archive_core::{JobContext, ProgressSnapshot};

use crate::console::Console;
use crate::term;
use crate::text::{clock, size};

/// Cells a character takes: two for the wide ones of East Asian scripts and
/// emoji.
fn cells(c: char) -> usize {
    match u32::from(c) {
        0x1100..=0x115f
        | 0x2e80..=0xa4cf
        | 0xac00..=0xd7a3
        | 0xf900..=0xfaff
        | 0xfe30..=0xfe6f
        | 0xff00..=0xff60
        | 0xffe0..=0xffe6
        | 0x1f300..=0x1faff
        | 0x20000..=0x3fffd => 2,
        _ => 1,
    }
}

pub fn columns(text: &str) -> usize {
    text.chars().map(cells).sum()
}

/// `name` cut in the middle to fit `width`.
fn shorten(name: &str, width: usize) -> String {
    if columns(name) <= width {
        return name.to_owned();
    }
    if width < 3 {
        return String::new();
    }
    let keep = width.saturating_sub(3);
    let take = |chars: &mut dyn Iterator<Item = char>, budget: usize| {
        let mut used = 0;
        chars
            .take_while(|&c| {
                used += cells(c);
                used <= budget
            })
            .collect::<Vec<_>>()
    };
    let head = take(&mut name.chars(), keep.div_ceil(2));
    let mut tail = take(&mut name.chars().rev(), keep / 2);
    tail.reverse();
    let mut shortened: String = head.into_iter().collect();
    shortened.push_str("...");
    shortened.extend(tail);
    shortened
}

/// The line for one archive. `prefix` is `[2/5] ` or nothing.
pub fn render(
    prefix: &str,
    name: &str,
    now: ProgressSnapshot,
    elapsed: Duration,
    stdin: bool,
    width: Option<usize>,
) -> String {
    let limit = width.unwrap_or(80).saturating_sub(1);
    let ratio = |done: u64, total: u64| (total > 0).then(|| (done as f64 / total as f64).min(1.0));
    // From stdin nobody knows how much is to come.
    let fraction = if stdin {
        None
    } else {
        ratio(now.output_done, now.output_total).or_else(|| ratio(now.input_done, now.input_total))
    };
    let percent = fraction.map(|f| format!("{:>3}%", (f * 100.0) as u64));
    if limit + 1 < 20 {
        let only = percent.unwrap_or_else(|| size(now.output_done));
        return shorten(only.trim(), limit);
    }

    let bar = fraction.map(|f| {
        let filled = (f * 20.0) as usize;
        format!("[{}{}]", "#".repeat(filled), "-".repeat(20 - filled))
    });
    let total = (!stdin && now.output_total > 0).then(|| format!(" of {}", size(now.output_total)));
    let rate = now.output_done as f64 / elapsed.as_secs_f64().max(0.001);
    let speed = format!("{}/s", size(rate as u64));
    let time = if stdin {
        Some(clock(elapsed))
    } else {
        fraction.filter(|&f| f > 0.0).map(|f| {
            let left = elapsed.as_secs_f64() * (1.0 - f) / f;
            let left = Duration::try_from_secs_f64(left).unwrap_or_default();
            format!("{} left", clock(left))
        })
    };

    let line = |dropped: usize, name: &str| {
        let mut amount = size(now.output_done);
        if dropped < 2 {
            amount.extend(total.clone());
        }
        let mut parts = vec![format!("{prefix}{name}")];
        parts.extend(bar.clone().filter(|_| dropped < 4));
        parts.extend(percent.clone());
        parts.push(amount);
        parts.extend((dropped < 3).then(|| speed.clone()));
        parts.extend(time.clone().filter(|_| dropped < 1));
        parts.join("  ")
    };
    for dropped in 0..=4 {
        let full = line(dropped, name);
        if columns(&full) <= limit {
            return full;
        }
    }
    let room = limit.saturating_sub(columns(&line(4, "")));
    if room >= 4 {
        line(4, &shorten(name, room))
    } else {
        let only = percent.unwrap_or_else(|| size(now.output_done));
        shorten(only.trim(), limit)
    }
}

/// Draws the line for as long as it lives.
pub struct Ticker {
    stop: Option<mpsc::Sender<()>>,
    thread: Option<thread::JoinHandle<()>>,
    console: Arc<Console>,
}

impl Ticker {
    pub fn start(
        console: Arc<Console>,
        job: &JobContext,
        prefix: String,
        name: String,
        stdin: bool,
    ) -> Self {
        let (stop, stopped) = mpsc::channel();
        let progress = job.progress().clone();
        let out = console.clone();
        let thread = thread::spawn(move || {
            let start = Instant::now();
            // Short jobs stay clean.
            let mut wait = Duration::from_millis(250);
            while stopped.recv_timeout(wait) == Err(RecvTimeoutError::Timeout) {
                wait = Duration::from_millis(100);
                let line = render(
                    &prefix,
                    &name,
                    progress.snapshot(),
                    start.elapsed(),
                    stdin,
                    term::width(),
                );
                out.progress(&line, columns(&line));
            }
        });
        Self {
            stop: Some(stop),
            thread: Some(thread),
            console,
        }
    }
}

impl Drop for Ticker {
    fn drop(&mut self) {
        self.stop.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.console.erase();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn half_way() -> ProgressSnapshot {
        ProgressSnapshot {
            input_total: 200_000_000,
            input_done: 100_000_000,
            output_total: 356_200_000,
            output_done: 160_100_000,
            ..ProgressSnapshot::default()
        }
    }

    #[test]
    fn row48_parts_are_dropped_in_order_and_the_width_is_kept() {
        let name = "a-long-name-for-an-archive-of-photos.zip";
        let at = |width| {
            let elapsed = Duration::from_millis(390);
            render("", name, half_way(), elapsed, false, Some(width))
        };
        let full = at(200);
        assert_eq!(
            full,
            format!(
                "{name}  [########------------]   44%  160.1 MB of 356.2 MB  410.5 MB/s  0:00 left"
            )
        );
        for width in [200, 120, 110, 100, 90, 80, 60, 40, 30, 20, 19, 8, 1] {
            let line = at(width);
            assert!(columns(&line) < width, "{width}: {line:?}");
        }
        assert!(!at(110).contains("left") && at(110).contains(" of "));
        assert!(!at(100).contains(" of ") && at(100).contains("MB/s"));
        assert!(!at(90).contains("MB/s") && at(90).contains('['));
        assert!(!at(80).contains('[') && at(80).contains(name));
        assert!(at(40).contains("...") && at(40).contains("44%"));
        assert_eq!(at(19), "44%");
    }

    #[test]
    fn row48_from_stdin_there_is_no_bar_and_time_runs_forward() {
        let now = ProgressSnapshot {
            output_done: 160_100_000,
            ..ProgressSnapshot::default()
        };
        let line = render(
            "[2/5] ",
            "logs.tar.gz",
            now,
            Duration::from_secs(3),
            true,
            None,
        );
        assert_eq!(line, "[2/5] logs.tar.gz  160.1 MB  53.4 MB/s  0:03");
    }

    #[test]
    fn wide_characters_count_twice() {
        assert_eq!(columns("a\u{4e2d}"), 3);
        assert_eq!(
            shorten("\u{4e2d}\u{4e2d}\u{4e2d}\u{4e2d}", 7),
            "\u{4e2d}...\u{4e2d}"
        );
    }
}
