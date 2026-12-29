//! Running independent work on several threads, in an order the sink accepts.

use std::sync::Mutex;

use crate::error::{Error, Result};
use crate::util::lock;

/// Calls `work` on each item, on up to `threads` threads, handing the items out
/// in order.
///
/// Use it for backends whose entries (ZIP) or blocks (7z) decode independently:
/// claim tickets in archive order, give each item a consecutive run of them,
/// keep the items in that order, and have `work` open each item's tickets in
/// order. That is what keeps a worker that waits for an earlier entry from
/// deadlocking, which work-stealing pools such as rayon do not give.
///
/// After the first error no more items are handed out, and that error is
/// returned once the running ones finish.
pub fn run_ordered<T, I>(
    threads: usize,
    items: I,
    work: impl Fn(T) -> Result<()> + Sync,
) -> Result<()>
where
    T: Send,
    I: IntoIterator<Item = T>,
    I::IntoIter: Send,
{
    let mut items = items.into_iter();
    if threads <= 1 {
        return items.try_for_each(work);
    }
    let shared = Mutex::new((items, None::<Error>));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let item = {
                        let mut shared = lock(&shared);
                        if shared.1.is_some() {
                            break;
                        }
                        shared.0.next()
                    };
                    let Some(item) = item else {
                        break;
                    };
                    if let Err(error) = work(item) {
                        lock(&shared).1.get_or_insert(error);
                    }
                }
            });
        }
    });
    let (_, error) = shared
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    error.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    #[test]
    fn every_item_runs_once() {
        for threads in [1, 8] {
            let sum = AtomicU64::new(0);
            run_ordered(threads, 1..=1000, |i| {
                sum.fetch_add(i, Ordering::Relaxed);
                Ok(())
            })
            .unwrap();
            assert_eq!(sum.into_inner(), 500_500);
        }
    }

    #[test]
    fn the_first_error_stops_the_handing_out() {
        let ran = AtomicU64::new(0);
        let error = run_ordered(4, 0..1_000_000, |i| {
            ran.fetch_add(1, Ordering::Relaxed);
            if i == 3 {
                Err(Error::Cancelled)
            } else {
                std::thread::yield_now();
                Ok(())
            }
        })
        .unwrap_err();
        assert_eq!(error.kind(), crate::ErrorKind::Cancelled);
        assert!(ran.into_inner() < 1_000_000);
    }
}
