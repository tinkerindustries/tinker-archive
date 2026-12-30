//! Extraction.
//!
//! The headers are read once to plan: what is selected, what has to be decoded
//! for it (the entries before it in a solid stream, the file a file copy
//! repeats), and the memory that takes. A second pass decodes.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::Ordering;

use super::{Item, Kind, RarArchive, Reader, Scanned, Scanner, allowance, entry};
use crate::archive::Selection;
use crate::error::{Damage, Error, Result};
use crate::formats::rar::adapter::{Allowance, Failure};
use crate::job::JobContext;
use crate::password::{Password, Rejection, Trial};
use crate::sink::{EntryWriter, Pipeline, Sink};

/// The smallest dictionary the decoder allocates.
const MIN_WINDOW: u64 = 1 << 18;
/// The decoder's buffers and tables beside the dictionary.
const DECODER: u64 = 8 << 20;
/// The most the PPMd mode of RAR 3 and 4 takes, which only the compressed data
/// says.
const PPMD: u64 = 256 << 20;
/// Most memory for keeping files that are repeated later.
const MAX_KEPT: u64 = 256 << 20;
/// Encrypted files tried before a password is taken to be wrong, when only
/// decoding can tell. More than one, in case one is damaged.
const TRIALS: usize = 3;
/// Errors after which the decoder has to be started again, before giving up.
const MAX_RESTARTS: u32 = 64;
const CHUNK: usize = 256 * 1024;
/// Less than this to decode, and UnRAR is given one thread. Each time an archive
/// is opened it may start 16, which costs about 2 ms: more than they save on
/// 2 MB, less on 20 MB (docs/rar.md).
const THREADS_PAY: u64 = 8 << 20;

/// What the plan knows about one entry.
#[derive(Clone, Default)]
struct Slot {
    selected: bool,
    /// Selected, but the sink's options leave nothing of it to write.
    skipped: bool,
    /// The data has to be decoded.
    decode: bool,
    /// It has to be decoded for a later entry, whether or not it is selected.
    for_others: bool,
    /// Has data of its own.
    data: bool,
    /// The dictionary, 0 if the data is stored.
    window: u64,
    may_use_ppmd: bool,
    solid: bool,
    encrypted: bool,
    password_check: bool,
    /// Decoding it shows whether a password is right: it has data of its own, or
    /// is a link that stores where it points.
    tells: bool,
    /// For a file copy, the entry it repeats.
    copy_of: Option<u64>,
    packed: u64,
    size: Option<u64>,
}

#[derive(Default)]
struct Plan {
    slots: Vec<Slot>,
    /// The names of encrypted entries that only decoding can try a password on.
    unchecked: BTreeMap<u64, String>,
    /// Entries that file copies repeat.
    sources: HashSet<u64>,
    /// What ended the reading of the headers.
    error: Option<Error>,
}

impl Plan {
    /// The last entry that anything has to be done for.
    fn last(&self) -> Option<usize> {
        self.slots
            .iter()
            .rposition(|slot| slot.selected || slot.decode)
    }

    /// Where decoding has to start for the entry at `index` to come out right.
    fn chain_start(&self, index: usize) -> usize {
        let mut start = index;
        if self.slots[index].window > 0 && self.slots[index].solid {
            for (at, slot) in self.slots[..index].iter().enumerate().rev() {
                if slot.window > 0 {
                    start = at;
                    if !slot.solid {
                        break;
                    }
                }
            }
        }
        start
    }

    /// The encrypted entries to try a password on, the quickest to decode
    /// first. An empty file or a directory "opens" with any password, so those
    /// are tried only when there is nothing else.
    fn candidates(&self) -> Vec<usize> {
        let cost = self.decoding_costs();
        let mut wanted: Vec<usize> = self
            .unchecked
            .keys()
            .map(|&index| index as usize)
            .filter(|&index| self.slots[index].selected || self.slots[index].decode)
            .collect();
        if wanted.iter().any(|&index| self.slots[index].tells) {
            wanted.retain(|&index| self.slots[index].tells);
        }
        wanted.sort_by_key(|&index| (cost[index], index));
        wanted.truncate(TRIALS);
        wanted
    }

    /// What the decoder may take for what is planned.
    fn allowance(&self, job: &JobContext) -> Allowance {
        let decoded = self
            .slots
            .iter()
            .filter(|slot| slot.decode)
            .fold(0u64, |sum, slot| {
                sum.saturating_add(slot.size.unwrap_or(u64::MAX))
            });
        let mut allowance = allowance(job);
        if decoded < THREADS_PAY {
            allowance.threads = 1;
        }
        allowance
    }

    /// For each entry, the bytes to be decoded to have it, as declared.
    fn decoding_costs(&self) -> Vec<u64> {
        let mut chain = 0u64;
        self.slots
            .iter()
            .map(|slot| {
                let size = slot.size.unwrap_or(u64::MAX);
                if slot.window == 0 {
                    return size;
                }
                if !slot.solid {
                    chain = 0;
                }
                chain = chain.saturating_add(size);
                chain
            })
            .collect()
    }

    /// Bytes the decoder needs for what is planned.
    fn memory(&self) -> u64 {
        let used = || self.slots.iter().filter(|slot| slot.decode);
        let Some(window) = used().map(|slot| slot.window).max().filter(|&w| w > 0) else {
            return 0;
        };
        let window = window.max(MIN_WINDOW);
        let ppmd = if used().any(|slot| slot.may_use_ppmd) {
            PPMD
        } else {
            0
        };
        // A copy may be decoded again beside the main pass.
        let second = if self.sources.is_empty() { 0 } else { window };
        window.saturating_add(second).saturating_add(DECODER + ppmd)
    }
}

fn plan(
    archive: &RarArchive,
    job: &JobContext,
    selection: &Selection,
    sink: &Sink,
) -> Result<Plan> {
    let mut plan = Plan::default();
    let mut copies: Vec<(u64, String)> = Vec::new();
    let mut scanner = Scanner::new(archive, job, false)?;
    loop {
        let Scanned { index, item } = match scanner.next(job) {
            Ok(Some(scanned)) => scanned,
            Ok(None) => break,
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(error) => {
                if plan.slots.is_empty() {
                    return Err(error);
                }
                plan.error = Some(error);
                break;
            }
        };
        let listed = entry(index, &item, &item.kind);
        let selected = selection.contains(&listed);
        let data = matches!(item.kind, Kind::File);
        if let Kind::Copy(name) = &item.kind
            && selected
        {
            copies.push((index, name.clone()));
        }
        if item.encrypted && !item.password_check {
            plan.unchecked.insert(index, item.path.as_str().to_owned());
        }
        plan.slots.push(Slot {
            selected,
            skipped: selected && sink.skips(&listed),
            data,
            window: item.window,
            may_use_ppmd: item.may_use_ppmd,
            solid: item.solid,
            encrypted: item.encrypted,
            password_check: item.password_check,
            tells: match item.kind {
                Kind::File => item.size != Some(0),
                Kind::StoredSymlink => true,
                _ => false,
            },
            packed: item.packed,
            size: item.size,
            ..Slot::default()
        });
    }
    if !copies.is_empty() {
        find_sources(archive, job, &mut plan, &copies)?;
    }

    // Backwards, so that what needs what is known.
    let mut needed_before = false;
    for (index, slot) in plan.slots.iter_mut().enumerate().rev() {
        if !slot.data {
            continue;
        }
        slot.for_others = plan.sources.contains(&(index as u64));
        if slot.window > 0 {
            slot.for_others |= needed_before;
            slot.decode = slot.selected || slot.for_others;
            needed_before = slot.decode && slot.solid;
        } else {
            slot.decode = slot.selected || slot.for_others;
        }
    }
    Ok(plan)
}

/// Fills in which entry each selected file copy repeats: the last one of that
/// name before it.
fn find_sources(
    archive: &RarArchive,
    job: &JobContext,
    plan: &mut Plan,
    copies: &[(u64, String)],
) -> Result<()> {
    let mut found: HashMap<&str, Vec<u64>> = copies
        .iter()
        .map(|(_, name)| (name.as_str(), Vec::new()))
        .collect();
    let mut scanner = Scanner::new(archive, job, false)?;
    loop {
        match scanner.next(job) {
            Ok(Some(Scanned { index, item })) => {
                if matches!(item.kind, Kind::File)
                    && let Some(at) = found.get_mut(item.path.as_str())
                {
                    at.push(index);
                }
            }
            Ok(None) => break,
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            // Already noted by the first pass.
            Err(_) => break,
        }
    }
    for (copy, name) in copies {
        let source = found
            .get(name.as_str())
            .and_then(|at| at.iter().rev().find(|&&at| at < *copy))
            .copied();
        if let Some(source) = source
            && let Some(slot) = plan.slots.get_mut(*copy as usize)
        {
            slot.copy_of = Some(source);
            plan.sources.insert(source);
        }
    }
    Ok(())
}

/// A reader and where it is, counting a file split over volumes once.
struct Cursor {
    reader: Reader,
    /// The index the next new entry gets.
    next: usize,
    /// The last header read continues in the next volume.
    continues: bool,
}

impl Cursor {
    fn open(
        archive: &RarArchive,
        allowance: &Allowance,
        password: Option<&Password>,
    ) -> Result<Self, Failure> {
        let reader = Reader::decode(&archive.first, password, allowance).map_err(|f| Failure {
            error: f.error,
            position_kept: false,
        })?;
        Ok(Self {
            reader,
            next: 0,
            continues: false,
        })
    }

    /// The next entry and its index, passing over the further parts of one
    /// that was skipped.
    fn next(&mut self) -> Result<Option<(usize, Item)>, Failure> {
        loop {
            let Some(item) = self.reader.next()? else {
                return Ok(None);
            };
            let further_part = item.continued && self.continues;
            self.continues = item.continues;
            if further_part {
                self.reader.skip()?;
                continue;
            }
            let index = self.next;
            self.next += 1;
            return Ok(Some((index, item)));
        }
    }
}

/// How one decoding went, apart from what stops the job.
type Decoded = Result<(), Failure>;

/// Decodes the entry just read into `output` and `keep`. What is decoded only
/// to get past it is counted against the limits of `past`.
fn decode(
    reader: &mut Reader,
    job: &JobContext,
    mut output: Option<&mut EntryWriter<'_>>,
    mut keep: Option<&mut Vec<u8>>,
    expected: Option<u64>,
    past: Option<&Sink>,
) -> Result<Decoded> {
    let mut stopped = None;
    let mut written = 0u64;
    let result = reader.read(|data| {
        if job.cancel_token().is_cancelled() {
            stopped = Some(Error::Cancelled);
            return false;
        }
        written = written.saturating_add(data.len() as u64);
        if let Some(keep) = keep.as_deref_mut()
            // The room was set aside for the declared size and no more.
            && keep.len().saturating_add(data.len()) <= keep.capacity()
        {
            keep.extend_from_slice(data);
        }
        let written_to = output.as_deref_mut().filter(|output| output.wants_data());
        let counted = match (written_to, past) {
            (Some(output), _) => output.write_chunk(data),
            (None, Some(sink)) => sink.discard(data.len() as u64),
            (None, None) => Ok(()),
        };
        if let Err(error) = counted {
            stopped = Some(error);
            return false;
        }
        true
    });
    if let Some(error) = stopped {
        return Err(error);
    }
    Ok(match result {
        Ok(()) if expected.is_some_and(|size| size != written) => Err(Failure {
            error: Error::Corrupt(Damage::Checksum),
            position_kept: true,
        }),
        other => other,
    })
}

/// Whether an error ends the whole archive, not only the entry it came from.
fn ends_job(error: &Error) -> bool {
    matches!(
        error,
        Error::Cancelled | Error::MissingVolume { .. } | Error::LimitExceeded(_)
    )
}

struct Run<'a> {
    archive: &'a RarArchive,
    job: &'a JobContext,
    sink: &'a Sink,
    plan: &'a Plan,
    password: Option<Password>,
    /// Why there is no password for the entries only decoding can check.
    locked: Option<Error>,
    /// Why the current solid stream cannot be decoded any further.
    broken: Option<Error>,
    restarts: u32,
    /// Files that are repeated later.
    kept: HashMap<u64, Vec<u8>>,
    room: u64,
}

impl Run<'_> {
    /// A cursor whose last entry read is `index`, everything it depends on
    /// having been decoded.
    fn position(
        &self,
        index: usize,
        password: Option<&Password>,
    ) -> Result<Result<(Cursor, Item), Failure>> {
        let start = self.plan.chain_start(index);
        let mut cursor = match Cursor::open(self.archive, &self.plan.allowance(self.job), password)
        {
            Ok(cursor) => cursor,
            Err(failure) => return Ok(Err(failure)),
        };
        loop {
            self.job.check_cancelled()?;
            let (at, item) = match cursor.next() {
                Ok(Some(next)) => next,
                Ok(None) => {
                    return Ok(Err(Failure {
                        error: Error::corrupt("the archive changed while it was read"),
                        position_kept: false,
                    }));
                }
                Err(failure) => return Ok(Err(failure)),
            };
            if at == index {
                return Ok(Ok((cursor, item)));
            }
            let needed = at >= start && at < index && self.plan.slots[at].window > 0;
            let passed = if needed {
                let past = Some(self.sink);
                decode(&mut cursor.reader, self.job, None, None, None, past)?
            } else {
                cursor.reader.skip()
            };
            if let Err(failure) = passed
                && (!failure.position_kept || ends_job(&failure.error))
            {
                return Ok(Err(failure));
            }
        }
    }

    /// Whether `password` decodes the entry at `index`.
    fn opens(&self, index: usize, password: &Password) -> Result<bool> {
        let (mut cursor, item) = match self.position(index, Some(password))? {
            Ok(positioned) => positioned,
            Err(failure) if ends_job(&failure.error) => return Err(failure.error),
            Err(_) => return Ok(false),
        };
        let result = match item.kind {
            Kind::StoredSymlink => cursor.reader.link_target().map(drop),
            _ => decode(&mut cursor.reader, self.job, None, None, item.size, None)?,
        };
        match result {
            Ok(()) => Ok(true),
            Err(failure) if ends_job(&failure.error) => Err(failure.error),
            Err(_) => Ok(false),
        }
    }

    /// Asks for the password before the memory for the decoder is reserved, so
    /// that a job waiting for a person keeps none from others.
    fn ask_ahead(&mut self) -> Result<()> {
        if self.password.is_some() {
            Ok(())
        } else if self.plan.unchecked.is_empty() {
            self.unlock_checked()
        } else {
            self.unlock_unchecked()
        }
    }

    /// Settles the password if the archive can check it: with the first entry
    /// that needs one.
    fn unlock_checked(&mut self) -> Result<()> {
        let Some(wanted) = self.plan.slots.iter().position(|slot| {
            slot.encrypted && slot.password_check && (slot.selected || slot.decode)
        }) else {
            return Ok(());
        };
        let mut cursor = Cursor::open(self.archive, &self.plan.allowance(self.job), None)
            .map_err(|f| f.error)?;
        while let Some((index, item)) = cursor.next().map_err(|f| f.error)? {
            if index == wanted {
                self.locked = self.unlock(&mut cursor.reader, &item)?;
                break;
            }
            cursor.reader.skip().map_err(|f| f.error)?;
        }
        Ok(())
    }

    /// Settles the password for entries that only decoding can check.
    fn unlock_unchecked(&mut self) -> Result<()> {
        let wanted = self.plan.candidates();
        let Some(&first) = wanted.first() else {
            return Ok(());
        };
        let name = self.plan.unchecked.get(&(first as u64));
        let found = self
            .job
            .unlock(&self.archive.first, name.map(String::as_str), |password| {
                // Held for the trial only, not while the next one is asked for.
                let _decoder = self
                    .job
                    .memory()
                    .reserve(self.plan.memory(), self.job.cancel_token())?;
                for &index in &wanted {
                    if self.opens(index, password)? {
                        return Ok(Trial::Opened(password.clone()));
                    }
                }
                Ok(Trial::Rejected(Rejection::MaybeWrong))
            });
        match found {
            Ok(password) => self.password = Some(password),
            Err(error @ (Error::PasswordRequired | Error::WrongPassword { .. })) => {
                self.locked = Some(error);
            }
            Err(error) => return Err(error),
        }
        Ok(())
    }

    /// Readies the reader to decrypt the entry just read. `Some` says why the
    /// entry cannot be decrypted.
    fn unlock(&mut self, reader: &mut Reader, item: &Item) -> Result<Option<Error>> {
        if let Some(password) = &self.password {
            reader.set_password(Some(password))?;
            if !item.password_check || reader.check_password()? != Some(false) {
                return Ok(None);
            }
        }
        // Once there is no password to be had, that is not asked again.
        if self.password.is_none()
            && let Some(locked) = &self.locked
        {
            return Ok(Some(locked.clone()));
        }
        if !item.password_check {
            return Ok(Some(self.locked.clone().unwrap_or(Error::PasswordRequired)));
        }
        let found = self
            .job
            .unlock(&self.archive.first, Some(item.path.as_str()), |password| {
                reader.set_password(Some(password))?;
                Ok(if reader.check_password()? == Some(false) {
                    Trial::Rejected(Rejection::Wrong)
                } else {
                    Trial::Opened(password.clone())
                })
            });
        match found {
            Ok(password) => {
                reader.set_password(Some(&password))?;
                self.password = Some(password);
                Ok(None)
            }
            Err(error @ (Error::PasswordRequired | Error::WrongPassword { .. })) => Ok(Some(error)),
            Err(error) => Err(error),
        }
    }

    fn run(&mut self, pipeline: &Pipeline<'_>) -> Result<()> {
        for _ in self.plan.slots.iter().filter(|slot| !slot.selected) {
            self.sink.pass_over()?;
        }
        let Some(last) = self.plan.last() else {
            return Ok(());
        };
        let mut cursor = Cursor::open(
            self.archive,
            &self.plan.allowance(self.job),
            self.password.as_ref(),
        )
        .map_err(|failure| failure.error)?;
        let widest = self
            .plan
            .slots
            .iter()
            .filter(|s| s.decode)
            .map(|s| s.window);
        cursor.reader.set_window_limit(widest.max().unwrap_or(0))?;

        while cursor.next <= last {
            self.sink.check()?;
            let Some((index, item)) = cursor.next().map_err(|failure| failure.error)? else {
                break;
            };
            let Some(slot) = self.plan.slots.get(index).cloned() else {
                break;
            };
            if !slot.selected && !slot.decode {
                cursor.reader.skip().map_err(|failure| failure.error)?;
                continue;
            }
            self.entry(pipeline, &mut cursor, index, &item, &slot)?;
        }
        Ok(())
    }

    /// Does what the plan says for the entry just read, and moves past it.
    fn entry(
        &mut self,
        pipeline: &Pipeline<'_>,
        cursor: &mut Cursor,
        index: usize,
        item: &Item,
        slot: &Slot,
    ) -> Result<()> {
        let at = index as u64;
        let compressed = slot.window > 0;
        if compressed && !slot.solid {
            self.broken = None;
        }
        let mut refused = self.broken.clone().filter(|_| compressed && slot.solid);
        if refused.is_none() && slot.encrypted {
            refused = self.unlock(&mut cursor.reader, item)?;
        }

        let mut kind = item.kind.clone();
        if refused.is_none() && matches!(kind, Kind::StoredSymlink) && slot.selected {
            match cursor.reader.link_target() {
                Ok(target) => kind = Kind::Symlink(target),
                Err(failure) if ends_job(&failure.error) => return Err(failure.error),
                Err(failure) => refused = Some(failure.error),
            }
        }
        let mut entry = entry(at, item, &kind);
        entry.compressed_size = Some(slot.packed);

        if let Some(error) = refused {
            if slot.selected
                && let Some(ticket) = self.sink.claim(&entry)?
            {
                self.sink.reject(ticket, error.clone());
            }
            if compressed {
                self.broken = Some(error);
            }
            return cursor.reader.skip().map_err(|failure| failure.error);
        }

        self.job
            .progress()
            .input_done
            .fetch_add(slot.packed, Ordering::Relaxed);
        let ticket = if slot.selected {
            self.sink.claim(&entry)?
        } else {
            None
        };
        // A question about what is in the way is asked before decoding starts,
        // because the decoder is shared and nobody may be waited for inside it.
        let mut output = match ticket {
            Some(ticket) if self.sink.asks_about(&ticket)? => Some(self.sink.open(ticket)?),
            Some(ticket) => Some(pipeline.open(ticket)?),
            None => None,
        };

        if let Kind::Copy(_) = kind {
            if let Some(output) = output {
                self.copy(output, slot)?;
            }
            return cursor.reader.skip().map_err(|failure| failure.error);
        }
        let wanted = output.as_ref().is_some_and(EntryWriter::wants_data);
        if !slot.data || !(wanted || slot.for_others) {
            // Directories and links are complete already, and so is a file
            // that is not to be written.
            if let Some(output) = output {
                output.finish()?;
            }
            return cursor.reader.skip().map_err(|failure| failure.error);
        }

        let mut keep = slot
            .size
            .filter(|&size| size <= self.room && self.plan.sources.contains(&at))
            .and_then(|size| usize::try_from(size).ok())
            .map(Vec::with_capacity);
        let result = decode(
            &mut cursor.reader,
            self.job,
            output.as_mut(),
            keep.as_mut(),
            slot.size,
            Some(self.sink),
        )?;
        match result {
            Ok(()) => {
                if let Some(data) = keep {
                    self.room = self.room.saturating_sub(data.len() as u64);
                    self.kept.insert(at, data);
                }
                if let Some(output) = output {
                    output.finish()?;
                }
                Ok(())
            }
            Err(failure) => self.failed(cursor, index, slot, output, failure),
        }
    }

    /// Records a failed decoding, and gets the reader going again if the
    /// failure stopped it.
    fn failed(
        &mut self,
        cursor: &mut Cursor,
        index: usize,
        slot: &Slot,
        output: Option<EntryWriter<'_>>,
        failure: Failure,
    ) -> Result<()> {
        if ends_job(&failure.error) {
            // Dropping the writer removes what was written.
            return Err(failure.error);
        }
        let error = match failure.error {
            Error::Corrupt(Damage::Checksum) if slot.encrypted && !slot.password_check => {
                Error::WrongPassword { certain: false }
            }
            other => other,
        };
        if let Some(output) = output {
            output.fail(error.clone());
        }
        if failure.position_kept {
            return Ok(());
        }
        self.restarts += 1;
        if self.restarts > MAX_RESTARTS {
            return Err(error);
        }
        if slot.window > 0 {
            self.broken = Some(error);
        }
        // Start again and seek past the entry.
        let password = self.password.as_ref();
        let mut fresh = Cursor::open(self.archive, &self.plan.allowance(self.job), password)
            .map_err(|f| f.error)?;
        while fresh.next <= index {
            if fresh.next().map_err(|f| f.error)?.is_none() {
                break;
            }
            fresh.reader.skip().map_err(|f| f.error)?;
        }
        *cursor = fresh;
        Ok(())
    }

    /// Writes a file copy: the data of the entry it repeats.
    fn copy(&mut self, mut output: EntryWriter<'_>, slot: &Slot) -> Result<()> {
        if !output.wants_data() {
            return output.finish();
        }
        let Some(source) = slot.copy_of else {
            output.fail(Error::corrupt(
                "it repeats a file that is not in the archive",
            ));
            return Ok(());
        };
        if let Some(data) = self.kept.get(&source) {
            for chunk in data.chunks(CHUNK) {
                output.write_chunk(chunk)?;
            }
            return output.finish();
        }
        // Too large to have kept, so decode it again.
        let index = source as usize;
        let (mut cursor, item) = match self.position(index, self.password.as_ref())? {
            Ok(positioned) => positioned,
            Err(failure) if ends_job(&failure.error) => return Err(failure.error),
            Err(failure) => {
                output.fail(failure.error);
                return Ok(());
            }
        };
        match decode(
            &mut cursor.reader,
            self.job,
            Some(&mut output),
            None,
            item.size,
            None,
        )? {
            Ok(()) => output.finish(),
            Err(failure) if ends_job(&failure.error) => Err(failure.error),
            Err(failure) => {
                output.fail(failure.error);
                Ok(())
            }
        }
    }
}

pub(super) fn run(
    archive: &RarArchive,
    job: &JobContext,
    selection: &Selection,
    sink: &Sink,
) -> Result<()> {
    job.progress().start(archive.size);
    let plan = plan(archive, job, selection, sink)?;

    let progress = job.progress();
    let selected = plan.slots.iter().filter(|slot| slot.selected);
    progress
        .entries_total
        .store(selected.clone().count() as u64, Ordering::Relaxed);
    let output = selected
        .filter(|slot| !slot.skipped)
        .filter_map(|slot| slot.size.filter(|_| slot.data || slot.copy_of.is_some()))
        .fold(0u64, u64::saturating_add);
    progress.output_total.store(output, Ordering::Relaxed);

    let mut run = Run {
        archive,
        job,
        sink,
        plan: &plan,
        password: archive.password.clone(),
        locked: None,
        broken: None,
        restarts: 0,
        kept: HashMap::new(),
        room: 0,
    };
    run.ask_ahead()?;

    // Nothing else is reserved while waiting, so this cannot deadlock.
    let needed = plan.memory();
    let _decoder = (needed > 0)
        .then(|| job.memory().reserve(needed, job.cancel_token()))
        .transpose()?;
    let kept_room = if plan.sources.is_empty() {
        0
    } else {
        (job.memory().available() / 4).min(MAX_KEPT)
    };
    let _kept = job.memory().try_reserve(kept_room);
    run.room = _kept.as_ref().map_or(0, |_| kept_room);

    sink.pipelined(|pipeline| run.run(pipeline))?;
    match plan.error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plan for encrypted files of these sizes, each on its own.
    fn plan(sizes: &[u64]) -> Plan {
        Plan {
            slots: sizes
                .iter()
                .map(|&size| Slot {
                    selected: true,
                    size: Some(size),
                    tells: size != 0,
                    ..Slot::default()
                })
                .collect(),
            unchecked: (0..sizes.len() as u64)
                .map(|index| (index, format!("{index}")))
                .collect(),
            ..Plan::default()
        }
    }

    #[test]
    fn little_to_decode_takes_one_thread() {
        let job = JobContext::new().with_threads(8);
        let threads = |sizes: &[u64]| {
            let mut plan = plan(sizes);
            for slot in &mut plan.slots {
                slot.decode = true;
            }
            plan.allowance(&job).threads
        };
        assert_eq!(threads(&[1 << 20, 1 << 20]), 1);
        assert_eq!(threads(&[THREADS_PAY / 2, THREADS_PAY / 2]), 8);
        assert_eq!(threads(&[u64::MAX, u64::MAX]), 8);
    }

    #[test]
    fn a_password_is_tried_on_what_can_show_that_it_is_wrong() {
        assert_eq!(plan(&[0, 900, 5, 40, 7000]).candidates(), [2, 3, 1]);
        assert_eq!(plan(&[0, 0, 9]).candidates(), [2]);
        // With nothing but empty files, any password will do for them.
        assert_eq!(plan(&[0, 0]).candidates(), [0, 1]);
        assert!(plan(&[]).candidates().is_empty());
    }
}
