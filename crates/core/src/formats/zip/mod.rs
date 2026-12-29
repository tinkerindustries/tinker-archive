//! ZIP, read through its central directory, with entries decoded in parallel.
//!
//! # What wins
//!
//! Every field of a ZIP can lie, and much of it is stored twice. This is what
//! is believed:
//!
//! - **The central directory** decides everything about an entry: name, method,
//!   sizes, CRC, flags, times and attributes. Of the local header only its
//!   signature and the two lengths that say where the data starts are used, so
//!   a data descriptor is never needed. An archive whose local headers say
//!   something else is extracted as the directory says, and the CRC decides.
//! - **The end record**: of those whose comment ends where the file does, the
//!   first that leads to a central directory, because the others are inside its
//!   comment (7-Zip does the same; a reader that takes the last one can be shown
//!   a different archive). ZIP64 values win over the short ones.
//! - **The directory's size** decides how many entries there are, and the count
//!   in the end record has to agree with it in the bits it has.
//! - **Names**: the Info-ZIP Unicode path field if its checksum matches the
//!   stored name, else UTF-8 if flagged, else code page 437; a name written on
//!   Unix or macOS that is valid UTF-8 is taken as such without the flag, and
//!   one that is not keeps its bytes where file names may be any bytes (Linux).
//! - **Times**: NTFS, then the extended timestamp, then the old Unix fields,
//!   all of which are UTC; else the DOS time, which is local time.
//!
//! # Overlapping entries
//!
//! An entry's data must end before the next local header, in the order they lie
//! in the file, or before the central directory. One that does not is refused,
//! and so are all entries that share a local header. That stops the archive
//! bombs that unpack one piece of data many times over.
//!
//! # Over 4 GB without ZIP64
//!
//! Such an archive is read if every number can be recovered: see the `wrapped`
//! module. An entry that stays in doubt is refused. A size that may have wrapped
//! is taken to be true only modulo 4 GiB: more output than it says is accepted
//! if it is longer by a multiple of that and has the CRC. Where the number is
//! known to be wrong it is not shown at all.
//!
//! # Encryption
//!
//! WinZip AES (AE-1 and AE-2) and the old PKWARE cipher. An AES entry's
//! authentication code, and every entry's CRC (except AE-2, which stores none),
//! are checked before the entry is finished.

mod crypto;
mod decode;
mod extra;
mod extract;
mod names;
mod records;
mod time;
mod volumes;
mod wrapped;

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::appledouble;
use crate::archive::{Archive, Backend, Selection};
use crate::detect::Format;
use crate::entry::{Entry, EntryKind, EntryPath};
use crate::error::{Error, IoOp, Limit, Result};
use crate::job::{JobContext, MemoryReservation, Warning};
use crate::sink::Sink;

use decode::Method;
use records::{End, Found, Record};
use volumes::{Naming, Source, Volumes};
use wrapped::Place;

pub(crate) struct ZipBackend;

/// Whether the first bytes of a file are those of a ZIP: a local header, an
/// empty central directory, or the marker of a split archive.
pub(crate) fn probe(head: &[u8]) -> bool {
    // An archive with nothing in it is only its end records.
    [b"PK\x03\x04", b"PK\x05\x06", b"PK\x06\x06", b"PK\x07\x08"]
        .iter()
        .any(|magic| head.starts_with(*magic))
}

/// Looks for a ZIP that does not start at the beginning of the file, such as a
/// self-extracting one, or a part of a split one.
pub(crate) fn probe_unmarked(path: &Path, file: &mut File) -> Result<bool> {
    match volumes::naming(path) {
        // A later part can start with anything; its set says what it is. Without
        // the rest of the set, opening says which part is missing.
        Naming::Spanned { main } => Ok(main.is_file() || path.with_extension("z01").is_file()),
        Naming::Numbered { stem } => {
            let mut first = stem.into_os_string();
            first.push(".001");
            let mut head = [0; 4];
            match File::open(first) {
                Ok(mut first) => Ok(first.read_exact(&mut head).is_ok() && probe(&head)),
                Err(e) => Ok(e.kind() == std::io::ErrorKind::NotFound),
            }
        }
        Naming::Plain => prefixed(path, file),
    }
}

/// Whether there is a ZIP at the end of a file that starts with something else.
fn prefixed(path: &Path, file: &mut File) -> Result<bool> {
    let io_error = |e| Error::from_read(e, path);
    let mut head = [0; 2];
    file.seek(SeekFrom::Start(0)).map_err(io_error)?;
    let program = file.read_exact(&mut head).is_ok() && head == *b"MZ";

    let job = JobContext::new();
    let volumes = Arc::new(Volumes::single(path)?);
    let mut source = Source::new(volumes.clone(), &job);
    let end = match records::find_end(&mut source, &volumes).map_err(io_error)? {
        Some(Found::End(end)) => end,
        // The last part of a split archive.
        Some(Found::Spanned { .. }) => return Ok(true),
        None => return Ok(false),
    };
    // Other files can have a ZIP somewhere near their end. It is this file's own
    // if nothing follows it, or the signature that is added to a program.
    if (end.trailing && !program) || end.directory_size == 0 {
        return Ok(false);
    }
    // And its first entry has to be where the directory says.
    let mut start = [0; 46];
    source
        .read_at(end.directory, &mut start)
        .map_err(io_error)?;
    let offset = u32::from_le_bytes([start[42], start[43], start[44], start[45]]);
    if offset == u32::MAX {
        return Ok(true);
    }
    let mut local = [0; records::LOCAL_LENGTH];
    let at = end.prefix.saturating_add(offset.into());
    Ok(source.read_at(at, &mut local).is_ok() && records::local_header_length(&local).is_some())
}

/// One entry of the central directory, with what it takes to read its data.
struct Member {
    /// Where its record is in the directory.
    record: usize,
    /// Where its local header is, counting all volumes as one.
    offset: u64,
    compressed: u64,
    uncompressed: u64,
    /// Where the next thing in the archive starts: the data ends by here.
    limit: u64,
    /// Why the data cannot be read at all.
    fault: Option<&'static str>,
    /// Whether the true uncompressed size may be the stored one and a multiple
    /// of 4 GiB.
    wraps: bool,
    /// Whether the stored uncompressed size is not to be shown.
    unknown: bool,
    /// Nor the stored compressed size.
    compressed_unknown: bool,
    /// An AppleDouble file beside what it describes.
    apple_double: bool,
}

impl Backend for ZipBackend {
    fn open(&self, path: &Path, _format: Format, job: &JobContext) -> Result<Box<dyn Archive>> {
        let (volumes, end) = locate(path, job)?;
        let read = |e| Error::from_read(e, path);

        // The directory and the index made of it are held while the archive is
        // open.
        let budget = job.memory();
        let held = end.directory_size.saturating_mul(2);
        if held > budget.total() {
            return Err(Error::LimitExceeded(Limit::Memory {
                needed: held,
                max: budget.total(),
            }));
        }
        let reservation = budget.hold(held);
        let length = usize::try_from(end.directory_size)
            .map_err(|_| Error::corrupt("the central directory is too large"))?;
        let mut directory = vec![0; length];
        Source::new(volumes.clone(), job)
            .read_at(end.directory, &mut directory)
            .map_err(read)?;
        let places = wrapped_places(&directory, &end, &volumes, job, path)?;
        let members = members(&directory, &end, &volumes, places.as_deref())?;
        if end.trailing {
            job.warn(Warning::TrailingData);
        }
        let mut archive = ZipArchive {
            paths: volumes.paths(),
            volumes,
            directory,
            members,
            held,
            _reservation: reservation,
        };
        archive.find_apple_doubles(job)?;
        Ok(Box::new(archive))
    }
}

/// Finds all the parts of the archive at `path` and its end record.
fn locate(path: &Path, job: &JobContext) -> Result<(Arc<Volumes>, End)> {
    let naming = volumes::naming(path);
    let mut volumes = Arc::new(match &naming {
        Naming::Plain => Volumes::single(path)?,
        Naming::Numbered { stem } => Volumes::numbered(stem)?,
        Naming::Spanned { main } => {
            if !main.is_file() {
                return Err(Error::MissingVolume {
                    volume: main
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                });
            }
            Volumes::single(main)?
        }
    });
    loop {
        job.progress().start(volumes.total());
        let mut source = Source::new(volumes.clone(), job);
        let found =
            records::find_end(&mut source, &volumes).map_err(|e| Error::from_read(e, path))?;
        match found {
            Some(Found::End(end)) => {
                if matches!(naming, Naming::Spanned { .. }) && volumes.count() == 1 {
                    return Err(Error::corrupt(
                        "the .zip file beside this part does not belong to a split archive",
                    ));
                }
                return Ok((volumes, end));
            }
            Some(Found::Spanned { disks }) => {
                let main = volumes
                    .paths()
                    .pop()
                    .ok_or_else(|| Error::corrupt("there is no last part"))?;
                volumes = Arc::new(Volumes::spanned(&main, disks)?);
            }
            None => {
                // The end is what is missing.
                if let Naming::Numbered { stem } = &naming {
                    return Err(Error::MissingVolume {
                        volume: volumes.next_numbered(stem),
                    });
                }
                let mut head = [0; 4];
                let starts_well = source.read_at(0, &mut head).is_ok() && probe(&head);
                return Err(if starts_well {
                    Error::Truncated
                } else {
                    Error::corrupt("there is no end of central directory record")
                });
            }
        }
    }
}

/// If the archive is over 4 GB and was written without ZIP64, where its entries
/// really are.
fn wrapped_places(
    directory: &[u8],
    end: &End,
    volumes: &Arc<Volumes>,
    job: &JobContext,
    path: &Path,
) -> Result<Option<Vec<Place>>> {
    if end.zip64 || end.spanned || end.prefix == 0 || !end.prefix.is_multiple_of(wrapped::WRAP) {
        return Ok(None);
    }
    let mut entries = Vec::new();
    for record in records::index(directory, end)? {
        let Some((fields, _)) = Record::parse(directory, record) else {
            return Err(Error::corrupt("the central directory is broken"));
        };
        entries.push(wrapped::Stored {
            name: fields.name,
            flags: fields.flags,
            crc: fields.crc,
            compressed: fields.compressed,
            uncompressed: fields.uncompressed,
            offset: fields.offset,
        });
    }
    let Some(&first) = entries.first() else {
        return Ok(None);
    };
    let mut source = Source::new(volumes.clone(), job);
    let mut read_at = |at, buffer: &mut [u8]| {
        job.check_cancelled().map_err(std::io::Error::other)?;
        source.read_at(at, buffer)
    };
    let read = |e| Error::from_read(e, path);
    if !wrapped::is_wrapped(end.prefix, first, end.directory, &mut read_at).map_err(read)? {
        return Ok(None);
    }
    wrapped::locate(&entries, end.directory, &mut read_at)
        .map(Some)
        .map_err(read)
}

/// Reads the directory into an index, and works out where each entry's data has
/// to end.
fn members(
    directory: &[u8],
    end: &End,
    volumes: &Volumes,
    places: Option<&[Place]>,
) -> Result<Vec<Member>> {
    let mut members = Vec::new();
    for record in records::index(directory, end)? {
        let Some((fields, _)) = Record::parse(directory, record) else {
            return Err(Error::corrupt("the central directory is broken"));
        };
        let mut sizes = extra::Sizes {
            uncompressed: fields.uncompressed.into(),
            compressed: fields.compressed.into(),
            offset: fields.offset.into(),
            disk: fields.disk.into(),
        };
        let mut fault = None;
        if !extra::zip64(fields.extra, &mut sizes) {
            fault = Some("the ZIP64 sizes of an entry are missing");
        }
        // Offsets count from the start of the entry's part in a `.z01` set, and
        // from the start of the archive otherwise, after anything put in front.
        let base = if end.spanned {
            volumes.start_of(sizes.disk)
        } else {
            Some(end.prefix)
        };
        let mut offset = base.and_then(|base| base.checked_add(sizes.offset));
        if offset.is_none_or(|offset| offset >= end.directory) {
            fault = Some("an entry's data lies outside the archive");
        }
        // What was found in the file replaces what a wrapped directory says.
        let place = places.and_then(|places| places.get(members.len()));
        if let Some(place) = place {
            offset = place.offset;
            sizes.compressed = place.compressed.unwrap_or(sizes.compressed);
            fault = match (place.offset, place.compressed) {
                (Some(_), Some(_)) => None,
                (Some(_), None) => Some(
                    "this ZIP is over 4 GB and was written without ZIP64, and how long this \
                     entry's data is cannot be told",
                ),
                (None, _) => Some(
                    "this ZIP is over 4 GB and was written without ZIP64, and where this \
                     entry's data is cannot be told",
                ),
            };
        }
        let mut member = Member {
            record,
            offset: offset.unwrap_or(u64::MAX),
            compressed: sizes.compressed,
            uncompressed: sizes.uncompressed,
            limit: 0,
            fault,
            wraps: false,
            unknown: false,
            compressed_unknown: false,
            apple_double: false,
        };
        if !end.zip64 && !end.spanned && !extra::has_zip64(fields.extra) {
            allow_wrapped_size(&mut member, &fields, places.is_some());
        }
        // Where the data's length was not found, the directory's sizes are all
        // there is, and they may have wrapped.
        let lost = place.is_some_and(|place| place.compressed.is_none());
        member.unknown |= lost;
        member.compressed_unknown = lost;
        members.push(member);
    }
    set_limits(&mut members, end.directory);
    Ok(members)
}

/// Notes whether an entry's size may have lost a multiple of 4 GiB, in an
/// archive with nothing of ZIP64 about it. `wrapped` says that its offsets have.
fn allow_wrapped_size(member: &mut Member, fields: &Record<'_>, wrapped: bool) {
    let code = match fields.method {
        decode::AES => extra::aes(fields.extra).map(|aes| aes.method),
        code => Some(code),
    };
    // The most the data can unpack to, for the two methods such writers use.
    let most = match code.and_then(Method::from_code) {
        Some(Method::Stored) => member.compressed,
        Some(Method::Deflate) => member.compressed.saturating_mul(1032),
        _ => return,
    };
    let size = member.uncompressed;
    if most < size.saturating_add(wrapped::WRAP) {
        return;
    }
    let encrypted = fields.flags & 1 != 0;
    if code == Some(0) && !encrypted {
        // A stored entry is as long as its data.
        if member
            .compressed
            .wrapping_sub(size)
            .is_multiple_of(wrapped::WRAP)
        {
            member.uncompressed = member.compressed;
        }
        return;
    }
    // Reading more than an entry says means reading it as a stream, and
    // encrypted that is not authenticated before it is written. So an encrypted
    // entry is believed unless the whole archive is known to have wrapped.
    member.wraps = wrapped || !encrypted;
    // Deflate never makes data this much longer.
    member.unknown = wrapped || size + size / 1000 + 64 < member.compressed;
}

/// Each entry may use what lies between its local header and the next one, in
/// the order of the file. Entries that share a header may use nothing.
fn set_limits(members: &mut [Member], end: u64) {
    let mut order: Vec<usize> = (0..members.len())
        .filter(|&i| members[i].fault.is_none())
        .collect();
    order.sort_unstable_by_key(|&i| members[i].offset);
    let mut next = end;
    let mut at = order.len();
    while at > 0 {
        let offset = members[order[at - 1]].offset;
        let mut first = at - 1;
        while first > 0 && members[order[first - 1]].offset == offset {
            first -= 1;
        }
        let shared = at - first > 1;
        for &i in &order[first..at] {
            members[i].limit = if shared { offset } else { next };
        }
        next = offset;
        at = first;
    }
}

struct ZipArchive {
    paths: Vec<PathBuf>,
    volumes: Arc<Volumes>,
    /// The central directory as stored.
    directory: Vec<u8>,
    members: Vec<Member>,
    /// What the directory and index take of the memory budget.
    held: u64,
    _reservation: Option<MemoryReservation>,
}

/// File type bits of a Unix mode.
const TYPE: u32 = 0o170_000;
const DIRECTORY: u32 = 0o040_000;
const LINK: u32 = 0o120_000;
const SPECIAL: [u32; 4] = [0o010_000, 0o020_000, 0o060_000, 0o140_000];

/// Whether there is something to extract. A device, pipe or socket has no data
/// of its own, so an entry marked as one that has some is a file: `zip -` and
/// `7zz a -si` record the mode of the pipe they read.
fn has_data(member: &Member) -> bool {
    member.uncompressed > 0 || member.unknown || member.wraps
}

/// Whether the entry is part of the `__MACOSX` folder that Finder adds at the
/// top of the archives it makes.
fn in_macosx(entry: &Entry) -> bool {
    let mut parts = entry
        .path
        .as_str()
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".");
    // A file that merely has the name is not Finder's folder.
    parts.next() == Some("__MACOSX")
        && (parts.next().is_some() || entry.kind == EntryKind::Directory)
}

/// Stands for a link target that has not been read: listing does not ask for a
/// password to read one.
const UNREAD_TARGET: &str = "(encrypted)";

impl ZipArchive {
    fn record(&self, index: usize) -> Result<Record<'_>> {
        Record::parse(&self.directory, self.members[index].record)
            .map(|(record, _)| record)
            .ok_or_else(|| Error::corrupt("the central directory is broken"))
    }

    /// Marks the `._name` entries that are AppleDouble files beside a `name`,
    /// as `ditto` and `zip` on a Mac write them. The directory says which have
    /// a companion, and only those have their first bytes read.
    fn find_apple_doubles(&mut self, job: &JobContext) -> Result<()> {
        let mut candidates = Vec::new();
        for index in 0..self.members.len() {
            if let Some(companion) = appledouble::companion_of(self.record(index)?.name) {
                candidates.push((index, companion));
            }
        }
        if candidates.is_empty() {
            return Ok(());
        }
        let mut names = HashSet::new();
        for index in 0..self.members.len() {
            names.insert(appledouble::name_of(self.record(index)?.name));
        }
        let mut source = Source::new(self.volumes.clone(), job);
        for (index, companion) in candidates {
            job.check_cancelled()?;
            if names.contains(&companion) && self.entry(index)?.kind == EntryKind::File {
                self.members[index].apple_double = self.starts_as_apple_double(&mut source, index);
            }
        }
        job.check_cancelled()
    }

    /// Whether the data starts as an AppleDouble file does. It does not if it is
    /// encrypted, since listing asks for no password, or cannot be read, which
    /// extracting it will report.
    fn starts_as_apple_double(&self, source: &mut Source, index: usize) -> bool {
        let member = &self.members[index];
        let Ok(record) = self.record(index) else {
            return false;
        };
        if record.flags & 1 != 0
            || member.fault.is_some()
            || member.uncompressed < appledouble::HEADER
        {
            return false;
        }
        let mut header = [0; records::LOCAL_LENGTH];
        if source.read_at(member.offset, &mut header).is_err() {
            return false;
        }
        let start = records::local_header_length(&header)
            .and_then(|length| member.offset.checked_add(length))
            .filter(|start| {
                start
                    .checked_add(member.compressed)
                    .is_some_and(|end| end <= member.limit)
            });
        let Some(start) = start else {
            return false;
        };
        if source.seek(SeekFrom::Start(start)).is_err() {
            return false;
        }
        let data = source.take(member.compressed);
        let mut head = [0; appledouble::START.len()];
        // The two methods the Mac's tools write. Neither needs memory to speak
        // of.
        let read = match Method::from_code(record.method) {
            Some(Method::Stored) => {
                let mut data = data;
                data.read_exact(&mut head)
            }
            Some(Method::Deflate) => {
                let data = BufReader::with_capacity(256, data);
                flate2::bufread::DeflateDecoder::new(data).read_exact(&mut head)
            }
            _ => return false,
        };
        read.is_ok() && head == appledouble::START
    }

    /// What the directory says about an entry. A link's target is its data, so
    /// it is only a placeholder here.
    fn entry(&self, index: usize) -> Result<Entry> {
        let record = self.record(index)?;
        let member = &self.members[index];
        let host = (record.made_by >> 8) as u8;
        let unicode = extra::unicode_path(record.extra, record.name);
        let path = names::decode(record.name, record.flags, host, unicode);

        let unix = matches!(host, names::HOST_UNIX | names::HOST_DARWIN);
        let mode = if unix { record.external >> 16 } else { 0 };
        let dos = matches!(
            host,
            names::HOST_FAT | names::HOST_HPFS | names::HOST_NTFS | names::HOST_VFAT
        );
        let is_directory = path.as_str().ends_with('/')
            || mode & TYPE == DIRECTORY
            || (dos && record.external & 0x10 != 0 && member.uncompressed == 0);
        let kind = if is_directory {
            EntryKind::Directory
        } else if mode & TYPE == LINK {
            EntryKind::Symlink(EntryPath::from(UNREAD_TARGET))
        } else if SPECIAL.contains(&(mode & TYPE)) && !has_data(member) {
            EntryKind::Other("device files, pipes and sockets")
        } else {
            EntryKind::File
        };

        let mut entry = Entry::new(index as u64, path, kind);
        entry.unix_mode = (mode != 0).then_some(mode & 0o7777);
        entry.dos_attributes = dos.then_some(record.external & 0xff);
        entry.macos_metadata = member.apple_double || in_macosx(&entry);
        entry.encrypted = record.flags & 1 != 0;
        if entry.kind == EntryKind::File {
            entry.size = (!member.unknown).then_some(member.uncompressed);
        }
        if !is_directory && !member.compressed_unknown {
            entry.compressed_size = Some(member.compressed);
            let aes = (record.method == decode::AES)
                .then(|| extra::aes(record.extra))
                .flatten();
            let method = decode::method_name(aes.map_or(record.method, |aes| aes.method));
            entry.method = Some(match (entry.encrypted, aes) {
                (false, _) => method,
                (true, Some(aes)) => {
                    format!("aes{}+{method}", 64 + 64 * u32::from(aes.strength)).into()
                }
                (true, None) => format!("zipcrypto+{method}").into(),
            });
            // AE-2 stores zero.
            entry.crc32 = (aes.is_none_or(|aes| aes.version == 1)).then_some(record.crc);
        }
        entry.modified = extra::modified(record.extra);
        if entry.modified.is_none() {
            entry.civil_modified = time::dos(record.date, record.time);
            entry.modified = entry.civil_modified.and_then(time::from_local);
        }
        Ok(entry)
    }
}

impl Archive for ZipArchive {
    fn format(&self) -> Format {
        Format::Zip
    }

    fn path(&self) -> Option<&Path> {
        self.paths.first().map(PathBuf::as_path)
    }

    fn volumes(&self) -> Vec<PathBuf> {
        self.paths.clone()
    }

    fn input_size(&self) -> Option<u64> {
        Some(self.volumes.total())
    }

    fn lists_cheaply(&self) -> bool {
        true
    }

    fn list(
        &mut self,
        job: &JobContext,
        visit: &mut dyn FnMut(&Entry) -> ControlFlow<()>,
    ) -> Result<()> {
        job.progress().start(self.volumes.total());
        let mut worker = extract::Worker::new(self, job);
        for index in 0..self.members.len() {
            job.check_cancelled()?;
            let mut entry = self.entry(index)?;
            if matches!(entry.kind, EntryKind::Symlink(_)) && !entry.encrypted {
                // A target that cannot be read is reported when extracting.
                match extract::link_target(self, job, &mut worker, index, &entry) {
                    Ok(target) => entry.kind = EntryKind::Symlink(target),
                    Err(Error::Cancelled) => return Err(Error::Cancelled),
                    Err(e @ Error::Io { op: IoOp::Read, .. }) => return Err(e),
                    Err(_) => {}
                }
            }
            if visit(&entry).is_break() {
                break;
            }
        }
        Ok(())
    }

    fn extract(&mut self, job: &JobContext, selection: &Selection, sink: &Sink) -> Result<()> {
        extract::run(self, job, selection, sink)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(offset: u64) -> Member {
        Member {
            record: 0,
            offset,
            compressed: 0,
            uncompressed: 0,
            limit: 0,
            fault: None,
            wraps: false,
            unknown: false,
            compressed_unknown: false,
            apple_double: false,
        }
    }

    #[test]
    fn an_entry_ends_where_the_next_one_starts() {
        // Out of the order of the file, and two sharing a header.
        let mut members = [member(50), member(0), member(80), member(80)];
        set_limits(&mut members, 100);
        let limits: Vec<u64> = members.iter().map(|m| m.limit).collect();
        assert_eq!(limits, [80, 50, 80, 80]);
    }
}
