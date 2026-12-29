//! What the job has put at each path: for hard links, for links that a later
//! entry supersedes, and for entries that take the place of earlier ones.
//!
//! Paths are kept as hashes, so that memory does not grow with their lengths.
//! Only the names that an archive uses twice are kept as they are.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::identity::Identity;
use crate::safety::fold_key;

/// Most times the folders are listed to tell whether the disk takes two
/// spellings for one name. After that it is taken to do as it did last, so that
/// an archive full of such names cannot make this cost the square of their
/// number.
const MOST_LISTINGS: u32 = 100;

/// Something the job made, as the report counts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Object {
    /// A file of this many bytes.
    File(u64),
    Hardlink,
    Symlink,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Standing {
    pub(super) object: Object,
    /// Whether it was counted as made by an earlier run.
    pub(super) resumed: bool,
}

/// An entry's name, as the other entries of the archive bear on it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Name {
    /// Equal for spellings that some disk takes for one name.
    pub(super) folded: u64,
    /// The hash of the path of the first file or link of this name, if this
    /// entry is not it.
    pub(super) first: Option<u64>,
}

/// An entry that has been written.
pub(super) struct Note<'a> {
    pub(super) index: u64,
    pub(super) seq: u64,
    /// The hash of `path`.
    pub(super) key: u64,
    /// Where the entry asked to be, relative to the destination.
    pub(super) path: &'a Path,
    /// Where it went instead.
    pub(super) renamed: Option<PathBuf>,
    pub(super) kept: Standing,
    pub(super) name: Name,
}

/// What an entry is about to replace, if the job made it.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Replaced {
    pub(super) kept: Standing,
    /// Set if it was spelled differently, to how, where that is known.
    pub(super) merged: Option<Option<PathBuf>>,
}

/// The last file or link written under a name that came up twice.
struct Repeated {
    seq: u64,
    index: u64,
    key: u64,
    path: PathBuf,
}

struct At {
    seq: u64,
    /// What the job has at the path itself: not under another name.
    here: Option<Standing>,
}

#[derive(Default)]
pub(super) struct Written {
    by_path: HashMap<u64, At>,
    renamed: HashMap<PathBuf, PathBuf>,
    repeated: HashMap<u64, Repeated>,
    listings: u32,
    /// What the last listing showed.
    ignores_case: Option<bool>,
}

impl Written {
    pub(super) fn note(&mut self, note: Note<'_>) {
        let at = self.by_path.entry(note.key).or_insert(At {
            seq: note.seq,
            here: None,
        });
        at.seq = note.seq;
        if let Some(renamed) = note.renamed {
            self.renamed.insert(note.path.to_owned(), renamed);
            return;
        }
        at.here = Some(note.kept);
        self.renamed.remove(note.path);
        if note.name.first.is_some() {
            let repeated = Repeated {
                seq: note.seq,
                index: note.index,
                key: note.key,
                path: note.path.to_owned(),
            };
            self.repeated.insert(note.name.folded, repeated);
        }
    }

    /// Where the job put the path with this hash, if it produced it, and by
    /// which turn.
    pub(super) fn get(&self, key: u64, path: &Path) -> Option<(u64, PathBuf)> {
        let seq = self.by_path.get(&key)?.seq;
        let at = self
            .renamed
            .get(path)
            .map_or_else(|| path.to_owned(), Clone::clone);
        Some((seq, at))
    }

    /// What the job made that an entry for `path` is about to replace, if
    /// anything is there. Call it before the entry is put there. `on_disk`
    /// gives where a path of the destination is.
    pub(super) fn replacing(
        &mut self,
        key: u64,
        path: &Path,
        name: Name,
        on_disk: impl Fn(&Path) -> Option<PathBuf>,
    ) -> Option<Replaced> {
        // Nearly every entry: no other has had its name.
        let first = name.first?;
        // A link is asked about before it is known whether anything is there.
        fs::symlink_metadata(on_disk(path)?).ok()?;
        let quiet = |kept| Replaced { kept, merged: None };
        let same = self.by_path.get(&key).and_then(|at| at.here).map(quiet);
        let (last, spelled) = match self.repeated.get(&name.folded) {
            Some(repeated) => (repeated.key, Some(repeated.path.clone())),
            None => (first, None),
        };
        if last == key {
            return same;
        }
        let Some(theirs) = self.by_path.get(&last).and_then(|at| at.here) else {
            return same;
        };
        // Another spelling was written last. Is it one object with this one?
        let earlier = match spelled {
            Some(earlier) => {
                let one = same_object(&on_disk, &earlier, path);
                one.then_some(Some(earlier))
            }
            None => match self.listed(&on_disk, path) {
                Listed::Apart => None,
                Listed::One(listed) => Some((listed != path).then_some(listed)),
                Listed::Unknown(one) => one.then_some(None),
            },
        };
        match earlier {
            Some(earlier) => Some(Replaced {
                kept: theirs,
                merged: Some(earlier),
            }),
            None => same,
        }
    }

    /// A later file that has taken the place a link of turn `seq` was to have at
    /// `path`, under another spelling: its index and path.
    pub(super) fn superseding(
        &self,
        seq: u64,
        path: &Path,
        name: Name,
        on_disk: impl Fn(&Path) -> Option<PathBuf>,
    ) -> Option<(u64, PathBuf)> {
        let later = self.repeated.get(&name.folded)?;
        let supersedes =
            later.seq > seq && later.path != path && same_object(&on_disk, &later.path, path);
        supersedes.then(|| (later.index, later.path.clone()))
    }

    fn listed(&mut self, on_disk: impl Fn(&Path) -> Option<PathBuf>, path: &Path) -> Listed {
        let usual = self
            .ignores_case
            .unwrap_or(cfg!(any(windows, target_os = "macos")));
        if self.listings >= MOST_LISTINGS {
            return Listed::Unknown(usual);
        }
        self.listings += 1;
        let listed = on_disk(path).map(|actual| spelled_on_disk(&actual, path));
        match listed {
            Some(Ok(listed)) => {
                self.ignores_case = Some(listed.is_some());
                listed.map_or(Listed::Apart, Listed::One)
            }
            _ => Listed::Unknown(usual),
        }
    }
}

enum Listed {
    /// The disk has this spelling and another one.
    Apart,
    /// The disk has one name for the path, spelled so.
    One(PathBuf),
    /// It could not be looked at. Whether there is likely one.
    Unknown(bool),
}

fn same_object(on_disk: impl Fn(&Path) -> Option<PathBuf>, a: &Path, b: &Path) -> bool {
    let look = |path: &Path| Identity::of(&on_disk(path)?).ok();
    matches!((look(a), look(b)), (Some((a, _)), Some((b, _))) if a.same_object(&b))
}

/// How the folders spell the names of `relative`, which is at `actual`. `None`
/// if one of them lists more than one spelling: the disk tells them apart.
fn spelled_on_disk(actual: &Path, relative: &Path) -> io::Result<Option<PathBuf>> {
    let names: Vec<_> = relative.components().collect();
    let Some(mut folder) = actual.ancestors().nth(names.len()).map(Path::to_owned) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let mut spelled = PathBuf::new();
    let tail = actual.components().skip(folder.components().count());
    for component in tail {
        let wanted = fold_key(component.as_os_str().as_encoded_bytes());
        let mut found = None;
        for entry in fs::read_dir(&folder)? {
            let name = entry?.file_name();
            if fold_key(name.as_encoded_bytes()) == wanted && found.replace(name).is_some() {
                return Ok(None);
            }
        }
        let found = found.ok_or(io::ErrorKind::NotFound)?;
        folder.push(&found);
        spelled.push(found);
    }
    Ok(Some(spelled))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_listings_say_how_the_disk_spells_a_name() {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("Dir")).unwrap();
        fs::write(folder.path().join("Dir/Name"), "").unwrap();
        let relative = Path::new("dir/name");
        let actual = folder.path().join(relative);
        let found = spelled_on_disk(&actual, relative).unwrap();
        assert_eq!(found, Some(PathBuf::from_iter(["Dir", "Name"])));
        // A second spelling beside it, where the disk has room for one.
        if fs::create_dir(folder.path().join("dir")).is_ok() {
            fs::write(folder.path().join("dir/name"), "").unwrap();
            assert_eq!(spelled_on_disk(&actual, relative).unwrap(), None);
        }
    }

    #[test]
    fn an_archive_cannot_have_the_folders_listed_without_end() {
        let mut written = Written::default();
        let nowhere = |_: &Path| None;
        for _ in 0..MOST_LISTINGS + 5 {
            assert!(matches!(
                written.listed(nowhere, Path::new("a")),
                Listed::Unknown(_)
            ));
        }
        assert_eq!(written.listings, MOST_LISTINGS);
    }
}
