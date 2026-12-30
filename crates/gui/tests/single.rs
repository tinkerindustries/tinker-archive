//! The pipe or socket by which a later launch hands over its files, with real processes where it matters.

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use tinker_archive_gui::single::{self, Claim, Primary, Request, testing};

const PATIENCE: Duration = Duration::from_secs(10);

/// A name no app and no other test has, and no files of its own once the test is over.
struct Name(String);

impl Name {
    fn new(test: &str) -> Self {
        Self(format!("tka-test-{}-{test}", std::process::id()))
    }
}

impl Drop for Name {
    fn drop(&mut self) {
        testing::remove_leftovers(&self.0);
    }
}

fn request(files: &[&str]) -> Request {
    let root = if cfg!(windows) { r"C:\" } else { "/" };
    Request {
        command: single::Command::Open,
        paths: files.iter().map(|f| PathBuf::from(root).join(f)).collect(),
    }
}

/// Becomes the running instance, and hands back what it is sent.
fn primary(name: &Name) -> (Primary, Receiver<Request>) {
    let (sender, receiver) = channel();
    let sender = std::sync::Mutex::new(sender);
    match single::claim(&name.0, &request(&[]), move |request| {
        let _ = sender.lock().expect("not poisoned").send(request);
    }) {
        Claim::Primary(primary) => (primary, receiver),
        Claim::Forwarded => panic!("forwarded"),
        Claim::Alone(why) => panic!("alone: {why}"),
    }
}

fn forwarded(name: &Name, request: &Request) -> bool {
    matches!(single::claim(&name.0, request, |_| {}), Claim::Forwarded)
}

#[test]
fn a_later_launch_hands_over() {
    let name = Name::new("hands-over");
    let (_primary, received) = primary(&name);
    let request = request(&["a.zip", "two words ü.7z"]);
    assert!(forwarded(&name, &request));
    assert_eq!(received.recv_timeout(PATIENCE), Ok(request));
}

#[test]
fn several_launches_at_once_all_arrive() {
    let name = Name::new("at-once");
    let (_primary, received) = primary(&name);
    let launches: Vec<_> = (0..5)
        .map(|n| {
            let name = name.0.clone();
            std::thread::spawn(move || {
                let request = request(&[&format!("{n}.zip")]);
                matches!(single::claim(&name, &request, |_| {}), Claim::Forwarded)
            })
        })
        .collect();
    for launch in launches {
        assert!(launch.join().expect("no panic"));
    }
    let mut files: Vec<PathBuf> = (0..5)
        .flat_map(|_| received.recv_timeout(PATIENCE).expect("five").paths)
        .collect();
    files.sort();
    assert_eq!(
        files,
        request(&["0.zip", "1.zip", "2.zip", "3.zip", "4.zip"]).paths
    );
}

#[test]
fn a_malformed_or_uncommitted_message_is_not_acted_on() {
    let name = Name::new("malformed");
    let (_primary, received) = primary(&name);
    let good = testing::message(&request(&["a.zip"])).expect("small");
    let mut other_magic = good.clone();
    other_magic[0] = b'X';
    let mut huge = good[..4].to_vec();
    huge.extend(u32::MAX.to_le_bytes());
    for bad in [
        other_magic,
        huge,
        good[..good.len() - 1].to_vec(),
        b"hello".to_vec(),
    ] {
        assert!(!testing::send(&name.0, &bad, true).expect("connected"));
    }
    // Acknowledged, and then the newcomer is gone without saying `COMMIT`.
    assert!(testing::send(&name.0, &good, false).expect("connected"));
    assert!(received.recv_timeout(Duration::from_millis(300)).is_err());
    // And it still listens.
    assert!(testing::send(&name.0, &good, true).expect("connected"));
    assert_eq!(received.recv_timeout(PATIENCE), Ok(request(&["a.zip"])));
}

#[test]
fn an_instance_that_does_not_answer_is_not_waited_for() {
    let name = Name::new("silent");
    let _silent = testing::listen_silently(&name.0).expect("free");
    let start = Instant::now();
    assert!(matches!(
        single::claim(&name.0, &request(&["a.zip"]), |_| {}),
        Claim::Alone(_)
    ));
    let waited = start.elapsed();
    assert!(waited >= Duration::from_millis(450), "{waited:?}");
    assert!(waited < Duration::from_secs(3), "{waited:?}");
}

#[test]
fn an_instance_about_to_exit_takes_nothing_more() {
    let name = Name::new("closing");
    let (primary, received) = primary(&name);
    assert!(!primary.try_close(|| false), "something is waiting");
    assert!(forwarded(&name, &request(&["a.zip"])));
    assert!(received.recv_timeout(PATIENCE).is_ok());
    assert!(primary.try_close(|| true));
    assert!(!forwarded(&name, &request(&["b.zip"])));
    assert!(received.recv_timeout(Duration::from_millis(300)).is_err());
}

#[test]
fn only_this_user_may_open_it() {
    let name = Name::new("security");
    let (_primary, _received) = primary(&name);
    let security = testing::security(&name.0).expect("readable");
    if cfg!(windows) {
        // Owner and the only entry of the access list are one SID, this user's.
        let (owner, access) = security
            .strip_prefix("O:")
            .and_then(|rest| rest.split_once("D:"))
            .expect("an owner and a list");
        assert_eq!(access, format!("P(A;;FA;;;{owner})"), "{security}");
    } else {
        assert_eq!(security, "mode 700");
    }
}

/// Run by the test below in a process of its own: holds the name until it is killed.
#[test]
fn holds_the_name_when_asked() {
    let Ok(name) = std::env::var("TKA_TEST_HOLD") else {
        return;
    };
    let claim = single::claim(&name, &request(&[]), |request| {
        println!("GOT {}", request.paths.len());
    });
    assert!(matches!(claim, Claim::Primary(_)));
    println!("HOLDING");
    std::thread::sleep(PATIENCE);
}

struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn another_process_is_found_and_replaced_once_it_is_gone() {
    use std::io::{BufRead, BufReader};
    let name = Name::new("processes");
    let mut child = Command::new(std::env::current_exe().expect("this test"))
        .args(["--exact", "holds_the_name_when_asked", "--nocapture"])
        .env("TKA_TEST_HOLD", &name.0)
        .stdout(Stdio::piped())
        .spawn()
        .expect("started");
    let output = child.stdout.take().expect("piped");
    let child = Killed(child);
    let (sender, lines) = channel();
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let wait_for = |wanted: &str| loop {
        let line = lines.recv_timeout(PATIENCE).expect("the other process");
        if line.ends_with(wanted) {
            break;
        }
    };
    wait_for("HOLDING");
    assert!(forwarded(&name, &request(&["a.zip", "b.zip"])));
    wait_for("GOT 2");

    // Killed, as by a crash: whatever it leaves behind, the next launch takes over.
    drop(child);
    let (_primary, _received) = primary(&name);
}
