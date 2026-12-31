//! What a window is showing: one value per window, which is one of the rows of docs/design/gui.md, section 12.
//!
//! Each variant carries only what its row needs, so that a state which the table does not have cannot be written
//! down: there is no selection while a job runs, no password question over a finished job, and no `Delete those
//! files` where there is no job that could have made any.
//!
//! [`crate::label`] turns a state into what the window says. The list, the search and the tick boxes are the
//! [`crate::model::RowsModel`]'s, and Settings and About are sheets that lie over any state.

use crate::text::PathText;

/// An archive's name, cleaned, with the extension that is never cut off.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Name {
    pub stem: String,
    pub ext: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum WindowState {
    Empty {
        folder_dropped: bool,
    },
    /// One archive.
    Archive {
        name: Name,
        stage: Stage,
        /// A folder was dropped, and nothing has happened since.
        folder_dropped: bool,
    },
    /// Several archives in one window.
    Batch {
        archives: u64,
        stage: BatchStage,
    },
}

/// Where files go.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Destination {
    pub path: PathText,
    /// The name that would have been used is taken.
    pub taken: Option<Taken>,
    /// The setting `Ask me each time`: there is no folder to show yet.
    pub ask: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Taken {
    pub name: String,
    /// A single file: it cannot be merged into, so there is no `Use that one`.
    pub is_file: bool,
}

/// What a complete listing, or as much of one as there is, has in it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listing {
    /// `ZIP`, `tar.gz` and so on.
    pub format: &'static str,
    /// Files that `Extract all` would write.
    pub files: u64,
    /// Their size, if the archive says.
    pub unpacked: Option<u64>,
    /// Some of them need a password.
    pub locked: bool,
    /// Entries that can never be extracted.
    pub unsafe_items: u64,
    /// No entries at all.
    pub empty: bool,
    pub problem: Option<ListProblem>,
}

/// Why a listing is shorter than the archive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListProblem {
    Damaged,
    Limit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selected {
    /// Top-most things selected.
    pub items: u64,
    pub bytes: Option<u64>,
    pub one_is_a_file: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stage {
    /// The listing has not started to arrive.
    Opening {
        /// It has taken over 150ms.
        slow: bool,
        to: Destination,
        /// The names are encrypted.
        password: Option<PasswordQuestion>,
    },
    /// Rows are arriving from an archive that must be read to be listed.
    Reading {
        files: u64,
        /// The part of the file read.
        read: Option<f32>,
        /// It has taken over a second.
        slow: bool,
        to: Destination,
        selected: Option<Selected>,
    },
    Browsing {
        listing: Listing,
        to: Destination,
        selected: Option<Selected>,
        /// Asked after `Extract` was pressed and before anything is written.
        question: Option<Preflight>,
        /// What the facts say instead, after rows were dragged.
        drag: Option<DragNote>,
    },
    /// The names are encrypted and no password was given.
    Locked {
        format: &'static str,
    },
    Running(Running),
    Finished(Finished),
    Cancelled {
        done: u64,
        total: Option<u64>,
        /// The job made something that can be deleted.
        created: bool,
        to: Destination,
    },
    /// Finished, with entries that failed.
    Problems(Problems),
    DiskFull {
        disk: String,
        done: u64,
        total: Option<u64>,
        progress: Option<f32>,
        created: bool,
        to: Destination,
    },
    /// The engine stopped at one of its limits.
    Limit {
        done: u64,
        created: bool,
        question: LimitQuestion,
        to: Destination,
    },
    NotWritable {
        folder: String,
        to: Destination,
    },
    RemoveFailed {
        path: String,
        message: String,
        to: Destination,
    },
    CantOpen(Page),
    MissingPart {
        part: Option<u32>,
        file: String,
    },
    /// The archive was moved or deleted while it was open. The list stays.
    Removed,
}

/// A page in place of the contents.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    pub heading: String,
    pub body: String,
    pub hint: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Running {
    pub done: u64,
    pub total: Option<u64>,
    /// Seconds.
    pub left: Option<u64>,
    /// `None` when the total is unknown.
    pub progress: Option<f32>,
    pub phase: Phase,
    pub to: Destination,
    pub question: Option<JobQuestion>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    /// Other jobs have the threads.
    Waiting,
    #[default]
    Going,
    /// Cancelled over 300ms ago.
    Stopping,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finished {
    pub files: u64,
    pub already_there: u64,
    pub links_refused: u64,
    /// The name, when exactly one file was asked for.
    pub single: Option<String>,
    pub to: Destination,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problems {
    pub files: u64,
    pub total: u64,
    pub problems: u64,
    /// The archive is damaged and the job stopped there.
    pub damaged: bool,
    /// Why, when exactly one file was asked for.
    pub single: Option<String>,
    pub to: Destination,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasswordQuestion {
    pub heading: String,
    pub body: String,
    /// The last one did not work: what to say.
    pub wrong: Option<&'static str>,
    /// In a window of several archives.
    pub several: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClashQuestion {
    /// Counted before starting.
    All {
        files: u64,
        others: u64,
        folder: String,
        example: String,
    },
    /// Found part-way.
    One {
        file: String,
        folder: String,
        example: String,
    },
}

/// Asked before anything is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Preflight {
    Clash(ClashQuestion),
    /// For what is being staged to be dragged out.
    Password(PasswordQuestion),
    LowSpace {
        disk: String,
        needed: u64,
        free: u64,
    },
}

/// How a drag out of the window stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragNote {
    /// This many items are being staged.
    Getting(u64),
    /// Staged, after the button was let go.
    Ready,
    TooLarge,
    Failed,
}

/// Asked by a running job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobQuestion {
    Password(PasswordQuestion),
    Clash(ClashQuestion),
    /// The window is being closed.
    Close {
        folder: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitQuestion {
    /// Unpacked bytes, out of this many of the archive.
    Output {
        input: u64,
        output: u64,
        /// Seen from the declared sizes, before anything was written.
        ahead: bool,
    },
    Entries {
        max: u64,
    },
    Records,
    Memory {
        needed: u64,
        allowed: u64,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum BatchStage {
    Ready {
        files: u64,
        unpacked: Option<u64>,
        /// One folder for all, if it was chosen.
        to: Option<Destination>,
        /// Asked before anything is written, or for an archive whose file names are locked.
        question: Option<Preflight>,
    },
    Running {
        /// Which archive, from 1, and of how many.
        current: u64,
        total: u64,
        progress: Option<f32>,
        phase: Phase,
        to: Option<Destination>,
        question: Option<JobQuestion>,
    },
    Done {
        extracted: u64,
        total: u64,
        problems: u64,
        to: Option<Destination>,
    },
    Cancelled {
        done: u64,
        created: bool,
        to: Option<Destination>,
    },
}

impl WindowState {
    /// Whether engine work that writes is going on, which closing the window would stop.
    pub fn running(&self) -> bool {
        matches!(
            self,
            Self::Archive {
                stage: Stage::Running(_),
                ..
            } | Self::Batch {
                stage: BatchStage::Running { .. },
                ..
            }
        )
    }
}
