//! How far a job is, and how long it has left (docs/design/gui.md, section 5).

use std::time::{Duration, Instant};

use tinker_archive_core::ProgressSnapshot;

/// Nothing is estimated before this.
const SETTLE: Duration = Duration::from_secs(3);
/// Between the two estimates that have to agree.
const APART: Duration = Duration::from_secs(1);

/// Follows one job's counters.
pub struct Progress {
    started: Instant,
    /// The part done, which never goes back unless the engine starts over.
    done: f64,
    entries: u64,
    earlier: Option<(Instant, f64)>,
    agreed: bool,
}

/// What the mat shows of a job.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    pub fraction: Option<f32>,
    pub entries_done: u64,
    pub entries_total: u64,
    /// Seconds left, rounded.
    pub left: Option<u64>,
}

impl Progress {
    pub fn new(now: Instant) -> Self {
        Self {
            started: now,
            done: 0.0,
            entries: 0,
            earlier: None,
            agreed: false,
        }
    }

    /// The job stood still for a question: what was timed says nothing now.
    pub fn resume(&mut self, now: Instant) {
        self.started = now;
        self.earlier = None;
        self.agreed = false;
    }

    pub fn update(&mut self, now: Instant, counters: ProgressSnapshot) -> Shown {
        // Bytes written where the total is known, else bytes of the archive read.
        let fraction = if counters.output_total > 0 {
            Some(counters.output_done as f64 / counters.output_total as f64)
        } else if counters.input_total > 0 {
            Some(counters.input_done as f64 / counters.input_total as f64)
        } else {
            None
        };
        if counters.entries_done < self.entries {
            self.done = 0.0;
            self.resume(now);
        }
        self.entries = counters.entries_done;
        let fraction = fraction.map(|f| {
            self.done = self.done.max(f.clamp(0.0, 1.0));
            self.done
        });
        Shown {
            fraction: fraction.map(|f| f as f32),
            entries_done: counters.entries_done,
            entries_total: counters.entries_total,
            left: fraction.and_then(|done| self.left(now, done)),
        }
    }

    fn left(&mut self, now: Instant, done: f64) -> Option<u64> {
        let elapsed = now.saturating_duration_since(self.started);
        if elapsed < SETTLE || done <= 0.0 {
            return None;
        }
        let left = elapsed.as_secs_f64() * (1.0 - done) / done;
        match self.earlier {
            Some((when, earlier)) if now.saturating_duration_since(when) >= APART => {
                // Both say when the job ends; allow for the time between them.
                let expected =
                    (earlier - now.saturating_duration_since(when).as_secs_f64()).max(0.0);
                self.agreed |= (left - expected).abs() <= 0.3 * left.max(expected).max(3.0);
                self.earlier = Some((now, left));
            }
            None => self.earlier = Some((now, left)),
            Some(_) => {}
        }
        self.agreed.then(|| rounded(left))
    }
}

/// The nearest 5 seconds under a minute, the nearest minute above.
fn rounded(seconds: f64) -> u64 {
    if seconds < 57.5 {
        ((seconds / 5.0).round() as u64 * 5).max(5)
    } else {
        ((seconds / 60.0).round() as u64).max(1) * 60
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(done: u64) -> ProgressSnapshot {
        ProgressSnapshot {
            output_total: 1000,
            output_done: done,
            entries_total: 10,
            entries_done: done / 100,
            ..ProgressSnapshot::default()
        }
    }

    #[test]
    fn time_left_waits_for_two_estimates_that_agree() {
        let start = Instant::now();
        let second = Duration::from_secs(1);
        let mut progress = Progress::new(start);
        assert_eq!(progress.update(start + second, at(50)).left, None);
        // A tenth in 3 seconds: 27 left.
        assert_eq!(progress.update(start + 3 * second, at(100)).left, None);
        // Twice that after 6 seconds: 24 left, as the first estimate had it.
        assert_eq!(progress.update(start + 6 * second, at(200)).left, Some(25));
    }

    #[test]
    fn progress_does_not_go_back() {
        let start = Instant::now();
        let mut progress = Progress::new(start);
        progress.update(start, at(500));
        let mut lower = at(400);
        lower.entries_done = 5;
        assert_eq!(progress.update(start, lower).fraction, Some(0.5));
        // Unless the engine started the archive again.
        assert_eq!(progress.update(start, at(100)).fraction, Some(0.1));
    }

    #[test]
    fn rounding() {
        assert_eq!(rounded(1.0), 5);
        assert_eq!(rounded(22.0), 20);
        assert_eq!(rounded(56.0), 55);
        assert_eq!(rounded(58.0), 60);
        assert_eq!(rounded(150.0), 180);
    }
}
