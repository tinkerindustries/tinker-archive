//! Keeps entries that could land on one path from being written at the same time.

use std::collections::{BTreeSet, HashMap};
use std::hash::{BuildHasher, RandomState};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crate::util::lock;

/// Hands out sequence numbers and tracks which are unfinished.
#[derive(Debug, Default)]
pub(super) struct Order {
    state: Mutex<OrderState>,
    finished: Condvar,
}

#[derive(Debug, Default)]
struct OrderState {
    next: u64,
    unfinished: BTreeSet<u64>,
}

impl Order {
    pub(super) fn issue(self: &Arc<Self>) -> Turn {
        let mut state = lock(&self.state);
        let seq = state.next;
        state.next += 1;
        state.unfinished.insert(seq);
        Turn {
            seq,
            order: self.clone(),
        }
    }
}

/// One entry's place in the order. Dropping it marks the entry finished.
#[derive(Debug)]
pub(super) struct Turn {
    seq: u64,
    order: Arc<Order>,
}

impl Turn {
    pub(super) fn seq(&self) -> u64 {
        self.seq
    }

    /// Waits until every earlier turn has finished. Returns false if
    /// `give_up` became true first.
    pub(super) fn wait_for_earlier(&self, give_up: impl Fn() -> bool) -> bool {
        let mut state = lock(&self.order.state);
        while state
            .unfinished
            .first()
            .is_some_and(|&first| first < self.seq)
        {
            if give_up() {
                return false;
            }
            // The timeout is only there to notice cancellation.
            state = self
                .order
                .finished
                .wait_timeout(state, Duration::from_millis(50))
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
        true
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        lock(&self.order.state).unfinished.remove(&self.seq);
        self.order.finished.notify_all();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Use {
    Directory,
    Other,
}

/// Which names earlier entries have used.
///
/// Only hashes are kept. A collision costs some parallelism and nothing else.
#[derive(Default)]
pub(super) struct Names {
    hasher: RandomState,
    used: HashMap<u64, Use>,
}

impl Names {
    /// Records the name made of `keys` (one fold key per component) and says
    /// whether the entry has to wait for all earlier ones: true when its name,
    /// or one of its parents, may already be taken by something else.
    pub(super) fn claim(&mut self, keys: &[String], is_directory: bool) -> bool {
        let mut must_wait = false;
        let mut path = String::new();
        for (i, key) in keys.iter().enumerate() {
            if i > 0 {
                path.push('/');
            }
            path.push_str(key);
            let hash = self.hasher.hash_one(&path);
            let is_last = i + 1 == keys.len();
            let new = if is_last && !is_directory {
                Use::Other
            } else {
                Use::Directory
            };
            if let Some(old) = self.used.insert(hash, new) {
                must_wait |= old == Use::Other || new == Use::Other;
            }
        }
        must_wait
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claim(names: &mut Names, path: &str, is_directory: bool) -> bool {
        let keys: Vec<String> = path.split('/').map(str::to_owned).collect();
        names.claim(&keys, is_directory)
    }

    #[test]
    fn only_clashing_names_wait() {
        let mut names = Names::default();
        assert!(!claim(&mut names, "d", true));
        assert!(!claim(&mut names, "d/a", false));
        assert!(!claim(&mut names, "d/b", false));
        assert!(!claim(&mut names, "d", true));
        // Same file twice.
        assert!(claim(&mut names, "d/a", false));
        // A file where a directory was, and the other way round.
        assert!(claim(&mut names, "d", false));
        assert!(claim(&mut names, "d/c", false));
    }

    #[test]
    fn a_turn_waits_for_all_earlier_turns() {
        let order = Arc::new(Order::default());
        let first = order.issue();
        let second = order.issue();
        let third = order.issue();
        assert!(!third.wait_for_earlier(|| true));
        drop(second);
        assert!(!third.wait_for_earlier(|| true));
        drop(first);
        assert!(third.wait_for_earlier(|| true));
    }
}
