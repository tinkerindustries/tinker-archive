//! The formats that tests about a front end's needs run through. To cover a
//! new backend, add it to [`KINDS`].
//!
//! RAR is not here, because nothing may create a RAR archive: `tests/app_rar.rs`
//! covers it with samples made elsewhere.

use tinker_archive_testkit::sevenz::{Coding, SevenZ};
use tinker_archive_testkit::zip::Zip;

use super::{Member, Tar, tar};

/// A file with its data, or with `None` a folder.
pub type Item = (String, Option<Vec<u8>>);

/// One way of packing items into an archive.
pub struct Kind {
    pub name: &'static str,
    /// With the dot.
    pub extension: &'static str,
    /// Read from front to back, with no index to plan from, so that a listing
    /// can fail part-way.
    pub forward_only: bool,
    pub build: fn(&[Item]) -> Vec<u8>,
}

pub const KINDS: [Kind; 4] = [
    Kind {
        name: "tar",
        extension: ".tar",
        forward_only: true,
        build: |items| pack(items).finish(),
    },
    Kind {
        name: "tar.gz",
        extension: ".tar.gz",
        forward_only: true,
        build: |items| pack(items).gz(),
    },
    Kind {
        name: "zip",
        extension: ".zip",
        forward_only: false,
        build: zip,
    },
    Kind {
        name: "7z",
        extension: ".7z",
        forward_only: false,
        build: sevenz,
    },
];

fn zip(items: &[Item]) -> Vec<u8> {
    let packed = items
        .iter()
        .fold(Zip::new(), |packed, (name, data)| match data {
            Some(data) if data.is_empty() => packed.file(name, data),
            Some(data) => packed.deflated(name, data),
            None => packed.dir(name),
        });
    // The short end record counts to 65,535.
    if items.len() > 60_000 {
        packed.zip64_end().finish()
    } else {
        packed.finish()
    }
}

fn sevenz(items: &[Item]) -> Vec<u8> {
    items
        .iter()
        .fold(SevenZ::new(), |packed, (name, data)| match data {
            Some(data) if data.is_empty() => packed.empty_file(name),
            Some(data) => packed.file(&[Coding::Lzma2], name, data),
            None => packed.directory(name),
        })
        .build()
}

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
