//! The contents of an archive as a tree, built from the engine's listing, sorted and searched. All of this runs off
//! the UI thread; what the list shows is a [`Snapshot`], which [`crate::model::RowsModel`] reads.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::sync::Arc;
use std::time::SystemTime;

use tinker_archive_core::{Entry, EntryKind, SinkOptions, UnsafeReason};

use crate::text::{Changed, clean, fold, natural};
use crate::ui::SortColumn;

/// The parent of a top-level node.
pub const ROOT: u32 = u32::MAX;

/// One entry of a listing, ready to be put into the tree.
#[derive(Debug)]
pub struct Item {
    pub index: u64,
    /// Where extraction would put it. Empty when it is blocked.
    pub components: Vec<OsString>,
    pub blocked: Option<Blocked>,
    pub kind: Kind,
    pub size: Option<u64>,
    pub time: Option<SystemTime>,
    pub encrypted: bool,
    pub metadata: bool,
    /// A link's target.
    pub target: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Blocked {
    /// The path as the archive names it.
    pub name: String,
    pub reason: UnsafeReason,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Folder,
    File,
    Link,
}

/// Options that plan where each entry goes, with nothing left out, so that what is left out can be shown.
pub fn planning_options() -> SinkOptions {
    SinkOptions {
        skip_macos_metadata: false,
        ..SinkOptions::default()
    }
}

impl Item {
    /// Calls the engine's own rules for names. Not for the UI thread.
    pub fn new(entry: &Entry, options: &SinkOptions) -> Self {
        let components: Vec<OsString> = match options.target_of(entry) {
            Some(path) => path.iter().map(OsStr::to_owned).collect(),
            None => Vec::new(),
        };
        let blocked = entry.unsafe_reason().map(|reason| Blocked {
            name: entry.path.as_str().to_owned(),
            reason,
        });
        let (kind, target) = match &entry.kind {
            EntryKind::Directory => (Kind::Folder, None),
            EntryKind::Symlink(target) | EntryKind::Hardlink(target) => {
                (Kind::Link, Some(target.as_str().to_owned()))
            }
            _ => (Kind::File, None),
        };
        Self {
            index: entry.index,
            components,
            blocked,
            kind,
            size: entry.size,
            time: entry.modified,
            encrypted: entry.encrypted,
            metadata: entry.macos_metadata,
            target,
        }
    }
}

/// A file, a folder or a link in the list.
#[derive(Clone, Debug)]
pub struct Node {
    pub parent: u32,
    pub depth: u16,
    /// The name as the system would have it, to rebuild a path in the archive.
    pub os_name: Arc<OsStr>,
    /// Cleaned, for showing.
    pub name: Arc<str>,
    /// Lower case and without accents.
    pub fold: Arc<str>,
    /// How `name` differs from the name in the archive.
    pub changed: Option<Changed>,
    pub kind: Kind,
    /// The entry, if the archive has one for it.
    pub entry: Option<u64>,
    /// Its own size, for a file.
    pub size: Option<u64>,
    pub time: Option<SystemTime>,
    pub encrypted: bool,
    pub blocked: Option<Arc<Blocked>>,
    pub metadata: bool,
    pub target: Option<Arc<str>>,
    // What follows is worked out for each snapshot.
    /// Bytes of it and all inside, leaving out what `Extract all` leaves out.
    pub total: u64,
    /// The newest time inside.
    pub newest: Option<SystemTime>,
    /// Things to tick: the files, links and empty folders in it, or itself.
    pub units: u32,
    /// Files and links that `Extract all` would write.
    pub files: u32,
}

impl Node {
    pub fn is_folder(&self) -> bool {
        self.kind == Kind::Folder
    }
}

/// Grows as entries arrive. Nodes are only ever added, so a node's number stays.
#[derive(Debug, Default)]
pub struct Builder {
    nodes: Vec<Node>,
    lookup: HashMap<(u32, Arc<OsStr>), u32>,
    unpacked_unknown: bool,
    encrypted: bool,
}

impl Builder {
    pub fn add(&mut self, item: Item) {
        self.encrypted |= item.encrypted;
        if item.kind == Kind::File && item.size.is_none() && !item.metadata {
            self.unpacked_unknown = true;
        }
        if let Some(blocked) = item.blocked {
            // Shown at the top, under its whole path: it goes nowhere.
            let name = OsString::from(&blocked.name);
            let mut node = node(ROOT, 0, name.into());
            node.kind = item.kind;
            node.entry = Some(item.index);
            node.size = item.size;
            node.time = item.time;
            node.blocked = Some(Arc::new(blocked));
            self.nodes.push(node);
            return;
        }
        let Some((last, folders)) = item.components.split_last() else {
            return;
        };
        let mut parent = ROOT;
        let mut depth = 0u16;
        for folder in folders {
            parent = self.child(parent, depth, folder, item.metadata);
            // A file where a folder is needed: the sink will say so when it gets there.
            self.nodes[parent as usize].kind = Kind::Folder;
            depth = depth.saturating_add(1);
        }
        let existing = self.nodes.len();
        let id = self.child(parent, depth, last, item.metadata);
        let new = id as usize == existing;
        let node = &mut self.nodes[id as usize];
        // The later of two entries of one name is what ends up there.
        if new || node.kind != Kind::Folder || item.kind == Kind::Folder {
            node.kind = item.kind;
        }
        node.entry = Some(item.index);
        node.size = item.size;
        node.time = item.time;
        node.encrypted = item.encrypted;
        node.metadata = item.metadata;
        node.target = item.target.map(|t| Arc::from(clean(&t).0));
    }

    fn child(&mut self, parent: u32, depth: u16, name: &OsStr, metadata: bool) -> u32 {
        let name: Arc<OsStr> = Arc::from(name);
        let next = self.nodes.len() as u32;
        let id = *self.lookup.entry((parent, name.clone())).or_insert(next);
        if id == next {
            let mut node = node(parent, depth, name);
            node.metadata = metadata;
            self.nodes.push(node);
        } else if !metadata && self.nodes[id as usize].entry.is_none() {
            self.nodes[id as usize].metadata = false;
        }
        id
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// The tree as it is now, with totals, sorted.
    pub fn build(&self, sort: Sort) -> TreeData {
        let mut nodes = self.nodes.clone();
        // Every folder is numbered before what is in it, so one pass from the end adds everything up.
        for id in (0..nodes.len()).rev() {
            let node = &mut nodes[id];
            if node.units == 0 && node.blocked.is_none() {
                // Nothing inside: it counts for itself.
                node.units = 1;
                if node.kind != Kind::Folder {
                    node.files = 1;
                    node.total = node.total.saturating_add(node.size.unwrap_or(0));
                }
            }
            node.newest = node.newest.max(node.time);
            let (parent, total, newest, units, files, metadata) = (
                node.parent,
                node.total,
                node.newest,
                node.units,
                node.files,
                node.metadata,
            );
            if parent == ROOT {
                continue;
            }
            let above = &mut nodes[parent as usize];
            above.newest = above.newest.max(newest);
            // A folder's totals leave out the metadata that a folder of real files holds.
            if metadata && !above.metadata {
                continue;
            }
            above.total = above.total.saturating_add(total);
            above.units = above.units.saturating_add(units);
            above.files = above.files.saturating_add(files);
        }

        let mut child_start = vec![0u32; nodes.len() + 1];
        let mut roots = Vec::new();
        for (id, node) in nodes.iter().enumerate() {
            match node.parent {
                ROOT => roots.push(id as u32),
                parent => child_start[parent as usize + 1] += 1,
            }
        }
        for i in 1..child_start.len() {
            child_start[i] += child_start[i - 1];
        }
        let mut next = child_start.clone();
        let mut children = vec![0u32; nodes.len() - roots.len()];
        // One sort of everything. The folders and the search results are then read from it in order, so that typing
        // a letter is a single pass with nothing to sort.
        let mut order: Vec<u32> = (0..nodes.len() as u32).collect();
        order.sort_unstable_by(|&a, &b| compare(&nodes, sort, a, b));
        roots.clear();
        for &id in &order {
            match nodes[id as usize].parent {
                ROOT => roots.push(id),
                parent => {
                    let at = &mut next[parent as usize];
                    children[*at as usize] = id;
                    *at += 1;
                }
            }
        }
        TreeData {
            nodes,
            child_start,
            children,
            roots,
            order,
            sort,
            unpacked_known: !self.unpacked_unknown,
            encrypted: self.encrypted,
        }
    }
}

fn node(parent: u32, depth: u16, os_name: Arc<OsStr>) -> Node {
    let (name, changed) = clean(&os_name.to_string_lossy());
    Node {
        parent,
        depth,
        fold: Arc::from(fold(&name)),
        name: Arc::from(name),
        os_name,
        changed,
        kind: Kind::Folder,
        entry: None,
        size: None,
        time: None,
        encrypted: false,
        blocked: None,
        metadata: false,
        target: None,
        total: 0,
        newest: None,
        units: 0,
        files: 0,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sort {
    pub column: SortColumn,
    pub descending: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Self {
            column: SortColumn::Name,
            descending: false,
        }
    }
}

fn compare(nodes: &[Node], sort: Sort, a: u32, b: u32) -> Ordering {
    let (x, y) = (&nodes[a as usize], &nodes[b as usize]);
    // Folders come first whatever the direction, and what can never be extracted comes last.
    let folders = x
        .blocked
        .is_some()
        .cmp(&y.blocked.is_some())
        .then(y.is_folder().cmp(&x.is_folder()));
    let by = match sort.column {
        SortColumn::Name => natural(&x.fold, &y.fold),
        SortColumn::Size => x.total.cmp(&y.total),
        SortColumn::Modified => x.newest.cmp(&y.newest),
    };
    folders
        .then(if sort.descending { by.reverse() } else { by })
        .then(a.cmp(&b))
}

/// The tree at one moment.
#[derive(Debug, Default)]
pub struct TreeData {
    pub nodes: Vec<Node>,
    child_start: Vec<u32>,
    children: Vec<u32>,
    pub roots: Vec<u32>,
    /// Every node, in sort order.
    pub order: Vec<u32>,
    pub sort: Sort,
    pub unpacked_known: bool,
    pub encrypted: bool,
}

impl TreeData {
    pub fn children(&self, id: u32) -> &[u32] {
        let id = id as usize;
        &self.children[self.child_start[id] as usize..self.child_start[id + 1] as usize]
    }

    /// The folders that `id` is in, the outermost first.
    pub fn ancestors(&self, id: u32) -> Vec<u32> {
        let mut above = Vec::new();
        let mut at = self.nodes[id as usize].parent;
        while at != ROOT {
            above.push(at);
            at = self.nodes[at as usize].parent;
        }
        above.reverse();
        above
    }

    /// The folders that `id` is in, and `id`. Empty for `ROOT`.
    pub fn ancestors_or_self(&self, id: u32) -> Vec<u32> {
        if id as usize >= self.nodes.len() {
            return Vec::new();
        }
        let mut above = self.ancestors(id);
        above.push(id);
        above
    }

    /// Whether `Extract all` leaves it out.
    pub fn left_out(&self, id: u32) -> bool {
        let node = &self.nodes[id as usize];
        node.metadata || node.blocked.is_some()
    }

    /// The nodes that match every word, in sort order. A query with a `/` or `\` in it is matched against the path.
    pub fn search(&self, query: &str) -> Vec<u32> {
        let by_path = query.contains(['/', '\\']);
        let words: Vec<String> = query
            .split_whitespace()
            .map(|w| fold(w).replace('\\', "/"))
            .collect();
        let mut path = String::new();
        self.order
            .iter()
            .copied()
            .filter(|&id| {
                let node = &self.nodes[id as usize];
                let text: &str = if by_path {
                    path.clear();
                    for above in self.ancestors(id) {
                        path.push_str(&self.nodes[above as usize].fold);
                        path.push('/');
                    }
                    path.push_str(&node.fold);
                    &path
                } else {
                    &node.fold
                };
                words.iter().all(|w| text.contains(w.as_str()))
            })
            .collect()
    }
}

/// What a search found, and for which query.
#[derive(Clone, Debug)]
pub struct Found {
    pub query: String,
    pub ids: Arc<Vec<u32>>,
}

/// What the list shows: a tree, and the results if there is a search.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub tree: Arc<TreeData>,
    pub found: Option<Found>,
    /// Every entry there is going to be is in it.
    pub complete: bool,
    /// Which archive's: see [`crate::work::TreeCommand::Reset`].
    pub epoch: u64,
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::time::Duration;

    pub fn file(index: u64, path: &str, size: u64) -> Item {
        Item {
            index,
            components: path.split('/').map(OsString::from).collect(),
            blocked: None,
            kind: Kind::File,
            size: Some(size),
            time: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1000 * (index + 1))),
            encrypted: false,
            metadata: false,
            target: None,
        }
    }

    fn names(tree: &TreeData, ids: &[u32]) -> Vec<String> {
        ids.iter()
            .map(|&i| tree.nodes[i as usize].name.to_string())
            .collect()
    }

    #[test]
    fn folders_that_have_no_entry_appear_and_add_up() {
        let mut builder = Builder::default();
        builder.add(file(0, "a/b/10.txt", 10));
        builder.add(file(1, "a/b/2.txt", 2));
        builder.add(file(2, "z.txt", 1));
        let mut metadata = file(3, "__MACOSX/a/x", 500);
        metadata.metadata = true;
        builder.add(metadata);
        let tree = builder.build(Sort::default());
        assert_eq!(names(&tree, &tree.roots), ["__MACOSX", "a", "z.txt"]);
        let a = &tree.nodes[tree.roots[1] as usize];
        assert_eq!((a.total, a.files, a.units), (12, 2, 2));
        assert!(tree.nodes[tree.roots[0] as usize].metadata);
        let b = tree.children(tree.roots[1])[0];
        assert_eq!(names(&tree, tree.children(b)), ["2.txt", "10.txt"]);
    }

    #[test]
    fn search_matches_names_or_paths_without_accents() {
        let mut builder = Builder::default();
        builder.add(file(0, "Photos/Été/gull.jpg", 1));
        builder.add(file(1, "Photos/eagle.jpg", 1));
        let tree = builder.build(Sort::default());
        assert_eq!(names(&tree, &tree.search("ete")), ["Été"]);
        assert_eq!(names(&tree, &tree.search("jpg gu")), ["gull.jpg"]);
        assert_eq!(names(&tree, &tree.search("photos\\ea")), ["eagle.jpg"]);
    }

    #[test]
    fn blocked_entries_are_outside_the_folders_sort_last_and_count_for_nothing() {
        let mut builder = Builder::default();
        builder.add(file(0, "a.txt", 1));
        let mut bad = file(1, "x", 100);
        bad.components.clear();
        bad.blocked = Some(Blocked {
            name: "../../x".into(),
            reason: UnsafeReason::ParentComponent,
        });
        builder.add(bad);
        let tree = builder.build(Sort::default());
        assert_eq!(names(&tree, &tree.roots), ["a.txt", "../../x"]);
        let blocked = &tree.nodes[tree.roots[1] as usize];
        assert_eq!((blocked.units, blocked.files), (0, 0));
    }
}
