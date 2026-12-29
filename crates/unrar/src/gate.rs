//! The one gate into UnRAR, which keeps state in globals.
//!
//! It is a lock that serves callers in the order they arrive, so that a job
//! decoding file after file cannot keep another waiting for ever; that a
//! caller can give up waiting for; and that the thread holding it may take
//! again, to keep it over several calls.

use std::cell::Cell;
use std::collections::VecDeque;
use std::marker::PhantomData;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// How often a waiting caller looks whether it has been cancelled.
const POLL: Duration = Duration::from_millis(20);

struct State {
    held: bool,
    next: u64,
    waiting: VecDeque<u64>,
    /// Handles dropped while the gate was busy, for its holder to free.
    buried: Vec<Box<dyn FnOnce() + Send>>,
}

static STATE: Mutex<State> = Mutex::new(State {
    held: false,
    next: 0,
    waiting: VecDeque::new(),
    buried: Vec::new(),
});
static FREED: Condvar = Condvar::new();

thread_local! {
    /// How many times this thread has taken the gate.
    static DEPTH: Cell<u32> = const { Cell::new(0) };
}

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The gate, until dropped.
pub(crate) struct Guard {
    /// It belongs to the thread that took it.
    thread: PhantomData<*const ()>,
}

impl Guard {
    fn new() -> Self {
        DEPTH.set(DEPTH.get() + 1);
        Self {
            thread: PhantomData,
        }
    }
}

/// Waits for the gate, or returns `None` once `cancelled` says so.
pub(crate) fn enter(cancelled: &dyn Fn() -> bool) -> Option<Guard> {
    if DEPTH.get() > 0 {
        return Some(Guard::new());
    }
    let mut state = state();
    let ticket = state.next;
    state.next += 1;
    state.waiting.push_back(ticket);
    while state.held || state.waiting.front() != Some(&ticket) {
        if cancelled() {
            state.waiting.retain(|&other| other != ticket);
            drop(state);
            FREED.notify_all();
            return None;
        }
        state = FREED
            .wait_timeout(state, POLL)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    }
    state.waiting.pop_front();
    state.held = true;
    drop(state);
    Some(Guard::new())
}

/// Runs `free`, which calls UnRAR, without waiting: now if nobody is
/// inside, otherwise by whoever is, as they leave.
pub(crate) fn bury(free: impl FnOnce() + Send + 'static) {
    let mut state = state();
    state.buried.push(Box::new(free));
    if !state.held {
        state.held = true;
        drop(state);
        drop(Guard::new());
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let depth = DEPTH.get();
        if depth > 1 {
            DEPTH.set(depth - 1);
            return;
        }
        loop {
            let mut state = state();
            let buried = std::mem::take(&mut state.buried);
            if buried.is_empty() {
                state.held = false;
                DEPTH.set(0);
                drop(state);
                FREED.notify_all();
                return;
            }
            drop(state);
            for free in buried {
                free();
            }
        }
    }
}
