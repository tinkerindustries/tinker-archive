//! What a job carries with it: threads, memory, cancellation, passwords, progress.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crate::error::{Error, Limit, Result};
use crate::util::lock;

/// Default [`MemoryBudget`], in bytes.
pub const DEFAULT_MEMORY_BUDGET: u64 = 1 << 30;

/// Settings and shared state for one listing, test or extraction.
///
/// Cloning is cheap and the clones share cancellation, progress, the memory
/// budget and the password cache.
#[derive(Clone, Debug)]
pub struct JobContext {
    threads: usize,
    memory: MemoryBudget,
    cancel: CancelToken,
    passwords: Passwords,
    progress: Arc<Progress>,
}

impl Default for JobContext {
    fn default() -> Self {
        Self::new()
    }
}

impl JobContext {
    /// A job that uses every core, the default memory budget and no password.
    pub fn new() -> Self {
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        Self {
            threads,
            memory: MemoryBudget::new(DEFAULT_MEMORY_BUDGET),
            cancel: CancelToken::new(),
            passwords: Passwords::default(),
            progress: Arc::new(Progress::default()),
        }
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

    /// Asks for the password of `archive`, or of one `entry` in it.
    ///
    /// Call with `rejected: None` first. If the password does not work, call
    /// again with it as `rejected` to get another. Returns
    /// [`Error::PasswordRequired`] if there is none to give, and
    /// [`Error::WrongPassword`] once the caller has rejected the last one.
    ///
    /// Safe to call from several workers at once: the provider is asked by one
    /// at a time, and the others get the answer it gave.
    pub fn password(
        &self,
        archive: &Path,
        entry: Option<&str>,
        rejected: Option<&Password>,
    ) -> Result<Password> {
        self.passwords.get(archive, entry, rejected)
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
/// A total of 0 means it is not known. `input_done / input_total` is always
/// meaningful when `input_total` is set, so prefer it for a progress bar.
#[derive(Debug, Default)]
pub struct Progress {
    /// Size of the archive in bytes.
    pub input_total: AtomicU64,
    /// Bytes of the archive consumed.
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

/// A password. Its `Debug` output does not show it, and it has no `Display`.
#[derive(Clone, PartialEq, Eq)]
pub struct Password(String);

impl Password {
    /// Wraps a password.
    pub fn new(password: impl Into<String>) -> Self {
        Self(password.into())
    }

    /// The password itself. Never log it or put it in an error message.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Password(***)")
    }
}

/// What a [`PasswordProvider`] is asked for.
#[derive(Debug)]
pub struct PasswordRequest<'a> {
    /// The archive being read.
    pub archive: &'a Path,
    /// The encrypted entry, or `None` for the archive's headers.
    pub entry: Option<&'a str>,
    /// 0 the first time; higher means the previous answer was wrong.
    pub attempt: u32,
}

/// Supplies passwords: a prompt in a front end, or a fixed value.
pub trait PasswordProvider: Send + Sync {
    /// Returns a password, or `None` to give up.
    fn password(&self, request: &PasswordRequest<'_>) -> Option<Password>;
}

/// A provider that offers one password, once.
impl PasswordProvider for Password {
    fn password(&self, request: &PasswordRequest<'_>) -> Option<Password> {
        (request.attempt == 0).then(|| self.clone())
    }
}

#[derive(Clone, Default)]
struct Passwords {
    provider: Option<Arc<dyn PasswordProvider>>,
    state: Arc<Mutex<PasswordState>>,
}

#[derive(Default)]
struct PasswordState {
    current: Option<Password>,
    attempts: u32,
}

impl std::fmt::Debug for Passwords {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Passwords")
            .field("has_provider", &self.provider.is_some())
            .finish()
    }
}

impl Passwords {
    fn new(provider: Arc<dyn PasswordProvider>) -> Self {
        Self {
            provider: Some(provider),
            state: Arc::default(),
        }
    }

    fn get(
        &self,
        archive: &Path,
        entry: Option<&str>,
        rejected: Option<&Password>,
    ) -> Result<Password> {
        // Held while asking, so that only one prompt is open at a time.
        let mut state = lock(&self.state);
        if let Some(current) = &state.current
            && rejected != Some(current)
        {
            return Ok(current.clone());
        }
        let none_left = if rejected.is_some() {
            Error::WrongPassword
        } else {
            Error::PasswordRequired
        };
        let Some(provider) = &self.provider else {
            return Err(none_left);
        };
        let request = PasswordRequest {
            archive,
            entry,
            attempt: state.attempts,
        };
        match provider.password(&request) {
            Some(password) => {
                state.attempts += 1;
                state.current = Some(password.clone());
                Ok(password)
            }
            None => Err(none_left),
        }
    }
}

/// How much memory a job may hold in large buffers.
///
/// This is bookkeeping, not an allocator: reserve before allocating anything
/// whose size depends on the archive (a dictionary, a whole-entry buffer), and
/// drop the [`MemoryReservation`] when the memory is freed.
#[derive(Clone, Debug)]
pub struct MemoryBudget(Arc<BudgetState>);

#[derive(Debug)]
struct BudgetState {
    total: u64,
    used: Mutex<u64>,
    freed: Condvar,
}

impl MemoryBudget {
    /// A budget of `total` bytes.
    pub fn new(total: u64) -> Self {
        Self(Arc::new(BudgetState {
            total,
            used: Mutex::new(0),
            freed: Condvar::new(),
        }))
    }

    /// The size of the budget.
    pub fn total(&self) -> u64 {
        self.0.total
    }

    /// Bytes not reserved by anyone.
    pub fn available(&self) -> u64 {
        self.0.total.saturating_sub(*lock(&self.0.used))
    }

    /// Reserves `bytes` if they are free now.
    pub fn try_reserve(&self, bytes: u64) -> Option<MemoryReservation> {
        let mut used = lock(&self.0.used);
        if bytes > self.0.total.saturating_sub(*used) {
            return None;
        }
        *used += bytes;
        Some(MemoryReservation {
            budget: self.clone(),
            bytes,
        })
    }

    /// Reserves `bytes`, waiting until others release enough.
    ///
    /// Fails at once if `bytes` is more than the whole budget. Do not call it
    /// while holding another reservation, or two workers can wait on each other.
    pub fn reserve(&self, bytes: u64, cancel: &CancelToken) -> Result<MemoryReservation> {
        if bytes > self.0.total {
            return Err(Error::LimitExceeded(Limit::Memory));
        }
        loop {
            cancel.check()?;
            if let Some(reservation) = self.try_reserve(bytes) {
                return Ok(reservation);
            }
            let used = lock(&self.0.used);
            if bytes > self.0.total.saturating_sub(*used) {
                // The timeout is only there to notice cancellation.
                drop(
                    self.0
                        .freed
                        .wait_timeout(used, Duration::from_millis(50))
                        .unwrap_or_else(|poisoned| poisoned.into_inner()),
                );
            }
        }
    }
}

/// Memory taken from a [`MemoryBudget`], returned on drop.
#[derive(Debug)]
pub struct MemoryReservation {
    budget: MemoryBudget,
    bytes: u64,
}

impl MemoryReservation {
    /// How much is reserved.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

impl Drop for MemoryReservation {
    fn drop(&mut self) {
        let mut used = lock(&self.budget.0.used);
        *used = used.saturating_sub(self.bytes);
        drop(used);
        self.budget.0.freed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU32;

    use super::*;

    #[test]
    fn budget_is_returned_on_drop() {
        let budget = MemoryBudget::new(100);
        let first = budget.try_reserve(60).unwrap();
        assert!(budget.try_reserve(60).is_none());
        drop(first);
        assert!(budget.try_reserve(60).is_some());
        assert_eq!(
            budget.reserve(101, &CancelToken::new()).unwrap_err().kind(),
            crate::ErrorKind::LimitExceeded
        );
    }

    #[test]
    fn password_is_asked_once_and_again_only_when_rejected() {
        struct Counting(AtomicU32);
        impl PasswordProvider for Counting {
            fn password(&self, request: &PasswordRequest<'_>) -> Option<Password> {
                self.0.fetch_add(1, Ordering::Relaxed);
                (request.attempt < 2).then(|| Password::new(format!("secret{}", request.attempt)))
            }
        }
        let provider = Arc::new(Counting(AtomicU32::new(0)));
        let job = JobContext::new().with_password_provider(provider.clone());
        let archive = Path::new("a.zip");

        let first = job.password(archive, None, None).unwrap();
        assert_eq!(job.password(archive, None, None).unwrap(), first);
        assert_eq!(provider.0.load(Ordering::Relaxed), 1);

        let second = job.password(archive, None, Some(&first)).unwrap();
        assert_ne!(first, second);
        // A worker that was still trying the first one just gets the second.
        assert_eq!(job.password(archive, None, Some(&first)).unwrap(), second);
        let error = job.password(archive, None, Some(&second)).unwrap_err();
        assert_eq!(error.kind(), crate::ErrorKind::WrongPassword);
    }

    #[test]
    fn password_is_not_shown_by_debug() {
        let job = JobContext::new().with_password_provider(Arc::new(Password::new("hunter2")));
        job.password(Path::new("a.zip"), None, None).unwrap();
        let shown = format!("{job:?} {:?}", Password::new("hunter2"));
        assert!(!shown.contains("hunter2"), "{shown}");
    }
}
