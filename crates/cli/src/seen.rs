//! What the selection learns about the entries as the engine shows them to it.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use tinker_archive_core::{Entry, EntryKind, Selection};

use crate::pattern::Matcher;
use crate::text::{safe, safe_bytes};

#[derive(Default)]
pub struct Seen {
    /// One more than the highest index shown.
    entries: AtomicU64,
    selected: AtomicBool,
    /// The bytes of the names that are not UTF-8.
    raw: Mutex<HashMap<u64, Box<[u8]>>>,
    /// The folders, noted only for `-v`.
    directories: Mutex<HashSet<u64>>,
    note_directories: bool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

impl Seen {
    pub fn new(note_directories: bool) -> Self {
        Self {
            note_directories,
            ..Self::default()
        }
    }

    /// Notes `entry` and says whether it is wanted.
    pub fn select(&self, matcher: &Matcher, entry: &Entry) -> bool {
        self.entries.fetch_max(entry.index + 1, Ordering::Relaxed);
        if !entry.path.is_exact() {
            lock(&self.raw).insert(entry.index, entry.path.raw().into());
        }
        if self.note_directories && entry.kind == EntryKind::Directory {
            lock(&self.directories).insert(entry.index);
        }
        let wanted = matcher.selects(entry.path.as_str());
        if wanted {
            self.selected.store(true, Ordering::Relaxed);
        }
        wanted
    }

    pub fn selection(self: &Arc<Self>, matcher: &Arc<Matcher>) -> Selection {
        let (seen, matcher) = (self.clone(), matcher.clone());
        Selection::Filter(Arc::new(move |entry| seen.select(&matcher, entry)))
    }

    /// The archive has entries, and none of them was wanted.
    pub fn nothing_selected(&self) -> bool {
        !self.is_empty() && !self.selected.load(Ordering::Relaxed)
    }

    pub fn is_empty(&self) -> bool {
        self.entries.load(Ordering::Relaxed) == 0
    }

    pub fn is_directory(&self, index: u64) -> bool {
        lock(&self.directories).contains(&index)
    }

    /// The name of an entry as it is printed.
    pub fn shown(&self, index: u64, path: &str) -> String {
        match lock(&self.raw).get(&index) {
            Some(raw) => safe_bytes(raw),
            None => safe(path),
        }
    }
}

/// An entry's path as JSON has it: `/` between names and none at the end.
pub fn json_path(path: &str) -> String {
    let path = if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    };
    path.trim_end_matches('/').to_owned()
}
