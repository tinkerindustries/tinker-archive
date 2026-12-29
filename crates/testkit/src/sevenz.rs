//! A 7z writer for tests. It can make what 7-Zip cannot: every method on any
//! machine, and headers that lie.
//!
//! It shares no code with what reads the archives.

use std::io::Write;

use aes::Aes256;
use aes::cipher::array::Array;
use aes::cipher::{BlockModeEncrypt, KeyIvInit};
use lzma_rust2::filter::bcj::BcjWriter;
use lzma_rust2::filter::bcj2::{Bcj2Options, Bcj2Writer};
use lzma_rust2::filter::delta::DeltaWriter;
use lzma_rust2::{Lzma2Options, Lzma2Writer, LzmaOptions, LzmaWriter};
use sha2::{Digest, Sha256};

const DICTIONARY: u32 = 1 << 20;
/// 2^6 rounds: enough to be a key derivation, and quick in a debug build.
const POWER: u8 = 6;
const SALT: [u8; 8] = *b"saltsalt";
const IV: [u8; 16] = *b"initialisationve";

const PPMD_ORDER: u8 = 6;
const PPMD_MEMORY: u32 = 1 << 20;

/// A branch filter.
#[derive(Clone, Copy, Debug)]
pub enum Bcj {
    X86,
    Arm,
    ArmThumb,
    Arm64,
    PowerPc,
    Sparc,
    Ia64,
    RiscV,
}

/// One step of compressing.
#[derive(Clone, Copy, Debug)]
pub enum Coding {
    Copy,
    /// The distance, from 1 to 256.
    Delta(u16),
    Bcj(Bcj),
    /// The x86 filter with four outputs. It comes first, and what follows it
    /// codes three of them.
    Bcj2,
    Lzma,
    Lzma2,
    /// LZMA2 cut into parts that decode on their own, as 7-Zip writes it with
    /// several threads.
    Lzma2Parts(usize),
    Ppmd,
    Bzip2,
    Deflate,
    /// Stored blocks only: both Deflate and Deflate64 read them.
    Deflate64,
    Zstd,
    /// In frames, as zstdmt writes it.
    ZstdFrames,
    Lz4,
    Lz4Frames,
    Brotli,
    BrotliFrames,
    Aes(&'static str),
    /// A method 7-Zip has and this tool does not.
    Swap4,
}

/// A coder as the header records it.
#[derive(Clone, Debug)]
pub struct Coder {
    pub id: Vec<u8>,
    pub properties: Vec<u8>,
    pub inputs: u64,
    /// Bytes it produces.
    pub size: u64,
}

/// A block: coders, their connections and the packed data. Every field can be
/// changed to make the header lie.
#[derive(Clone, Debug, Default)]
pub struct Folder {
    pub coders: Vec<Coder>,
    /// Input, then the output it reads.
    pub bind_pairs: Vec<(u64, u64)>,
    /// The inputs the packed streams feed.
    pub packed: Vec<u64>,
    pub packs: Vec<Vec<u8>>,
    /// Size and checksum of each file in the block.
    pub files: Vec<(u64, Option<u32>)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Data,
    Directory,
    Empty,
    Anti,
}

#[derive(Clone, Debug)]
struct Item {
    name: String,
    kind: Kind,
    modified: Option<u64>,
    attributes: Option<u32>,
}

/// An archive being built.
#[derive(Clone, Debug, Default)]
pub struct SevenZ {
    pub folders: Vec<Folder>,
    items: Vec<Item>,
    header_coding: Option<Vec<Coding>>,
}

impl SevenZ {
    pub fn new() -> Self {
        Self::default()
    }

    /// A block holding these files.
    #[must_use]
    pub fn solid<N: AsRef<str>, D: AsRef<[u8]>>(
        mut self,
        coding: &[Coding],
        files: &[(N, D)],
    ) -> Self {
        let mut data = Vec::new();
        let mut sizes = Vec::new();
        for (name, content) in files {
            let content = content.as_ref();
            data.extend_from_slice(content);
            sizes.push((content.len() as u64, Some(crc32fast::hash(content))));
            self.items.push(Item {
                name: name.as_ref().to_owned(),
                kind: Kind::Data,
                modified: None,
                attributes: None,
            });
        }
        let mut folder = encode(coding, &data);
        folder.files = sizes;
        self.folders.push(folder);
        self
    }

    /// A file in a block of its own.
    #[must_use]
    pub fn file(self, coding: &[Coding], name: &str, content: impl AsRef<[u8]>) -> Self {
        self.solid(coding, &[(name, content.as_ref())])
    }

    fn streamless(mut self, name: &str, kind: Kind) -> Self {
        self.items.push(Item {
            name: name.to_owned(),
            kind,
            modified: None,
            attributes: None,
        });
        self
    }

    #[must_use]
    pub fn directory(self, name: &str) -> Self {
        self.streamless(name, Kind::Directory)
    }

    #[must_use]
    pub fn empty_file(self, name: &str) -> Self {
        self.streamless(name, Kind::Empty)
    }

    /// An entry that says a file is to be deleted.
    #[must_use]
    pub fn anti(self, name: &str) -> Self {
        self.streamless(name, Kind::Anti)
    }

    /// A symbolic link, stored the way p7zip does: the target is the data.
    #[must_use]
    pub fn symlink(self, coding: &[Coding], name: &str, target: &str) -> Self {
        self.file(coding, name, target).unix_mode(0o120_777)
    }

    /// Sets the Windows attributes of the last entry.
    #[must_use]
    pub fn attributes(mut self, attributes: u32) -> Self {
        if let Some(item) = self.items.last_mut() {
            item.attributes = Some(attributes);
        }
        self
    }

    /// Gives the last entry a Unix mode, file type and all.
    #[must_use]
    pub fn unix_mode(self, mode: u32) -> Self {
        self.attributes((mode << 16) | 0x8020)
    }

    /// Sets the time of the last entry, in 100 ns from 1601.
    #[must_use]
    pub fn modified(mut self, ticks: u64) -> Self {
        if let Some(item) = self.items.last_mut() {
            item.modified = Some(ticks);
        }
        self
    }

    /// Stores the header coded this way. With [`Coding::Aes`] the names are
    /// encrypted.
    #[must_use]
    pub fn header_coding(mut self, coding: &[Coding]) -> Self {
        self.header_coding = Some(coding.to_vec());
        self
    }

    /// The archive.
    pub fn build(&self) -> Vec<u8> {
        let mut packed = Vec::new();
        for folder in &self.folders {
            for pack in &folder.packs {
                packed.extend_from_slice(pack);
            }
        }

        let header = self.header();
        let next = match &self.header_coding {
            None => header,
            Some(coding) => {
                let folder = encode(coding, &header);
                let mut next = vec![0x17];
                streams_info(
                    &mut next,
                    packed.len() as u64,
                    std::slice::from_ref(&folder),
                    Some(crc32fast::hash(&header)),
                );
                for pack in &folder.packs {
                    packed.extend_from_slice(pack);
                }
                next
            }
        };
        wrap(&packed, &next)
    }

    fn header(&self) -> Vec<u8> {
        let mut out = vec![0x01];
        if !self.folders.is_empty() {
            out.push(0x04);
            streams_info(&mut out, 0, &self.folders, None);
        }
        out.push(0x05);
        number(&mut out, self.items.len() as u64);

        let empty: Vec<bool> = self.items.iter().map(|i| i.kind != Kind::Data).collect();
        if empty.contains(&true) {
            property(&mut out, 0x0E, &bits(&empty));
            let of_empty = |wanted: fn(Kind) -> bool| -> Vec<bool> {
                self.items
                    .iter()
                    .filter(|i| i.kind != Kind::Data)
                    .map(|i| wanted(i.kind))
                    .collect()
            };
            let files = of_empty(|kind| kind != Kind::Directory);
            if files.contains(&true) {
                property(&mut out, 0x0F, &bits(&files));
            }
            let anti = of_empty(|kind| kind == Kind::Anti);
            if anti.contains(&true) {
                property(&mut out, 0x10, &bits(&anti));
            }
        }

        let mut names = vec![0];
        for item in &self.items {
            for unit in item.name.encode_utf16().chain([0]) {
                names.extend_from_slice(&unit.to_le_bytes());
            }
        }
        property(&mut out, 0x11, &names);

        let times: Vec<Option<[u8; 8]>> = self
            .items
            .iter()
            .map(|i| i.modified.map(u64::to_le_bytes))
            .collect();
        optional(&mut out, 0x14, &times);
        let attributes: Vec<Option<[u8; 4]>> = self
            .items
            .iter()
            .map(|i| i.attributes.map(u32::to_le_bytes))
            .collect();
        optional(&mut out, 0x15, &attributes);
        out.extend_from_slice(&[0x00, 0x00]);
        out
    }
}

/// Puts the signature and start header around packed data and a header.
pub fn wrap(packed: &[u8], header: &[u8]) -> Vec<u8> {
    let mut start = Vec::new();
    start.extend_from_slice(&(packed.len() as u64).to_le_bytes());
    start.extend_from_slice(&(header.len() as u64).to_le_bytes());
    start.extend_from_slice(&crc32fast::hash(header).to_le_bytes());
    let mut out = b"7z\xbc\xaf\x27\x1c\x00\x04".to_vec();
    out.extend_from_slice(&crc32fast::hash(&start).to_le_bytes());
    out.extend_from_slice(&start);
    out.extend_from_slice(packed);
    out.extend_from_slice(header);
    out
}

/// Makes the checksums right again after the header of `archive` was changed,
/// so that what was changed is read.
pub fn fix_checksums(archive: &mut [u8]) {
    let Some(start) = archive.get(12..32) else {
        return;
    };
    let field = |range: std::ops::Range<usize>| {
        let mut bytes = [0; 8];
        bytes.copy_from_slice(&start[range]);
        u64::from_le_bytes(bytes)
    };
    let (offset, size) = (field(0..8), field(8..16));
    let header = 32_u64
        .checked_add(offset)
        .and_then(|from| Some((from, from.checked_add(size)?)))
        .filter(|&(_, to)| to <= archive.len() as u64);
    if let Some((from, to)) = header {
        let crc = crc32fast::hash(&archive[from as usize..to as usize]);
        archive[28..32].copy_from_slice(&crc.to_le_bytes());
    }
    let crc = crc32fast::hash(&archive[12..32]);
    archive[8..12].copy_from_slice(&crc.to_le_bytes());
}

/// Where the header of an archive is.
pub fn header_range(archive: &[u8]) -> std::ops::Range<usize> {
    let field = |at: usize| {
        let mut bytes = [0; 8];
        bytes.copy_from_slice(&archive[at..at + 8]);
        u64::from_le_bytes(bytes) as usize
    };
    let from = 32 + field(12);
    from..from + field(20)
}

/// 7z's variable-length number.
pub fn number(out: &mut Vec<u8>, value: u64) {
    let mut first = 0;
    let mut mask = 0x80;
    let mut extra = 0;
    while extra < 8 {
        if value < 1_u64 << (7 * (extra + 1)) {
            first |= (value >> (8 * extra)) as u8;
            break;
        }
        first |= mask;
        mask >>= 1;
        extra += 1;
    }
    out.push(first);
    out.extend_from_slice(&value.to_le_bytes()[..extra]);
}

fn bits(values: &[bool]) -> Vec<u8> {
    values
        .chunks(8)
        .map(|chunk| {
            chunk
                .iter()
                .enumerate()
                .fold(0, |byte, (i, &set)| byte | (u8::from(set) << (7 - i)))
        })
        .collect()
}

fn property(out: &mut Vec<u8>, id: u8, payload: &[u8]) {
    out.push(id);
    number(out, payload.len() as u64);
    out.extend_from_slice(payload);
}

/// Which of the values are there, then those.
fn defined<const N: usize>(values: &[Option<[u8; N]>]) -> (Vec<u8>, Vec<u8>) {
    let all = values.iter().all(Option::is_some);
    let mut which = vec![u8::from(all)];
    if !all {
        which.extend(bits(
            &values.iter().map(Option::is_some).collect::<Vec<_>>(),
        ));
    }
    let present = values.iter().flatten().flatten().copied().collect();
    (which, present)
}

/// A property some entries have, such as the time.
fn optional<const N: usize>(out: &mut Vec<u8>, id: u8, values: &[Option<[u8; N]>]) {
    if values.iter().all(Option::is_none) {
        return;
    }
    let (mut payload, present) = defined(values);
    // Not stored somewhere else.
    payload.push(0);
    payload.extend::<Vec<u8>>(present);
    property(out, id, &payload);
}

fn streams_info(out: &mut Vec<u8>, at: u64, folders: &[Folder], folder_crc: Option<u32>) {
    let packs: Vec<&Vec<u8>> = folders.iter().flat_map(|f| &f.packs).collect();
    out.push(0x06);
    number(out, at);
    number(out, packs.len() as u64);
    out.push(0x09);
    for pack in &packs {
        number(out, pack.len() as u64);
    }
    out.push(0x00);

    out.extend_from_slice(&[0x07, 0x0B]);
    number(out, folders.len() as u64);
    out.push(0x00);
    for folder in folders {
        number(out, folder.coders.len() as u64);
        for coder in &folder.coders {
            let complex = coder.inputs != 1;
            let has_properties = !coder.properties.is_empty();
            out.push(
                coder.id.len() as u8 | (u8::from(complex) << 4) | (u8::from(has_properties) << 5),
            );
            out.extend_from_slice(&coder.id);
            if complex {
                number(out, coder.inputs);
                number(out, 1);
            }
            if has_properties {
                number(out, coder.properties.len() as u64);
                out.extend_from_slice(&coder.properties);
            }
        }
        for &(input, output) in &folder.bind_pairs {
            number(out, input);
            number(out, output);
        }
        if folder.packed.len() > 1 {
            for &input in &folder.packed {
                number(out, input);
            }
        }
    }
    out.push(0x0C);
    for coder in folders.iter().flat_map(|f| &f.coders) {
        number(out, coder.size);
    }
    if let Some(crc) = folder_crc {
        out.extend_from_slice(&[0x0A, 0x01]);
        out.extend_from_slice(&crc.to_le_bytes());
    }
    out.push(0x00);

    if folders.iter().any(|f| !f.files.is_empty()) {
        out.extend_from_slice(&[0x08, 0x0D]);
        for folder in folders {
            number(out, folder.files.len() as u64);
        }
        if folders.iter().any(|f| f.files.len() > 1) {
            out.push(0x09);
            for folder in folders {
                for &(size, _) in folder.files.iter().rev().skip(1).rev() {
                    number(out, size);
                }
            }
        }
        let crcs: Vec<Option<[u8; 4]>> = folders
            .iter()
            .flat_map(|f| &f.files)
            .map(|&(_, crc)| crc.map(u32::to_le_bytes))
            .collect();
        let (which, present) = defined(&crcs);
        out.push(0x0A);
        out.extend(which);
        out.extend(present);
        out.push(0x00);
    }
    out.push(0x00);
}

fn encode(coding: &[Coding], data: &[u8]) -> Folder {
    if let [Coding::Bcj2, rest @ ..] = coding {
        return encode_bcj2(rest, data);
    }
    let mut current = data.to_vec();
    let mut coders = Vec::new();
    for &step in coding {
        let size = current.len() as u64;
        let (id, properties, output) = apply(step, &current);
        coders.push(Coder {
            id,
            properties,
            inputs: 1,
            size,
        });
        current = output;
    }
    // Decoding runs the other way: the first coder reads the packed data.
    coders.reverse();
    Folder {
        bind_pairs: (1..coders.len() as u64).map(|i| (i, i - 1)).collect(),
        coders,
        packed: vec![0],
        packs: vec![current],
        files: Vec::new(),
    }
}

/// The four streams of BCJ2: the first three coded with `coding`, at most one
/// step, the last stored.
fn encode_bcj2(coding: &[Coding], data: &[u8]) -> Folder {
    let mut writer = Bcj2Writer::new(
        [Vec::new(), Vec::new(), Vec::new(), Vec::new()],
        &Bcj2Options::default(),
    )
    .unwrap();
    writer.write_all(data).unwrap();
    let [main, call, jump, range] = writer.finish().unwrap();

    let step = coding.first().copied().unwrap_or(Coding::Copy);
    let mut coders = vec![Coder {
        id: vec![0x03, 0x03, 0x01, 0x1B],
        properties: Vec::new(),
        inputs: 4,
        size: data.len() as u64,
    }];
    let mut packs = Vec::new();
    for stream in [main, call, jump] {
        let (id, properties, output) = apply(step, &stream);
        coders.push(Coder {
            id,
            properties,
            inputs: 1,
            size: stream.len() as u64,
        });
        packs.push(output);
    }
    packs.push(range);
    Folder {
        coders,
        bind_pairs: vec![(0, 1), (1, 2), (2, 3)],
        packed: vec![4, 5, 6, 3],
        packs,
        files: Vec::new(),
    }
}

/// Runs one step, giving the method, its properties and the output.
fn apply(step: Coding, data: &[u8]) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let plain = |id: &[u8], output| (id.to_vec(), Vec::new(), output);
    match step {
        Coding::Copy => plain(&[0x00], data.to_vec()),
        Coding::Swap4 => plain(&[0x02, 0x03, 0x04], data.to_vec()),
        Coding::Delta(distance) => {
            let mut writer = DeltaWriter::new(Vec::new(), usize::from(distance));
            writer.write_all(data).unwrap();
            (vec![0x03], vec![(distance - 1) as u8], writer.into_inner())
        }
        Coding::Bcj(kind) => bcj(kind, data),
        Coding::Bcj2 => panic!("BCJ2 comes first"),
        Coding::Lzma => {
            let options = lzma_options();
            let mut writer = LzmaWriter::new_no_header(Vec::new(), &options, false).unwrap();
            let byte = writer.props();
            writer.write_all(data).unwrap();
            let mut properties = vec![byte];
            properties.extend_from_slice(&DICTIONARY.to_le_bytes());
            (vec![0x03, 0x01, 0x01], properties, writer.finish().unwrap())
        }
        // 2^20 bytes of dictionary.
        Coding::Lzma2 => (vec![0x21], vec![16], lzma2(data)),
        Coding::Lzma2Parts(parts) => {
            let mut output = Vec::new();
            for part in data.chunks(data.len().div_ceil(parts).max(1)) {
                output.pop();
                output.extend(lzma2(part));
            }
            (vec![0x21], vec![16], output)
        }
        Coding::Ppmd => {
            let mut writer =
                ppmd_rust::Ppmd7Encoder::new(Vec::new(), u32::from(PPMD_ORDER), PPMD_MEMORY)
                    .unwrap();
            writer.write_all(data).unwrap();
            let mut properties = vec![PPMD_ORDER];
            properties.extend_from_slice(&PPMD_MEMORY.to_le_bytes());
            (
                vec![0x03, 0x04, 0x01],
                properties,
                writer.finish(false).unwrap(),
            )
        }
        Coding::Bzip2 => {
            let mut writer =
                bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::default());
            writer.write_all(data).unwrap();
            plain(&[0x04, 0x02, 0x02], writer.finish().unwrap())
        }
        Coding::Deflate => {
            let mut writer =
                flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            writer.write_all(data).unwrap();
            plain(&[0x04, 0x01, 0x08], writer.finish().unwrap())
        }
        Coding::Deflate64 => {
            let mut output = Vec::new();
            let chunks: Vec<&[u8]> = data.chunks(0xFFFF).collect();
            for (i, chunk) in chunks.iter().enumerate() {
                output.push(u8::from(i + 1 == chunks.len()));
                let length = chunk.len() as u16;
                output.extend_from_slice(&length.to_le_bytes());
                output.extend_from_slice(&(!length).to_le_bytes());
                output.extend_from_slice(chunk);
            }
            plain(&[0x04, 0x01, 0x09], output)
        }
        Coding::Zstd => plain(&[0x04, 0xF7, 0x11, 0x01], zstd_frame(data)),
        Coding::ZstdFrames => plain(&[0x04, 0xF7, 0x11, 0x01], frames(data, zstd_frame, &[])),
        Coding::Lz4 => plain(&[0x04, 0xF7, 0x11, 0x04], lz4_frame(data)),
        Coding::Lz4Frames => plain(&[0x04, 0xF7, 0x11, 0x04], frames(data, lz4_frame, &[])),
        Coding::Brotli => plain(&[0x04, 0xF7, 0x11, 0x02], brotli_stream(data)),
        Coding::BrotliFrames => plain(
            &[0x04, 0xF7, 0x11, 0x02],
            // "BR", and how much is in the frame in units of 64 KiB.
            frames(data, brotli_stream, b"BR\x01\x00"),
        ),
        Coding::Aes(password) => {
            let mut properties = vec![POWER | 0xC0, 0x7F];
            properties.extend_from_slice(&SALT);
            properties.extend_from_slice(&IV);
            (
                vec![0x06, 0xF1, 0x07, 0x01],
                properties,
                encrypt(password, data),
            )
        }
    }
}

fn lzma_options() -> LzmaOptions {
    let mut options = LzmaOptions::with_preset(4);
    options.dict_size = DICTIONARY;
    options
}

fn lzma2(data: &[u8]) -> Vec<u8> {
    let mut options = Lzma2Options::with_preset(4);
    options.lzma_options = lzma_options();
    let mut writer = Lzma2Writer::new(Vec::new(), options);
    writer.write_all(data).unwrap();
    writer.finish().unwrap()
}

fn bcj(kind: Bcj, data: &[u8]) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let out = Vec::new();
    let (id, mut writer): (&[u8], _) = match kind {
        Bcj::X86 => (&[0x03, 0x03, 0x01, 0x03], BcjWriter::new_x86(out, 0)),
        Bcj::Arm => (&[0x03, 0x03, 0x05, 0x01], BcjWriter::new_arm(out, 0)),
        Bcj::ArmThumb => (&[0x03, 0x03, 0x07, 0x01], BcjWriter::new_arm_thumb(out, 0)),
        Bcj::Arm64 => (&[0x0A], BcjWriter::new_arm64(out, 0)),
        Bcj::PowerPc => (&[0x03, 0x03, 0x02, 0x05], BcjWriter::new_ppc(out, 0)),
        Bcj::Sparc => (&[0x03, 0x03, 0x08, 0x05], BcjWriter::new_sparc(out, 0)),
        Bcj::Ia64 => (&[0x03, 0x03, 0x04, 0x01], BcjWriter::new_ia64(out, 0)),
        Bcj::RiscV => (&[0x0B], BcjWriter::new_riscv(out, 0)),
    };
    writer.write_all(data).unwrap();
    (id.to_vec(), Vec::new(), writer.finish().unwrap())
}

fn zstd_frame(data: &[u8]) -> Vec<u8> {
    zstd::stream::encode_all(data, 3).unwrap()
}

fn lz4_frame(data: &[u8]) -> Vec<u8> {
    let mut writer = lz4_flex::frame::FrameEncoder::new(Vec::new());
    writer.write_all(data).unwrap();
    writer.finish().unwrap()
}

fn brotli_stream(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut writer = brotli::CompressorWriter::new(&mut out, 4096, 5, 22);
        writer.write_all(data).unwrap();
    }
    out
}

/// Two frames, each behind a skippable frame that gives its length.
fn frames(data: &[u8], compress: fn(&[u8]) -> Vec<u8>, extra: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for part in data.chunks(data.len().div_ceil(2).max(1)) {
        let frame = compress(part);
        out.extend_from_slice(&0x184D_2A50_u32.to_le_bytes());
        out.extend_from_slice(&(4 + extra.len() as u32).to_le_bytes());
        out.extend_from_slice(&(frame.len() as u32).to_le_bytes());
        out.extend_from_slice(extra);
        out.extend(frame);
    }
    out
}

/// 7z's encryption, with the salt and vector of this file.
fn encrypt(password: &str, data: &[u8]) -> Vec<u8> {
    let mut hash = Sha256::new();
    for round in 0..1_u64 << POWER {
        hash.update(SALT);
        for unit in password.encode_utf16() {
            hash.update(unit.to_le_bytes());
        }
        hash.update(round.to_le_bytes());
    }
    let mut key = [0; 32];
    key.copy_from_slice(&hash.finalize());

    let mut out = data.to_vec();
    out.resize(data.len().div_ceil(16) * 16, 0);
    let (blocks, _) = Array::slice_as_chunks_mut(&mut out);
    cbc::Encryptor::<Aes256>::new(&Array::from(key), &Array::from(IV)).encrypt_blocks(blocks);
    out
}
