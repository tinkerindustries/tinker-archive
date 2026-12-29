//! Keeps entries that could land on one path from being written at the same time.

use std::collections::{BTreeSet, HashMap};
use std::hash::{BuildHasher, RandomState};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use super::written::Name;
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
/// Only hashes are kept. A collision costs some parallelism, and sends an entry
/// that replaces a file to look at what else has its name.
#[derive(Default)]
pub(super) struct Names {
    hasher: RandomState,
    /// With the hash of the path of the first file or link of the name, or 0.
    used: HashMap<u64, (Use, u64)>,
}

/// What [`Names::claim`] has to say.
pub(super) struct Claim {
    /// The entry has to wait for all earlier ones: its name, or one of its
    /// parents, may already be taken by something else.
    pub(super) must_wait: bool,
    pub(super) name: Name,
}

impl Names {
    /// Records the name made of `keys` (one fold key per component). `exact`
    /// is the hash of the path as it is spelled.
    pub(super) fn claim(&mut self, keys: &[String], is_directory: bool, exact: u64) -> Claim {
        let mut must_wait = false;
        let mut name = Name {
            folded: 0,
            first: None,
        };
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
            let first = if new == Use::Other { exact } else { 0 };
            let mut first_of_name = None;
            if let Some((old, earlier)) = self.used.insert(hash, (new, first)) {
                must_wait |= old == Use::Other || new == Use::Other;
                // Kept through a folder of the name, which may well fail for
                // the file that is there.
                if earlier != 0 {
                    self.used.insert(hash, (new, earlier));
                    first_of_name = (new == Use::Other).then_some(earlier);
                }
            }
            if is_last {
                name = Name {
                    folded: hash,
                    first: first_of_name,
                };
            }
        }
        Claim { must_wait, name }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claim(names: &mut Names, path: &str, is_directory: bool) -> bool {
        let keys: Vec<String> = path.split('/').map(str::to_owned).collect();
        names.claim(&keys, is_directory, 0).must_wait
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
    fn a_name_remembers_who_had_it_first() {
        let mut names = Names::default();
        let mut first = |key: &str, is_directory, exact| {
            let claim = names.claim(&[key.to_owned()], is_directory, exact);
            claim.name.first
        };
        assert_eq!(first("a", false, 1), None);
        assert_eq!(first("b", false, 2), None);
        assert_eq!(first("a", false, 3), Some(1));
        assert_eq!(first("a", false, 4), Some(1));
        // A folder of the name in between changes nothing.
        assert_eq!(first("a", true, 5), None);
        assert_eq!(first("a", false, 6), Some(1));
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
