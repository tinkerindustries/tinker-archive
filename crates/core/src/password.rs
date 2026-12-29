//! Passwords. Nothing here logs one or puts one in an error.

use std::path::Path;
use std::sync::{Arc, Mutex, TryLockError};

use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::job::CancelToken;
use crate::pool::Seat;
use crate::util::lock;

/// A password. Its memory is cleared on drop, its `Debug` output does not show
/// it, and it has no `Display`.
#[derive(Clone, PartialEq, Eq)]
pub struct Password(Zeroizing<String>);

impl Password {
    /// Wraps a password.
    pub fn new(password: impl Into<String>) -> Self {
        Self(Zeroizing::new(password.into()))
    }

    /// The password itself. Never log it or put it in an error message.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Password(***)")
    }
}

/// Why a password did not work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejection {
    /// The format can tell that the password is wrong.
    Wrong,
    /// The password is wrong or the data is damaged; the format cannot say.
    MaybeWrong,
}

/// What trying a password led to. See [`JobContext::unlock`](crate::JobContext::unlock).
pub enum Trial<T> {
    /// It works. The value is handed back to the caller.
    Opened(T),
    /// It does not.
    Rejected(Rejection),
}

/// What a [`PasswordProvider`] is asked for.
#[derive(Debug)]
pub struct PasswordRequest<'a> {
    /// The archive being read.
    pub archive: &'a Path,
    /// The encrypted entry, or `None` for the archive's headers.
    pub entry: Option<&'a str>,
    /// Which question this is for the archive, counting from 1.
    pub attempt: u32,
    /// Why the last password tried for this did not work, if one was tried.
    pub previous: Option<Rejection>,
}

/// The answer to a [`PasswordRequest`].
#[derive(Debug)]
pub enum PasswordReply {
    /// Try this one.
    Password(Password),
    /// There are no more. Nothing further is asked for this archive.
    GiveUp,
    /// Stop the whole job.
    Cancel,
}

/// Supplies passwords: a prompt in a front end, or a list.
pub trait PasswordProvider: Send + Sync {
    /// Answers one request.
    fn password(&self, request: &PasswordRequest<'_>) -> PasswordReply;

    /// Told when a password opened something, so that a front end can try it
    /// first on the next archive.
    fn accepted(&self, _password: &Password) {}
}

/// A provider that offers one password, once.
impl PasswordProvider for Password {
    fn password(&self, request: &PasswordRequest<'_>) -> PasswordReply {
        if request.attempt == 1 {
            PasswordReply::Password(self.clone())
        } else {
            PasswordReply::GiveUp
        }
    }
}

/// The passwords of one job.
#[derive(Clone, Default)]
pub(crate) struct Passwords {
    provider: Option<Arc<dyn PasswordProvider>>,
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    /// Every password offered so far, in that order. One that was wrong for one
    /// entry may be what another needs.
    offered: Vec<Password>,
    asked: u32,
    gave_up: bool,
}

impl std::fmt::Debug for Passwords {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Passwords")
            .field("has_provider", &self.provider.is_some())
            .finish()
    }
}

impl Passwords {
    pub(crate) fn new(provider: Arc<dyn PasswordProvider>) -> Self {
        Self {
            provider: Some(provider),
            state: Arc::default(),
        }
    }

    /// The same provider and the passwords it has offered, with nothing asked yet. Its
    /// own lock, so that it never waits for a question of this one.
    pub(crate) fn again(&self) -> Self {
        // The lock is held while a question is open, and this must not wait.
        let offered = match self.state.try_lock() {
            Ok(state) => state.offered.clone(),
            Err(TryLockError::Poisoned(state)) => state.into_inner().offered.clone(),
            Err(TryLockError::WouldBlock) => Vec::new(),
        };
        Self {
            provider: self.provider.clone(),
            state: Arc::new(Mutex::new(State {
                offered,
                ..State::default()
            })),
        }
    }

    pub(crate) fn unlock<T>(
        &self,
        cancel: &CancelToken,
        seat: Option<&Seat>,
        archive: &Path,
        entry: Option<&str>,
        mut try_password: impl FnMut(&Password) -> Result<Trial<T>>,
    ) -> Result<T> {
        let mut tried = 0;
        let mut previous = None;
        let failed = |previous: Option<Rejection>| match previous {
            None => Error::PasswordRequired,
            Some(rejection) => Error::WrongPassword {
                certain: rejection == Rejection::Wrong,
            },
        };
        loop {
            cancel.check()?;
            // Outside the lock, so that workers try known passwords side by side.
            let known: Vec<Password> = lock(&self.state).offered[tried..].to_vec();
            for password in &known {
                tried += 1;
                match try_password(password)? {
                    Trial::Opened(value) => return Ok(value),
                    Trial::Rejected(rejection) => previous = Some(rejection),
                }
            }

            let Some(provider) = &self.provider else {
                return Err(failed(previous));
            };
            // Held while asking and trying, so that only one question is open
            // at a time and the others then get its answer.
            let mut state = lock(&self.state);
            if state.offered.len() > tried {
                continue;
            }
            if state.gave_up {
                return Err(failed(previous));
            }
            state.asked += 1;
            let request = PasswordRequest {
                archive,
                entry,
                attempt: state.asked,
                previous,
            };
            // Other jobs of a pool go on while the question is open.
            let asking = seat.map(Seat::asking);
            let reply = provider.password(&request);
            drop(asking);
            match reply {
                PasswordReply::Password(password) => {
                    if !state.offered.contains(&password) {
                        state.offered.push(password.clone());
                        tried = state.offered.len();
                    }
                    match try_password(&password)? {
                        Trial::Opened(value) => {
                            provider.accepted(&password);
                            return Ok(value);
                        }
                        Trial::Rejected(rejection) => previous = Some(rejection),
                    }
                }
                PasswordReply::GiveUp => {
                    state.gave_up = true;
                    return Err(failed(previous));
                }
                PasswordReply::Cancel => {
                    cancel.cancel();
                    return Err(Error::Cancelled);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ErrorKind, JobContext};

    /// Answers from a list, and records what it was asked.
    #[derive(Default)]
    struct Script {
        answers: Mutex<Vec<&'static str>>,
        asked: Mutex<Vec<(u32, Option<Rejection>)>>,
        accepted: Mutex<Vec<String>>,
    }

    impl PasswordProvider for Script {
        fn password(&self, request: &PasswordRequest<'_>) -> PasswordReply {
            lock(&self.asked).push((request.attempt, request.previous));
            let mut answers = lock(&self.answers);
            match answers.first().copied() {
                None => PasswordReply::GiveUp,
                Some("^C") => PasswordReply::Cancel,
                Some(answer) => {
                    answers.remove(0);
                    PasswordReply::Password(Password::new(answer))
                }
            }
        }

        fn accepted(&self, password: &Password) {
            lock(&self.accepted).push(password.expose().to_owned());
        }
    }

    fn job(answers: &[&'static str]) -> (JobContext, Arc<Script>) {
        let script = Arc::new(Script {
            answers: Mutex::new(answers.to_vec()),
            ..Script::default()
        });
        (
            JobContext::new().with_password_provider(script.clone()),
            script,
        )
    }

    fn opens(right: &str) -> impl FnMut(&Password) -> Result<Trial<String>> {
        move |password| {
            Ok(if password.expose() == right {
                Trial::Opened(right.to_owned())
            } else {
                Trial::Rejected(Rejection::Wrong)
            })
        }
    }

    #[test]
    fn asks_until_one_works_then_reuses_it_silently() {
        let (job, script) = job(&["no", "yes", "other"]);
        let archive = Path::new("a.zip");
        assert_eq!(job.unlock(archive, None, opens("yes")).unwrap(), "yes");
        assert_eq!(job.unlock(archive, Some("f"), opens("yes")).unwrap(), "yes");
        // A second password for another entry.
        assert_eq!(
            job.unlock(archive, Some("g"), opens("other")).unwrap(),
            "other"
        );
        assert_eq!(
            *lock(&script.asked),
            [
                (1, None),
                (2, Some(Rejection::Wrong)),
                (3, Some(Rejection::Wrong))
            ]
        );
        assert_eq!(*lock(&script.accepted), ["yes", "other"]);
    }

    #[test]
    fn a_password_that_was_wrong_for_one_entry_is_tried_on_the_next() {
        let (job, script) = job(&["second", "first"]);
        let archive = Path::new("a.zip");
        assert_eq!(
            job.unlock(archive, Some("a"), opens("first")).unwrap(),
            "first"
        );
        assert_eq!(
            job.unlock(archive, Some("b"), opens("second")).unwrap(),
            "second"
        );
        assert_eq!(lock(&script.asked).len(), 2);
    }

    #[test]
    fn giving_up_and_cancelling() {
        let archive = Path::new("a.zip");
        let (none, _) = job(&[]);
        let error = none.unlock(archive, None, opens("x")).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::PasswordRequired);

        let (wrong, script) = job(&["no"]);
        let error = wrong.unlock(archive, None, opens("x")).unwrap_err();
        assert!(matches!(error, Error::WrongPassword { certain: true }));
        // Nothing more is asked after giving up, and every entry is told the
        // same.
        let error = wrong.unlock(archive, Some("f"), opens("x")).unwrap_err();
        assert!(matches!(error, Error::WrongPassword { certain: true }));
        assert_eq!(lock(&script.asked).len(), 2);

        let (cancel, _) = job(&["^C"]);
        let error = cancel.unlock(archive, None, opens("x")).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Cancelled);
        assert!(cancel.cancel_token().is_cancelled());

        let silent = JobContext::new();
        let error = silent.unlock(archive, None, opens("x")).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::PasswordRequired);
    }

    #[test]
    fn passwords_are_not_shown_by_debug() {
        let job = JobContext::new().with_password_provider(Arc::new(Password::new("hunter2")));
        job.unlock(Path::new("a.zip"), None, opens("hunter2"))
            .unwrap();
        let shown = format!("{job:?} {:?}", Password::new("hunter2"));
        assert!(!shown.contains("hunter2"), "{shown}");
    }
}
