//! Small things shared inside the crate.

use std::sync::{Mutex, MutexGuard};

/// Locks, ignoring poisoning: every value we guard stays consistent even if a
/// thread panicked, and the panic is reported where the thread is joined.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A number from the environment, to compare settings on a machine without
/// building each. Temporary: not to be merged.
pub(crate) fn test_setting(name: &str) -> Option<u64> {
    std::env::var(name).ok()?.parse().ok()
}
