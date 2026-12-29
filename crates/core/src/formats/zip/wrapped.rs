//! ZIPs over 4 GB written without ZIP64, as older versions of the macOS Archive
//! Utility write them: offsets and sizes are stored modulo 2^32 and nothing says
//! so.
//!
//! Such an archive shows as data in front of it, a multiple of 4 GiB long, with
//! a local header at the very start of the file. An entry is then where a local
//! header with its name is, at its stored offset plus some multiple of 4 GiB,
//! taken in the order of the directory. How long its data is follows from where
//! the next header is: what lies between has to be the data, whose length is
//! known modulo 4 GiB, and the data descriptor, which repeats the CRC and both
//! stored sizes. An entry for which that does not work out is refused, and the
//! CRC has the last word on every other.

use std::io;

use super::records::{self, LOCAL_LENGTH};

/// What offsets and sizes are stored modulo.
pub(super) const WRAP: u64 = 1 << 32;

/// The flag of an entry whose data a descriptor follows.
const DESCRIPTOR: u16 = 1 << 3;

/// Reads at a position, filling the buffer.
pub(super) type ReadAt<'a> = dyn FnMut(u64, &mut [u8]) -> io::Result<()> + 'a;

/// An entry as the central directory has it, numbers modulo [`WRAP`].
#[derive(Clone, Copy)]
pub(super) struct Stored<'a> {
    pub(super) name: &'a [u8],
    pub(super) flags: u16,
    pub(super) crc: u32,
    pub(super) compressed: u32,
    pub(super) uncompressed: u32,
    pub(super) offset: u32,
}

/// Where an entry really is, as far as that can be told.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Place {
    /// Of its local header.
    pub(super) offset: Option<u64>,
    /// Of its data.
    pub(super) compressed: Option<u64>,
}

/// Where the data after the local header at `at` starts, if there is a header
/// for `name` there, ending before `end`.
fn header(read_at: &mut ReadAt<'_>, at: u64, name: &[u8], end: u64) -> io::Result<Option<u64>> {
    let shortest = (LOCAL_LENGTH + name.len()) as u64;
    if at.checked_add(shortest).is_none_or(|last| last > end) {
        return Ok(None);
    }
    let mut fixed = [0; LOCAL_LENGTH];
    read_at(at, &mut fixed)?;
    let Some(length) = records::local_header_length(&fixed) else {
        return Ok(None);
    };
    if usize::from(u16::from_le_bytes([fixed[26], fixed[27]])) != name.len() {
        return Ok(None);
    }
    let mut found = vec![0; name.len()];
    read_at(at + LOCAL_LENGTH as u64, &mut found)?;
    Ok((found == name).then_some(at + length))
}

/// Whether offsets have wrapped: `prefix` bytes seem to be in front, a multiple
/// of 4 GiB, yet a local header starts the file, and the first entry is not
/// where it would be if they really were.
pub(super) fn is_wrapped(
    prefix: u64,
    first: Stored<'_>,
    directory: u64,
    read_at: &mut ReadAt<'_>,
) -> io::Result<bool> {
    if prefix == 0 || !prefix.is_multiple_of(WRAP) {
        return Ok(false);
    }
    let mut start = [0; 4];
    read_at(0, &mut start)?;
    if start != *b"PK\x03\x04" {
        return Ok(false);
    }
    let after = prefix.saturating_add(first.offset.into());
    Ok(header(read_at, after, first.name, directory)?.is_none())
}

/// The length of the data that starts at `data`, if it can end where something
/// else starts, at `next`.
fn length(
    entry: &Stored<'_>,
    data: u64,
    next: u64,
    read_at: &mut ReadAt<'_>,
) -> io::Result<Option<u64>> {
    // A descriptor has a signature or not.
    let tails: &[u64] = if entry.flags & DESCRIPTOR == 0 {
        &[0]
    } else {
        &[16, 12]
    };
    let mut descriptor = *b"PK\x07\x08............";
    descriptor[4..8].copy_from_slice(&entry.crc.to_le_bytes());
    descriptor[8..12].copy_from_slice(&entry.compressed.to_le_bytes());
    descriptor[12..].copy_from_slice(&entry.uncompressed.to_le_bytes());
    for &tail in tails {
        let Some(length) = next.checked_sub(data.saturating_add(tail)) else {
            continue;
        };
        if length % WRAP != u64::from(entry.compressed) {
            continue;
        }
        if tail > 0 {
            let mut found = [0; 16];
            let found = &mut found[..tail as usize];
            read_at(next - tail, found)?;
            if *found != descriptor[16 - found.len()..] {
                continue;
            }
        }
        return Ok(Some(length));
    }
    Ok(None)
}

/// Finds every entry. The directory starts at `directory`, and lists them in the
/// order they are in the file.
pub(super) fn locate(
    entries: &[Stored<'_>],
    directory: u64,
    read_at: &mut ReadAt<'_>,
) -> io::Result<Vec<Place>> {
    let mut places = vec![Place::default(); entries.len()];
    // The entry whose length the next header will tell, and where its data is.
    let mut open: Option<(usize, u64)> = None;
    // No header can be before this.
    let mut from = 0_u64;
    for (i, entry) in entries.iter().enumerate() {
        let mut at = from + u64::from(entry.offset).wrapping_sub(from) % WRAP;
        // The first header with the name that the entry before can end at, or
        // failing that the first with the name.
        let mut first = None;
        let mut fitting = None;
        while at < directory {
            if let Some(data) = header(read_at, at, entry.name, directory)? {
                let before = match open {
                    Some((j, start)) => length(&entries[j], start, at, read_at)?,
                    None => None,
                };
                if open.is_none() || before.is_some() {
                    fitting = Some((at, data, before));
                    break;
                }
                first.get_or_insert((at, data, None));
            }
            at += WRAP;
        }
        if let Some((j, _)) = open.take() {
            places[j].compressed = fitting.and_then(|(_, _, before)| before);
        }
        if let Some((at, data, _)) = fitting.or(first) {
            places[i].offset = Some(at);
            open = Some((i, data));
            from = data + u64::from(entry.compressed);
        }
    }
    if let Some((j, start)) = open {
        places[j].compressed = length(&entries[j], start, directory, read_at)?;
    }
    Ok(places)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    const GIB: u64 = 1 << 30;

    /// A file of any size that is zeros but for what has been put in it.
    #[derive(Default)]
    struct Sparse {
        pieces: BTreeMap<u64, Vec<u8>>,
        end: u64,
    }

    impl Sparse {
        fn put(&mut self, at: u64, bytes: &[u8]) {
            self.pieces.insert(at, bytes.to_vec());
            self.end = self.end.max(at + bytes.len() as u64);
        }

        fn add(&mut self, bytes: &[u8]) {
            self.put(self.end, bytes);
        }

        fn read(&self, at: u64, buffer: &mut [u8]) -> io::Result<()> {
            if at + buffer.len() as u64 > self.end {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            buffer.fill(0);
            for (&start, piece) in &self.pieces {
                for (i, byte) in buffer.iter_mut().enumerate() {
                    let within = (at + i as u64).checked_sub(start);
                    if let Some(found) = within.and_then(|w| piece.get(w as usize)) {
                        *byte = *found;
                    }
                }
            }
            Ok(())
        }

        fn locate(&self, entries: &[Stored<'_>]) -> Vec<Place> {
            let mut read_at = |at, buffer: &mut [u8]| self.read(at, buffer);
            locate(entries, self.end, &mut read_at).unwrap()
        }
    }

    fn local(name: &str) -> Vec<u8> {
        let mut header = b"PK\x03\x04".to_vec();
        header.extend([0; 22]);
        header.extend((name.len() as u16).to_le_bytes());
        header.extend([0, 0]);
        header.extend(name.as_bytes());
        header
    }

    /// Writes entries of these sizes, each followed by a descriptor of `tail`
    /// bytes, and returns what a directory would say of them.
    fn archive<'a>(
        entries: &[(&'a str, u64)],
        tail: usize,
    ) -> (Sparse, Vec<Stored<'a>>, Vec<Place>) {
        let mut file = Sparse::default();
        let mut stored = Vec::new();
        let mut places = Vec::new();
        for &(name, size) in entries {
            let offset = file.end;
            file.add(&local(name));
            let data = file.end;
            let entry = Stored {
                name: name.as_bytes(),
                flags: if tail > 0 { DESCRIPTOR } else { 0 },
                crc: 0xfeed_beef,
                compressed: size as u32,
                uncompressed: size as u32,
                offset: offset as u32,
            };
            let mut descriptor = b"PK\x07\x08".to_vec();
            for value in [entry.crc, entry.compressed, entry.uncompressed] {
                descriptor.extend(value.to_le_bytes());
            }
            file.end = data + size;
            file.add(&descriptor[16 - tail..]);
            stored.push(entry);
            places.push(Place {
                offset: Some(offset),
                compressed: Some(size),
            });
        }
        (file, stored, places)
    }

    const ENTRIES: [(&str, u64); 6] = [
        ("small", 100),
        ("big", 5 * GIB),
        ("after", 7),
        ("bigger", 9 * GIB + 3),
        ("exactly", 4 * GIB),
        ("last", 6 * GIB),
    ];

    #[test]
    fn every_entry_is_found_with_its_true_length() {
        for tail in [16, 12, 0] {
            let (file, stored, places) = archive(&ENTRIES, tail);
            assert_eq!(file.locate(&stored), places, "{tail}");
        }
    }

    #[test]
    fn a_header_inside_a_larger_entry_is_passed_over() {
        let (mut file, stored, places) = archive(&ENTRIES, 16);
        // Where `after` would be if `big` were 4 GiB shorter.
        let real = places[2].offset.unwrap();
        file.put(real - 4 * GIB, &local("after"));
        assert_eq!(file.locate(&stored), places);
    }

    #[test]
    fn a_length_that_cannot_be_confirmed_is_not_given() {
        // A descriptor that says something else.
        let (mut file, stored, places) = archive(&ENTRIES, 16);
        let next = places[2].offset.unwrap();
        file.put(next - 12, &[0; 4]);
        let mut expected = places.clone();
        expected[1].compressed = None;
        assert_eq!(file.locate(&stored), expected);

        // Room that is not the length modulo 4 GiB.
        let (file, mut stored, places) = archive(&ENTRIES, 0);
        stored[3].compressed += 1;
        let mut expected = places;
        expected[3].compressed = None;
        assert_eq!(file.locate(&stored), expected);
    }

    #[test]
    fn a_missing_header_costs_the_entry_and_the_length_before_it() {
        let (mut file, stored, places) = archive(&ENTRIES, 16);
        file.put(places[2].offset.unwrap(), b"gone");
        let mut expected = places;
        expected[1].compressed = None;
        expected[2] = Place::default();
        assert_eq!(file.locate(&stored), expected);
    }

    #[test]
    fn a_real_prefix_of_4_gib_is_not_wrapping() {
        let (mut file, stored, places) = archive(&[("a", 10), ("b", 10)], 0);
        // Another archive in front, exactly 4 GiB long, as when two are joined.
        let mut joined = Sparse::default();
        joined.put(0, &local("other"));
        for (&at, piece) in &file.pieces {
            joined.put(4 * GIB + at, piece);
        }
        let ask = |file: &Sparse, prefix| {
            let mut read_at = |at, buffer: &mut [u8]| file.read(at, buffer);
            is_wrapped(prefix, stored[0], file.end, &mut read_at).unwrap()
        };
        assert!(!ask(&joined, 4 * GIB));
        // With the first entry at the start of the file and not after the
        // prefix, offsets have wrapped.
        file.end = 4 * GIB + places[1].offset.unwrap() + 100;
        assert!(ask(&file, 4 * GIB));
        assert!(!ask(&file, 4 * GIB + 1));
        assert!(!ask(&file, 0));
    }
}
