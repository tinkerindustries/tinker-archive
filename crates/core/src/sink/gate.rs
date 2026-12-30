//! A limit on how many small files are created, written and closed at once.
//!
//! It is for [`Sink::open`](super::Sink::open) alone, where a thread has one
//! file at a time and waits for nothing that another holder of a place has. The
//! writer threads of a pipeline keep several files open and must not wait here;
//! there the limit is on how many of them there are.

use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

use crate::util::lock;

/// How many at once, where that is limited. On a Mac (M5, APFS) many small
/// files took 20 to 30% less time with 4 than with 10 (docs/benchmarks.md).
pub(super) const AT_ONCE: Option<usize> = if cfg!(target_os = "macos") {
    Some(4)
} else {
    None
};

/// Files up to this size wait for a place. Larger ones are few, and their time
/// is in decoding, which wants every processor.
pub(super) const SMALL_FILE: u64 = 1 << 20;

pub(super) struct Gate {
    free: Mutex<usize>,
    returned: Condvar,
}

/// One of the places, given back when this is dropped.
pub(super) struct Place<'a>(&'a Gate);

impl Gate {
    pub(super) fn new(places: usize) -> Self {
        Self {
            free: Mutex::new(places),
            returned: Condvar::new(),
        }
    }

    /// Waits for a place, or until `give_up` becomes true.
    pub(super) fn enter(&self, give_up: impl Fn() -> bool) -> Option<Place<'_>> {
        let mut free = lock(&self.free);
        loop {
            if give_up() {
                return None;
            }
            if *free > 0 {
                *free -= 1;
                return Some(Place(self));
            }
            // The timeout is only there to notice cancellation.
            free = self
                .returned
                .wait_timeout(free, Duration::from_millis(50))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        *lock(&self.0.free) += 1;
        self.0.returned.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;

    use super::super::{Conflict, ConflictResolver, Overwrite, Resolution, Sink, SinkOptions};
    use super::*;
    use crate::entry::{Entry, EntryKind, EntryPath};
    use crate::job::JobContext;

    /// Says it is asked, and answers when told to.
    struct Slow {
        asked: Mutex<mpsc::Sender<()>>,
        answer: Mutex<mpsc::Receiver<()>>,
    }

    impl ConflictResolver for Slow {
        fn resolve(&self, _: &Conflict<'_>) -> Resolution {
            lock(&self.asked).send(()).expect("the test listens");
            match lock(&self.answer).recv_timeout(Duration::from_secs(10)) {
                Ok(()) => Resolution::Skip,
                Err(_) => Resolution::Cancel,
            }
        }
    }

    fn small(index: u64, name: &str) -> Entry {
        let mut entry = Entry::new(index, EntryPath::from_bytes(name), EntryKind::File);
        entry.size = Some(1);
        entry
    }

    #[test]
    fn an_entry_that_is_being_asked_about_holds_no_place() {
        let folder = tempfile::tempdir().expect("a folder");
        std::fs::write(folder.path().join("there"), "old").expect("written");
        let (asked, was_asked) = mpsc::channel();
        let (answer, answered) = mpsc::channel();
        let options = SinkOptions {
            overwrite: Overwrite::Ask(Arc::new(Slow {
                asked: Mutex::new(asked),
                answer: Mutex::new(answered),
            })),
            ..SinkOptions::default()
        };
        let job = JobContext::new();
        let mut sink = Sink::extract(folder.path(), options, &job).expect("a sink");
        sink.gate = Some(Gate::new(1));
        let claim = |entry: &Entry| sink.claim(entry).expect("claimed").expect("wanted");
        let taken = claim(&small(0, "there"));
        let free = claim(&small(1, "new"));
        std::thread::scope(|scope| {
            let first = scope.spawn(|| sink.open(taken).expect("opened").finish());
            was_asked
                .recv_timeout(Duration::from_secs(10))
                .expect("a question");
            // With the only place held, this would not return.
            let mut output = sink.open(free).expect("opened");
            output.write_chunk(b"x").expect("written");
            output.finish().expect("finished");
            answer.send(()).expect("still asking");
            first.join().expect("no panic").expect("finished");
        });
        let gate = sink.gate.as_ref().expect("set above");
        assert_eq!(*lock(&gate.free), 1);
    }

    #[test]
    fn there_are_only_so_many_places() {
        let gate = Gate::new(2);
        let first = gate.enter(|| false).expect("free");
        let second = gate.enter(|| false).expect("free");
        assert_eq!(*lock(&gate.free), 0);
        std::thread::scope(|scope| {
            let third = scope.spawn(|| gate.enter(|| false).is_some());
            std::thread::sleep(Duration::from_millis(20));
            assert!(!third.is_finished(), "a third got in");
            drop(first);
            assert!(third.join().expect("no panic"));
        });
        drop(second);
        assert_eq!(*lock(&gate.free), 2);
    }

    #[test]
    fn waiting_for_a_place_can_be_given_up() {
        let gate = Gate::new(1);
        let _held = gate.enter(|| false).expect("free");
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| gate.enter(|| stop.load(Ordering::Relaxed)).is_none());
            std::thread::sleep(Duration::from_millis(20));
            stop.store(true, Ordering::Relaxed);
            assert!(waiting.join().expect("no panic"));
        });
    }
}
