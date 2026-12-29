//! Several jobs in one process, sharing threads and memory.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::error::Result;
use crate::job::{JobContext, MemoryBudget};
use crate::util::lock;

/// How long a place given up for a question has to stay free before another job
/// takes it. A question answered at once, as after "yes to all", lets no one in.
const SETTLE: Duration = Duration::from_millis(50);

/// Runs a limited number of jobs at once, sharing one thread and memory budget.
///
/// A job that waits for a person (a password, or what to do about a file) gives
/// up its place until it is answered, so that it holds up no other job, and
/// what it holds in memory meanwhile does not count against the others. An
/// answered job carries on at once, even if that puts one more than the limit
/// to work for a while.
#[derive(Clone, Debug)]
pub struct JobPool(Arc<PoolState>);

#[derive(Debug)]
struct PoolState {
    max_jobs: usize,
    threads: usize,
    memory: MemoryBudget,
    running: Mutex<Running>,
    changed: Condvar,
}

#[derive(Debug, Default)]
struct Running {
    /// Jobs with a place and no open question.
    jobs: usize,
    /// Jobs with a place given up to a question.
    asking: usize,
    /// When a question last opened or closed.
    changed_at: Option<Instant>,
}

impl PoolState {
    fn has_room(&self, running: &Running) -> bool {
        running.jobs < self.max_jobs
            && (running.asking == 0 || running.changed_at.is_none_or(|at| at.elapsed() >= SETTLE))
    }
}

impl JobPool {
    /// A pool that runs `max_jobs` at once (at least 1), with `threads` threads
    /// and `memory` bytes between them.
    pub fn new(max_jobs: usize, threads: usize, memory: u64) -> Self {
        Self(Arc::new(PoolState {
            max_jobs: max_jobs.max(1),
            threads: threads.max(1),
            memory: MemoryBudget::new(memory),
            running: Mutex::default(),
            changed: Condvar::new(),
        }))
    }

    /// Waits for a place, then returns `job` set to use the pool's share, and
    /// the place, which is free again when it is dropped.
    ///
    /// A job that is alone gets all the threads; one that joins others gets its
    /// share, `threads / max_jobs`. Fails with
    /// [`Error::Cancelled`](crate::Error::Cancelled) if `job` is cancelled while
    /// it waits.
    pub fn admit(&self, job: JobContext) -> Result<(JobContext, Place)> {
        let state = &self.0;
        let mut running = lock(&state.running);
        while !state.has_room(&running) {
            job.check_cancelled()?;
            // The timeout is there to notice cancellation, and the passing of
            // time.
            running = state
                .changed
                .wait_timeout(running, SETTLE)
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
        job.check_cancelled()?;
        let threads = if running.jobs == 0 {
            state.threads
        } else {
            (state.threads / state.max_jobs).max(1)
        };
        running.jobs += 1;
        drop(running);
        let memory = state.memory.holder();
        let seat = Arc::new(Seat {
            pool: self.0.clone(),
            memory: memory.clone(),
            state: Mutex::default(),
        });
        let place = Place(seat.clone());
        Ok((job.seated(threads, memory, seat), place))
    }

    /// Whether [`admit`](Self::admit) would have to wait, so that a front end
    /// can say that a job is waiting to start.
    pub fn is_full(&self) -> bool {
        !self.0.has_room(&lock(&self.0.running))
    }
}

/// A job's place in a [`JobPool`].
#[derive(Debug)]
#[must_use = "the place is free again as soon as this is dropped"]
pub struct Place(Arc<Seat>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.release();
    }
}

/// What the job itself holds of its place.
#[derive(Debug)]
pub(crate) struct Seat {
    pool: Arc<PoolState>,
    memory: MemoryBudget,
    state: Mutex<SeatState>,
}

#[derive(Debug, Default)]
struct SeatState {
    /// Questions open.
    questions: u32,
    released: bool,
}

impl Seat {
    /// Steps aside for as long as the returned value lives.
    pub(crate) fn asking(&self) -> Asking<'_> {
        let mut state = lock(&self.state);
        state.questions += 1;
        if state.questions == 1 && !state.released {
            self.change(|running| {
                running.jobs = running.jobs.saturating_sub(1);
                running.asking += 1;
                running.changed_at = Some(Instant::now());
            });
            self.memory.park(true);
        }
        Asking(self)
    }

    fn release(&self) {
        let mut state = lock(&self.state);
        if !std::mem::replace(&mut state.released, true) {
            let asking = state.questions > 0;
            self.change(|running| {
                let count = if asking {
                    &mut running.asking
                } else {
                    &mut running.jobs
                };
                *count = count.saturating_sub(1);
            });
        }
    }

    fn change(&self, change: impl FnOnce(&mut Running)) {
        change(&mut lock(&self.pool.running));
        self.pool.changed.notify_all();
    }
}

/// A question is open.
pub(crate) struct Asking<'a>(&'a Seat);

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        let mut state = lock(&self.0.state);
        state.questions -= 1;
        if state.questions == 0 && !state.released {
            self.0.change(|running| {
                running.jobs += 1;
                running.asking = running.asking.saturating_sub(1);
                running.changed_at = Some(Instant::now());
            });
            self.0.memory.park(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CancelToken, ErrorKind};

    fn admit(pool: &JobPool) -> (JobContext, Place) {
        pool.admit(JobContext::new()).unwrap()
    }

    #[test]
    fn a_job_alone_gets_every_thread_and_others_get_their_share() {
        let pool = JobPool::new(2, 8, 100);
        let (first, first_place) = admit(&pool);
        let (second, _second_place) = admit(&pool);
        assert_eq!((first.threads(), second.threads()), (8, 4));
        assert!(pool.is_full());
        drop(first_place);
        assert!(!pool.is_full());
    }

    #[test]
    fn waiting_for_a_place_can_be_cancelled() {
        let pool = JobPool::new(1, 1, 100);
        let _held = admit(&pool);
        let cancel = CancelToken::new();
        let job = JobContext::new().with_cancel(cancel.clone());
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| pool.admit(job).map(|_| ()));
            cancel.cancel();
            let error = waiting.join().unwrap().unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Cancelled);
        });
    }

    #[test]
    fn a_job_with_a_question_open_frees_its_place_and_its_memory() {
        let pool = JobPool::new(1, 1, 100);
        let (first, first_place) = admit(&pool);
        let held = first.memory().try_reserve(80).unwrap();
        let asking = first.seat().unwrap().asking();

        let (second, _second_place) = admit(&pool);
        assert!(second.memory().try_reserve(100).is_some());
        // The one asking is still bounded by the budget.
        assert!(first.memory().try_reserve(30).is_none());
        assert_eq!(first.memory().available(), 20);
        let more = first.memory().try_reserve(20).unwrap();

        drop(asking);
        // Over for a while, and nothing to spare.
        assert_eq!(second.memory().available(), 0);
        assert!(pool.is_full());
        drop((held, more));
        assert_eq!(second.memory().available(), 100);
        drop(first_place);
    }

    #[test]
    fn a_place_given_up_during_a_question_is_counted_once() {
        let pool = JobPool::new(1, 1, 100);
        let (job, place) = admit(&pool);
        let asking = job.seat().unwrap().asking();
        drop(place);
        drop(asking);
        assert!(!pool.is_full());
        let running = lock(&pool.0.running);
        assert_eq!((running.jobs, running.asking), (0, 0));
    }

    #[test]
    fn questions_answered_at_once_let_no_one_in() {
        let pool = JobPool::new(1, 1, 100);
        let (job, place) = admit(&pool);
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| admit(&pool));
            let started = Instant::now();
            while started.elapsed() < SETTLE * 6 {
                drop(job.seat().unwrap().asking());
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(!waiting.is_finished());
            drop(place);
            drop(waiting.join().unwrap());
        });
    }
}
