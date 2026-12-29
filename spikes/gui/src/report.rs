//! One line per check, so that a script or a person can read the result of a run.

use std::fmt::Display;
use std::sync::atomic::{AtomicU32, Ordering};

static FAILED: AtomicU32 = AtomicU32::new(0);
static HANDS: AtomicU32 = AtomicU32::new(0);

pub fn pass(name: &str, detail: impl Display) {
    println!("PASS        {name}: {detail}");
}

pub fn fail(name: &str, detail: impl Display) {
    FAILED.fetch_add(1, Ordering::Relaxed);
    println!("FAIL        {name}: {detail}");
}

pub fn hands(name: &str, detail: impl Display) {
    HANDS.fetch_add(1, Ordering::Relaxed);
    println!("NEEDS HANDS {name}: {detail}");
}

pub fn info(name: &str, detail: impl Display) {
    println!("INFO        {name}: {detail}");
}

pub fn check(ok: bool, name: &str, detail: impl Display) -> bool {
    if ok {
        pass(name, detail);
    } else {
        fail(name, detail);
    }
    ok
}

/// Prints the totals and returns the exit code.
pub fn finish() -> i32 {
    let failed = FAILED.load(Ordering::Relaxed);
    println!(
        "SUMMARY     {failed} failed, {} need hands",
        HANDS.load(Ordering::Relaxed)
    );
    i32::from(failed > 0)
}
