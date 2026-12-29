//! Several jobs in one process: none may hold up another, nor take its names.

mod common;

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::fake::Fake;
use common::formats::{KINDS, items};
use common::*;
use engine::{
    Archive, Conflict, ConflictResolver, Destination, JobContext, JobPool, Outcome, Overwrite,
    Password, PasswordProvider, PasswordReply, PasswordRequest, Resolution, Selection, SinkOptions,
};
use tinker_archive_testkit::sevenz::{Coding, SevenZ};
use tinker_archive_testkit::zip::{Member as ZipMember, Zip};

/// Long enough for anything, short enough to fail rather than hang.
const PATIENCE: Duration = Duration::from_secs(30);

/// A person who is asked something and answers when the test says so.
struct Person {
    asked: Mutex<Sender<()>>,
    answer: Mutex<Receiver<()>>,
    times: AtomicU32,
    /// What they answer when asked for a password.
    password: &'static str,
}

impl Person {
    /// Returns the person, a receiver that hears each question and a sender
    /// that lets it be answered.
    fn new() -> (Arc<Self>, Receiver<()>, Sender<()>) {
        Self::knowing("secret")
    }

    fn knowing(password: &'static str) -> (Arc<Self>, Receiver<()>, Sender<()>) {
        let (asked, hear) = channel();
        let (answer, wait) = channel();
        let person = Arc::new(Self {
            asked: Mutex::new(asked),
            answer: Mutex::new(wait),
            times: AtomicU32::new(0),
            password,
        });
        (person, hear, answer)
    }

    fn consider(&self) {
        self.times.fetch_add(1, Ordering::Relaxed);
        self.asked.lock().unwrap().send(()).unwrap();
        self.answer
            .lock()
            .unwrap()
            .recv_timeout(PATIENCE)
            .expect("nobody else got on while this one waited");
    }
}

impl PasswordProvider for Person {
    fn password(&self, _: &PasswordRequest<'_>) -> PasswordReply {
        self.consider();
        PasswordReply::Password(Password::new(self.password))
    }
}

impl ConflictResolver for Person {
    fn resolve(&self, _: &Conflict<'_>) -> Resolution {
        self.consider();
        Resolution::Replace
    }
}

fn extract(
    archive: &mut dyn Archive,
    destination: &Destination,
    overwrite: Overwrite,
    job: &JobContext,
) -> Outcome {
    let mut options = SinkOptions::for_archive(archive);
    options.overwrite = overwrite;
    engine::extract(archive, destination, &Selection::All, options, job)
}

/// The pool has room for one job, so the second runs only if the first gives up
/// its place while it waits.
fn another_runs_while(first: impl FnOnce(JobContext) -> Outcome + Send, person: Person3) {
    let fixture = Fixture::new();
    let tar = Tar::new().file("a", "a");
    let path = fixture.archive("o.tar.gz", &tar.gz());
    runs_beside(&path, 64 << 20, first, person);
}

/// The same with the archive the second job extracts and the pool's budget.
fn runs_beside(
    second: &Path,
    budget: u64,
    first: impl FnOnce(JobContext) -> Outcome + Send,
    person: Person3,
) {
    let (hear, answer) = person;
    let pool = JobPool::new(1, 2, budget);
    let (job, place) = pool.admit(JobContext::new()).unwrap();
    std::thread::scope(|scope| {
        let waiting = scope.spawn(move || {
            let outcome = first(job);
            drop(place);
            outcome
        });
        hear.recv_timeout(PATIENCE).expect("a question");

        let other = Fixture::new();
        let (job, _place) = pool.admit(JobContext::new()).unwrap();
        // All of the budget is there for it.
        assert!(job.memory().try_reserve(budget).is_some());
        assert!(other.run_with(second, &job, |_| {}).is_success());

        answer.send(()).unwrap();
        let outcome = waiting.join().unwrap();
        assert!(outcome.is_success(), "{outcome:?}");
    });
}

type Person3 = (Receiver<()>, Sender<()>);

#[test]
fn a_password_prompt_holds_up_no_other_job() {
    let fixture = Fixture::new();
    let out = fixture.out();
    let (person, hear, answer) = Person::new();
    another_runs_while(
        move |job| {
            let job = job.with_password_provider(person);
            let mut fake = Fake::new().file("f", "f");
            fake.password = Some("secret");
            // What it holds while waiting is not the others' concern.
            let _held = job.memory().reserve(48 << 20, job.cancel_token());
            extract(&mut fake, &Destination::Folder(out), Overwrite::Fail, &job)
        },
        (hear, answer),
    );
    assert_eq!(fixture.read("f"), "f");
}

#[test]
fn a_question_about_a_file_holds_up_no_other_job() {
    for kind in &KINDS {
        let fixture = Fixture::new();
        fixture.existing("f", "old");
        let path = fixture.archive(
            &format!("q{}", kind.extension),
            &(kind.build)(&items(&["f"])),
        );
        let out = fixture.out();
        let (person, hear, answer) = Person::new();
        another_runs_while(
            move |job| {
                let mut archive = engine::open(&path, &job).unwrap();
                let ask = Overwrite::Ask(person);
                extract(archive.as_mut(), &Destination::Folder(out), ask, &job)
            },
            (hear, answer),
        );
        assert_eq!(fixture.read("f"), "f", "{}", kind.name);
    }
}

/// Real archives ask from inside their own reading: ZIP per entry, 7z for the
/// data or for the names.
#[test]
fn a_password_prompt_for_an_archive_holds_up_no_other_job() {
    let zip = |member: ZipMember| Zip::new().member(member.data("f")).finish();
    let chain = [Coding::Lzma2, Coding::Aes("secret")];
    let sevenz = || SevenZ::new().file(&chain, "f", "f");
    let archives = [
        ("aes.zip", zip(ZipMember::new("f").aes("secret", 3, 2))),
        ("old.zip", zip(ZipMember::new("f").zipcrypto("secret"))),
        ("data.7z", sevenz().build()),
        ("names.7z", sevenz().header_coding(&chain).build()),
    ];
    for (name, bytes) in archives {
        let fixture = Fixture::new();
        let path = fixture.archive(name, &bytes);
        let out = fixture.out();
        let (person, hear, answer) = Person::new();
        another_runs_while(
            move |job| {
                let job = job.with_password_provider(person);
                let mut archive = engine::open(&path, &job).unwrap();
                extract(
                    archive.as_mut(),
                    &Destination::Folder(out),
                    Overwrite::Fail,
                    &job,
                )
            },
            (hear, answer),
        );
        assert_eq!(fixture.read("f"), "f", "{name}");
    }
}

/// UnRAR runs one job at a time, and none of them may be in it while a person
/// is being asked.
#[cfg(feature = "rar")]
#[test]
fn a_rar_that_waits_for_an_answer_holds_up_no_other_rar() {
    let sample = |name: &str| {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/rar/libarchive")
            .join(format!("test_read_format_rar{name}.rar"))
    };
    let other = sample("5_multiple_files_solid");

    // Room for PPMd, which a RAR of version 4 may turn to at any point.
    let budget = 512 << 20;
    // A password for the data, and one for the names.
    for (name, password) in [
        ("4_encrypted_filenames", "password"),
        ("_encryption_data", "12345678"),
        ("_encryption_header", "12345678"),
    ] {
        let fixture = Fixture::new();
        let path = sample(name);
        let out = fixture.out();
        let (person, hear, answer) = Person::knowing(password);
        runs_beside(
            &other,
            budget,
            move |job| {
                let job = job.with_password_provider(person);
                let mut archive = engine::open(&path, &job).unwrap();
                extract(
                    archive.as_mut(),
                    &Destination::Folder(out),
                    Overwrite::Fail,
                    &job,
                )
            },
            (hear, answer),
        );
    }

    // A question about a file.
    let path = sample("5_solid");
    let fixture = Fixture::new();
    // One file in the way, so one question.
    fixture.existing("test.bin", "mine");
    let out = fixture.out();
    let (person, hear, answer) = Person::new();
    let asked = person.clone();
    runs_beside(
        &other,
        budget,
        move |job| {
            let mut archive = engine::open(&path, &job).unwrap();
            let ask = Overwrite::Ask(person);
            extract(archive.as_mut(), &Destination::Folder(out), ask, &job)
        },
        (hear, answer),
    );
    assert_eq!(asked.times.load(Ordering::Relaxed), 1);
    assert_ne!(fs::read(fixture.out().join("test.bin")).unwrap(), b"mine");
}

#[test]
fn a_password_that_worked_is_not_asked_for_again() {
    let fixture = Fixture::new();
    let (person, hear, answer) = Person::new();
    answer.send(()).unwrap();
    let job = JobContext::new().with_password_provider(person.clone());
    let mut fake = Fake::new().file("f", "f");
    fake.password = Some("secret");
    let destination = Destination::Folder(fixture.out());
    assert!(extract(&mut fake, &destination, Overwrite::Fail, &job).is_success());
    hear.recv_timeout(PATIENCE).unwrap();
    let again = job.again();
    assert!(extract(&mut fake, &destination, Overwrite::Replace, &again).is_success());
    assert_eq!(person.times.load(Ordering::Relaxed), 1);
}

#[test]
fn jobs_at_the_same_time_take_different_names() {
    for kind in &KINDS {
        for packed in [items(&["n"]), items(&["n/", "n/a"]), items(&["a", "b"])] {
            let fixture = Fixture::new();
            let path = fixture.archive(&format!("n{}", kind.extension), &(kind.build)(&packed));
            let destination = Destination::Unused {
                base: fixture.out(),
                folder: "n".into(),
                always_folder: false,
            };
            std::thread::scope(|scope| {
                let jobs: Vec<_> = (0..6)
                    .map(|_| {
                        scope.spawn(|| {
                            let job = JobContext::new();
                            let mut archive = engine::open(&path, &job).unwrap();
                            extract(archive.as_mut(), &destination, Overwrite::Fail, &job)
                        })
                    })
                    .collect();
                for job in jobs {
                    let outcome = job.join().unwrap();
                    assert!(outcome.is_success(), "{}: {outcome:?}", kind.name);
                }
            });
            assert_eq!(fs::read_dir(fixture.out()).unwrap().count(), 6);
        }
    }
}
