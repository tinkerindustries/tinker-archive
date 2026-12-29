//! Whole operations on an open archive: extract with its layout decided, test,
//! and list within limits.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use crate::archive::{Archive, Outcome, Selection, run};
use crate::entry::Entry;
use crate::error::{Error, Limit, Result, UnsafeReason};
use crate::job::JobContext;
use crate::names;
use crate::placement::TopItems;
use crate::sink::{
    LateFolder, Limits, Placed, Plan, Report, Sink, SinkOptions, Source, check_size, plan_entry,
};

/// Where an archive is extracted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Destination {
    /// Into this folder. Links in its path are followed: the caller's user
    /// named it.
    Folder(PathBuf),
    /// Into `folder` inside `base`. Unlike `base`, it must not be a link.
    Named {
        /// The folder the user chose.
        base: PathBuf,
        /// The folder in it, usually [`folder_name`].
        folder: OsString,
    },
    /// Into `base` if everything is under one top-level name, so that nothing
    /// is scattered about, and into `folder` inside it otherwise.
    Auto {
        /// The folder the user chose.
        base: PathBuf,
        /// The folder to use for several items, usually [`folder_name`].
        folder: OsString,
    },
    /// Into `base` without merging with anything there: what appears in it is
    /// new, under the next free name if the one wanted is taken (`name (1)`).
    ///
    /// A single top-level item goes straight into `base`; several go into
    /// `folder`. [`TopItems`](crate::TopItems) says beforehand which it will be.
    /// A forward-only archive is still read only once: a second top-level name
    /// moves the first item into the folder.
    Unused {
        /// The folder the user chose.
        base: PathBuf,
        /// The folder to use for several items, usually [`archive_name`].
        ///
        /// [`archive_name`]: crate::archive_name
        folder: OsString,
        /// Put everything in `folder`, even a single item. A folder of that very
        /// name is not put inside another.
        always_folder: bool,
    },
}

/// The folder to use for `archive` in `base`: its [`archive_name`], with
/// `-extracted` added if a file already has that name.
///
/// [`archive_name`]: crate::archive_name
pub fn folder_name(archive: &Path, base: &Path) -> OsString {
    let mut folder = names::archive_name(archive);
    let taken = fs::symlink_metadata(base.join(&folder)).is_ok_and(|m| !m.is_dir());
    // A reserved name has it already.
    let added = folder.as_encoded_bytes().ends_with(b"-extracted");
    if taken && !added {
        folder.push("-extracted");
    }
    folder
}

/// Extracts the selected entries of `archive` to `destination`.
///
/// Links are made and folder metadata applied at the end. Everything that
/// happened is in the [`Outcome`].
///
/// With a [`Journal`](crate::Journal) that has been used for this archive
/// before, `destination` is ignored: the job carries on where that one left off.
pub fn extract(
    archive: &mut dyn Archive,
    destination: &Destination,
    selection: &Selection,
    options: SinkOptions,
    job: &JobContext,
) -> Outcome {
    let earlier = options
        .journal
        .as_ref()
        .and_then(|journal| journal.placed(&Source::of(&*archive)));
    if let Some(placed) = earlier {
        return resume(archive, &placed, selection, options, job);
    }
    match destination {
        Destination::Folder(folder) => into(archive, folder, selection, options, job),
        Destination::Named { base, folder } => {
            into_named(archive, base, folder, selection, options, job)
        }
        Destination::Auto { base, folder } => {
            automatic(archive, base, folder, selection, options, job)
        }
        Destination::Unused {
            base,
            folder,
            always_folder,
        } => unused(
            archive,
            base,
            folder,
            *always_folder,
            selection,
            options,
            job,
        ),
    }
}

/// Decodes the selected entries, writing nothing.
pub fn test(
    archive: &mut dyn Archive,
    selection: &Selection,
    options: SinkOptions,
    job: &JobContext,
) -> Outcome {
    let sink = Sink::test(options, job);
    run(archive, job, selection, sink)
}

/// [`Archive::list`], stopping with an error if the archive is past a limit.
///
/// The size and ratio limits apply only to archives that are decoded to be
/// listed: an index can be read however much it promises.
pub fn list(
    archive: &mut dyn Archive,
    job: &JobContext,
    limits: &Limits,
    visit: &mut dyn FnMut(&Entry) -> ControlFlow<()>,
) -> Result<()> {
    let mut declared = Declared::new(limits, archive, !archive.lists_cheaply());
    let mut exceeded = None;
    let progress = job.progress().clone();
    let input_done = || progress.input_done.load(Ordering::Relaxed);
    archive.list(
        job,
        &mut |entry| match declared.add(entry, input_done(), true) {
            Ok(()) => visit(entry),
            Err(error) => {
                exceeded = Some(error);
                ControlFlow::Break(())
            }
        },
    )?;
    match exceeded {
        Some(error) => Err(error),
        None => declared.finish(input_done()),
    }
}

/// The limits applied to what an archive says about itself, to stop early.
struct Declared<'a> {
    limits: &'a Limits,
    input_size: Option<u64>,
    sizes: bool,
    entries: u64,
    total: u64,
}

impl<'a> Declared<'a> {
    fn new(limits: &'a Limits, archive: &dyn Archive, sizes: bool) -> Self {
        Self {
            limits,
            input_size: archive.input_size(),
            sizes,
            entries: 0,
            total: 0,
        }
    }

    /// Counts an entry, and its size if reading the archive means decoding it.
    fn add(&mut self, entry: &Entry, input_done: u64, decoded: bool) -> Result<()> {
        self.entries += 1;
        if let Some(max) = self.limits.max_entries
            && self.entries > max
        {
            return Err(Error::LimitExceeded(Limit::Entries { max }));
        }
        if !self.sizes || !decoded {
            return Ok(());
        }
        let before = self.total;
        self.total = self.total.saturating_add(entry.size.unwrap_or(0));
        match self.input_size {
            Some(size) => check_size(self.limits, self.total, size, Some(size)),
            // Of a stream only what has been decoded can be compared.
            None => check_size(self.limits, before, input_done, None),
        }
    }

    /// Checks the last entry of a stream, once it has been read past.
    fn finish(&self, input_done: u64) -> Result<()> {
        if self.sizes && self.input_size.is_none() {
            check_size(self.limits, self.total, input_done, None)?;
        }
        Ok(())
    }
}

fn failed(error: Error) -> Outcome {
    Outcome {
        report: Report::default(),
        error: Some(error),
    }
}

/// A sink that writes under `folder`, what `archive` gives it.
fn sink_for(
    archive: &dyn Archive,
    folder: &Path,
    options: SinkOptions,
    job: &JobContext,
) -> Result<Sink> {
    let mut sink = Sink::extract(folder, options, job)?;
    sink.reading(archive);
    Ok(sink)
}

fn into(
    archive: &mut dyn Archive,
    folder: &Path,
    selection: &Selection,
    options: SinkOptions,
    job: &JobContext,
) -> Outcome {
    match sink_for(archive, folder, options, job) {
        Ok(sink) => run(archive, job, selection, sink),
        Err(error) => failed(error),
    }
}

/// Extracts into a folder whose name was chosen here, so a link there is one
/// the user did not ask to have followed.
fn into_named(
    archive: &mut dyn Archive,
    base: &Path,
    folder: &OsStr,
    selection: &Selection,
    options: SinkOptions,
    job: &JobContext,
) -> Outcome {
    let path = base.join(folder);
    // Junctions count as symbolic links here.
    if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
        return failed(Error::Unsafe(UnsafeReason::ThroughLink));
    }
    into(archive, &path, selection, options, job)
}

/// Extracts into a new folder in `base`, under the next free name from
/// `folder`.
fn into_new(
    archive: &mut dyn Archive,
    base: &Path,
    folder: &OsStr,
    selection: &Selection,
    options: SinkOptions,
    job: &JobContext,
) -> Outcome {
    match sink_for(archive, base, options, job) {
        Ok(sink) => {
            sink.use_new_folder(folder);
            run(archive, job, selection, sink)
        }
        Err(error) => failed(error),
    }
}

fn automatic(
    archive: &mut dyn Archive,
    base: &Path,
    folder: &OsStr,
    selection: &Selection,
    options: SinkOptions,
    job: &JobContext,
) -> Outcome {
    // A stream cannot be read twice, nor extracted again if a move fails.
    if archive.path().is_none() {
        return into_named(archive, base, folder, selection, options, job);
    }
    if !archive.lists_cheaply() {
        let top = match top_names(archive, selection, &options, job, false) {
            Ok(items) => items.first().map(|top| top.name.clone()),
            Err(error) => return failed(error),
        };
        let Some(top) = top else {
            return into(archive, base, selection, options, job);
        };
        let exists = |name: &OsStr| fs::symlink_metadata(base.join(name)).is_ok();
        if !exists(&top) && !exists(folder) {
            let late = LateFolder {
                folder: folder.to_owned(),
                new: None,
            };
            return placing_late(archive, base, late, selection, options, job);
        }
    }
    match top_names(archive, selection, &options, job, true) {
        Ok(items) if items.several() => into_named(archive, base, folder, selection, options, job),
        Ok(_) => into(archive, base, selection, options, job),
        Err(error) => failed(error),
    }
}

fn unused(
    archive: &mut dyn Archive,
    base: &Path,
    folder: &OsStr,
    always_folder: bool,
    selection: &Selection,
    options: SinkOptions,
    job: &JobContext,
) -> Outcome {
    // A stream cannot be extracted again if a move fails.
    if archive.path().is_none() {
        return into_new(archive, base, folder, selection, options, job);
    }
    if !archive.lists_cheaply() {
        let late = LateFolder {
            folder: folder.to_owned(),
            new: Some(always_folder),
        };
        return placing_late(archive, base, late, selection, options, job);
    }
    let items = match top_names(archive, selection, &options, job, true) {
        Ok(items) => items,
        Err(error) => return failed(error),
    };
    let Some(first) = items.first() else {
        // Nothing to write, and so nothing to make.
        return into(archive, base, selection, options, job);
    };
    if items.several() || !items.lands_directly(folder, always_folder) {
        return into_new(archive, base, folder, selection, options, job);
    }
    match sink_for(archive, base, options, job) {
        Ok(sink) => {
            sink.pend_top(&first.name);
            run(archive, job, selection, sink)
        }
        Err(error) => failed(error),
    }
}

/// The top-level names extraction would write, up to the first one, or with
/// `until_second` as far as it takes to know whether there are several.
///
/// A listing that fails still gives what it saw: extraction will run into the
/// same trouble and report it.
fn top_names(
    archive: &mut dyn Archive,
    selection: &Selection,
    options: &SinkOptions,
    job: &JobContext,
    until_second: bool,
) -> Result<TopItems> {
    let mut items = TopItems::new();
    let mut declared = Declared::new(&options.limits, archive, true);
    let mut exceeded = None;
    let progress = job.progress().clone();
    let cheap = archive.lists_cheaply();
    let listed = archive.list(job, &mut |entry| {
        let selected = selection.contains(entry);
        let read = progress.input_done.load(Ordering::Relaxed);
        // What a stream skips is decoded all the same.
        if let Err(error) = declared.add(entry, read, selected || !cheap) {
            exceeded = Some(error);
            return ControlFlow::Break(());
        }
        if !selected {
            return ControlFlow::Continue(());
        }
        if let Plan::Go(planned) = plan_entry(entry, options) {
            items.note(&planned.components, planned.is_directory);
        }
        let done = if until_second {
            items.several()
        } else {
            items.first().is_some()
        };
        if done {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    });
    match (listed, exceeded) {
        // Declared sizes or counts are over a limit: write nothing.
        (_, Some(error)) => Err(error),
        (Err(Error::Cancelled), None) => Err(Error::Cancelled),
        _ => Ok(items),
    }
}

/// Writes straight to `base`, moving into the archive's folder if a second
/// top-level name turns up, so that the archive is read only once.
fn placing_late(
    archive: &mut dyn Archive,
    base: &Path,
    late: LateFolder,
    selection: &Selection,
    options: SinkOptions,
    job: &JobContext,
) -> Outcome {
    let sink = match sink_for(archive, base, options.clone(), job) {
        Ok(sink) => sink,
        Err(error) => return failed(error),
    };
    sink.place_late(late.clone());
    run_late(archive, base, &late, sink, selection, options, job)
}

/// Runs a sink with a decision still to come, and starts again straight into
/// the folder if the move there failed.
fn run_late(
    archive: &mut dyn Archive,
    base: &Path,
    late: &LateFolder,
    sink: Sink,
    selection: &Selection,
    options: SinkOptions,
    job: &JobContext,
) -> Outcome {
    let extraction = archive.extract(job, selection, &sink);
    if !sink.restart_requested() {
        return sink.finish(extraction);
    }
    drop(sink);
    if let Some(observer) = &options.observer {
        observer.restarted();
    }
    if late.new.is_some() {
        into_new(archive, base, &late.folder, selection, options, job)
    } else {
        into_named(archive, base, &late.folder, selection, options, job)
    }
}

/// Carries on a job that the journal remembers.
fn resume(
    archive: &mut dyn Archive,
    placed: &Placed,
    selection: &Selection,
    options: SinkOptions,
    job: &JobContext,
) -> Outcome {
    let base = &placed.destination;
    let sink = match sink_for(archive, base, options.clone(), job) {
        Ok(sink) => sink,
        Err(error) => return failed(error),
    };
    sink.resume(placed);
    match &placed.late {
        Some(late) => run_late(archive, base, late, sink, selection, options, job),
        None => run(archive, job, selection, sink),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicU32;

    use super::*;
    use crate::sink::{EntryEvent, FAIL_MOVES, Observer};

    #[test]
    fn folders_are_named_after_the_archive() {
        for (archive, folder) in [
            ("x/linux-6.tar.gz", "linux-6"),
            ("A.TGZ", "A"),
            ("a.tar", "a"),
            ("a.7z.001", "a"),
            ("a.zip.001", "a"),
            ("a.part01.rar", "a"),
            ("a.part.rar", "a.part"),
            ("a.r00", "a"),
            ("a.z01", "a"),
            ("setup.exe", "setup"),
            ("notes.zip", "notes"),
            ("v1.2.zip", "v1.2"),
            ("dots. . .zip", "dots"),
            ("noextension", "noextension"),
            (".zip", "archive"),
            ("...zip", "archive"),
            ("con.tar.gz", "con-extracted"),
            (".hidden", ".hidden"),
        ] {
            let base = Path::new("no/such/base");
            assert_eq!(folder_name(Path::new(archive), base), folder, "{archive}");
        }
    }

    #[test]
    fn a_file_with_the_folders_name_is_stepped_around() {
        let base = tempfile::tempdir().unwrap();
        fs::write(base.path().join("data"), b"").unwrap();
        fs::create_dir(base.path().join("folder")).unwrap();
        let name = |archive| folder_name(Path::new(archive), base.path());
        assert_eq!(name("data"), "data-extracted");
        assert_eq!(name("folder.zip"), "folder");
    }

    #[derive(Default)]
    struct Restarts(AtomicU32);

    impl Observer for Restarts {
        fn entry(&self, _: &EntryEvent<'_>) {}

        fn restarted(&self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn row74_when_the_move_fails_the_archive_is_extracted_again_into_the_folder() {
        use tinker_archive_testkit::tar::Tar;

        let tar = Tar::new().file("src/a", "a").file("LICENSE", "l");
        for bytes in [tar.clone().finish(), tar.gz()] {
            let root = tempfile::tempdir().unwrap();
            let archive = root.path().join("many.tar");
            fs::write(&archive, bytes).unwrap();
            let out = root.path().join("out");

            let job = JobContext::new();
            let mut archive = crate::open(&archive, &job).unwrap();
            let restarts = Arc::new(Restarts::default());
            let mut options = SinkOptions::for_archive(archive.as_ref());
            options.observer = Some(restarts.clone());
            let destination = Destination::Auto {
                base: out.clone(),
                folder: "many".into(),
            };

            FAIL_MOVES.set(true);
            let outcome = extract(
                archive.as_mut(),
                &destination,
                &Selection::All,
                options,
                &job,
            );
            FAIL_MOVES.set(false);

            assert!(outcome.is_success(), "{outcome:?}");
            assert_eq!(restarts.0.load(Ordering::Relaxed), 1);
            // Counted once, not twice.
            assert_eq!((outcome.report.files, outcome.report.bytes), (2, 2));
            assert_eq!(job.progress().snapshot().output_done, 2);
            let found: Vec<_> = tinker_archive_testkit::tree(&out).into_keys().collect();
            assert_eq!(found, ["many", "many/LICENSE", "many/src", "many/src/a"]);
        }
    }

    /// Puts a file of someone else's into the folder being written.
    struct Intruder(PathBuf);

    impl Observer for Intruder {
        fn entry(&self, _: &EntryEvent<'_>) {
            let folder = self.0.join("src");
            if folder.is_dir() {
                fs::write(folder.join("theirs"), "theirs").unwrap();
            }
        }

        fn wants_all(&self) -> bool {
            true
        }
    }

    #[test]
    fn undoing_a_failed_move_leaves_what_something_else_put_there() {
        use tinker_archive_testkit::tar::Tar;

        let tar = Tar::new().file("src/a", "a").file("LICENSE", "l");
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("many.tar");
        fs::write(&archive, tar.finish()).unwrap();
        let out = root.path().join("out");

        let job = JobContext::new();
        let mut archive = crate::open(&archive, &job).unwrap();
        let mut options = SinkOptions::for_archive(archive.as_ref());
        options.observer = Some(Arc::new(Intruder(out.clone())));
        let destination = Destination::Auto {
            base: out.clone(),
            folder: "many".into(),
        };

        FAIL_MOVES.set(true);
        let outcome = extract(
            archive.as_mut(),
            &destination,
            &Selection::All,
            options,
            &job,
        );
        FAIL_MOVES.set(false);

        match &outcome.error {
            Some(Error::Io { op, path, .. }) => {
                assert_eq!(*op, crate::IoOp::Remove);
                assert_eq!(*path, out.join("src"));
            }
            other => panic!("{other:?}"),
        }
        let found: Vec<_> = tinker_archive_testkit::tree(&out).into_keys().collect();
        assert_eq!(found, ["src", "src/theirs"]);
    }
}
