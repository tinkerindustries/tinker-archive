//! One thread at a time, and what that means for the others.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use tinker_archive_unrar::{Archive, Error, Mode, hold};

fn sample() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/data/rar/rarfile/rar5-subdirs.rar")
}

fn open(cancel: &Arc<AtomicBool>) -> Result<Archive, Error> {
    let cancel = cancel.clone();
    let cancelled = move || cancel.load(Ordering::Relaxed);
    Archive::open(&sample(), Mode::List, None, 1, 1 << 30, cancelled).map_err(|e| e.error)
}

const PATIENCE: Duration = Duration::from_secs(30);

#[test]
fn waiting_for_a_turn_stops_when_cancelled_and_dropping_does_not_wait() {
    let cancel = Arc::new(AtomicBool::new(false));
    let mut opened_before = open(&cancel).unwrap();

    let (inside, entered) = mpsc::channel();
    let (leave, told) = mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        let _turn = hold(&|| false).unwrap();
        inside.send(()).unwrap();
        let _ = told.recv_timeout(PATIENCE);
    });
    entered.recv_timeout(PATIENCE).unwrap();

    let (done, finished) = mpsc::channel();
    let flag = cancel.clone();
    let waiter = std::thread::spawn(move || {
        let read = opened_before.read_header().map(drop);
        // None of these may pass for having done its work: the next call
        // could find the gate free and go on without it.
        let others = [
            opened_before.set_password(Some("password")),
            opened_before.set_window_limit(1 << 20),
            opened_before.check_password().map(drop),
            opened_before.raw_name().map(drop),
        ];
        let opened = open(&flag).map(drop);
        drop(opened_before);
        done.send((read, others, opened)).unwrap();
    });
    assert!(
        finished.recv_timeout(Duration::from_millis(200)).is_err(),
        "did not wait for its turn"
    );
    cancel.store(true, Ordering::Relaxed);
    let (read, others, opened) = finished
        .recv_timeout(PATIENCE / 3)
        .expect("cancelling did not end the wait");
    assert_eq!(read, Err(Error::Stopped));
    assert_eq!(others, [Err(Error::Stopped); 4]);
    assert_eq!(opened, Err(Error::Stopped));

    leave.send(()).unwrap();
    holder.join().unwrap();
    waiter.join().unwrap();
    // Still in working order.
    let cancel = Arc::new(AtomicBool::new(false));
    let mut archive = open(&cancel).unwrap();
    assert!(archive.read_header().unwrap().is_some());
}
