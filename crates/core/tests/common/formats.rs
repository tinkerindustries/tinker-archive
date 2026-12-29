//! The formats that tests about a front end's needs run through. To cover a
//! new backend, add it to [`KINDS`].

use super::{Member, Tar, tar};

/// A file with its data, or with `None` a folder.
pub type Item = (String, Option<Vec<u8>>);

/// One way of packing items into an archive.
pub struct Kind {
    pub name: &'static str,
    /// With the dot.
    pub extension: &'static str,
    pub build: fn(&[Item]) -> Vec<u8>,
}

pub const KINDS: [Kind; 2] = [
    Kind {
        name: "tar",
        extension: ".tar",
        build: |items| pack(items).finish(),
    },
    Kind {
        name: "tar.gz",
        extension: ".tar.gz",
        build: |items| pack(items).gz(),
    },
];

fn pack(items: &[Item]) -> Tar {
    items
        .iter()
        .fold(Tar::new(), |packed, (name, data)| match data {
            Some(data) => packed.file(name, data),
            None => packed.member(Member::new(tar::DIRECTORY, name)),
        })
}

/// Items from paths: one ending in `/` is a folder, and a file holds its path.
pub fn items<S: AsRef<str>>(paths: &[S]) -> Vec<Item> {
    paths
        .iter()
        .map(|path| {
            let path = path.as_ref();
            match path.strip_suffix('/') {
                Some(folder) => (folder.to_owned(), None),
                None => (path.to_owned(), Some(path.as_bytes().to_vec())),
            }
        })
        .collect()
}
