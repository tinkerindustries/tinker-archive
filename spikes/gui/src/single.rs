//! One running instance per user: a later launch hands its files to the first one and exits.
//!
//! The exchange has two steps. The newcomer sends its request and waits for `ACK`; only then does
//! it send `COMMIT` and exit, and only on `COMMIT` does the running instance act. So a newcomer
//! that gives up after 500ms can carry on alone without the files being handled twice.
//!
//! Everything read from the other end is checked, whoever sent it.

#[cfg(unix)]
#[path = "single_unix.rs"]
mod os;
#[cfg(windows)]
#[path = "single_windows.rs"]
mod os;

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};

pub use os::{remove_leftovers, security_description};

/// How long a newcomer waits before it carries on alone.
pub const ANSWER: Duration = Duration::from_millis(500);
/// Requests with the same verb that arrive this close together share a window.
pub const GROUP: Duration = Duration::from_millis(400);
/// A group is handed on after this long even if requests keep arriving.
const GROUP_LIMIT: Duration = Duration::from_secs(2);

const MAGIC: [u8; 4] = *b"TKA\x01";
const ACK: u8 = 0x06;
const COMMIT: u8 = 0x04;
const MAX_MESSAGE: usize = 1 << 20;
const MAX_PATHS: usize = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    Open = 1,
    ExtractHere = 2,
    ExtractTo = 3,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub verb: Verb,
    pub paths: Vec<PathBuf>,
}

/// What the Unix form calls its folder and files. Here rather than in `single_unix`, so that the
/// length of the path they make is tested on every platform.
pub mod socket_names {
    /// A socket's path and its NUL must fit in this on macOS. Linux allows 108.
    pub const SUN_PATH: usize = 104;

    /// The spike's own folder, so that its tests never touch the app's. Phase 5 uses `tka-`.
    pub fn folder(uid: u32) -> String {
        format!("tkas-{uid}")
    }

    /// The same length however long `name` is, and the same in every build, so that an updated app
    /// still finds the one that is running.
    pub fn file(name: &str, extension: &str) -> String {
        // FNV-1a. The standard library's hasher may change from one Rust release to the next.
        let hash = name.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        });
        format!("{hash:08x}.{extension}")
    }
}

/// `MAGIC`, the body's length, then the body: verb, path count, and each path with its length.
pub fn encode(request: &Request) -> Option<Vec<u8>> {
    let mut body = vec![request.verb as u8];
    body.extend(u32::try_from(request.paths.len()).ok()?.to_le_bytes());
    for path in &request.paths {
        let bytes = os::path_bytes(path);
        body.extend(u32::try_from(bytes.len()).ok()?.to_le_bytes());
        body.extend(bytes);
    }
    if body.len() > MAX_MESSAGE || request.paths.len() > MAX_PATHS {
        return None;
    }
    let mut message = MAGIC.to_vec();
    message.extend((body.len() as u32).to_le_bytes());
    message.extend(body);
    Some(message)
}

/// Reads one message. Nothing is allocated from a length before it has been checked.
pub fn read_request(from: &mut impl Read) -> Option<Request> {
    let mut head = [0; 8];
    from.read_exact(&mut head).ok()?;
    if head[..4] != MAGIC {
        return None;
    }
    let len = u32::from_le_bytes(head[4..].try_into().ok()?) as usize;
    if len > MAX_MESSAGE {
        return None;
    }
    let mut body = vec![0; len];
    from.read_exact(&mut body).ok()?;
    decode(&body)
}

fn decode(body: &[u8]) -> Option<Request> {
    fn take<'a>(rest: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
        let (taken, left) = rest.split_at_checked(n)?;
        *rest = left;
        Some(taken)
    }
    fn number(rest: &mut &[u8]) -> Option<usize> {
        Some(u32::from_le_bytes(take(rest, 4)?.try_into().ok()?) as usize)
    }
    let mut rest = body;
    let verb = match take(&mut rest, 1)?[0] {
        1 => Verb::Open,
        2 => Verb::ExtractHere,
        3 => Verb::ExtractTo,
        _ => return None,
    };
    let count = number(&mut rest)?;
    if count > MAX_PATHS {
        return None;
    }
    let mut paths = Vec::new();
    for _ in 0..count {
        let len = number(&mut rest)?;
        let path = os::path_from_bytes(take(&mut rest, len)?)?;
        // A relative path would be resolved against the wrong process's folder.
        if !path.is_absolute() {
            return None;
        }
        paths.push(path);
    }
    rest.is_empty().then_some(Request { verb, paths })
}

/// For the self-test: sends bytes as they are and says whether `ACK` came back, then hangs up.
pub fn send_raw(name: &str, bytes: &[u8]) -> io::Result<bool> {
    let mut stream = os::connect(name, ANSWER)?;
    stream.write_all(bytes)?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut ack = [0];
        let _ = tx.send(stream.read_exact(&mut ack).is_ok() && ack == [ACK]);
    });
    Ok(rx.recv_timeout(ANSWER).unwrap_or(false))
}

/// For the self-test: takes the name and never answers.
pub fn listen_silently(name: &str) -> io::Result<impl Sized> {
    os::listen(name)?.ok_or_else(|| io::Error::other("already taken"))
}

/// Joins requests that arrive close together.
#[derive(Default)]
pub struct Grouper {
    groups: Vec<(Request, Instant, Instant)>,
}

impl Grouper {
    pub fn push(&mut self, request: Request, now: Instant) {
        match self.groups.iter_mut().find(|g| g.0.verb == request.verb) {
            Some(group) => {
                group.0.paths.extend(request.paths);
                group.2 = now;
            }
            None => self.groups.push((request, now, now)),
        }
    }

    fn due(group: &(Request, Instant, Instant)) -> Instant {
        (group.2 + GROUP).min(group.1 + GROUP_LIMIT)
    }

    pub fn next_due(&self) -> Option<Instant> {
        self.groups.iter().map(Self::due).min()
    }

    pub fn take_due(&mut self, now: Instant) -> Vec<Request> {
        let (due, waiting) = self.groups.drain(..).partition(|g| Self::due(g) <= now);
        self.groups = waiting;
        let due: Vec<_> = due;
        due.into_iter().map(|g| g.0).collect()
    }
}

#[derive(Default)]
struct State {
    grouper: Grouper,
    /// Newcomers that have had `ACK` and not yet sent `COMMIT`.
    in_flight: usize,
    last_ack: Option<Instant>,
    closing: bool,
}

type Shared = Arc<(Mutex<State>, Condvar)>;

/// The running instance's side. Dropping it does not stop the listener; the process ending does.
pub struct Primary {
    shared: Shared,
}

impl Primary {
    /// Adds this process's own files, so they group with those that arrive just after.
    pub fn push(&self, request: Request) {
        self.shared
            .0
            .lock()
            .unwrap()
            .grouper
            .push(request, Instant::now());
        self.shared.1.notify_all();
    }

    /// Call before exiting. `false` means a newcomer's files are on the way: stay.
    /// After `true`, newcomers get no answer and carry on alone.
    pub fn try_close(&self) -> bool {
        let mut state = self.shared.0.lock().unwrap();
        // A COMMIT follows its ACK at once. One still missing after a second is not coming, and a
        // Windows pipe read has no time limit of its own.
        let expected = state.in_flight > 0
            && state
                .last_ack
                .is_some_and(|t| t.elapsed() < Duration::from_secs(1));
        state.closing = !expected && state.grouper.groups.is_empty();
        state.closing
    }
}

/// Talks to one newcomer.
fn serve(shared: &Shared, mut stream: impl Read + Write) {
    let Some(request) = read_request(&mut stream) else {
        return;
    };
    {
        let mut state = shared.0.lock().unwrap();
        if state.closing {
            return;
        }
        state.in_flight += 1;
        state.last_ack = Some(Instant::now());
    }
    let mut commit = [0];
    let committed = stream.write_all(&[ACK]).is_ok()
        && stream.flush().is_ok()
        && stream.read_exact(&mut commit).is_ok()
        && commit == [COMMIT];
    let mut state = shared.0.lock().unwrap();
    state.in_flight -= 1;
    if committed {
        state.grouper.push(request, Instant::now());
        shared.1.notify_all();
    }
}

/// Hands groups to `on_group` when they are due.
fn deliver(shared: Shared, mut on_group: impl FnMut(Request)) {
    let (lock, wake) = &*shared;
    let mut state = lock.lock().unwrap();
    loop {
        let now = Instant::now();
        let due = state.grouper.take_due(now);
        if !due.is_empty() {
            drop(state);
            due.into_iter().for_each(&mut on_group);
            state = lock.lock().unwrap();
            continue;
        }
        state = match state.grouper.next_due() {
            Some(at) => {
                wake.wait_timeout(state, at.saturating_duration_since(now))
                    .unwrap()
                    .0
            }
            None => wake.wait(state).unwrap(),
        };
    }
}

pub enum Claim {
    /// This is the instance that stays.
    Primary(Primary),
    /// The files are with the running instance. Exit.
    Forwarded,
    /// Nobody answered in time, or nobody can be trusted: open a window as if alone.
    Alone(String),
}

const WAITING: u8 = 0;
const COMMITTING: u8 = 1;
const ABANDONED: u8 = 2;

/// Sends the request and returns once the running instance has it.
fn hand_over(mut stream: impl Read + Write, message: &[u8], stage: &AtomicU8) -> io::Result<()> {
    stream.write_all(message)?;
    stream.flush()?;
    let mut ack = [0];
    stream.read_exact(&mut ack)?;
    if ack != [ACK] {
        return Err(io::Error::other("unexpected answer"));
    }
    if stage
        .compare_exchange(WAITING, COMMITTING, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err(io::Error::other("answered too late"));
    }
    stream.write_all(&[COMMIT])?;
    stream.flush()
}

/// Becomes the running instance, or hands `request` to it. `name` separates the app from others;
/// the user, the session and elevation are added here.
pub fn claim(
    name: &str,
    request: &Request,
    on_group: impl FnMut(Request) + Send + 'static,
) -> Claim {
    let listener = match os::listen(name) {
        Ok(listener) => listener,
        Err(e) => return Claim::Alone(e.to_string()),
    };
    if let Some(listener) = listener {
        let shared = Shared::default();
        let worker = shared.clone();
        std::thread::spawn(move || deliver(worker, on_group));
        let worker = shared.clone();
        std::thread::spawn(move || {
            listener.accept(move |stream| {
                let shared = worker.clone();
                std::thread::spawn(move || serve(&shared, stream));
            });
        });
        return Claim::Primary(Primary { shared });
    }

    let Some(message) = encode(request) else {
        return Claim::Alone("too many files to hand over".into());
    };
    let stage = Arc::new(AtomicU8::new(WAITING));
    let (tx, rx) = mpsc::channel();
    let theirs = stage.clone();
    let name = name.to_string();
    std::thread::spawn(move || {
        let result = os::connect(&name, ANSWER).and_then(|s| hand_over(s, &message, &theirs));
        let _ = tx.send(result);
    });
    let result = rx.recv_timeout(ANSWER).unwrap_or_else(|_| {
        if stage
            .compare_exchange(WAITING, ABANDONED, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            Err(io::Error::other("no answer within 500ms"))
        } else {
            // It answered just now; let the COMMIT finish.
            rx.recv().unwrap_or_else(|e| Err(io::Error::other(e)))
        }
    });
    match result {
        Ok(()) => Claim::Forwarded,
        Err(e) => Claim::Alone(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::socket_names::{SUN_PATH, file, folder};

    /// The longest path the Unix form can make, under a per-user temporary folder as macOS gives it,
    /// which is where `$TMPDIR` points there.
    #[test]
    fn the_longest_socket_path_leaves_room() {
        let base = "/var/folders/ab/abcdefghijklmnopqrstuvwxyz0000/T/";
        assert_eq!(base.len(), 49);
        let path = PathBuf::from(base)
            .join(folder(u32::MAX))
            .join(file(&"a long name ".repeat(100), "sock"));
        let with_nul = path.as_os_str().len() + 1;
        assert!(
            with_nul + 16 <= SUN_PATH,
            "{with_nul} of {SUN_PATH} bytes: {}",
            path.display()
        );
    }

    #[test]
    fn a_name_is_the_same_file_in_every_build() {
        assert_eq!(file("tinker-archive", "sock"), "b71e7d15.sock");
    }
}
