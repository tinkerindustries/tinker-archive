//! The list: a tree with folders that open in place, ticks, a current row and search results, as one
//! `slint::Model`.
//!
//! Nothing is formatted until the list asks for a row. Rows that appear while an archive is still being read, or when
//! a folder opens, are reported as inserted rows, so that the list does not move under the reader.

use std::any::Any;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use slint::{Model, ModelNotify, ModelTracker, SharedString};
use tinker_archive_core::EntryPath;

use crate::platform::format_time;
use crate::state::Selected;
use crate::strings as s;
use crate::text::{Changed, size, split_name};
use crate::tree::{Kind, Node, ROOT, Snapshot, TreeData};
use crate::ui::{EntryFlag, EntryKind, EntryRow};

/// Above this many inserted rows the list is told to start again, which costs less than telling it each one.
const MOST_INSERTED: usize = 20_000;

#[derive(Default)]
struct State {
    snapshot: Snapshot,
    open: Vec<bool>,
    /// What the reader has selected: the things ticked, and the folders that were ticked as a whole. A folder whose
    /// things were all ticked one by one looks the same, but is not itself selected.
    ticked: Vec<bool>,
    /// Ticked units at and below each node, as [`Node::units`] counts them.
    chosen: Vec<u32>,
    /// Node numbers in the order shown.
    visible: Vec<u32>,
    /// The current row's node, or `ROOT`.
    current: u32,
    /// Where `Shift` selects from.
    anchor: u32,
    /// The single top folder that was opened without being asked.
    opened_for_reader: Option<u32>,
    /// The reader has done something, so the list no longer opens things by itself.
    touched: bool,
}

/// What a selection means for extraction.
#[derive(Clone, Debug, Default)]
pub struct Selection {
    pub selected: Option<Selected>,
    /// Entries to extract.
    pub entries: BTreeSet<u64>,
    /// The closest folder that holds all of it, which the paths are relative to.
    pub base: Option<EntryPath>,
    /// The top-most things selected.
    pub top: Vec<u32>,
}

/// How a move by keyboard changes the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    /// Selects the row moved to.
    Select,
    /// Selects from the anchor to it.
    Extend,
    /// Leaves the selection alone.
    Keep,
}

#[derive(Default)]
pub struct RowsModel {
    state: RefCell<State>,
    notify: ModelNotify,
}

fn tree_of(state: &State) -> Arc<TreeData> {
    state.snapshot.tree.clone()
}

/// The children of `id` that its count of units includes.
fn counted<'a>(tree: &'a TreeData, id: u32) -> impl Iterator<Item = u32> + 'a {
    let metadata = tree.nodes[id as usize].metadata;
    tree.children(id)
        .iter()
        .copied()
        .filter(move |&c| metadata || !tree.nodes[c as usize].metadata)
}

fn is_unit(tree: &TreeData, id: u32) -> bool {
    tree.nodes[id as usize].blocked.is_none() && counted(tree, id).next().is_none()
}

/// Ticks or unticks `id` and what is in it. Ticking a folder leaves out the metadata in it, unless the folder is
/// metadata itself; unticking takes everything, and the folders above are then no longer wholly ticked.
fn set(tree: &TreeData, ticked: &mut [bool], id: u32, on: bool) {
    let mut stack = vec![id];
    while let Some(id) = stack.pop() {
        if on && tree.nodes[id as usize].blocked.is_some() {
            continue;
        }
        ticked[id as usize] = on;
        if on {
            stack.extend(counted(tree, id));
        } else {
            stack.extend_from_slice(tree.children(id));
        }
    }
    if !on {
        let mut above = tree.nodes[id as usize].parent;
        while above != ROOT {
            ticked[above as usize] = false;
            above = tree.nodes[above as usize].parent;
        }
    }
}

fn count_chosen(tree: &TreeData, ticked: &[bool]) -> Vec<u32> {
    let mut chosen = vec![0u32; tree.nodes.len()];
    for id in (0..tree.nodes.len() as u32).rev() {
        let node = &tree.nodes[id as usize];
        if ticked[id as usize] && is_unit(tree, id) {
            chosen[id as usize] = 1;
        }
        let parent = node.parent;
        if parent != ROOT && (!node.metadata || tree.nodes[parent as usize].metadata) {
            chosen[parent as usize] += chosen[id as usize];
        }
    }
    chosen
}

/// 0 none, 1 some inside, 2 selected.
fn tick(tree: &TreeData, chosen: &[u32], id: u32) -> i32 {
    let units = tree.nodes[id as usize].units;
    match chosen[id as usize] {
        0 => 0,
        some if some >= units => 2,
        _ => 1,
    }
}

fn searching(state: &State) -> bool {
    state.snapshot.found.is_some()
}

fn rows_below(tree: &TreeData, open: &[bool], ids: &[u32], out: &mut Vec<u32>) {
    let mut stack: Vec<u32> = ids.iter().rev().copied().collect();
    while let Some(id) = stack.pop() {
        out.push(id);
        if open[id as usize] {
            stack.extend(tree.children(id).iter().rev());
        }
    }
}

fn visible_rows(state: &State) -> Vec<u32> {
    if let Some(found) = &state.snapshot.found {
        return found.ids.as_ref().clone();
    }
    let tree = &state.snapshot.tree;
    let mut visible = Vec::new();
    rows_below(tree, &state.open, &tree.roots, &mut visible);
    visible
}

/// Where each row of `new` that is not in `old` goes, if `old` is all there, in the same order.
fn insertions(old: &[u32], new: &[u32]) -> Option<Vec<usize>> {
    let mut inserted = Vec::new();
    let mut next = old.iter().peekable();
    for (row, id) in new.iter().enumerate() {
        if next.peek() == Some(&id) {
            next.next();
        } else {
            inserted.push(row);
        }
    }
    (next.peek().is_none() && inserted.len() <= MOST_INSERTED).then_some(inserted)
}

impl RowsModel {
    pub fn new() -> Self {
        let model = Self::default();
        model.clear();
        model
    }

    /// Forgets the tree and everything about it.
    pub fn clear(&self) {
        *self.state.borrow_mut() = State {
            current: ROOT,
            anchor: ROOT,
            ..State::default()
        };
        self.notify.reset();
    }

    /// Shows a newer tree, or the results of a newer search.
    pub fn show(&self, snapshot: Snapshot) {
        enum Changed {
            All,
            Rows {
                inserted: Vec<usize>,
                folders: Vec<usize>,
            },
        }
        let changed = {
            let mut state = self.state.borrow_mut();
            let old_tree = tree_of(&state);
            let grown = old_tree.nodes.len();
            let was_searching = searching(&state);
            // Folders that were ticked as a whole stay so as things arrive in them.
            let whole: HashSet<u32> = (0..grown as u32)
                .filter(|&id| state.ticked[id as usize] && old_tree.nodes[id as usize].is_folder())
                .collect();
            let new_tree = !Arc::ptr_eq(&old_tree, &snapshot.tree);
            state.snapshot = snapshot;
            let tree = tree_of(&state);
            let count = tree.nodes.len();
            state.open.resize(count, false);
            state.ticked.resize(count, false);
            if new_tree && !whole.is_empty() {
                for id in grown..count {
                    let mut above = tree.nodes[id].parent;
                    while above != ROOT {
                        if whole.contains(&above) {
                            let State { ticked, .. } = &mut *state;
                            set(&tree, ticked, id as u32, !tree.left_out(id as u32));
                            break;
                        }
                        above = tree.nodes[above as usize].parent;
                    }
                }
            }
            state.chosen = count_chosen(&tree, &state.ticked);
            if !state.touched {
                open_single_folder(&mut state);
            }
            let visible = visible_rows(&state);
            let inserted = if was_searching || searching(&state) {
                None
            } else {
                insertions(&state.visible, &visible)
            };
            state.visible = visible;
            match inserted {
                // Folders whose totals grew.
                Some(inserted) if new_tree => {
                    let folders = state
                        .visible
                        .iter()
                        .enumerate()
                        .filter(|&(_, &id)| {
                            (id as usize) < grown && tree.nodes[id as usize].is_folder()
                        })
                        .map(|(row, _)| row)
                        .collect();
                    Changed::Rows { inserted, folders }
                }
                Some(inserted) => Changed::Rows {
                    inserted,
                    folders: Vec::new(),
                },
                None => Changed::All,
            }
        };
        match changed {
            Changed::All => self.notify.reset(),
            Changed::Rows { inserted, folders } => {
                // One at a time: Slint 1.19.1 moves the view when one range inserted above it is longer than the
                // number of rows above it.
                for row in inserted {
                    self.notify.row_added(row, 1);
                }
                for row in folders {
                    self.notify.row_changed(row);
                }
            }
        }
    }

    pub fn tree(&self) -> Arc<TreeData> {
        tree_of(&self.state.borrow())
    }

    pub fn searching(&self) -> bool {
        searching(&self.state.borrow())
    }

    /// Whether the list has all there is going to be.
    pub fn complete(&self) -> bool {
        self.state.borrow().snapshot.complete
    }

    /// The number of search results.
    pub fn found(&self) -> Option<u64> {
        let state = self.state.borrow();
        state.snapshot.found.as_ref().map(|f| f.ids.len() as u64)
    }

    pub fn current(&self) -> Option<usize> {
        let state = self.state.borrow();
        state.visible.iter().position(|&id| id == state.current)
    }

    pub fn node(&self, row: usize) -> Option<u32> {
        self.state.borrow().visible.get(row).copied()
    }

    /// Whether anything is ticked, when every row shows its tick box.
    pub fn any_ticked(&self) -> bool {
        self.state.borrow().ticked.contains(&true)
    }

    /// Changes the ticks with `change`, and reports the rows that look different.
    fn retick(&self, change: impl FnOnce(&TreeData, &State, &mut [bool])) {
        let rows: Vec<usize> = {
            let mut state = self.state.borrow_mut();
            state.touched = true;
            let tree = tree_of(&state);
            let mut ticked = std::mem::take(&mut state.ticked);
            change(&tree, &state, &mut ticked);
            state.ticked = ticked;
            let chosen = count_chosen(&tree, &state.ticked);
            let old = std::mem::replace(&mut state.chosen, chosen);
            state
                .visible
                .iter()
                .enumerate()
                .filter(|&(_, &id)| old.get(id as usize) != state.chosen.get(id as usize))
                .map(|(row, _)| row)
                .collect()
        };
        for row in rows {
            self.notify.row_changed(row);
        }
    }

    /// A click on a row: alone, or with `Ctrl` or `Shift`.
    pub fn press(&self, row: usize, control: bool, shift: bool) {
        let Some(id) = self.node(row) else { return };
        let anchor = self.state.borrow().anchor;
        if shift && anchor != ROOT {
            self.extend(row, control);
        } else if control {
            self.toggle(row);
            return;
        } else {
            self.retick(|tree, _, ticked| {
                ticked.fill(false);
                set(tree, ticked, id, true);
            });
            self.state.borrow_mut().anchor = id;
        }
        self.state.borrow_mut().current = id;
    }

    fn extend(&self, row: usize, keep: bool) {
        self.retick(|tree, state, ticked| {
            let from = state
                .visible
                .iter()
                .position(|&id| id == state.anchor)
                .unwrap_or(row);
            if !keep {
                ticked.fill(false);
            }
            let (first, last) = (from.min(row), from.max(row));
            for at in first..=last {
                let Some(&id) = state.visible.get(at) else {
                    break;
                };
                // An open folder is selected only if the range takes in all that is shown of it. Otherwise the rows
                // in the range speak for themselves.
                let open = !searching(state) && state.open[id as usize];
                let depth = tree.nodes[id as usize].depth;
                let cut_off = open
                    && state.visible.get(last + 1).is_some_and(|&next| {
                        let node = &tree.nodes[next as usize];
                        node.parent != ROOT && node.depth > depth
                    });
                if !cut_off {
                    set(tree, ticked, id, true);
                }
            }
        });
    }

    /// A click on a tick box, or `Space`.
    pub fn toggle(&self, row: usize) {
        let Some(id) = self.node(row) else { return };
        self.retick(|tree, state, ticked| {
            let on = tick(tree, &state.chosen, id) != 2;
            set(tree, ticked, id, on);
        });
        let mut state = self.state.borrow_mut();
        state.current = id;
        state.anchor = id;
    }

    /// `Ctrl+A`: everything, or every search result.
    pub fn select_all(&self) {
        self.retick(|tree, state, ticked| match &state.snapshot.found {
            Some(found) => {
                for &id in found.ids.iter() {
                    if !tree.left_out(id) {
                        set(tree, ticked, id, true);
                    }
                }
            }
            None => {
                for &id in &tree.roots {
                    if !tree.left_out(id) {
                        set(tree, ticked, id, true);
                    }
                }
            }
        });
    }

    pub fn select_none(&self) {
        self.retick(|_, _, ticked| ticked.fill(false));
    }

    /// Selects `row` alone if it is not selected, as a right click or a drag does.
    pub fn select_if_not(&self, row: usize) {
        let Some(id) = self.node(row) else { return };
        let selected = {
            let state = self.state.borrow();
            tick(&state.snapshot.tree, &state.chosen, id) == 2
        };
        if selected {
            self.state.borrow_mut().current = id;
        } else {
            self.press(row, false, false);
        }
    }

    /// Moves the current row, as the arrow keys do.
    pub fn move_to(&self, row: usize, how: Move) {
        let count = self.row_count();
        if count == 0 {
            return;
        }
        let row = row.min(count - 1);
        let Some(id) = self.node(row) else { return };
        match how {
            Move::Select => self.press(row, false, false),
            Move::Extend => {
                {
                    let mut state = self.state.borrow_mut();
                    if state.anchor == ROOT {
                        state.anchor = if state.current == ROOT {
                            id
                        } else {
                            state.current
                        };
                    }
                }
                self.extend(row, false);
                self.state.borrow_mut().current = id;
            }
            Move::Keep => {
                let mut state = self.state.borrow_mut();
                state.current = id;
                state.touched = true;
            }
        }
    }

    /// Opens or closes the folder in `row`.
    pub fn toggle_open(&self, row: usize) {
        let Some(id) = self.node(row) else { return };
        let (opening, count) = {
            let mut state = self.state.borrow_mut();
            let tree = tree_of(&state);
            if searching(&state) || tree.children(id).is_empty() {
                return;
            }
            state.touched = true;
            let opening = !state.open[id as usize];
            state.open[id as usize] = opening;
            let count = if opening {
                let mut inserted = Vec::new();
                rows_below(&tree, &state.open, tree.children(id), &mut inserted);
                let count = inserted.len();
                state.visible.splice(row + 1..row + 1, inserted);
                count
            } else {
                let depth = tree.nodes[id as usize].depth;
                let count = state.visible[row + 1..]
                    .iter()
                    .take_while(|&&c| {
                        let node = &tree.nodes[c as usize];
                        node.parent != ROOT && node.depth > depth
                    })
                    .count();
                let hidden: Vec<u32> = state.visible.drain(row + 1..row + 1 + count).collect();
                // A current row inside is now the folder.
                if hidden.contains(&state.current) {
                    state.current = id;
                }
                count
            };
            (opening, count)
        };
        self.notify.row_changed(row);
        if opening && count <= MOST_INSERTED {
            for i in 0..count {
                self.notify.row_added(row + 1 + i, 1);
            }
        } else if opening {
            self.notify.reset();
        } else if count > 0 {
            self.notify.row_removed(row + 1, count);
        }
    }

    /// `*`: opens the folder in `row` and every folder in it.
    pub fn open_all_inside(&self, row: usize) {
        let Some(id) = self.node(row) else { return };
        {
            let mut state = self.state.borrow_mut();
            let tree = tree_of(&state);
            if searching(&state) {
                return;
            }
            state.touched = true;
            let mut stack = vec![id];
            while let Some(id) = stack.pop() {
                if !tree.children(id).is_empty() {
                    state.open[id as usize] = true;
                    stack.extend_from_slice(tree.children(id));
                }
            }
            state.visible = visible_rows(&state);
        }
        self.notify.reset();
    }

    pub fn close_all(&self) {
        {
            let mut state = self.state.borrow_mut();
            if searching(&state) {
                return;
            }
            state.touched = true;
            state.open.fill(false);
            let tree = tree_of(&state);
            if let Some(&top) = tree.ancestors_or_self(state.current).first() {
                state.current = top;
            }
            state.visible = visible_rows(&state);
        }
        self.notify.reset();
    }

    /// `→`: opens the folder, or goes to what is first in it.
    pub fn right(&self) {
        let Some(row) = self.current() else { return };
        let Some(id) = self.node(row) else { return };
        let (has_children, open) = {
            let state = self.state.borrow();
            (
                !state.snapshot.tree.children(id).is_empty() && !searching(&state),
                state.open[id as usize],
            )
        };
        if has_children && open {
            self.move_to(row + 1, Move::Select);
        } else if has_children {
            self.toggle_open(row);
        }
    }

    /// `←`: closes the folder, or goes to the one it is in.
    pub fn left(&self) {
        let Some(row) = self.current() else { return };
        let Some(id) = self.node(row) else { return };
        let (open, parent) = {
            let state = self.state.borrow();
            let open = !searching(&state) && state.open[id as usize];
            (open, state.snapshot.tree.nodes[id as usize].parent)
        };
        if open {
            self.toggle_open(row);
        } else if parent != ROOT && !self.searching() {
            let above = self
                .state
                .borrow()
                .visible
                .iter()
                .position(|&v| v == parent);
            if let Some(above) = above {
                self.move_to(above, Move::Select);
            }
        }
    }

    /// Whether the whole of `row` is selected.
    pub fn ticked(&self, row: usize) -> bool {
        self.node(row).is_some_and(|id| {
            let state = self.state.borrow();
            tick(&state.snapshot.tree, &state.chosen, id) == 2
        })
    }

    /// What is selected, for the mat and for extraction.
    pub fn selection(&self) -> Selection {
        let state = self.state.borrow();
        let tree = &state.snapshot.tree;
        let mut found = Selection::default();
        let mut stack: Vec<u32> = tree.roots.clone();
        while let Some(id) = stack.pop() {
            if state.ticked.get(id as usize) == Some(&true) {
                found.top.push(id);
                let mut inside = vec![id];
                while let Some(id) = inside.pop() {
                    if state.ticked[id as usize] {
                        found.entries.extend(tree.nodes[id as usize].entry);
                    }
                    inside.extend_from_slice(tree.children(id));
                }
            } else {
                stack.extend_from_slice(tree.children(id));
            }
        }
        if found.top.is_empty() {
            return found;
        }
        // The folders that every selected item is in.
        let mut base = tree.ancestors(found.top[0]);
        for &id in &found.top[1..] {
            let above = tree.ancestors(id);
            let shared = base.iter().zip(&above).take_while(|(a, b)| a == b).count();
            base.truncate(shared);
        }
        if !base.is_empty() {
            let mut path = OsString::new();
            for (i, &id) in base.iter().enumerate() {
                if i > 0 {
                    path.push("/");
                }
                path.push(&*tree.nodes[id as usize].os_name);
            }
            found.base = Some(EntryPath::from_bytes(path.as_encoded_bytes()));
        }
        let one = found.top.len() == 1;
        found.selected = Some(Selected {
            items: found.top.len() as u64,
            bytes: tree.unpacked_known.then(|| {
                found
                    .top
                    .iter()
                    .map(|&id| tree.nodes[id as usize].total)
                    .sum()
            }),
            one_is_a_file: one && !tree.nodes[found.top[0] as usize].is_folder(),
        });
        found
    }
}

/// One top-level folder that holds everything is shown open.
fn open_single_folder(state: &mut State) {
    let tree = tree_of(state);
    let single = match tree.roots.as_slice() {
        [id] if tree.nodes[*id as usize].is_folder() => Some(*id),
        _ => None,
    };
    if single == state.opened_for_reader {
        return;
    }
    if let Some(old) = state.opened_for_reader.take() {
        state.open[old as usize] = false;
    }
    if let Some(id) = single {
        state.open[id as usize] = true;
        state.opened_for_reader = Some(id);
    }
}

/// The icon a file gets, by its extension.
fn kind_of(node: &Node, ext: &str) -> EntryKind {
    match node.kind {
        Kind::Folder => return EntryKind::Folder,
        Kind::Link => return EntryKind::Link,
        Kind::File => {}
    }
    let ext = ext.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "heic" | "avif"
        | "svg" | "ico" | "raw" | "cr2" | "nef" | "arw" | "dng" | "psd" => EntryKind::Image,
        "txt" | "md" | "pdf" | "doc" | "docx" | "odt" | "rtf" | "log" | "tex" => EntryKind::Text,
        "rs" | "c" | "h" | "cpp" | "hpp" | "cs" | "java" | "js" | "ts" | "py" | "rb" | "go"
        | "swift" | "kt" | "sh" | "ps1" | "bat" | "json" | "toml" | "yaml" | "yml" | "xml"
        | "html" | "css" | "sql" | "gpx" => EntryKind::Code,
        "mp3" | "wav" | "flac" | "aac" | "m4a" | "ogg" | "opus" | "wma" | "aiff" => {
            EntryKind::Audio
        }
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "wmv" | "m4v" | "mpg" | "mpeg" => EntryKind::Video,
        "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "xz" | "bz2" | "zst" | "iso" | "dmg"
        | "cab" | "jar" => EntryKind::Archive,
        _ => EntryKind::File,
    }
}

fn row_of(state: &State, row: usize) -> Option<EntryRow> {
    let id = *state.visible.get(row)?;
    let tree = &state.snapshot.tree;
    let node = &tree.nodes[id as usize];
    let searching = searching(state);
    let is_folder = node.is_folder() && node.blocked.is_none();
    let (stem, ext) = if is_folder || node.blocked.is_some() {
        (&*node.name, "")
    } else {
        split_name(&node.name)
    };
    let location = if searching {
        tree.ancestors(id)
            .iter()
            .map(|&above| &*tree.nodes[above as usize].name)
            .collect::<Vec<_>>()
            .join(" › ")
    } else {
        String::new()
    };
    // Where metadata that is left out begins.
    let first_left_out =
        node.metadata && (node.parent == ROOT || !tree.nodes[node.parent as usize].metadata);
    let detail = if let Some(blocked) = &node.blocked {
        s::unsafe_reason(blocked.reason).to_owned()
    } else if first_left_out {
        s::LEFT_OUT.to_owned()
    } else if let Some(changed) = node.changed {
        match changed {
            Changed::Hidden => s::HIDDEN_CHARACTERS,
            Changed::Lettering => s::UNUSUAL_CHARACTERS,
        }
        .to_owned()
    } else if let Some(target) = &node.target {
        s::link_to(target)
    } else {
        String::new()
    };
    let bytes = if is_folder {
        (node.files > 0 && tree.unpacked_known).then_some(node.total)
    } else if node.kind == Kind::Link {
        None
    } else {
        node.size
    };
    let size_text = bytes.map(size).unwrap_or_default();
    let time = if is_folder { node.newest } else { node.time };
    let modified = time.map(format_time).unwrap_or_default();

    let mut spoken = vec![format!("{stem}{ext}")];
    if node.blocked.is_some() {
        spoken.push(s::SPOKEN_BLOCKED.to_owned());
        spoken.push(detail.to_lowercase());
    } else {
        if is_folder {
            spoken.push(s::SPOKEN_FOLDER.to_owned());
        } else if node.kind == Kind::Link {
            spoken.push(s::SPOKEN_LINK.to_owned());
        }
        if !size_text.is_empty() {
            spoken.push(s::spoken_size(&size_text));
        }
        if !modified.is_empty() {
            spoken.push(modified.clone());
        }
        if node.encrypted {
            spoken.push(s::SPOKEN_LOCKED.to_owned());
        }
        if !detail.is_empty() {
            spoken.push(detail.clone());
        }
        // Slint has no working tree role, so the level is in the words.
        if searching {
            if !location.is_empty() {
                spoken.push(location.clone());
            }
        } else {
            spoken.push(s::spoken_level(u64::from(node.depth) + 1));
        }
    }

    let shared = |text: &str| SharedString::from(text);
    Some(EntryRow {
        id: id.min(i32::MAX as u32) as i32,
        stem: shared(stem),
        ext: shared(ext),
        location: shared(&location),
        detail: shared(&detail),
        depth: if searching { 0 } else { i32::from(node.depth) },
        kind: kind_of(node, ext),
        open: !searching && state.open[id as usize],
        tick: tick(tree, &state.chosen, id),
        flag: if node.blocked.is_some() {
            EntryFlag::Blocked
        } else if node.encrypted {
            EntryFlag::Locked
        } else {
            EntryFlag::None
        },
        size: shared(&size_text),
        modified: shared(&modified),
        spoken: shared(&spoken.join(", ")),
    })
}

impl Model for RowsModel {
    type Data = EntryRow;

    fn row_count(&self) -> usize {
        self.state.borrow().visible.len()
    }

    fn row_data(&self, row: usize) -> Option<EntryRow> {
        row_of(&self.state.borrow(), row)
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// How wide the widest date is that `format` writes, by `measure`, for the list's Modified column.
///
/// The format is the user's: it may spell out the day of the week and the month, and the digits of most fonts differ in
/// width. Laying out a sample of every date would cost the start of the program several milliseconds, so the widest
/// digit is found first, then the widest day of the week, then the widest month on that day, then the widest time on
/// that date. Each line that differs from the others is measured once.
pub fn widest_date(
    format: impl Fn(SystemTime) -> String,
    mut measure: impl FnMut(&str) -> f32,
) -> f32 {
    const DAY: i64 = 86_400;
    /// 1 January 2027, in days.
    const NEW_YEAR: i64 = 20_819;
    /// The 21st of each month of that year, counted from its first day. Where the local date is a day to either side,
    /// it still has two digits.
    const LATE: [i64; 12] = [20, 51, 79, 110, 140, 171, 201, 232, 263, 293, 324, 354];

    let digit = ('0'..='9')
        .map(|digit| (digit, measure(&digit.to_string().repeat(8))))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map_or('0', |(digit, _)| digit);
    let mut measured = HashMap::<String, f32>::new();
    let mut widest = 0.0_f32;
    let mut width = |day: i64, hour: i64| {
        let seconds = u64::try_from(day * DAY + hour * 3_600).unwrap_or_default();
        let line: String = format(UNIX_EPOCH + Duration::from_secs(seconds))
            .chars()
            .map(|c| if c.is_ascii_digit() { digit } else { c })
            .collect();
        let width = *measured
            .entry(line)
            .or_insert_with_key(|line| measure(line));
        widest = widest.max(width);
        width
    };
    // At noon, so that the local date is the same number of days from this one all through.
    let mut pick = |days: &mut dyn Iterator<Item = i64>| {
        days.map(|day| (day, width(day, 12)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map_or(NEW_YEAR, |(day, _)| day)
    };
    let weekday = pick(&mut (0..7).map(|later| NEW_YEAR + LATE[0] + later));
    let date = pick(&mut LATE.iter().map(|late| {
        let day = NEW_YEAR + late;
        day + (weekday - day).rem_euclid(7)
    }));
    // Two days of hours, which cover the whole of the local date in any time zone.
    for hour in (-12..36).step_by(3) {
        width(date, hour);
    }
    widest
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A width for each character, and no two alike enough to hide a wrong choice.
    fn pretend_width(line: &str) -> f32 {
        line.chars()
            .map(|c| (u32::from(c) * 31 % 17 + 4) as f32)
            .sum()
    }

    /// `Wednesday, September 30, 2026 11:13 AM`, in a time zone `offset` seconds east.
    fn long_date(time: SystemTime, offset: i64) -> String {
        const DAYS: [&str; 7] = [
            "Sunday",
            "Monday",
            "Tuesday",
            "Wednesday",
            "Thursday",
            "Friday",
            "Saturday",
        ];
        const MONTHS: [&str; 12] = [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ];
        let seconds = time.duration_since(UNIX_EPOCH).unwrap().as_secs() as i64 + offset;
        let (days, within) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
        // The civil date of a count of days, by Howard Hinnant's method.
        let z = days + 719_468;
        let (era, of_era) = (z.div_euclid(146_097), z.rem_euclid(146_097));
        let year_of_era = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
        let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let shifted = (5 * of_year + 2) / 153;
        let day = of_year - (153 * shifted + 2) / 5 + 1;
        let month = if shifted < 10 {
            shifted + 3
        } else {
            shifted - 9
        };
        let year = year_of_era + era * 400 + i64::from(month <= 2);
        let (hour, minute) = (within / 3_600, within % 3_600 / 60);
        format!(
            "{}, {} {day}, {year} {}:{minute:02} {}",
            DAYS[(days + 4).rem_euclid(7) as usize],
            MONTHS[month as usize - 1],
            (hour + 11) % 12 + 1,
            if hour < 12 { "AM" } else { "PM" },
        )
    }

    /// No date over several years is wider than the column is measured for, and it takes few lines to find out.
    fn check_dates(format: impl Fn(SystemTime) -> String, most_lines: usize) {
        let mut lines = 0;
        let widest = widest_date(&format, |line| {
            lines += 1;
            pretend_width(line)
        });
        assert!(lines <= most_lines, "{lines} lines were measured");
        // Every day and five hours over some years.
        for step in 0..1_500 {
            let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000 + step * 104_400);
            let date = format(time);
            assert!(!date.is_empty());
            // With every digit as wide as the widest.
            let widest_digit = ('0'..='9')
                .max_by(|a, b| {
                    pretend_width(&a.to_string()).total_cmp(&pretend_width(&b.to_string()))
                })
                .unwrap();
            let date: String = date
                .chars()
                .map(|c| if c.is_ascii_digit() { widest_digit } else { c })
                .collect();
            assert!(pretend_width(&date) <= widest, "{date}");
        }
    }

    #[test]
    fn no_date_is_wider_than_the_column_is_measured_for() {
        check_dates(format_time, 60);
        // Names in full, which the English of some countries writes, on both sides of the date line.
        for offset in [-11 * 3_600, 0, 5 * 3_600 + 1_800, 13 * 3_600] {
            check_dates(|time| long_date(time, offset), 40);
        }
    }
    use crate::tree::tests::file;
    use crate::tree::{Builder, Sort};

    fn model(files: &[&str]) -> RowsModel {
        let mut builder = Builder::default();
        for (i, path) in files.iter().enumerate() {
            builder.add(file(i as u64, path, 1000));
        }
        let model = RowsModel::new();
        model.show(Snapshot {
            tree: Arc::new(builder.build(Sort::default())),
            found: None,
            complete: true,
            epoch: 0,
        });
        model
    }

    fn names(model: &RowsModel) -> Vec<String> {
        (0..model.row_count())
            .filter_map(|row| model.row_data(row))
            .map(|row| format!("{}{}", row.stem, row.ext))
            .collect()
    }

    fn row(model: &RowsModel, name: &str) -> usize {
        names(model)
            .iter()
            .position(|n| n == name)
            .unwrap_or_else(|| panic!("no row {name}"))
    }

    fn base(selection: &Selection) -> Option<&str> {
        selection.base.as_ref().map(EntryPath::as_str)
    }

    #[test]
    fn a_row_says_how_its_name_is_not_the_one_it_has() {
        let model = model(&["\u{1d49c}.txt", "b\u{202e}.txt", "c.txt"]);
        let detail = |name: &str| {
            let row = model.row_data(row(&model, name)).unwrap();
            row.detail.to_string()
        };
        assert_eq!(detail("A.txt"), s::UNUSUAL_CHARACTERS);
        assert_eq!(detail("b\u{fffd}.txt"), s::HIDDEN_CHARACTERS);
        assert_eq!(detail("c.txt"), "");
    }

    #[test]
    fn one_top_folder_is_open_and_two_are_not() {
        assert_eq!(
            names(&model(&["a/b.txt", "a/c.txt"])),
            ["a", "b.txt", "c.txt"]
        );
        assert_eq!(names(&model(&["a/b.txt", "d/c.txt"])), ["a", "d"]);
    }

    #[test]
    fn paths_are_relative_to_the_folder_that_holds_the_selection() {
        let model = model(&["docs/api/index.html", "docs/a.txt", "other.txt"]);
        model.toggle_open(row(&model, "docs"));
        model.toggle_open(row(&model, "api"));
        model.press(row(&model, "index.html"), false, false);
        let one = model.selection();
        assert_eq!(base(&one), Some("docs/api"));
        assert_eq!(
            one.selected.map(|s| (s.items, s.one_is_a_file)),
            Some((1, true))
        );
        model.press(row(&model, "a.txt"), true, false);
        let two = model.selection();
        assert_eq!(base(&two), Some("docs"));
        assert_eq!(
            two.selected.map(|s| (s.items, s.bytes)),
            Some((2, Some(2000)))
        );
        assert_eq!(two.entries.into_iter().collect::<Vec<_>>(), [0, 1]);
    }

    #[test]
    fn a_folder_with_some_taken_out_shows_a_dash() {
        let model = model(&["a/b.txt", "a/c.txt", "d.txt"]);
        model.toggle_open(row(&model, "a"));
        model.toggle(row(&model, "a"));
        let ticks = |model: &RowsModel| -> Vec<i32> {
            (0..model.row_count())
                .filter_map(|row| model.row_data(row))
                .map(|row| row.tick)
                .collect()
        };
        assert_eq!(ticks(&model), [2, 2, 2, 0]);
        model.toggle(row(&model, "c.txt"));
        assert_eq!(ticks(&model), [1, 2, 0, 0]);
        let selection = model.selection();
        assert_eq!(selection.entries.into_iter().collect::<Vec<_>>(), [0]);
        assert_eq!(base(&model.selection()), Some("a"));
    }

    #[test]
    fn metadata_is_selected_only_by_hand() {
        let mut builder = Builder::default();
        builder.add(file(0, "a.txt", 1));
        let mut metadata = file(1, "__MACOSX/a.txt", 500);
        metadata.metadata = true;
        builder.add(metadata);
        let model = RowsModel::new();
        model.show(Snapshot {
            tree: Arc::new(builder.build(Sort::default())),
            found: None,
            complete: true,
            epoch: 0,
        });
        model.select_all();
        assert_eq!(
            model.selection().entries.into_iter().collect::<Vec<_>>(),
            [0]
        );
        model.press(row(&model, "__MACOSX"), false, false);
        assert_eq!(
            model.selection().entries.into_iter().collect::<Vec<_>>(),
            [1]
        );
    }

    #[test]
    fn rows_that_arrive_are_inserted_and_the_current_row_stays() {
        let mut builder = Builder::default();
        builder.add(file(0, "m.txt", 1));
        builder.add(file(1, "z.txt", 1));
        let model = RowsModel::new();
        let show = |builder: &Builder| {
            model.show(Snapshot {
                tree: Arc::new(builder.build(Sort::default())),
                found: None,
                complete: true,
                epoch: 0,
            });
        };
        show(&builder);
        model.press(1, false, false);
        builder.add(file(2, "a.txt", 1));
        show(&builder);
        assert_eq!(names(&model), ["a.txt", "m.txt", "z.txt"]);
        assert_eq!(model.current(), Some(2));
        assert_eq!(
            model.selection().entries.into_iter().collect::<Vec<_>>(),
            [1]
        );
    }

    #[test]
    fn insertions_are_found_only_when_nothing_moved() {
        assert_eq!(insertions(&[1, 3], &[0, 1, 2, 3, 4]), Some(vec![0, 2, 4]));
        assert_eq!(insertions(&[3, 1], &[1, 2, 3]), None);
    }
}
