//! The source's side of XDND, version 5: what to say to which window, and when. [`x11`](super::x11) sends and hears it.
//! <https://www.freedesktop.org/wiki/Specifications/XDND/>

use std::time::{Duration, Instant};

use crate::dragout::DragEnd;

/// The version spoken, and the oldest that a target may speak.
pub const VERSION: u32 = 5;
pub const OLDEST: u32 = 3;
/// How long a target may take to say whether it takes the files, before it counts as saying no.
const ANSWER: Duration = Duration::from_secs(2);
/// How long a target may take to fetch them after the drop.
const FINISH: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub window: u32,
    /// The window that hears for it, which is most often itself.
    pub hears: u32,
    pub version: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Say {
    Enter,
    Position(i16, i16),
    Leave,
    Drop,
}

/// What the messages have in common.
#[derive(Clone, Copy, Debug)]
pub struct Source {
    pub window: u32,
    /// The atoms of `text/uri-list` and `XdndActionCopy`.
    pub files: u32,
    pub copy: u32,
}

impl Source {
    /// The five numbers of a message.
    pub fn message(&self, target: Target, say: Say, time: u32) -> [u32; 5] {
        match say {
            Say::Enter => [
                self.window,
                target.version.min(VERSION) << 24,
                self.files,
                0,
                0,
            ],
            Say::Position(x, y) => {
                let at =
                    u32::from(x.max(0).unsigned_abs()) << 16 | u32::from(y.max(0).unsigned_abs());
                [self.window, 0, at, time, self.copy]
            }
            Say::Leave => [self.window, 0, 0, 0, 0],
            Say::Drop => [self.window, 0, time, 0, 0],
        }
    }
}

/// One drag. It is told what happens, and [`Drag::next`] says what to send for as long as there is something.
#[derive(Debug, Default)]
pub struct Drag {
    /// What is under the pointer.
    over: Option<Target>,
    at: (i16, i16),
    /// The target that knows of the drag, and where it thinks the pointer is.
    told: Option<Target>,
    told_at: Option<(i16, i16)>,
    /// Since when it has owed an answer.
    asked: Option<Instant>,
    accepted: bool,
    released: bool,
    cancelled: bool,
    dropped: Option<Instant>,
    end: Option<DragEnd>,
}

impl Drag {
    pub fn moved(&mut self, over: Option<Target>, at: (i16, i16)) {
        if !self.released {
            (self.over, self.at) = (over, at);
        }
    }

    pub fn released(&mut self) {
        self.released = true;
    }

    pub fn is_released(&self) -> bool {
        self.released
    }

    pub fn cancel(&mut self) {
        self.cancelled = true;
    }

    /// `XdndStatus`, with the window it says it is from.
    pub fn status(&mut self, from: u32, accepted: bool) {
        if self.is_from(from) && self.dropped.is_none() {
            self.asked = None;
            self.accepted = accepted;
        }
    }

    /// `XdndFinished`. Before version 5 it does not say whether the files were taken.
    pub fn finished(&mut self, from: u32, taken: bool) {
        if self.dropped.is_some() && self.is_from(from) {
            let known = self.told.is_some_and(|target| target.version >= 5);
            self.end.get_or_insert(if taken || !known {
                DragEnd::Dropped
            } else {
                DragEnd::Failed
            });
        }
    }

    fn is_from(&self, window: u32) -> bool {
        self.told
            .is_some_and(|target| target.window == window || target.hears == window)
    }

    /// How it ended, once [`Drag::next`] has nothing more to say.
    pub fn end(&self) -> Option<DragEnd> {
        self.end
    }

    pub fn next(&mut self, now: Instant) -> Option<(Target, Say)> {
        if self.end.is_some() {
            return None;
        }
        if let Some(since) = self.dropped {
            if now.duration_since(since) >= FINISH {
                self.end = Some(DragEnd::Failed);
            }
            return None;
        }
        if self.cancelled || (self.told.is_some() && self.told != self.over) {
            if let Some(old) = self.told.take() {
                return Some((old, Say::Leave));
            }
            self.end = Some(DragEnd::Cancelled);
            return None;
        }
        let Some(target) = self.over else {
            if self.released {
                self.end = Some(DragEnd::Cancelled);
            }
            return None;
        };
        if self.told.is_none() {
            self.told = Some(target);
            (self.told_at, self.asked, self.accepted) = (None, None, false);
            return Some((target, Say::Enter));
        }
        if let Some(since) = self.asked {
            if now.duration_since(since) < ANSWER {
                return None;
            }
            (self.asked, self.accepted) = (None, false);
        }
        if self.told_at != Some(self.at) {
            (self.told_at, self.asked) = (Some(self.at), Some(now));
            return Some((target, Say::Position(self.at.0, self.at.1)));
        }
        if !self.released {
            return None;
        }
        if self.accepted {
            self.dropped = Some(now);
            return Some((target, Say::Drop));
        }
        self.cancelled = true;
        self.next(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Target = Target {
        window: 10,
        hears: 10,
        version: 5,
    };
    const B: Target = Target {
        window: 20,
        hears: 21,
        version: 4,
    };

    fn said(drag: &mut Drag, now: Instant) -> Vec<(u32, Say)> {
        std::iter::from_fn(|| drag.next(now))
            .take(10)
            .map(|(target, say)| (target.window, say))
            .collect()
    }

    /// A drag that `target` has accepted.
    fn accepted(target: Target, now: Instant) -> Drag {
        let mut drag = Drag::default();
        drag.moved(Some(target), (1, 1));
        said(&mut drag, now);
        drag.status(target.window, true);
        drag
    }

    #[test]
    fn a_drop_goes_from_enter_to_finished() {
        let now = Instant::now();
        let mut drag = Drag::default();
        drag.moved(None, (0, 0));
        assert_eq!(said(&mut drag, now), []);
        drag.moved(Some(A), (5, 6));
        assert_eq!(
            said(&mut drag, now),
            [(10, Say::Enter), (10, Say::Position(5, 6))]
        );
        // One question at a time, and only the last place matters.
        drag.moved(Some(A), (7, 8));
        drag.moved(Some(A), (9, 9));
        assert_eq!(said(&mut drag, now), []);
        drag.status(10, true);
        assert_eq!(said(&mut drag, now), [(10, Say::Position(9, 9))]);
        // The button is let go before the answer.
        drag.released();
        assert_eq!(said(&mut drag, now), []);
        drag.status(10, true);
        assert_eq!(said(&mut drag, now), [(10, Say::Drop)]);
        assert_eq!(drag.end(), None);
        drag.finished(99, true);
        assert_eq!(drag.end(), None);
        drag.finished(10, true);
        assert_eq!(drag.end(), Some(DragEnd::Dropped));
        assert_eq!(said(&mut drag, now), []);
    }

    #[test]
    fn moving_between_windows_leaves_the_first() {
        let now = Instant::now();
        let mut drag = accepted(A, now);
        drag.moved(Some(B), (2, 2));
        assert_eq!(
            said(&mut drag, now),
            [
                (10, Say::Leave),
                (20, Say::Enter),
                (20, Say::Position(2, 2))
            ]
        );
        // The first one's answer comes late.
        drag.status(10, true);
        drag.released();
        assert_eq!(said(&mut drag, now), []);
        drag.status(21, false);
        assert_eq!(said(&mut drag, now), [(20, Say::Leave)]);
        assert_eq!(drag.end(), Some(DragEnd::Cancelled));
    }

    #[test]
    fn letting_go_over_nothing_cancels() {
        let now = Instant::now();
        let mut drag = accepted(A, now);
        drag.moved(None, (3, 3));
        drag.released();
        assert_eq!(said(&mut drag, now), [(10, Say::Leave)]);
        assert_eq!(drag.end(), Some(DragEnd::Cancelled));

        let mut drag = Drag::default();
        drag.released();
        assert_eq!(said(&mut drag, now), []);
        assert_eq!(drag.end(), Some(DragEnd::Cancelled));
    }

    #[test]
    fn escape_cancels_even_over_a_target() {
        let now = Instant::now();
        let mut drag = accepted(A, now);
        drag.cancel();
        assert_eq!(said(&mut drag, now), [(10, Say::Leave)]);
        assert_eq!(drag.end(), Some(DragEnd::Cancelled));
        drag.finished(10, true);
        assert_eq!(drag.end(), Some(DragEnd::Cancelled));
    }

    #[test]
    fn a_target_that_never_answers_is_given_up() {
        let now = Instant::now();
        let mut drag = Drag::default();
        drag.moved(Some(A), (1, 1));
        said(&mut drag, now);
        drag.released();
        assert_eq!(said(&mut drag, now + ANSWER / 2), []);
        assert_eq!(drag.end(), None);
        assert_eq!(said(&mut drag, now + ANSWER), [(10, Say::Leave)]);
        assert_eq!(drag.end(), Some(DragEnd::Cancelled));
    }

    #[test]
    fn a_target_that_never_finishes_may_still_have_the_files() {
        let now = Instant::now();
        let mut drag = accepted(A, now);
        drag.released();
        assert_eq!(said(&mut drag, now), [(10, Say::Drop)]);
        drag.status(10, false);
        assert_eq!(said(&mut drag, now + FINISH / 2), []);
        assert_eq!(drag.end(), None);
        assert_eq!(said(&mut drag, now + FINISH), []);
        assert_eq!(drag.end(), Some(DragEnd::Failed));
    }

    #[test]
    fn only_version_5_can_say_that_it_took_nothing() {
        let now = Instant::now();
        for (target, end) in [(A, DragEnd::Failed), (B, DragEnd::Dropped)] {
            let mut drag = accepted(target, now);
            drag.released();
            said(&mut drag, now);
            drag.finished(target.hears, false);
            assert_eq!(drag.end(), Some(end));
        }
    }

    #[test]
    fn messages_have_the_numbers_of_the_specification() {
        let source = Source {
            window: 7,
            files: 100,
            copy: 200,
        };
        assert_eq!(source.message(A, Say::Enter, 9), [7, 5 << 24, 100, 0, 0]);
        assert_eq!(source.message(B, Say::Enter, 9)[1], 4 << 24);
        let newer = Target { version: 9, ..A };
        assert_eq!(source.message(newer, Say::Enter, 9)[1], 5 << 24);
        assert_eq!(
            source.message(A, Say::Position(258, 3), 9),
            [7, 0, 0x0102_0003, 9, 200]
        );
        assert_eq!(source.message(A, Say::Position(-1, -1), 9)[2], 0);
        assert_eq!(source.message(A, Say::Leave, 9), [7, 0, 0, 0, 0]);
        assert_eq!(source.message(A, Say::Drop, 9), [7, 0, 9, 0, 0]);
    }
}
