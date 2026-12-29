//! One running instance per user: a later launch hands its command and files to the first one and exits
//! (docs/design/gui.md, section 6).
//!
//! The exchange has two steps. The newcomer sends its request and waits for `ACK`; only then does it send `COMMIT`
//! and exit, and only on `COMMIT` does the running instance act. So a newcomer that gives up after 500ms can carry on
//! alone without the files being handled twice.
//!
//! Only this user can open the pipe or socket. Everything read from the other end is checked all the same.

#[cfg(unix)]
#[path = "single/unix.rs"]
mod os;
#[cfg(windows)]
#[path = "single/windows.rs"]
mod os;

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant};

/// How long a newcomer waits before it carries on alone.
const ANSWER: Duration = Duration::from_millis(500);
/// How long an instance that is about to exit waits for a `COMMIT` that should follow its `ACK` at once.
const COMMIT_WITHIN: Duration = Duration::from_secs(1);
/// Newcomers talked to at once. Explorer starts one process for each selected file.
const MOST_AT_ONCE: usize = 64;

const MAGIC: [u8; 4] = *b"TKA\x01";
const ACK: u8 = 0x06;
const COMMIT: u8 = 0x04;
/// The most a message may be.
const MAX_MESSAGE: usize = 1 << 20;
/// The most paths in one message.
const MAX_PATHS: usize = 10_000;

/// What was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Show these archives.
    Open,
    /// Extract into the folder each archive is in.
    ExtractHere,
    /// Extract into a folder named after each archive.
    ExtractTo,
}

/// One launch: its command, and the files, with absolute paths.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub command: Command,
    pub paths: Vec<PathBuf>,
}

/// What the Unix form calls its folder and files. Here rather than with that form, so that the length of the path
/// they make is tested on every platform.
#[cfg(any(unix, test))]
mod socket_names {
    /// A socket's path and its NUL must fit in this on macOS. Linux allows 108.
    #[cfg(test)]
    pub const SUN_PATH: usize = 104;

    pub fn folder(uid: u32) -> String {
        format!("tka-{uid}")
    }

    /// The same length however long `name` is, and the same in every build, so that an updated app still finds the
    /// one that is running.
    pub fn file(name: &str, extension: &str) -> String {
        // FNV-1a. The standard library's hasher may change from one Rust release to the next.
        let hash = name.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        });
        format!("{hash:08x}.{extension}")
    }
}

/// `MAGIC`, the body's length, then the body: command, path count, and each path with its length.
fn encode(request: &Request) -> Option<Vec<u8>> {
    let mut body = vec![match request.command {
        Command::Open => 1,
        Command::ExtractHere => 2,
        Command::ExtractTo => 3,
    }];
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
    message.extend(u32::try_from(body.len()).ok()?.to_le_bytes());
    message.extend(body);
    Some(message)
}

/// Reads one message. Nothing is allocated from a length before it has been checked.
fn read_request(from: &mut impl Read) -> Option<Request> {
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
    let command = match take(&mut rest, 1)?[0] {
        1 => Command::Open,
        2 => Command::ExtractHere,
        3 => Command::ExtractTo,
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
    rest.is_empty().then_some(Request { command, paths })
}

#[derive(Default)]
struct State {
    /// Newcomers that have had `ACK` and not yet sent `COMMIT`.
    in_flight: usize,
    last_ack: Option<Instant>,
    closing: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    talking: AtomicUsize,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The running instance's side. The listener ends with the process.
pub struct Primary {
    shared: Arc<Shared>,
}

impl Primary {
    /// Call before exiting. `true` means that nothing is on its way and `nothing_waiting` agreed: from then on
    /// newcomers get no answer and carry on alone. `false` means stay.
    pub fn try_close(&self, nothing_waiting: impl FnOnce() -> bool) -> bool {
        let mut state = self.shared.state();
        // A COMMIT follows its ACK at once. One still missing after a second is not coming, and a read from a
        // Windows pipe has no time limit of its own.
        let expected = state.in_flight > 0
            && state
                .last_ack
                .is_some_and(|at| at.elapsed() < COMMIT_WITHIN);
        state.closing = !expected && nothing_waiting();
        state.closing
    }
}

/// Talks to one newcomer.
fn serve(shared: &Shared, mut stream: impl Read + Write, deliver: &dyn Fn(Request)) {
    let Some(request) = read_request(&mut stream) else {
        return;
    };
    {
        let mut state = shared.state();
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
    // Delivered under the lock, so that `try_close` sees either a newcomer in flight or its request.
    let mut state = shared.state();
    state.in_flight -= 1;
    if committed {
        deliver(request);
    }
}

pub enum Claim {
    /// This is the instance that stays.
    Primary(Primary),
    /// The files are with the running instance. Exit.
    Forwarded,
    /// Nobody answered in time, or nobody can be trusted: carry on as if alone. Holds why.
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

/// Becomes the running instance, or hands `request` to it. `name` separates this app from others, and a test from the
/// app; the user, the session and elevation are added here. `deliver` is called on a thread of its own with what
/// later launches ask.
pub fn claim(
    name: &str,
    request: &Request,
    deliver: impl Fn(Request) + Send + Sync + 'static,
) -> Claim {
    let listener = match os::listen(name) {
        Ok(listener) => listener,
        Err(error) => return Claim::Alone(error.to_string()),
    };
    if let Some(listener) = listener {
        let shared = Arc::new(Shared::default());
        let theirs = shared.clone();
        let deliver = Arc::new(deliver);
        let spawned = std::thread::Builder::new()
            .name("instance".to_owned())
            .spawn(move || {
                listener.accept(move |stream| {
                    if theirs.talking.fetch_add(1, Ordering::SeqCst) >= MOST_AT_ONCE {
                        theirs.talking.fetch_sub(1, Ordering::SeqCst);
                        return;
                    }
                    let (shared, deliver) = (theirs.clone(), deliver.clone());
                    std::thread::spawn(move || {
                        serve(&shared, stream, &*deliver);
                        shared.talking.fetch_sub(1, Ordering::SeqCst);
                    });
                });
            });
        return match spawned {
            Ok(_) => Claim::Primary(Primary { shared }),
            Err(error) => Claim::Alone(error.to_string()),
        };
    }

    let Some(message) = encode(request) else {
        return Claim::Alone("too many files to hand over".to_owned());
    };
    let stage = Arc::new(AtomicU8::new(WAITING));
    let (sender, receiver) = mpsc::channel();
    let theirs = stage.clone();
    let name = name.to_owned();
    std::thread::spawn(move || {
        let result =
            os::connect(&name, ANSWER).and_then(|stream| hand_over(stream, &message, &theirs));
        let _ = sender.send(result);
    });
    let result = receiver.recv_timeout(ANSWER).unwrap_or_else(|_| {
        if stage
            .compare_exchange(WAITING, ABANDONED, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            Err(io::Error::other("no answer within 500ms"))
        } else {
            // It answered just now; let the COMMIT finish.
            receiver
                .recv()
                .unwrap_or_else(|error| Err(io::Error::other(error)))
        }
    });
    match result {
        Ok(()) => Claim::Forwarded,
        Err(error) => Claim::Alone(error.to_string()),
    }
}

/// What the tests of the socket or pipe need to see. Not for the app.
#[doc(hidden)]
pub mod testing {
    use std::io::{self, Read, Write};
    use std::sync::mpsc;

    use super::{ACK, ANSWER, COMMIT, Request, encode, os};

    /// The bytes a newcomer sends for `request`.
    pub fn message(request: &Request) -> Option<Vec<u8>> {
        encode(request)
    }

    /// Sends bytes as they are, and `COMMIT` after an `ACK` if `commit`. `true` if `ACK` came back.
    pub fn send(name: &str, bytes: &[u8], commit: bool) -> io::Result<bool> {
        let mut stream = os::connect(name, ANSWER)?;
        stream.write_all(bytes)?;
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let mut ack = [0];
            let answered = stream.read_exact(&mut ack).is_ok() && ack == [ACK];
            if answered && commit {
                let _ = stream.write_all(&[COMMIT]);
            }
            let _ = sender.send(answered);
        });
        Ok(receiver.recv_timeout(ANSWER).unwrap_or(false))
    }

    /// Takes the name and never answers, for as long as what is returned lives.
    pub fn listen_silently(name: &str) -> io::Result<impl Sized> {
        os::listen(name)?.ok_or_else(|| io::Error::other("already taken"))
    }

    /// Who may open the running instance's pipe or socket: its owner and access list on Windows, the folder's mode
    /// elsewhere.
    pub fn security(name: &str) -> io::Result<String> {
        os::security(name)
    }

    /// Removes what instances of `name` left behind, once they have all ended. The app never does this: removing a
    /// held lock would let a second instance lock a new file of the same name.
    pub fn remove_leftovers(name: &str) {
        os::remove_leftovers(name);
    }
}

#[cfg(test)]
mod tests {
    use super::socket_names::{SUN_PATH, file, folder};
    use super::*;

    fn request(command: Command, paths: &[&str]) -> Request {
        let root = if cfg!(windows) { r"C:\" } else { "/" };
        Request {
            command,
            paths: paths.iter().map(|p| PathBuf::from(root).join(p)).collect(),
        }
    }

    fn read(mut bytes: &[u8]) -> Option<Request> {
        read_request(&mut bytes)
    }

    #[test]
    fn a_message_is_read_as_it_was_written() {
        for command in [Command::Open, Command::ExtractHere, Command::ExtractTo] {
            let request = request(command, &["a.zip", "two words ü.7z", "旅行.rar"]);
            assert_eq!(read(&encode(&request).unwrap()), Some(request));
        }
        let none = request(Command::Open, &[]);
        assert_eq!(read(&encode(&none).unwrap()), Some(none));
    }

    #[test]
    fn a_malformed_message_is_refused() {
        let good = encode(&request(Command::Open, &["a.zip"])).unwrap();
        // Another magic, another version.
        let mut bad = good.clone();
        bad[3] = 2;
        assert_eq!(read(&bad), None);
        // A command that does not exist.
        let mut bad = good.clone();
        bad[8] = 9;
        assert_eq!(read(&bad), None);
        // Cut short, anywhere.
        for len in 0..good.len() {
            assert_eq!(read(&good[..len]), None, "at {len}");
        }
        // A length that was not earned, and nothing is allocated for it.
        let mut bad = MAGIC.to_vec();
        bad.extend(u32::MAX.to_le_bytes());
        assert_eq!(read(&bad), None);
        // More paths than allowed.
        let mut body = vec![1];
        body.extend((MAX_PATHS as u32 + 1).to_le_bytes());
        assert_eq!(decode(&body), None);
        // Bytes left over.
        let mut body = good[8..].to_vec();
        body.push(0);
        assert_eq!(decode(&body), None);
        // A relative path.
        let relative = Request {
            command: Command::Open,
            paths: vec![PathBuf::from("a.zip")],
        };
        assert_eq!(read(&encode(&relative).unwrap()), None);
    }

    #[test]
    fn too_much_is_not_sent() {
        let many = request(Command::Open, &vec!["a"; MAX_PATHS + 1]);
        assert_eq!(encode(&many), None);
        let long = "x".repeat(300);
        let big = request(Command::Open, &vec![long.as_str(); 4000]);
        assert_eq!(encode(&big), None);
    }

    /// The longest path the Unix form can make, under a per-user temporary folder as macOS gives it.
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
