//! The contents tree as a `slint::Model`. COPY THIS into phase 5.
//!
//! Nothing is formatted until the list asks for a row, and opening or closing a folder reports
//! the one range that changed, so the scroll position stays.
//!
//! What phase 5 still has to add: the engine's listing in place of `Tree::sample`, filtering and
//! sorting on a worker with a generation number, accent-insensitive matching, the system's date
//! format, and ticks for partly selected folders.

use std::cell::{Cell, RefCell};

use slint::{Model, ModelNotify, ModelTracker};

use crate::{EntryFlag, EntryKind, EntryRow, SortColumn};

pub struct Entry {
    name: String,
    /// The name folded for search and sorting.
    fold: String,
    kind: EntryKind,
    depth: u16,
    parent: u32,
    size: u64,
    /// Minutes since 1970.
    modified: u32,
}

const ROOT: u32 = u32::MAX;

#[derive(Default)]
pub struct Tree {
    entries: Vec<Entry>,
    children: Vec<Vec<u32>>,
    roots: Vec<u32>,
}

impl Tree {
    pub fn add(
        &mut self,
        parent: Option<u32>,
        name: String,
        kind: EntryKind,
        size: u64,
        modified: u32,
    ) -> u32 {
        let id = self.entries.len() as u32;
        let depth = parent.map_or(0, |p| self.entries[p as usize].depth + 1);
        self.entries.push(Entry {
            fold: name.to_lowercase(),
            name,
            kind,
            depth,
            parent: parent.unwrap_or(ROOT),
            size,
            modified,
        });
        self.children.push(Vec::new());
        match parent {
            Some(p) => self.children[p as usize].push(id),
            None => self.roots.push(id),
        }
        id
    }

    /// Folders take the total size and newest date of what is inside.
    pub fn finish(&mut self) {
        for id in (0..self.entries.len()).rev() {
            let (size, modified, parent) = {
                let e = &self.entries[id];
                (e.size, e.modified, e.parent)
            };
            if parent != ROOT {
                let p = &mut self.entries[parent as usize];
                p.size += size;
                p.modified = p.modified.max(modified);
            }
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// A made-up archive of exactly `count` entries: folders of 499 files.
    pub fn sample(count: usize) -> Tree {
        let mut tree = Tree::default();
        let kinds = [
            (".jpg", EntryKind::Image),
            (".txt", EntryKind::Text),
            (".rs", EntryKind::Code),
            (".mp4", EntryKind::Video),
            (".wav", EntryKind::Audio),
            (".tar.gz", EntryKind::Archive),
        ];
        let stems = [
            "IMG_20260615",
            "Gullfoss from the lower path, long exposure, second attempt after the rain",
            "report",
            "Þingvellir drone",
            "חוזה",
            "写真",
            "seagulls",
        ];
        let mut folder = None;
        let mut n = 0u32;
        while tree.len() < count {
            if tree.len() % 500 == 0 {
                let index = tree.len() / 500;
                folder = Some(tree.add(
                    None,
                    format!("Day {} - folder", index + 1),
                    EntryKind::Folder,
                    0,
                    29_000_000,
                ));
                continue;
            }
            n = n.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let (ext, kind) = kinds[(n >> 5) as usize % kinds.len()];
            let stem = stems[(n >> 11) as usize % stems.len()];
            tree.add(
                folder,
                format!("{stem} {}{ext}", tree.len()),
                kind,
                u64::from(n >> 7),
                29_000_000 + (n >> 12),
            );
        }
        tree.finish();
        tree
    }
}

struct State {
    open: Vec<bool>,
    selected: Vec<bool>,
    /// Entry ids in the order shown.
    visible: Vec<u32>,
    query: String,
    /// Every entry, in the current sort order.
    order: Vec<u32>,
}

pub struct RowsModel {
    tree: RefCell<Tree>,
    state: RefCell<State>,
    notify: ModelNotify,
    /// How many rows have been formatted, for the spike's measurements.
    pub formatted: Cell<u64>,
    /// Reports an inserted range as one notification, to show what Slint does with it.
    pub one_range: Cell<bool>,
}

impl RowsModel {
    pub fn new(tree: Tree) -> RowsModel {
        let state = State {
            open: vec![false; tree.len()],
            selected: vec![false; tree.len()],
            visible: tree.roots.clone(),
            query: String::new(),
            order: Vec::new(),
        };
        let model = RowsModel {
            tree: RefCell::new(tree),
            state: RefCell::new(state),
            notify: ModelNotify::default(),
            one_range: Cell::new(false),
            formatted: Cell::new(0),
        };
        model.sort(SortColumn::Name, false);
        model
    }

    /// The visible rows below `id`, in order.
    fn below(tree: &Tree, open: &[bool], ids: &[u32], out: &mut Vec<u32>) {
        for &id in ids {
            out.push(id);
            if open[id as usize] {
                Self::below(tree, open, &tree.children[id as usize], out);
            }
        }
    }

    fn rebuild(&self) {
        let tree = self.tree.borrow();
        let mut state = self.state.borrow_mut();
        let mut visible = std::mem::take(&mut state.visible);
        visible.clear();
        if state.query.is_empty() {
            Self::below(&tree, &state.open, &tree.roots, &mut visible);
        } else {
            let words: Vec<String> = state
                .query
                .split_whitespace()
                .map(str::to_lowercase)
                .collect();
            visible.extend(state.order.iter().copied().filter(|&id| {
                let fold = &tree.entries[id as usize].fold;
                words.iter().all(|w| fold.contains(w.as_str()))
            }));
        }
        state.visible = visible;
        drop(state);
        drop(tree);
        self.notify.reset();
    }

    /// One sort of everything, which the folders and the search results are then read from in
    /// order. Typing a letter is a single pass over `order`, with nothing to sort.
    pub fn sort(&self, column: SortColumn, descending: bool) {
        {
            let mut tree = self.tree.borrow_mut();
            let mut order: Vec<u32> = (0..tree.len() as u32).collect();
            order.sort_unstable_by(|&a, &b| compare(&tree, column, descending, a, b));
            tree.roots.clear();
            tree.children.iter_mut().for_each(Vec::clear);
            for &id in &order {
                match tree.entries[id as usize].parent {
                    ROOT => tree.roots.push(id),
                    parent => tree.children[parent as usize].push(id),
                }
            }
            self.state.borrow_mut().order = order;
        }
        self.rebuild();
    }

    pub fn set_query(&self, query: &str) {
        self.state.borrow_mut().query = query.to_string();
        self.rebuild();
    }

    pub fn open_all(&self) {
        let folders: Vec<bool> = self
            .tree
            .borrow()
            .entries
            .iter()
            .map(|e| e.kind == EntryKind::Folder)
            .collect();
        self.state.borrow_mut().open = folders;
        self.rebuild();
    }

    /// Opens or closes the folder in `row`.
    pub fn toggle_open(&self, row: usize) {
        let (opening, count) = {
            let tree = self.tree.borrow();
            let mut state = self.state.borrow_mut();
            let Some(&id) = state.visible.get(row) else {
                return;
            };
            let entry = &tree.entries[id as usize];
            if entry.kind != EntryKind::Folder || !state.query.is_empty() {
                return;
            }
            let opening = !state.open[id as usize];
            let count = if opening {
                state.open[id as usize] = true;
                let mut inserted = Vec::new();
                Self::below(
                    &tree,
                    &state.open,
                    &tree.children[id as usize],
                    &mut inserted,
                );
                let count = inserted.len();
                state.visible.splice(row + 1..row + 1, inserted);
                count
            } else {
                state.open[id as usize] = false;
                let count = state.visible[row + 1..]
                    .iter()
                    .take_while(|&&c| tree.entries[c as usize].depth > entry.depth)
                    .count();
                state.visible.drain(row + 1..row + 1 + count);
                count
            };
            (opening, count)
        };
        self.notify.row_changed(row);
        if opening {
            if self.one_range.get() {
                self.notify.row_added(row + 1, count);
            } else {
                // Slint 1.19.1 moves the view when one range inserted above it is longer than the
                // number of rows above it. Single rows are always counted correctly.
                for i in 0..count {
                    self.notify.row_added(row + 1 + i, 1);
                }
            }
        } else {
            self.notify.row_removed(row + 1, count);
        }
    }

    /// Selects only `row`, or adds it when `add` is set.
    pub fn select(&self, row: usize, add: bool) {
        let changed: Vec<usize> = {
            let mut state = self.state.borrow_mut();
            let Some(&id) = state.visible.get(row) else {
                return;
            };
            let mut changed = vec![row];
            if !add {
                let selected = std::mem::take(&mut state.selected);
                changed.extend(
                    state
                        .visible
                        .iter()
                        .enumerate()
                        .filter(|&(_, &v)| selected[v as usize])
                        .map(|(i, _)| i),
                );
                state.selected = vec![false; selected.len()];
            }
            state.selected[id as usize] = true;
            changed
        };
        for row in changed {
            self.notify.row_changed(row);
        }
    }
}

fn compare(
    tree: &Tree,
    column: SortColumn,
    descending: bool,
    a: u32,
    b: u32,
) -> std::cmp::Ordering {
    let (x, y) = (&tree.entries[a as usize], &tree.entries[b as usize]);
    // Folders come first whatever the direction.
    let folders = (y.kind == EntryKind::Folder).cmp(&(x.kind == EntryKind::Folder));
    let by = match column {
        SortColumn::Name => natural(&x.fold, &y.fold),
        SortColumn::Size => x.size.cmp(&y.size),
        SortColumn::Modified => x.modified.cmp(&y.modified),
    };
    folders
        .then(if descending { by.reverse() } else { by })
        .then(a.cmp(&b))
}

/// The way people count: `2` before `10`.
pub fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    loop {
        match (a.first(), b.first()) {
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                // The digit run, without its leading zeros.
                fn take<'a>(s: &mut &'a [u8]) -> &'a [u8] {
                    let n = s.iter().take_while(|c| c.is_ascii_digit()).count();
                    let (digits, rest) = s.split_at(n);
                    *s = rest;
                    let zeros = digits.iter().take_while(|&&c| c == b'0').count();
                    &digits[zeros..]
                }
                let (m, n) = (take(&mut a), take(&mut b));
                let order = m.len().cmp(&n.len()).then_with(|| m.cmp(n));
                if order.is_ne() {
                    return order;
                }
            }
            (Some(x), Some(y)) if x == y => (a, b) = (&a[1..], &b[1..]),
            (x, y) => return x.cmp(&y),
        }
    }
}

/// Replaces what could disguise a name: control characters and text-direction controls.
pub fn clean(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '\u{200E}'
            | '\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{061C}'
            | '\u{2028}'
            | '\u{2029}' => '\u{FFFD}',
            c if c.is_control() => '\u{FFFD}',
            c => c,
        })
        .collect()
}

/// Splits off the extension that must always be visible.
pub fn split_name(name: &str) -> (&str, &str) {
    let Some(dot) = name.rfind('.').filter(|&d| d > 0) else {
        return (name, "");
    };
    let mut start = dot;
    let stem = &name[..dot];
    if let Some(inner) = stem.rfind('.').filter(|&d| d > 0) {
        let pair = &name[inner..];
        if [".tar.gz", ".min.js"]
            .iter()
            .any(|p| pair.eq_ignore_ascii_case(p))
        {
            start = inner;
        }
    }
    if name[start..].chars().count() > 12 {
        return (name, "");
    }
    name.split_at(start)
}

/// Powers of 1000: one decimal under 100, none from 100, none for KB.
pub fn size_text(bytes: u64) -> String {
    let units = ["KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} bytes");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 999.5 && unit + 1 < units.len() {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 || value >= 99.95 {
        format!("{value:.0} {}", units[unit])
    } else {
        format!("{value:.1} {}", units[unit])
    }
}

/// A stand-in for the system's short date and time.
fn date_text(minutes: u32) -> String {
    let (days, minute) = (i64::from(minutes / 1440), minutes % 1440);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let names = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!(
        "{day} {} {year} {:02}:{:02}",
        names[(month - 1) as usize],
        minute / 60,
        minute % 60
    )
}

impl Model for RowsModel {
    type Data = EntryRow;

    fn row_count(&self) -> usize {
        self.state.borrow().visible.len()
    }

    fn row_data(&self, row: usize) -> Option<EntryRow> {
        let tree = self.tree.borrow();
        let state = self.state.borrow();
        let &id = state.visible.get(row)?;
        let e = &tree.entries[id as usize];
        self.formatted.set(self.formatted.get() + 1);

        let name = clean(&e.name);
        let folder = e.kind == EntryKind::Folder;
        let (stem, ext) = if folder {
            (name.as_str(), "")
        } else {
            split_name(&name)
        };
        let size = size_text(e.size);
        let modified = date_text(e.modified);
        let mut spoken = name.clone();
        if folder {
            spoken.push_str(", folder");
        }
        spoken = format!("{spoken}, {size}, {modified}, level {}", e.depth + 1);
        let location = match (state.query.is_empty(), e.parent) {
            (false, p) if p != ROOT => clean(&tree.entries[p as usize].name),
            _ => String::new(),
        };
        Some(EntryRow {
            id: id as i32,
            stem: stem.into(),
            ext: ext.into(),
            location: location.into(),
            detail: Default::default(),
            depth: i32::from(e.depth),
            kind: e.kind,
            open: state.open[id as usize],
            tick: if state.selected[id as usize] { 2 } else { 0 },
            flag: EntryFlag::None,
            size: size.into(),
            modified: modified.into(),
            spoken: spoken.into(),
        })
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}
