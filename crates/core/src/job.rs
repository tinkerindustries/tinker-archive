//! What a job carries with it: threads, memory, cancellation, passwords,
//! warnings and progress.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crate::error::{Error, Limit, Result};
use crate::password::{PasswordProvider, Passwords, Trial};
use crate::pool::Seat;
use crate::util::lock;

/// Settings and shared state for listing, testing or extracting one archive.
///
/// Cloning is cheap and the clones share cancellation, progress, the memory
/// budget, the passwords and the warnings.
#[derive(Clone, Debug)]
pub struct JobContext {
    threads: usize,
    memory: MemoryBudget,
    cancel: CancelToken,
    passwords: Passwords,
    progress: Arc<Progress>,
    warnings: Arc<Mutex<Vec<Warning>>>,
    /// The job's place in a [`JobPool`](crate::JobPool), if it has one.
    seat: Option<Arc<Seat>>,
}

impl Default for JobContext {
    fn default() -> Self {
        Self::new()
    }
}

/// Something worth telling the user that does not make the job fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Warning {
    /// There was other data after the end of the archive; it was ignored.
    TrailingData,
    /// The declared sizes do not fit in the free space. The job carries on.
    LowSpace {
        /// Bytes the archive says it needs.
        needed: u64,
        /// Bytes free.
        free: u64,
    },
}

impl JobContext {
    /// A job that uses every core, the default memory budget and no password.
    pub fn new() -> Self {
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        Self {
            threads,
            memory: MemoryBudget::new(default_memory_budget()),
            cancel: CancelToken::new(),
            passwords: Passwords::default(),
            progress: Arc::new(Progress::default()),
            warnings: Arc::default(),
            seat: None,
        }
    }

    /// A context for another run over the same archive: it keeps the threads,
    /// the memory budget, the password provider and the passwords it has
    /// offered, and has its own cancellation, progress and warnings.
    ///
    /// For extracting after a listing that was cancelled, or running again after
    /// a failure. A job from a [`JobPool`](crate::JobPool) gives up its place
    /// in the copy: admit the copy again.
    pub fn again(&self) -> Self {
        Self {
            threads: self.threads,
            memory: self.memory.unshared(),
            cancel: CancelToken::new(),
            passwords: self.passwords.again(),
            progress: Arc::new(Progress::default()),
            warnings: Arc::default(),
            seat: None,
        }
    }

    pub(crate) fn seated(mut self, threads: usize, memory: MemoryBudget, seat: Arc<Seat>) -> Self {
        self.threads = threads;
        self.memory = memory;
        self.seat = Some(seat);
        self
    }

    pub(crate) fn seat(&self) -> Option<&Arc<Seat>> {
        self.seat.as_ref()
    }

    /// Sets the number of worker threads; 0 keeps the current value.
    pub fn with_threads(mut self, threads: usize) -> Self {
        if threads > 0 {
            self.threads = threads;
        }
        self
    }

    /// Sets the memory budget in bytes.
    pub fn with_memory_budget(mut self, bytes: u64) -> Self {
        self.memory = MemoryBudget::new(bytes);
        self
    }

    /// Uses a cancellation token the caller keeps a clone of.
    pub fn with_cancel(mut self, cancel: CancelToken) -> Self {
        self.cancel = cancel;
        self
    }

    /// Sets who is asked for passwords.
    pub fn with_password_provider(mut self, provider: Arc<dyn PasswordProvider>) -> Self {
        self.passwords = Passwords::new(provider);
        self
    }

    /// How many threads the job may use for decoding. At least 1.
    pub fn threads(&self) -> usize {
        self.threads
    }

    /// The shared memory budget.
    pub fn memory(&self) -> &MemoryBudget {
        &self.memory
    }

    /// The cancellation token.
    pub fn cancel_token(&self) -> &CancelToken {
        &self.cancel
    }

    /// Returns [`Error::Cancelled`] once the job has been cancelled.
    pub fn check_cancelled(&self) -> Result<()> {
        self.cancel.check()
    }

    /// The progress counters.
    pub fn progress(&self) -> &Arc<Progress> {
        &self.progress
    }

    /// Records a warning.
    pub fn warn(&self, warning: Warning) {
        let mut warnings = lock(&self.warnings);
        if !warnings.contains(&warning) {
            warnings.push(warning);
        }
    }

    /// Takes the warnings recorded so far.
    pub fn take_warnings(&self) -> Vec<Warning> {
        std::mem::take(&mut lock(&self.warnings))
    }

    /// Finds the password for `archive`, or for one `entry` in it.
    ///
    /// `try_password` says whether a password opens the data. Passwords the
    /// provider has already offered, whether or not they worked then, are tried
    /// first, without asking anyone; then the provider is asked until one works
    /// or it gives up. Returns what
    /// `try_password` made of the password that worked.
    ///
    /// Fails with [`Error::PasswordRequired`] if there was nothing to try,
    /// [`Error::WrongPassword`] if nothing that was tried worked, and
    /// [`Error::Cancelled`] if the provider asked to cancel. Safe to call from
    /// several workers at once; only one question is asked at a time.
    pub fn unlock<T>(
        &self,
        archive: &std::path::Path,
        entry: Option<&str>,
        try_password: impl FnMut(&crate::Password) -> Result<Trial<T>>,
    ) -> Result<T> {
        self.passwords.unlock(
            &self.cancel,
            self.seat.as_deref(),
            archive,
            entry,
            try_password,
        )
    }
}

/// Stops a job from any thread.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    /// A token that has not been cancelled.
    pub fn new() -> Self {
        Self::default()
    }

    /// Asks the job to stop. It cannot be undone.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// Whether [`cancel`](Self::cancel) has been called.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    /// Returns [`Error::Cancelled`] once cancelled.
    pub fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// Counters a front end polls, for instance ten times a second.
///
/// A total of 0 means it is not known.
#[derive(Debug, Default)]
pub struct Progress {
    /// Size of the archive in bytes.
    pub input_total: AtomicU64,
    /// Bytes of the archive read.
    pub input_done: AtomicU64,
    /// Total output bytes, if the format records it.
    pub output_total: AtomicU64,
    /// Bytes of output produced (or verified, when testing).
    pub output_done: AtomicU64,
    /// Number of entries to do, if known.
    pub entries_total: AtomicU64,
    /// Entries finished, whether they succeeded or not.
    pub entries_done: AtomicU64,
}

impl Progress {
    /// Zeroes the counters for a new listing or extraction of `input_total`
    /// bytes. A backend calls it first thing.
    pub fn start(&self, input_total: u64) {
        for counter in [
            &self.input_done,
            &self.output_total,
            &self.output_done,
            &self.entries_total,
            &self.entries_done,
        ] {
            counter.store(0, Ordering::Relaxed);
        }
        self.input_total.store(input_total, Ordering::Relaxed);
    }

    /// Reads all the counters. They are not read as one atomic step.
    pub fn snapshot(&self) -> ProgressSnapshot {
        let load = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        ProgressSnapshot {
            input_total: load(&self.input_total),
            input_done: load(&self.input_done),
            output_total: load(&self.output_total),
            output_done: load(&self.output_done),
            entries_total: load(&self.entries_total),
            entries_done: load(&self.entries_done),
        }
    }
}

/// The values of [`Progress`] at one moment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(missing_docs)]
pub struct ProgressSnapshot {
    pub input_total: u64,
    pub input_done: u64,
    pub output_total: u64,
    pub output_done: u64,
    pub entries_total: u64,
    pub entries_done: u64,
}

/// How much memory a job may hold in large buffers.
///
/// This is bookkeeping, not an allocator: reserve before allocating anything
/// whose size depends on the archive (a dictionary, a whole-entry buffer), and
/// drop the [`MemoryReservation`] when the memory is freed.
///
/// The jobs of a [`JobPool`](crate::JobPool) share one budget. What a job holds
/// while it waits for a person to answer a question does not count against the
/// others, so that they never wait for that answer. Together they can then hold
/// more than the budget, but each job never does.
#[derive(Clone, Debug)]
pub struct MemoryBudget {
    shared: Arc<BudgetState>,
    /// What one job of a pool holds, of what is used.
    holder: Option<Arc<Mutex<Holding>>>,
}

#[derive(Debug)]
struct BudgetState {
    total: u64,
    used: Mutex<Used>,
    freed: Condvar,
}

/// What is reserved by those not waiting for a person.
#[derive(Debug, Default)]
struct Used {
    bytes: u64,
    /// Of `bytes`, what is held for as long as an archive is open.
    kept: u64,
}

#[derive(Debug, Default)]
struct Holding {
    bytes: u64,
    kept: u64,
    /// Waiting for a person: `bytes` and `kept` are not part of `used`.
    parked: bool,
}

impl MemoryBudget {
    /// A budget of `total` bytes.
    pub fn new(total: u64) -> Self {
        Self {
            shared: Arc::new(BudgetState {
                total,
                used: Mutex::default(),
                freed: Condvar::new(),
            }),
            holder: None,
        }
    }

    /// The size of the budget.
    pub fn total(&self) -> u64 {
        self.shared.total
    }

    /// Bytes this job could reserve now.
    pub fn available(&self) -> u64 {
        let used = lock(&self.shared.used);
        self.room(used.bytes, self.holder.as_ref().map(|h| lock(h)).as_deref())
    }

    fn room(&self, used: u64, holding: Option<&Holding>) -> u64 {
        let total = self.shared.total;
        let free = total.saturating_sub(used);
        // A job is bounded by the budget even when what it holds is not counted.
        match holding {
            Some(holding) => free.min(total.saturating_sub(holding.bytes)),
            None => free,
        }
    }

    /// A handle on the same budget that keeps count of what one job holds.
    pub(crate) fn holder(&self) -> Self {
        Self {
            shared: self.shared.clone(),
            holder: Some(Arc::default()),
        }
    }

    fn unshared(&self) -> Self {
        Self {
            shared: self.shared.clone(),
            holder: None,
        }
    }

    /// The job waits for a person, or has stopped waiting.
    pub(crate) fn park(&self, parked: bool) {
        let Some(holder) = &self.holder else {
            return;
        };
        let mut used = lock(&self.shared.used);
        let mut holding = lock(holder);
        if holding.parked != parked {
            holding.parked = parked;
            if parked {
                used.bytes = used.bytes.saturating_sub(holding.bytes);
                used.kept = used.kept.saturating_sub(holding.kept);
            } else {
                used.bytes = used.bytes.saturating_add(holding.bytes);
                used.kept = used.kept.saturating_add(holding.kept);
            }
        }
        drop((used, holding));
        self.shared.freed.notify_all();
    }

    /// Reserves `bytes` if they are free now.
    pub fn try_reserve(&self, bytes: u64) -> Option<MemoryReservation> {
        self.take(bytes, false, false)
    }

    /// [`try_reserve`](Self::try_reserve) for what stays for as long as an
    /// archive is open, such as its index. It is never waited for.
    pub(crate) fn hold(&self, bytes: u64) -> Option<MemoryReservation> {
        self.take(bytes, true, false)
    }

    /// Reserves `bytes`. `kept` says that they are [held](Self::hold), and
    /// `waiting` that the caller would otherwise wait for them.
    fn take(&self, bytes: u64, kept: bool, waiting: bool) -> Option<MemoryReservation> {
        let mut used = lock(&self.shared.used);
        let mut holding = self.holder.as_ref().map(|h| lock(h));
        // When all that is used is held by open archives, none of it comes back
        // until their jobs go on, and each may be waiting here: let one.
        let stuck = waiting && used.bytes > 0 && used.bytes == used.kept;
        if !stuck && bytes > self.room(used.bytes, holding.as_deref()) {
            return None;
        }
        let kept_bytes = if kept { bytes } else { 0 };
        let parked = holding.as_ref().is_some_and(|holding| holding.parked);
        if let Some(holding) = &mut holding {
            holding.bytes += bytes;
            holding.kept += kept_bytes;
        }
        if !parked {
            used.bytes += bytes;
            used.kept += kept_bytes;
        }
        Some(MemoryReservation {
            budget: self.clone(),
            bytes,
            kept,
        })
    }

    /// Reserves `bytes`, waiting until others release enough.
    ///
    /// Fails at once if `bytes` is more than the whole budget. Do not call it
    /// while holding another reservation, or two workers can wait on each other.
    pub fn reserve(&self, bytes: u64, cancel: &CancelToken) -> Result<MemoryReservation> {
        if bytes > self.shared.total {
            return Err(Error::LimitExceeded(Limit::Memory {
                needed: bytes,
                max: self.shared.total,
            }));
        }
        loop {
            cancel.check()?;
            if let Some(reservation) = self.take(bytes, false, true) {
                return Ok(reservation);
            }
            let used = lock(&self.shared.used);
            // The timeout is only there to notice cancellation.
            drop(
                self.shared
                    .freed
                    .wait_timeout(used, Duration::from_millis(50))
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
            );
        }
    }
}

/// Memory taken from a [`MemoryBudget`], returned on drop.
#[derive(Debug)]
pub struct MemoryReservation {
    budget: MemoryBudget,
    bytes: u64,
    kept: bool,
}

impl MemoryReservation {
    /// How much is reserved.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

impl Drop for MemoryReservation {
    fn drop(&mut self) {
        let mut used = lock(&self.budget.shared.used);
        let kept = if self.kept { self.bytes } else { 0 };
        let parked = self.budget.holder.as_ref().is_some_and(|holder| {
            let mut holding = lock(holder);
            holding.bytes = holding.bytes.saturating_sub(self.bytes);
            holding.kept = holding.kept.saturating_sub(kept);
            holding.parked
        });
        if !parked {
            used.bytes = used.bytes.saturating_sub(self.bytes);
            used.kept = used.kept.saturating_sub(kept);
        }
        drop(used);
        self.budget.shared.freed.notify_all();
    }
}

/// A quarter of the machine's memory, but at least 512 MB and at most 4 GB.
pub fn default_memory_budget() -> u64 {
    let quarter = physical_memory().map_or(1_000_000_000, |total| total / 4);
    quarter.clamp(512_000_000, 4_000_000_000)
}

#[cfg(windows)]
fn physical_memory() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: the pointer is to a live structure whose length field is set, as
    // the function requires. There is no safe way to ask in the standard library.
    #[allow(unsafe_code)]
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    (ok != 0).then_some(status.ullTotalPhys)
}

#[cfg(unix)]
fn physical_memory() -> Option<u64> {
    // SAFETY: sysconf reads a system value and takes no pointers. There is no
    // safe way to ask in the standard library.
    #[allow(unsafe_code)]
    let (pages, page_size) = unsafe {
        (
            libc::sysconf(libc::_SC_PHYS_PAGES),
            libc::sysconf(libc::_SC_PAGESIZE),
        )
    };
    let pages = u64::try_from(pages).ok()?;
    pages.checked_mul(u64::try_from(page_size).ok()?)
}

#[cfg(not(any(windows, unix)))]
fn physical_memory() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_is_returned_on_drop() {
        let budget = MemoryBudget::new(100);
        let first = budget.try_reserve(60).unwrap();
        assert!(budget.try_reserve(60).is_none());
        drop(first);
        assert!(budget.try_reserve(60).is_some());
        let error = budget.reserve(101, &CancelToken::new()).unwrap_err();
        assert_eq!(error.kind(), crate::ErrorKind::LimitExceeded);
    }

    #[test]
    fn jobs_that_hold_open_archives_do_not_wait_on_each_other_for_ever() {
        let budget = MemoryBudget::new(100);
        let (first, second) = (budget.holder(), budget.holder());
        let held = (first.hold(40).unwrap(), second.hold(40).unwrap());
        // Neither fits beside the two that are held.
        let cancel = CancelToken::new();
        let running = first.reserve(50, &cancel).unwrap();
        // Now something will be given back, so the other waits for it.
        let (send, done) = std::sync::mpsc::channel();
        let waiter = {
            let (second, cancel) = (second.clone(), cancel.clone());
            std::thread::spawn(move || send.send(second.reserve(50, &cancel).map(drop).is_ok()))
        };
        assert!(done.recv_timeout(Duration::from_millis(200)).is_err());
        drop(running);
        assert_eq!(done.recv_timeout(Duration::from_secs(10)), Ok(true));
        waiter.join().unwrap().unwrap();
        drop(held);
        assert_eq!(budget.available(), 100);
    }

    #[test]
    fn default_budget_is_bounded() {
        assert!(physical_memory().is_some_and(|total| total > 100_000_000));
        assert!((512_000_000..=4_000_000_000).contains(&default_memory_budget()));
    }
}
