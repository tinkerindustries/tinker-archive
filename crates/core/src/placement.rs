//! Where the files of an archive go when nothing that is there may be merged
//! into: [`Destination::Unused`](crate::Destination::Unused).
//!
//! The sink and the preview a front end shows use the functions here, so that
//! they cannot disagree.

use std::ffi::{OsStr, OsString};
use std::path::Path;

use crate::entry::Entry;
use crate::names::next_free_name;
use crate::sink::{Plan, SinkOptions, TopLevel, plan_entry, same_name_key};

/// The names at the top of what extraction would write.
///
/// Fill it from a listing, one [`add`](Self::add) per selected entry, then ask
/// for [`placement`](Self::placement).
#[derive(Clone, Debug, Default)]
pub struct TopItems {
    first: Option<(Vec<u8>, TopLevel)>,
    several: bool,
    /// Whether the first name was a folder when it first appeared, which is all
    /// there is to go on when it has to be made.
    first_is_directory: bool,
}

/// What a name did to a [`TopItems`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Noted {
    /// The first name of all.
    First,
    /// The first name that differs from the first.
    Second,
    Other,
}

impl TopItems {
    /// Nothing yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds an entry that is to be extracted with these options. One that the
    /// sink would refuse or leave out adds nothing.
    pub fn add(&mut self, options: &SinkOptions, entry: &Entry) {
        if !options.leaves_out(entry)
            && let Plan::Go(planned) = plan_entry(entry, options)
        {
            self.note(&planned.components, planned.is_directory);
        }
    }

    pub(crate) fn note(&mut self, components: &[OsString], is_directory: bool) -> Noted {
        let Some(name) = components.first() else {
            return Noted::Other;
        };
        let key = same_name_key(name);
        let is_directory = is_directory || components.len() > 1;
        match &mut self.first {
            None => {
                let top = TopLevel {
                    name: name.clone(),
                    is_directory,
                };
                self.first = Some((key, top));
                self.first_is_directory = is_directory;
                Noted::First
            }
            Some((first, top)) if *first == key => {
                top.is_directory |= is_directory;
                Noted::Other
            }
            Some(_) if !self.several => {
                self.several = true;
                Noted::Second
            }
            Some(_) => Noted::Other,
        }
    }

    /// The first name, whether or not there are others.
    pub(crate) fn first(&self) -> Option<&TopLevel> {
        self.first.as_ref().map(|(_, top)| top)
    }

    /// Whether there is more than one name.
    pub fn several(&self) -> bool {
        self.several
    }

    /// The only item, if there is exactly one.
    pub fn single(&self) -> Option<&TopLevel> {
        self.first().filter(|_| !self.several)
    }

    /// The first item's name is now `name`.
    pub(crate) fn rename_first(&mut self, name: OsString) {
        if let Some((_, top)) = &mut self.first {
            top.name = name;
        }
    }

    /// Whether an archive whose only item is the first one puts it straight into
    /// the base folder. With `always_folder` only a folder of the same name may,
    /// since it is the folder asked for.
    pub(crate) fn lands_directly(&self, folder: &OsStr, always_folder: bool) -> bool {
        !always_folder
            || self.first_is_directory
                && self
                    .first()
                    .is_some_and(|top| same_name_key(&top.name) == same_name_key(folder))
    }

    /// What extracting to [`Destination::Unused`](crate::Destination::Unused)
    /// would put in `base`, looking at `base` as it is now.
    ///
    /// `complete` says that every entry has been added. Until it has, the number
    /// of items is not known, and the answer is the folder. `None` means nothing
    /// would be written.
    pub fn placement(
        &self,
        base: &Path,
        folder: &OsStr,
        always_folder: bool,
        complete: bool,
    ) -> Option<Placement> {
        if complete && self.first.is_none() {
            return None;
        }
        let direct = self
            .single()
            .filter(|_| complete && self.lands_directly(folder, always_folder));
        let (wanted, is_directory, numbered_as) = match direct {
            Some(top) => (
                top.name.as_os_str(),
                top.is_directory,
                self.first_is_directory,
            ),
            None => (folder, true, true),
        };
        let name = next_free_name(base, wanted, numbered_as);
        Some(Placement {
            taken: (name != wanted).then(|| wanted.to_owned()),
            name,
            is_directory,
            in_folder: direct.is_none(),
        })
    }
}

/// What a front end shows as the destination before extracting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placement {
    /// What appears in the base folder.
    pub name: OsString,
    /// Whether that is a folder.
    pub is_directory: bool,
    /// Whether it is a folder made to hold the items, rather than the archive's
    /// only item.
    pub in_folder: bool,
    /// The name that was wanted, if it was taken and [`name`](Self::name) is the
    /// next free one.
    pub taken: Option<OsString>,
}
