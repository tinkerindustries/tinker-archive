//! `tka l`: rows, names or JSON, as the entries are read.

use std::ops::ControlFlow;

use tinker_archive_core::{self as engine, Archive, Entry, EntryKind, ErrorKind};

use crate::console::Color;
use crate::json::{Object, base64};
use crate::run::{Current, Done, Session, Status};
use crate::seen::json_path;
use crate::sink::unsafe_warning;
use crate::term::Stream;
use crate::text::{self, local_time, safe, safe_bytes, utc_time};

#[derive(Default)]
struct Tally {
    files: u64,
    directories: u64,
    links: u64,
    bytes: u64,
    unknown_size: bool,
    encrypted: bool,
    refused: u64,
}

impl Tally {
    fn add(&mut self, entry: &Entry) {
        match entry.kind {
            EntryKind::Directory => self.directories += 1,
            EntryKind::Symlink(_) | EntryKind::Hardlink(_) => self.links += 1,
            _ => {
                self.files += 1;
                match entry.size {
                    Some(size) => self.bytes = self.bytes.saturating_add(size),
                    None => self.unknown_size = true,
                }
            }
        }
        self.encrypted |= entry.encrypted;
        self.refused += u64::from(entry.unsafe_reason().is_some());
    }
}

fn name_of(entry: &Entry) -> String {
    let mut name = if entry.path.is_exact() {
        safe(entry.path.as_str())
    } else {
        safe_bytes(entry.path.raw())
    };
    if entry.kind == EntryKind::Directory && !name.ends_with('/') {
        name.push('/');
    }
    name
}

/// The date of an entry: as stored if it has no zone, else in local time.
fn modified(entry: &Entry, seconds: bool) -> Option<String> {
    if let Some(t) = entry.civil_modified {
        let date = format!("{:04}-{:02}-{:02}", t.year, t.month, t.day);
        let time = format!("{:02}:{:02}", t.hour, t.minute);
        return Some(if seconds {
            format!("{date} {time}:{:02}", t.second)
        } else {
            format!("{date} {time}")
        });
    }
    local_time(entry.modified?, seconds)
}

/// `drwxr-xr-x`
fn permissions(kind: &EntryKind, mode: u32) -> String {
    let mut shown = String::from(match kind {
        EntryKind::Directory => "d",
        EntryKind::Symlink(_) => "l",
        _ => "-",
    });
    for (shift, special, letter) in [(6, 0o4000, 's'), (3, 0o2000, 's'), (0, 0o1000, 't')] {
        let bits = mode >> shift;
        shown.push(if bits & 4 != 0 { 'r' } else { '-' });
        shown.push(if bits & 2 != 0 { 'w' } else { '-' });
        shown.push(match (bits & 1 != 0, mode & special != 0) {
            (true, false) => 'x',
            (false, false) => '-',
            (true, true) => letter,
            (false, true) => letter.to_ascii_uppercase(),
        });
    }
    shown
}

fn header(verbose: bool) -> String {
    if verbose {
        format!(
            "{:>15}  {:>15}  {:19}  {:10}  {:12}  {:8}  {:5}  Name",
            "Size", "Packed", "Modified", "Mode", "Method", "CRC-32", "Flags"
        )
    } else {
        format!("{:>10}  {:16}  Name", "Size", "Modified")
    }
}

/// One row of the table, ending in `name`.
fn row(entry: &Entry, verbose: bool, name: &str) -> String {
    let size = |shown: fn(u64) -> String| match entry.kind {
        EntryKind::File => entry.size.map_or_else(|| "?".to_owned(), shown),
        _ => "-".to_owned(),
    };
    let date = modified(entry, verbose).unwrap_or_else(|| "?".to_owned());
    let mut name = name.to_owned();
    if let EntryKind::Symlink(target) | EntryKind::Hardlink(target) = &entry.kind {
        let arrow = if matches!(entry.kind, EntryKind::Symlink(_)) {
            "->"
        } else {
            "=>"
        };
        let target = safe_bytes(if target.is_exact() {
            target.as_str().as_bytes()
        } else {
            target.raw()
        });
        name = format!("{name} {arrow} {target}");
    }
    if !verbose {
        return format!("{:>10}  {date:16}  {name}", size(text::size));
    }
    let packed = entry
        .compressed_size
        .map_or_else(|| "-".to_owned(), text::number);
    let mode = entry
        .unix_mode
        .map_or_else(|| "-".to_owned(), |mode| permissions(&entry.kind, mode));
    let method = safe(entry.method.as_deref().unwrap_or("-"));
    let crc = entry
        .crc32
        .map_or_else(|| "-".to_owned(), |crc| format!("{crc:08x}"));
    let mut flags = String::new();
    if entry.encrypted {
        flags.push('e');
    }
    if entry.unsafe_reason().is_some() {
        flags.push('!');
    }
    format!(
        "{:>15}  {packed:>15}  {date:19}  {mode:10}  {method:12}  {crc:8}  {flags:5}  {name}",
        size(text::number)
    )
}

fn entry_line(archive: u64, entry: &Entry) -> String {
    let raw = (!entry.path.is_exact()).then(|| base64(entry.path.raw()));
    let target = match &entry.kind {
        EntryKind::Symlink(target) | EntryKind::Hardlink(target) => Some(target.as_str()),
        _ => None,
    };
    let time = match entry.civil_modified {
        // No zone, so no `Z`.
        Some(t) => Some(format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            t.year, t.month, t.day, t.hour, t.minute, t.second
        )),
        None => entry.modified.and_then(utc_time),
    };
    let mode = entry.unix_mode.map(|mode| format!("{:04o}", mode & 0o7777));
    let crc = entry.crc32.map(|crc| format!("{crc:08x}"));
    let size = entry.size.filter(|_| entry.kind == EntryKind::File);
    Object::new("entry")
        .number("archive", archive)
        .number("index", entry.index)
        .text("path", &json_path(entry.path.as_str()))
        .maybe_text("path_base64", raw.as_deref())
        .text("kind", entry.kind.as_str())
        .maybe_text("link_target", target)
        .maybe_number("size", size)
        .maybe_number("packed_size", entry.compressed_size)
        .maybe_text("modified", time.as_deref())
        .maybe_text("mode", mode.as_deref())
        .flag("encrypted", entry.encrypted)
        .maybe_text("method", entry.method.as_deref())
        .maybe_text("crc32", crc.as_deref())
        .maybe_text("unsafe", entry.unsafe_reason().map(|why| why.code()))
        .finish()
}

fn footer(tally: &Tally, archive: &dyn Archive) -> String {
    let mut parts = vec![text::count(tally.files + tally.links, "file")];
    if tally.directories > 0 {
        parts.push(text::count(tally.directories, "folder"));
    }
    parts.push(if tally.unknown_size {
        "?".to_owned()
    } else {
        text::size(tally.bytes)
    });
    let mut about = vec![archive.format().name().to_owned()];
    if let Some(size) = archive.input_size() {
        about.push(format!("{} on disk", text::size(size)));
    }
    if tally.encrypted {
        about.push("encrypted".to_owned());
    }
    format!("{} ({})", parts.join(", "), about.join(", "))
}

impl Session {
    pub fn list(&self, current: &Current<'_>, archive: &mut dyn Archive) -> Done {
        let options = &self.options;
        let table = !options.json && !options.names;
        if table {
            if current.of > 1 {
                if current.number > 0 {
                    self.console.out("");
                }
                self.console.out(&format!("{}:", current.name));
            }
            self.console.out(&header(options.verbose));
        }
        let mut tally = Tally::default();
        let listed = engine::list(archive, &current.job, &self.limits(), &mut |entry| {
            if self.console.closed() {
                return ControlFlow::Break(());
            }
            if !current.seen.select(&self.matcher, entry) {
                return ControlFlow::Continue(());
            }
            tally.add(entry);
            if options.json {
                self.console.out(&entry_line(current.number, entry));
            } else if options.names {
                self.console.out(&name_of(entry));
            } else {
                let mut name = name_of(entry);
                if entry.kind == EntryKind::Directory {
                    name = self.console.paint(Stream::Out, Color::Blue, &name);
                }
                self.console.out(&row(entry, options.verbose, &name));
            }
            ControlFlow::Continue(())
        });

        let mut done = Done {
            files: tally.files,
            directories: tally.directories,
            links: tally.links,
            bytes: (!tally.unknown_size).then_some(tally.bytes),
            ..Done::default()
        };
        match &listed {
            Ok(()) => {
                if table {
                    self.console.out("");
                    self.console.out(&footer(&tally, archive));
                }
            }
            Err(error) if error.kind() == ErrorKind::Cancelled => done.status = Status::Cancelled,
            Err(error) => {
                current.log.error(&current.problem(error, true), None);
                done.status = Status::Failed;
                done.failed = 1;
            }
        }
        current.warnings("");
        if tally.refused > 0 && done.status != Status::Cancelled {
            let advice = !options.json && !options.verbose;
            current
                .log
                .footnote("unsafe_entries", &unsafe_warning(tally.refused, advice));
        }
        done
    }
}
