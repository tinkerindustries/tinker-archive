//! Writes ZIP files byte by byte, so that they can say anything, true or not.
//!
//! ```
//! use tinker_archive_testkit::zip::{Member, Zip, DEFLATE};
//!
//! let bytes = Zip::new()
//!     .file("a.txt", "hello")
//!     .member(Member::new("b.txt").data("world").method(DEFLATE).claimed_size(9))
//!     .finish();
//! ```

use std::io::Write;

use aes::{Aes128, Aes192, Aes256};
use ctr::Ctr128LE;
use ctr::cipher::{KeyIvInit, StreamCipher};
use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;

pub const STORED: u16 = 0;
pub const DEFLATE: u16 = 8;
pub const DEFLATE64: u16 = 9;
pub const BZIP2: u16 = 12;
pub const LZMA: u16 = 14;
pub const ZSTD: u16 = 93;
pub const XZ: u16 = 95;

/// "Version made by" for Unix and for DOS, with ZIP version 3.0.
pub const UNIX: u16 = 3 << 8 | 30;
pub const DOS: u16 = 20;

/// The general purpose flags.
pub const ENCRYPTED: u16 = 1;
pub const DESCRIPTOR: u16 = 1 << 3;
pub const UTF8: u16 = 1 << 11;

/// 2023-11-14 22:13:20 as DOS stores it.
pub const DATE: u16 = (43 << 9) | (11 << 5) | 14;
pub const TIME: u16 = (22 << 11) | (13 << 5) | 10;

#[derive(Clone, Debug)]
pub enum Encryption {
    ZipCrypto(String),
    /// AE-`version` with a key of 128, 192 or 256 bits for strength 1, 2 or 3.
    Aes {
        password: String,
        strength: u8,
        version: u16,
    },
}

/// One entry.
#[derive(Clone, Debug)]
pub struct Member {
    pub name: Vec<u8>,
    pub data: Vec<u8>,
    pub method: u16,
    pub flags: u16,
    pub made_by: u16,
    pub external: u32,
    pub date: u16,
    pub time: u16,
    /// Extra fields of the central directory, and of the local header too.
    pub extra: Vec<u8>,
    /// Compressed bytes to store instead of compressing `data`.
    pub packed: Option<Vec<u8>>,
    pub encryption: Option<Encryption>,
    /// Sizes in ZIP64 fields, whether or not they need to be.
    pub zip64: bool,
    pub claimed_size: Option<u64>,
    pub claimed_packed: Option<u64>,
    pub claimed_crc: Option<u32>,
    /// What the local header says, where it should differ.
    pub local_name: Option<Vec<u8>>,
    pub local_method: Option<u16>,
}

impl Member {
    pub fn new(name: impl AsRef<[u8]>) -> Self {
        Self {
            name: name.as_ref().to_vec(),
            data: Vec::new(),
            method: STORED,
            flags: 0,
            made_by: UNIX,
            external: 0o100_644 << 16,
            date: DATE,
            time: TIME,
            extra: Vec::new(),
            packed: None,
            encryption: None,
            zip64: false,
            claimed_size: None,
            claimed_packed: None,
            claimed_crc: None,
            local_name: None,
            local_method: None,
        }
    }

    pub fn data(mut self, data: impl AsRef<[u8]>) -> Self {
        self.data = data.as_ref().to_vec();
        self
    }

    pub fn method(mut self, method: u16) -> Self {
        self.method = method;
        self
    }

    pub fn flags(mut self, flags: u16) -> Self {
        self.flags |= flags;
        self
    }

    pub fn made_by(mut self, made_by: u16) -> Self {
        self.made_by = made_by;
        self
    }

    /// Unix type and permission bits.
    pub fn mode(mut self, mode: u32) -> Self {
        self.external = mode << 16;
        self
    }

    pub fn external(mut self, external: u32) -> Self {
        self.external = external;
        self
    }

    pub fn dos_time(mut self, date: u16, time: u16) -> Self {
        (self.date, self.time) = (date, time);
        self
    }

    pub fn extra(mut self, id: u16, data: impl AsRef<[u8]>) -> Self {
        self.extra.extend(field(id, data.as_ref()));
        self
    }

    pub fn packed(mut self, packed: impl AsRef<[u8]>) -> Self {
        self.packed = Some(packed.as_ref().to_vec());
        self
    }

    pub fn zipcrypto(mut self, password: &str) -> Self {
        self.encryption = Some(Encryption::ZipCrypto(password.into()));
        self
    }

    pub fn aes(mut self, password: &str, strength: u8, version: u16) -> Self {
        self.encryption = Some(Encryption::Aes {
            password: password.into(),
            strength,
            version,
        });
        self
    }

    pub fn zip64(mut self) -> Self {
        self.zip64 = true;
        self
    }

    pub fn claimed_size(mut self, size: u64) -> Self {
        self.claimed_size = Some(size);
        self
    }

    pub fn claimed_packed(mut self, size: u64) -> Self {
        self.claimed_packed = Some(size);
        self
    }

    pub fn claimed_crc(mut self, crc: u32) -> Self {
        self.claimed_crc = Some(crc);
        self
    }

    pub fn local_name(mut self, name: impl AsRef<[u8]>) -> Self {
        self.local_name = Some(name.as_ref().to_vec());
        self
    }

    pub fn local_method(mut self, method: u16) -> Self {
        self.local_method = Some(method);
        self
    }

    /// What is stored after the local header: compressed and encrypted, with
    /// the fields that describe it.
    fn encode(&self) -> Encoded {
        let mut body = self
            .packed
            .clone()
            .unwrap_or_else(|| compress(self.method, &self.data));
        let mut crc = crc32(&self.data);
        let mut method = self.method;
        let mut flags = self.flags;
        let mut extra = self.extra.clone();
        match &self.encryption {
            None => {}
            Some(Encryption::ZipCrypto(password)) => {
                flags |= ENCRYPTED;
                let check = if flags & DESCRIPTOR != 0 {
                    (self.time >> 8) as u8
                } else {
                    (self.claimed_crc.unwrap_or(crc) >> 24) as u8
                };
                body = zipcrypto(password.as_bytes(), check, &body);
            }
            Some(Encryption::Aes {
                password,
                strength,
                version,
            }) => {
                flags |= ENCRYPTED;
                let mut value = version.to_le_bytes().to_vec();
                value.extend(b"AE");
                value.push(*strength);
                value.extend(method.to_le_bytes());
                extra.extend(field(0x9901, &value));
                method = 99;
                body = aes(password.as_bytes(), *strength, &body);
                if *version == 2 {
                    crc = 0;
                }
            }
        }
        Encoded {
            crc: self.claimed_crc.unwrap_or(crc),
            size: self.claimed_size.unwrap_or(self.data.len() as u64),
            packed: self.claimed_packed.unwrap_or(body.len() as u64),
            body,
            method,
            flags,
            extra,
        }
    }
}

struct Encoded {
    body: Vec<u8>,
    crc: u32,
    size: u64,
    packed: u64,
    method: u16,
    flags: u16,
    extra: Vec<u8>,
}

/// An extra field.
pub fn field(id: u16, data: &[u8]) -> Vec<u8> {
    let mut out = id.to_le_bytes().to_vec();
    out.extend((data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

/// The Info-ZIP Unicode path field, for the stored name `raw`.
pub fn unicode_path(raw: &[u8], name: &str) -> Vec<u8> {
    let mut data = vec![1];
    data.extend(crc32(raw).to_le_bytes());
    data.extend(name.as_bytes());
    data
}

/// The extended timestamp field with a modification time.
pub fn timestamp(seconds: i32) -> Vec<u8> {
    let mut data = vec![1];
    data.extend(seconds.to_le_bytes());
    data
}

/// The NTFS field, all three times the same, in 100 ns steps since 1601.
pub fn ntfs_times(ticks: u64) -> Vec<u8> {
    let mut data = vec![0; 4];
    data.extend(field(1, &[ticks.to_le_bytes(); 3].concat()));
    data
}

pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(data);
    crc.sum()
}

/// `data` compressed as `method` stores it. Deflate64 is written in stored
/// blocks, which are the same in deflate and deflate64.
pub fn compress(method: u16, data: &[u8]) -> Vec<u8> {
    match method {
        DEFLATE => {
            let mut encoder =
                flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(data).expect("writing to a Vec");
            encoder.finish().expect("writing to a Vec")
        }
        DEFLATE64 => stored_blocks(data),
        BZIP2 => {
            let mut encoder =
                bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::default());
            encoder.write_all(data).expect("writing to a Vec");
            encoder.finish().expect("writing to a Vec")
        }
        LZMA => lzma(data),
        ZSTD => zstd::stream::encode_all(data, 3).expect("compressing a slice"),
        XZ => {
            // A low preset: tests run these unoptimised.
            let options = lzma_rust2::XzOptions::with_preset(1);
            let mut encoder =
                lzma_rust2::XzWriter::new(Vec::new(), options).expect("default options");
            encoder.write_all(data).expect("writing to a Vec");
            encoder.finish().expect("writing to a Vec")
        }
        _ => data.to_vec(),
    }
}

fn stored_blocks(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut chunks = data.chunks(65_535).peekable();
    if data.is_empty() {
        out.extend([1, 0, 0, 0xff, 0xff]);
    }
    while let Some(chunk) = chunks.next() {
        out.push(u8::from(chunks.peek().is_none()));
        let length = chunk.len() as u16;
        out.extend(length.to_le_bytes());
        out.extend((!length).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    out
}

/// LZMA as ZIP stores it: a version, the properties, then the stream with no
/// end marker.
fn lzma(data: &[u8]) -> Vec<u8> {
    let options = lzma_rust2::LzmaOptions::with_preset(1);
    let mut encoder =
        lzma_rust2::LzmaWriter::new_no_header(Vec::new(), &options, false).expect("a preset");
    let properties = encoder.props();
    encoder.write_all(data).expect("writing to a Vec");
    let stream = encoder.finish().expect("writing to a Vec");
    let mut out = vec![9, 20, 5, 0, properties];
    out.extend(options.dict_size.to_le_bytes());
    out.extend(stream);
    out
}

fn zipcrypto(password: &[u8], check: u8, data: &[u8]) -> Vec<u8> {
    fn step(crc: u32, byte: u8) -> u32 {
        let mut value = (crc ^ u32::from(byte)) & 0xff;
        for _ in 0..8 {
            value = (value >> 1) ^ (0xedb8_8320 * (value & 1));
        }
        value ^ (crc >> 8)
    }
    fn update(keys: &mut [u32; 3], byte: u8) {
        keys[0] = step(keys[0], byte);
        keys[1] = keys[1]
            .wrapping_add(keys[0] & 0xff)
            .wrapping_mul(134_775_813)
            .wrapping_add(1);
        keys[2] = step(keys[2], (keys[1] >> 24) as u8);
    }
    let mut keys = [0x1234_5678, 0x2345_6789, 0x3456_7890];
    for &byte in password {
        update(&mut keys, byte);
    }
    let mut plain = b"salty bytes".to_vec();
    plain.push(check);
    plain.extend_from_slice(data);
    for byte in &mut plain {
        let temp = (keys[2] | 2) & 0xffff;
        let stream = (temp.wrapping_mul(temp ^ 1) >> 8) as u8;
        update(&mut keys, *byte);
        *byte ^= stream;
    }
    plain
}

fn aes(password: &[u8], strength: u8, data: &[u8]) -> Vec<u8> {
    let salt: Vec<u8> = (0..4 + 4 * strength)
        .map(|i| i.wrapping_mul(17).wrapping_add(strength))
        .collect();
    let key_length = salt.len() * 2;
    let mut keys = vec![0; 2 * key_length + 2];
    pbkdf2::pbkdf2_hmac::<Sha1>(password, &salt, 1000, &mut keys);
    let (encryption, rest) = keys.split_at(key_length);
    let (authentication, verifier) = rest.split_at(key_length);

    let mut secret = data.to_vec();
    let counter = 1u128.to_le_bytes();
    let right = "the key has the length the cipher takes";
    match strength {
        1 => Ctr128LE::<Aes128>::new_from_slices(encryption, &counter)
            .expect(right)
            .apply_keystream(&mut secret),
        2 => Ctr128LE::<Aes192>::new_from_slices(encryption, &counter)
            .expect(right)
            .apply_keystream(&mut secret),
        _ => Ctr128LE::<Aes256>::new_from_slices(encryption, &counter)
            .expect(right)
            .apply_keystream(&mut secret),
    }
    let mut mac = <Hmac<Sha1> as KeyInit>::new_from_slice(authentication).expect("any length");
    mac.update(&secret);

    let mut out = salt;
    out.extend_from_slice(verifier);
    out.extend(secret);
    out.extend_from_slice(&mac.finalize().into_bytes()[..10]);
    out
}

/// A ZIP being built.
#[derive(Clone, Default)]
pub struct Zip {
    members: Vec<Member>,
    comment: Vec<u8>,
    prefix: Vec<u8>,
    adjust_offsets: bool,
    zip64_end: bool,
    claimed_count: Option<u64>,
}

/// Where a member's local header went: the part and the offset in it.
struct Placed {
    disk: u32,
    offset: u64,
}

impl Zip {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn member(mut self, member: Member) -> Self {
        self.members.push(member);
        self
    }

    /// Gives every member added so far this DOS date and time.
    pub fn dated(mut self, date: u16, time: u16) -> Self {
        for member in &mut self.members {
            (member.date, member.time) = (date, time);
        }
        self
    }

    /// A file, stored without compression.
    pub fn file(self, name: impl AsRef<[u8]>, data: impl AsRef<[u8]>) -> Self {
        self.member(Member::new(name).data(data))
    }

    pub fn deflated(self, name: impl AsRef<[u8]>, data: impl AsRef<[u8]>) -> Self {
        self.member(Member::new(name).data(data).method(DEFLATE))
    }

    /// A folder. The name gets a `/` if it has none.
    pub fn dir(self, name: impl AsRef<[u8]>) -> Self {
        let mut name = name.as_ref().to_vec();
        if !name.ends_with(b"/") {
            name.push(b'/');
        }
        self.member(Member::new(name).mode(0o040_755))
    }

    pub fn symlink(self, name: impl AsRef<[u8]>, target: impl AsRef<[u8]>) -> Self {
        self.member(Member::new(name).data(target).mode(0o120_777))
    }

    pub fn comment(mut self, comment: impl AsRef<[u8]>) -> Self {
        self.comment = comment.as_ref().to_vec();
        self
    }

    /// Data in front, as in a self-extracting archive. The offsets count from
    /// where the archive starts.
    pub fn prefix(mut self, prefix: impl AsRef<[u8]>) -> Self {
        self.prefix = prefix.as_ref().to_vec();
        self
    }

    /// Makes the offsets count the prefix, as `zip -A` does.
    pub fn adjust_offsets(mut self) -> Self {
        self.adjust_offsets = true;
        self
    }

    /// A ZIP64 end record, with all ones in the short one.
    pub fn zip64_end(mut self) -> Self {
        self.zip64_end = true;
        self
    }

    pub fn claimed_count(mut self, count: u64) -> Self {
        self.claimed_count = Some(count);
        self
    }

    pub fn finish(&self) -> Vec<u8> {
        let mut parts = self.build(u64::MAX);
        parts.pop().unwrap_or_default()
    }

    /// The parts of a `.z01`, `.z02`, ..., `.zip` set, each of about
    /// `part_size` bytes. A file's data may be cut between parts; a header is
    /// not.
    pub fn spanned(&self, part_size: u64) -> Vec<Vec<u8>> {
        self.build(part_size)
    }

    fn build(&self, part_size: u64) -> Vec<Vec<u8>> {
        let spanned = part_size != u64::MAX;
        let mut parts = vec![self.prefix.clone()];
        if spanned {
            parts[0].extend(b"PK\x07\x08");
        }
        // Appends bytes that may be cut.
        let append = |parts: &mut Vec<Vec<u8>>, mut bytes: &[u8]| {
            while !bytes.is_empty() {
                let last = parts.last_mut().expect("there is always a part");
                let room = part_size.saturating_sub(last.len() as u64);
                if room == 0 {
                    parts.push(Vec::new());
                    continue;
                }
                let taken = room.min(bytes.len() as u64) as usize;
                last.extend_from_slice(&bytes[..taken]);
                bytes = &bytes[taken..];
            }
        };
        // Starts a new part if a header would not fit in this one.
        let keep_whole = |parts: &mut Vec<Vec<u8>>, length: usize| {
            let used = parts.last().map_or(0, |p| p.len() as u64);
            if used + length as u64 > part_size && used > 0 {
                parts.push(Vec::new());
            }
        };
        let uncounted = if self.adjust_offsets || spanned {
            0
        } else {
            self.prefix.len() as u64
        };

        let mut placed = Vec::new();
        let encoded: Vec<Encoded> = self.members.iter().map(Member::encode).collect();
        for (member, entry) in self.members.iter().zip(&encoded) {
            let header = local_header(member, entry);
            keep_whole(&mut parts, header.len());
            let last = parts.last().expect("there is always a part");
            placed.push(Placed {
                disk: (parts.len() - 1) as u32,
                offset: last.len() as u64 - uncounted.min(last.len() as u64),
            });
            append(&mut parts, &header);
            append(&mut parts, &entry.body);
            if entry.flags & DESCRIPTOR != 0 {
                let mut descriptor = b"PK\x07\x08".to_vec();
                descriptor.extend(entry.crc.to_le_bytes());
                if member.zip64 {
                    descriptor.extend(entry.packed.to_le_bytes());
                    descriptor.extend(entry.size.to_le_bytes());
                } else {
                    descriptor.extend((entry.packed as u32).to_le_bytes());
                    descriptor.extend((entry.size as u32).to_le_bytes());
                }
                append(&mut parts, &descriptor);
            }
        }

        let mut directory = Vec::new();
        for ((member, entry), placed) in self.members.iter().zip(&encoded).zip(&placed) {
            directory.extend(central_record(member, entry, placed));
        }
        let count = self.claimed_count.unwrap_or(self.members.len() as u64);
        let end_length = 22 + self.comment.len() + if self.zip64_end { 76 } else { 0 };
        keep_whole(&mut parts, directory.len() + end_length);
        let directory_disk = (parts.len() - 1) as u32;
        let directory_offset =
            parts.last().map_or(0, |p| p.len() as u64) - if spanned { 0 } else { uncounted };
        parts
            .last_mut()
            .expect("there is always a part")
            .extend(&directory);

        let last_disk = (parts.len() - 1) as u32;
        let last = parts.last_mut().expect("there is always a part");
        let wide = self.zip64_end;
        if wide {
            let at = last.len() as u64 - uncounted;
            last.extend(b"PK\x06\x06");
            last.extend(44u64.to_le_bytes());
            last.extend(45u16.to_le_bytes());
            last.extend(45u16.to_le_bytes());
            last.extend(last_disk.to_le_bytes());
            last.extend(directory_disk.to_le_bytes());
            last.extend(count.to_le_bytes());
            last.extend(count.to_le_bytes());
            last.extend((directory.len() as u64).to_le_bytes());
            last.extend(directory_offset.to_le_bytes());
            last.extend(b"PK\x06\x07");
            last.extend(last_disk.to_le_bytes());
            last.extend(at.to_le_bytes());
            last.extend((last_disk + 1).to_le_bytes());
        }
        let short = |value: u64| if wide { u16::MAX } else { value as u16 };
        let long = |value: u64| if wide { u32::MAX } else { value as u32 };
        last.extend(b"PK\x05\x06");
        last.extend(short(last_disk.into()).to_le_bytes());
        last.extend(short(directory_disk.into()).to_le_bytes());
        last.extend(short(count).to_le_bytes());
        last.extend(short(count).to_le_bytes());
        last.extend(long(directory.len() as u64).to_le_bytes());
        last.extend(long(directory_offset).to_le_bytes());
        last.extend((self.comment.len() as u16).to_le_bytes());
        last.extend(&self.comment);
        parts
    }
}

fn local_header(member: &Member, entry: &Encoded) -> Vec<u8> {
    let name = member.local_name.as_ref().unwrap_or(&member.name);
    // With a descriptor, the header leaves the values out.
    let (crc, packed, size) = if entry.flags & DESCRIPTOR != 0 {
        (0, 0, 0)
    } else {
        (entry.crc, entry.packed, entry.size)
    };
    let mut extra = entry.extra.clone();
    if member.zip64 {
        extra.extend(field(
            1,
            &[size.to_le_bytes(), packed.to_le_bytes()].concat(),
        ));
    }
    let narrow = |value: u64| {
        if member.zip64 { u32::MAX } else { value as u32 }
    };
    let mut out = b"PK\x03\x04".to_vec();
    out.extend(20u16.to_le_bytes());
    out.extend(entry.flags.to_le_bytes());
    out.extend(member.local_method.unwrap_or(entry.method).to_le_bytes());
    out.extend(member.time.to_le_bytes());
    out.extend(member.date.to_le_bytes());
    out.extend(crc.to_le_bytes());
    out.extend(narrow(packed).to_le_bytes());
    out.extend(narrow(size).to_le_bytes());
    out.extend((name.len() as u16).to_le_bytes());
    out.extend((extra.len() as u16).to_le_bytes());
    out.extend(name);
    out.extend(extra);
    out
}

fn central_record(member: &Member, entry: &Encoded, placed: &Placed) -> Vec<u8> {
    let mut wide = Vec::new();
    let mut narrow = |value: u64| {
        if member.zip64 || value >= u64::from(u32::MAX) {
            wide.extend(value.to_le_bytes());
            u32::MAX
        } else {
            value as u32
        }
    };
    let size = narrow(entry.size);
    let packed = narrow(entry.packed);
    let offset = narrow(placed.offset);
    let mut extra = entry.extra.clone();
    if !wide.is_empty() {
        extra.extend(field(1, &wide));
    }
    let mut out = b"PK\x01\x02".to_vec();
    out.extend(member.made_by.to_le_bytes());
    out.extend(20u16.to_le_bytes());
    out.extend(entry.flags.to_le_bytes());
    out.extend(entry.method.to_le_bytes());
    out.extend(member.time.to_le_bytes());
    out.extend(member.date.to_le_bytes());
    out.extend(entry.crc.to_le_bytes());
    out.extend(packed.to_le_bytes());
    out.extend(size.to_le_bytes());
    out.extend((member.name.len() as u16).to_le_bytes());
    out.extend((extra.len() as u16).to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out.extend((placed.disk as u16).to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out.extend(member.external.to_le_bytes());
    out.extend(offset.to_le_bytes());
    out.extend(&member.name);
    out.extend(extra);
    out
}
