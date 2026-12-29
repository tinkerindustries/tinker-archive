//! What a front end tells the [`Sink`](super::Sink), and what it gets back.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use super::journal::Journal;
use super::plan::{Plan, plan_entry};
use crate::archive::Archive;
use crate::entry::{Entry, EntryPath};
use crate::error::{Error, Limit};

/// Most failures kept in a [`Report`] with their details; the rest are counted.
pub(super) const MAX_FAILURES: usize = 10_000;

/// What to do when something is already at an entry's path.
///
/// It applies the same way to things that were there before and to two entries
/// of one archive, in archive order. A folder is never replaced by a file, nor a
/// file by a folder: then only `Skip` and, for a file entry, `Rename` help. An
/// entry for a folder that already exists merges with it.
#[derive(Clone, Default)]
pub enum Overwrite {
    /// Report the entry as failed and keep what is there.
    #[default]
    Fail,
    /// Keep what is there, without reporting an error.
    Skip,
    /// Replace it, once the new file is complete.
    Replace,
    /// Keep it and write the entry as `name (1).ext`.
    Rename,
    /// Ask, one file at a time.
    Ask(Arc<dyn ConflictResolver>),
}

impl std::fmt::Debug for Overwrite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Fail => "Fail",
            Self::Skip => "Skip",
            Self::Replace => "Replace",
            Self::Rename => "Rename",
            Self::Ask(_) => "Ask",
        })
    }
}

/// A file or link in the way of an entry.
#[derive(Debug)]
pub struct Conflict<'a> {
    /// What is there, under the destination as it was given: a relative
    /// destination gives a relative path.
    pub path: &'a Path,
    /// Its size.
    pub existing_size: u64,
    /// Its modification time.
    pub existing_modified: Option<SystemTime>,
    /// The entry's path in the archive.
    pub entry_path: &'a str,
    /// The entry's size, if the archive records it.
    pub entry_size: Option<u64>,
    /// The entry's modification time.
    pub entry_modified: Option<SystemTime>,
}

/// The answer to a [`Conflict`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    /// Keep what is there.
    Skip,
    /// Replace it.
    Replace,
    /// Write the entry under another name.
    Rename,
    /// Stop the whole job.
    Cancel,
}

/// Answers conflicts under [`Overwrite::Ask`].
///
/// Calls come one at a time, from whichever thread is writing the entry; other
/// threads carry on. An answer for "all" is for the resolver to remember.
pub trait ConflictResolver: Send + Sync {
    /// Decides what to do about one file.
    fn resolve(&self, conflict: &Conflict<'_>) -> Resolution;
}

/// What became of one entry.
#[derive(Debug)]
pub enum EntryStatus<'a> {
    /// Extracted, or verified when testing. `output` is the path written, if
    /// any, relative to the destination: with [`Destination::Auto`] the
    /// destination is settled only at the end, in [`Report::destination`].
    /// Reported only if [`Observer::wants_all`].
    ///
    /// [`Destination::Auto`]: crate::Destination::Auto
    Done {
        /// Where it went.
        output: Option<&'a Path>,
    },
    /// Written under another name.
    Renamed {
        /// Where it went, relative to the destination.
        output: &'a Path,
    },
    /// Left alone because something was there.
    Skipped,
    /// Failed.
    Failed(&'a Error),
}

/// One entry's outcome.
#[derive(Debug)]
pub struct EntryEvent<'a> {
    /// [`Entry::index`](crate::Entry::index).
    pub index: u64,
    /// The entry's path as the archive gives it.
    pub path: &'a str,
    /// What happened.
    pub status: EntryStatus<'a>,
}

/// An entry that has taken the place of one the archive spells differently,
/// because the disk takes the two names for one: only one is left of them.
#[derive(Debug)]
pub struct Merged<'a> {
    /// [`Entry::index`](crate::Entry::index) of the later entry, which is what
    /// is left.
    pub index: u64,
    /// Its path as the archive gives it.
    pub path: &'a str,
    /// The earlier one, relative to the destination, as far as it is known.
    pub earlier: Option<&'a Path>,
}

/// Told about entries as they finish, from whichever thread finishes them.
pub trait Observer: Send + Sync {
    /// Failures, skips and renames always arrive; successes only if
    /// [`wants_all`](Self::wants_all).
    fn entry(&self, event: &EntryEvent<'_>);

    /// Whether to report entries that simply worked. It costs a little.
    fn wants_all(&self) -> bool {
        false
    }

    /// Extraction is starting again from the beginning, after a folder could not
    /// be moved: counts start again, and entries may be reported a second time.
    fn restarted(&self) {}

    /// Two entries that the archive tells apart have become one on disk, the
    /// later having replaced the earlier. An exact repeat of a path, as an
    /// updated tar has, is not reported.
    fn merged(&self, _merged: &Merged<'_>) {}
}

/// Bounds on one archive, measured on actual output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Most bytes of output in total.
    pub max_total_bytes: Option<u64>,
    /// Most entries.
    pub max_entries: Option<u64>,
    /// Most output bytes per compressed byte read.
    pub max_ratio: Option<u64>,
    /// The ratio is not checked until the output is larger than this, so that
    /// small and very repetitive archives are not refused.
    pub ratio_grace_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_total_bytes: None,
            max_entries: Some(5_000_000),
            // Just under what deflate can reach (about 1032), so that only
            // data that is nearly all repetition comes near it.
            max_ratio: Some(1000),
            ratio_grace_bytes: 1_000_000_000,
        }
    }
}

impl Limits {
    /// These limits without the one that `hit` says stopped a job, for a user
    /// who chooses to go on with that one archive. Other kinds of limit are not
    /// set here: for memory, give the job a larger
    /// [`MemoryBudget`](crate::MemoryBudget).
    pub fn lifted(&self, hit: &Limit) -> Self {
        let mut limits = *self;
        match hit {
            Limit::TotalBytes { .. } => limits.max_total_bytes = None,
            Limit::Entries { .. } => limits.max_entries = None,
            Limit::Ratio { .. } => limits.max_ratio = None,
            _ => {}
        }
        limits
    }

    /// No bounds at all.
    pub fn unlimited() -> Self {
        Self {
            max_total_bytes: None,
            max_entries: None,
            max_ratio: None,
            ratio_grace_bytes: 0,
        }
    }
}

/// How a [`Sink`](super::Sink) behaves.
#[derive(Clone, Default)]
pub struct SinkOptions {
    /// What to do about existing files.
    pub overwrite: Overwrite,
    /// Bounds on the output.
    pub limits: Limits,
    /// Size of the archive in bytes, if it is a file. The ratio limit is
    /// measured against what has been read of it, and never more than this.
    pub input_size: Option<u64>,
    /// The file whose download mark is copied to everything extracted.
    pub mark_from: Option<PathBuf>,
    /// Files that are never replaced, such as the archives being read.
    pub protected: Vec<PathBuf>,
    /// A folder in the archive, such as `a/b`, that paths are made relative to
    /// before [`strip_components`](Self::strip_components). What is not in it
    /// is left out. It is compared with the entries' paths byte for byte, so
    /// take it from an [`Entry::path`].
    pub relative_to: Option<EntryPath>,
    /// Leading folders to drop from each path. Entries with no more than this
    /// many components are left out.
    pub strip_components: usize,
    /// Told what happens to each entry.
    pub observer: Option<Arc<dyn Observer>>,
    /// Records what is made, so that it can be discarded or the job continued.
    /// Without one, nothing is kept for each file.
    pub journal: Option<Arc<Journal>>,
    /// Leave out the metadata macOS adds to archives, the entries marked
    /// [`Entry::macos_metadata`]. They are counted in
    /// [`Report::metadata_skipped`]. [`for_archive`](Self::for_archive) sets
    /// it; turn it off when the user says which entries to extract. Testing
    /// ignores it.
    pub skip_macos_metadata: bool,
}

impl SinkOptions {
    /// Default options, with what comes from the archive filled in.
    pub fn for_archive(archive: &dyn Archive) -> Self {
        Self {
            input_size: archive.input_size(),
            mark_from: archive.path().map(Path::to_owned),
            protected: archive.volumes(),
            skip_macos_metadata: true,
            ..Self::default()
        }
    }

    /// Where `entry` would go under the destination, going by these options and
    /// its name alone. `None` if it would be refused or left out.
    pub fn target_of(&self, entry: &Entry) -> Option<PathBuf> {
        match plan_entry(entry, self) {
            Plan::Go(planned) if !self.leaves_out(entry) => {
                Some(planned.components.iter().collect())
            }
            _ => None,
        }
    }

    /// Whether extraction leaves this entry out as macOS metadata.
    pub(crate) fn leaves_out(&self, entry: &Entry) -> bool {
        self.skip_macos_metadata && entry.macos_metadata
    }

    /// Whether the entry is not under [`relative_to`](Self::relative_to).
    pub(crate) fn outside(&self, entry: &Entry) -> bool {
        self.relative_to.is_some() && matches!(plan_entry(entry, self), Plan::LeftOut)
    }
}

impl std::fmt::Debug for SinkOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SinkOptions")
            .field("overwrite", &self.overwrite)
            .field("limits", &self.limits)
            .field("relative_to", &self.relative_to)
            .field("strip_components", &self.strip_components)
            .field("skip_macos_metadata", &self.skip_macos_metadata)
            .finish_non_exhaustive()
    }
}

/// One entry that did not work.
#[derive(Clone, Debug)]
pub struct Failure {
    /// [`Entry::index`](crate::Entry::index) of the entry.
    pub index: u64,
    /// Its path as the archive names it.
    pub path: String,
    /// What went wrong.
    pub error: Error,
}

/// The single item at the top of what was extracted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopLevel {
    /// Its name in the destination.
    pub name: OsString,
    /// Whether it is a folder.
    pub is_directory: bool,
}

/// What an extraction or test did.
#[derive(Clone, Debug, Default)]
pub struct Report {
    /// Files written, or verified when testing.
    pub files: u64,
    /// Folder entries handled.
    pub directories: u64,
    /// Symbolic links made.
    pub symlinks: u64,
    /// Hard links made.
    pub hardlinks: u64,
    /// Entries left alone because of the overwrite policy, or because a later
    /// entry took their place.
    pub skipped: u64,
    /// Entries written under another name.
    pub renamed: u64,
    /// Bytes of the files that were kept, or that passed a test. The limits
    /// count everything decoded, kept or not.
    pub bytes: u64,
    /// Number of entries that failed.
    pub failed: u64,
    /// The first failures, with their details.
    pub failures: Vec<Failure>,
    /// Entries outside [`SinkOptions::relative_to`], or with no components left
    /// after stripping.
    pub left_out: u64,
    /// Of `files`, `symlinks` and `hardlinks`, those that an earlier run with
    /// the same [`Journal`] had finished, and were left as they were.
    pub resumed: u64,
    /// Files and links left out as macOS metadata.
    pub metadata_skipped: u64,
    /// Entries that replaced one the archive spells differently, as `name` does
    /// `Name` where the disk ignores case. See [`Observer::merged`]. What was
    /// replaced is not counted in `files`, `symlinks`, `hardlinks` or `bytes`,
    /// nor is what an exact repeat of a path replaced.
    pub merged: u64,
    /// When testing: entries that extraction would refuse as unsafe.
    pub unsafe_entries: u64,
    /// The folder that entry paths are relative to.
    pub destination: Option<PathBuf>,
    /// The one item at the top of it, if there is exactly one.
    pub top_level: Option<TopLevel>,
}

impl Report {
    /// Whether every entry worked. A job can still have failed as a whole.
    pub fn is_clean(&self) -> bool {
        self.failed == 0
    }

    /// Files and links that were kept.
    pub fn kept(&self) -> u64 {
        self.files + self.symlinks + self.hardlinks
    }
}
