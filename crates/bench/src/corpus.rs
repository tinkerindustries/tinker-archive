//! The corpus: datasets made from a fixed seed, and the archives of them.
//!
//! The same seed gives the same files, byte for byte, on every machine, and
//! the tar, gzip and ZIP files too, which the testkit writes. The 7z files are
//! written by the machine's own 7-Zip, so they differ between versions of it.
//!
//! Nothing here makes a RAR archive, and nothing in this project may. RAR is
//! measured on the samples in the repository only.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use tinker_archive_testkit::sevenz::{Coding, SevenZ};
use tinker_archive_testkit::tar::Tar;
use tinker_archive_testkit::{gzip, zip};

/// Changing anything that changes the corpus raises this, so that an old one is
/// made again.
const VERSION: u32 = 1;

const MIB: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Quick,
    Full,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Quick => "quick",
            Self::Full => "full",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Tar,
    TarGz,
    ZipDeflate,
    ZipStored,
    /// LZMA2 in one solid block, with a 16 MiB dictionary.
    SevenZSolid,
    /// LZMA2 in many blocks.
    SevenZBlocks,
    /// One solid block with a 256 MiB dictionary.
    SevenZBigDictionary,
    SevenZPpmd,
    Rar,
}

impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Self::Tar => "tar",
            Self::TarGz => "tar.gz",
            Self::ZipDeflate => "zip-deflate",
            Self::ZipStored => "zip-stored",
            Self::SevenZSolid => "7z-lzma2",
            Self::SevenZBlocks => "7z-lzma2-blocks",
            Self::SevenZBigDictionary => "7z-lzma2-256m",
            Self::SevenZPpmd => "7z-ppmd",
            Self::Rar => "rar",
        }
    }

    fn file_name(self) -> String {
        let extension = match self {
            Self::Tar => "tar",
            Self::TarGz => "tar.gz",
            Self::ZipDeflate | Self::ZipStored => "zip",
            Self::Rar => "rar",
            _ => "7z",
        };
        format!("{}.{extension}", self.name().replace('.', "-"))
    }
}

/// A file as it should come out.
#[derive(Clone, Debug)]
pub struct Expected {
    pub path: String,
    pub size: u64,
    pub sha256: [u8; 32],
}

/// One archive to time.
pub struct Archive {
    pub dataset: String,
    pub format: Format,
    pub path: PathBuf,
    /// Bytes of the archive, all volumes.
    pub packed: u64,
    pub expected: Vec<Expected>,
    /// What wrote it.
    pub written_by: String,
    /// Entries that every tool is told to leave out: symbolic links, which
    /// not every system lets a program make and not every tool writes as one.
    pub left_out: Vec<String>,
}

impl Archive {
    pub fn unpacked(&self) -> u64 {
        self.expected.iter().map(|file| file.size).sum()
    }
}

pub const DATASETS: [(&str, &str); 7] = [
    ("small", "many small text files"),
    ("large", "one large compressible file"),
    ("random", "one large incompressible file"),
    ("mixed", "a tree of text, records and random bytes"),
    ("parts", "40 text files of one size"),
    ("ppmd", "8 text files, for PPMd"),
    ("medium", "text files of a few to tens of MB"),
];

/// The archives made of a dataset. Quick mode has a few, so that it is quick.
fn formats(dataset: &str, mode: Mode) -> &'static [Format] {
    use Format::*;
    if mode == Mode::Quick {
        return match dataset {
            "small" => &[TarGz, ZipDeflate, SevenZSolid],
            "large" => &[TarGz, ZipDeflate, SevenZSolid],
            "random" => &[ZipStored],
            "mixed" => &[Tar, ZipDeflate, SevenZBlocks],
            "parts" => &[SevenZBlocks],
            "medium" => &[ZipDeflate],
            _ => &[],
        };
    }
    match dataset {
        "small" => &[Tar, TarGz, ZipDeflate, ZipStored, SevenZSolid, SevenZBlocks],
        "large" => &[Tar, TarGz, ZipDeflate, SevenZSolid],
        "random" => &[Tar, TarGz, ZipStored, SevenZSolid],
        "mixed" => &[Tar, TarGz, ZipDeflate, ZipStored, SevenZSolid, SevenZBlocks],
        "parts" => &[SevenZSolid, SevenZBlocks, SevenZBigDictionary],
        "ppmd" => &[SevenZPpmd],
        "medium" => &[ZipDeflate],
        _ => &[],
    }
}

/// A small, fast generator. It only has to give the same bytes everywhere.
struct Random(u64);

impl Random {
    fn new(seed: u64, stream: &str) -> Self {
        let mut hash = Sha256::new();
        hash.update(seed.to_le_bytes());
        hash.update(stream.as_bytes());
        let mut first = [0; 8];
        first.copy_from_slice(&hash.finalize()[..8]);
        Self(u64::from_le_bytes(first) | 1)
    }

    fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, limit: u64) -> u64 {
        ((u128::from(self.next()) * u128::from(limit)) >> 64) as u64
    }

    fn between(&mut self, low: usize, high: usize) -> usize {
        low + self.below((high - low + 1) as u64) as usize
    }

    fn bytes(&mut self, length: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(length + 8);
        while out.len() < length {
            out.extend_from_slice(&self.next().to_le_bytes());
        }
        out.truncate(length);
        out
    }
}

/// Words picked with a skew, in sentences, with a passage from before now and
/// then. Deflate makes it about a third, LZMA about a quarter.
fn text(random: &mut Random, length: usize) -> Vec<u8> {
    let words: Vec<Vec<u8>> = (0..8192)
        .map(|_| {
            let length = random.between(2, 10);
            (0..length)
                .map(|_| b"etaoinshrdlucmfwypvbgkjqxz"[random.below(26) as usize])
                .collect()
        })
        .collect();
    let mut out = Vec::with_capacity(length + 8192);
    while out.len() < length {
        if out.len() > 64 * 1024 && random.below(400) == 0 {
            let taken = random.between(200, 4000);
            let back = random.between(taken, out.len().min(8 * MIB));
            let from = out.len() - back;
            out.extend_from_within(from..from + taken);
            continue;
        }
        for i in 0..random.between(4, 18) {
            if i > 0 {
                out.push(b' ');
            }
            // The cube of a fraction favours the first words strongly.
            let fraction = random.below(1 << 20) as f64 / f64::from(1 << 20);
            let index = (fraction * fraction * fraction * words.len() as f64) as usize;
            out.extend_from_slice(&words[index.min(words.len() - 1)]);
        }
        out.extend_from_slice(if random.below(6) == 0 { b".\n" } else { b". " });
    }
    out.truncate(length);
    out
}

/// Records of 32 bytes: a counter, a few small fields, zeros and some noise.
fn records(random: &mut Random, length: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(length + 32);
    let mut counter = random.next() as u32;
    while out.len() < length {
        counter = counter.wrapping_add(random.below(4) as u32);
        out.extend_from_slice(&counter.to_le_bytes());
        out.extend_from_slice(&(random.below(1000) as u32).to_le_bytes());
        out.extend_from_slice(&random.next().to_le_bytes());
        out.extend_from_slice(&[0; 12]);
        out.extend_from_slice(&(random.below(16) as u32).to_le_bytes());
    }
    out.truncate(length);
    out
}

type Files = Vec<(String, Vec<u8>)>;

/// Cuts `pool` into files of about these sizes, so that making many of them
/// costs one vocabulary and no more.
fn cut(pool: &[u8], sizes: &[usize], name: impl Fn(usize) -> String) -> Files {
    let mut at = 0;
    sizes
        .iter()
        .enumerate()
        .map(|(i, &size)| {
            if at + size > pool.len() {
                at = 0;
            }
            let data = pool[at..at + size].to_vec();
            at += size;
            (name(i), data)
        })
        .collect()
}

fn dataset(name: &str, mode: Mode, seed: u64) -> Files {
    let quick = mode == Mode::Quick;
    let pick = |a: usize, b: usize| if quick { a } else { b };
    let mut random = Random::new(seed, name);
    match name {
        "small" => {
            let sizes: Vec<usize> = (0..pick(500, 5000))
                .map(|_| {
                    // Mostly small, a few up to 24 KiB.
                    let top = 1 << random.between(9, 14);
                    random.between(200, top + top / 2)
                })
                .collect();
            let pool = text(&mut random, sizes.iter().sum::<usize>());
            cut(&pool, &sizes, |i| {
                format!("small/d{:02}/f{i:05}.txt", i % 100)
            })
        }
        "large" => vec![(
            "large/big.txt".into(),
            text(&mut random, pick(48, 400) * MIB),
        )],
        "random" => vec![("random/noise.bin".into(), random.bytes(pick(32, 256) * MIB))],
        "mixed" => {
            let count = pick(200, 2000);
            let sizes: Vec<usize> = (0..count)
                .map(|_| {
                    let top = 1 << random.between(10, 15);
                    random.between(500, top)
                })
                .collect();
            let pool = text(&mut random, sizes.iter().sum::<usize>());
            let mut files = cut(&pool, &sizes, |i| {
                format!("mixed/src/m{:02}/n{:02}/s{i:05}.txt", i % 17, i % 5)
            });
            for i in 0..pick(12, 80) {
                let size = random.between(64 * 1024, 768 * 1024);
                files.push((
                    format!("mixed/data/r{i:03}.dat"),
                    records(&mut random, size),
                ));
            }
            for i in 0..pick(2, 4) {
                files.push((
                    format!("mixed/big/log{i}.txt"),
                    text(&mut random, pick(6, 32) * MIB),
                ));
            }
            for i in 0..pick(2, 4) {
                files.push((
                    format!("mixed/media/clip{i}.bin"),
                    random.bytes(pick(3, 20) * MIB),
                ));
            }
            files
        }
        "parts" => {
            let pool = text(&mut random, pick(40, 400) * MIB);
            let size = pool.len() / 40;
            cut(&pool, &[size; 40], |i| format!("parts/part{i:02}.txt"))
        }
        "ppmd" => {
            let pool = text(&mut random, pick(4, 32) * MIB);
            let size = pool.len() / 8;
            cut(&pool, &[size; 8], |i| format!("ppmd/part{i}.txt"))
        }
        // Too large to be decoded in a worker's own buffers, and many enough to
        // be decoded side by side.
        "medium" => {
            let sizes: &[usize] = if quick {
                &[8, 2, 16, 4, 12]
            } else {
                &[
                    8, 24, 2, 48, 12, 5, 32, 10, 16, 3, 40, 8, 20, 4, 12, 24, 6, 16,
                ]
            };
            let sizes: Vec<usize> = sizes.iter().map(|size| size * MIB).collect();
            let pool = text(&mut random, sizes.iter().sum());
            cut(&pool, &sizes, |i| format!("medium/f{i:02}.txt"))
        }
        _ => Vec::new(),
    }
}

fn manifest(files: &Files) -> Vec<Expected> {
    files
        .iter()
        .map(|(path, data)| Expected {
            path: path.clone(),
            size: data.len() as u64,
            sha256: Sha256::digest(data).into(),
        })
        .collect()
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<[u8; 32]> {
    let mut out = [0; 32];
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

fn read_manifest(path: &Path) -> Option<Vec<Expected>> {
    fs::read_to_string(path)
        .ok()?
        .lines()
        .map(|line| {
            let mut fields = line.splitn(3, ' ');
            Some(Expected {
                sha256: unhex(fields.next()?)?,
                size: fields.next()?.parse().ok()?,
                path: fields.next()?.to_owned(),
            })
        })
        .collect()
}

fn write_manifest(path: &Path, files: &[Expected]) -> io::Result<()> {
    let lines: String = files
        .iter()
        .map(|f| format!("{} {} {}\n", hex(&f.sha256), f.size, f.path))
        .collect();
    fs::write(path, lines)
}

fn coding_of(format: Format) -> Option<Coding> {
    match format {
        Format::SevenZSolid | Format::SevenZBlocks => Some(Coding::Lzma2Parts(8)),
        Format::SevenZPpmd => Some(Coding::Ppmd),
        _ => None,
    }
}

/// The options 7-Zip is given. They are spelled out, not left to its defaults,
/// which differ between versions.
fn seven_zip_options(format: Format, mode: Mode) -> Vec<String> {
    let block = if mode == Mode::Quick { "4m" } else { "40m" };
    let mut options: Vec<String> = ["-t7z", "-mx=5", "-bso0", "-bsp0"].map(String::from).into();
    let more: &[&str] = match format {
        Format::SevenZSolid => &["-m0=lzma2", "-md=16m", "-ms=on", "-mmt=8"],
        Format::SevenZBlocks => &["-m0=lzma2", "-md=16m", "-mmt=8"],
        Format::SevenZBigDictionary => &["-m0=lzma2", "-md=256m", "-ms=on", "-mmt=8"],
        Format::SevenZPpmd => &["-m0=ppmd:mem=192m", "-ms=on"],
        _ => &[],
    };
    options.extend(more.iter().map(|&s| s.to_owned()));
    if format == Format::SevenZBlocks {
        options.push(format!("-ms={block}"));
    }
    options
}

struct Builder<'a> {
    name: &'a str,
    mode: Mode,
    seed: u64,
    /// Where this dataset's archives go.
    folder: PathBuf,
    files: Option<Files>,
}

impl Builder<'_> {
    fn files(&mut self) -> &Files {
        let (name, mode, seed) = (self.name, self.mode, self.seed);
        self.files.get_or_insert_with(|| dataset(name, mode, seed))
    }

    /// The dataset as files on disk, for 7-Zip to read.
    fn tree(&mut self) -> io::Result<PathBuf> {
        let tree = self.folder.join("tree");
        let done = self.folder.join("tree.done");
        if done.exists() {
            return Ok(tree);
        }
        if tree.exists() {
            fs::remove_dir_all(&tree)?;
        }
        // A fixed time, so that what is stored does not change from run to run.
        let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        for (path, data) in self.files() {
            let target = tree.join(path);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut file = File::create(&target)?;
            file.write_all(data)?;
            file.set_modified(time)?;
        }
        File::create(done)?;
        Ok(tree)
    }

    fn build(
        &mut self,
        format: Format,
        out: &Path,
        seven_zip: Option<&Path>,
    ) -> io::Result<Option<String>> {
        let bytes = match format {
            Format::Tar | Format::TarGz => {
                let mut tar = Tar::new();
                for (path, data) in self.files() {
                    tar = tar.file(path, data);
                }
                let tar = tar.finish();
                match format {
                    Format::Tar => tar,
                    _ => gzip::compress(&tar),
                }
            }
            Format::ZipDeflate | Format::ZipStored => {
                let method = match format {
                    Format::ZipDeflate => zip::DEFLATE,
                    _ => zip::STORED,
                };
                let mut archive = zip::Zip::new();
                for (path, data) in self.files() {
                    archive = archive.member(zip::Member::new(path).data(data).method(method));
                }
                archive.finish()
            }
            _ => match seven_zip {
                Some(program) => {
                    let tree = self.tree()?;
                    let status = Command::new(program)
                        .arg("a")
                        .args(seven_zip_options(format, self.mode))
                        .arg(out)
                        .arg(".")
                        .current_dir(&tree)
                        .status()?;
                    if !status.success() {
                        return Err(io::Error::other(format!("7-Zip failed: {status}")));
                    }
                    return Ok(Some("7-Zip".into()));
                }
                None => {
                    let Some(coding) = coding_of(format) else {
                        return Ok(None);
                    };
                    let files = self.files();
                    let mut archive = SevenZ::new();
                    if format == Format::SevenZBlocks {
                        for block in files.chunks(files.len().div_ceil(10).max(1)) {
                            archive = archive.solid(&[coding], block);
                        }
                    } else {
                        archive = archive.solid(&[coding], files);
                    }
                    fs::write(out, archive.build())?;
                    return Ok(Some("the testkit (1 MiB dictionary)".into()));
                }
            },
        };
        fs::write(out, bytes)?;
        Ok(Some("the testkit".into()))
    }
}

/// What the stamp beside an archive says wrote it, if the archive can be kept.
/// `version` is that of the 7-Zip which would write it now, and is empty if
/// that is not known or 7-Zip does not write this kind of archive.
fn writer_in(stamp: &str, header: &str, version: &str) -> Option<String> {
    let rest = stamp.strip_prefix(header)?.trim_end();
    let (made_with, writer) = rest.rsplit_once('\n').unwrap_or(("", rest));
    (version.is_empty() || made_with == version).then(|| writer.to_owned())
}

fn stamp_of(header: &str, version: &str, writer: &str) -> String {
    if version.is_empty() {
        format!("{header}{writer}\n")
    } else {
        format!("{header}{version}\n{writer}\n")
    }
}

/// Makes what is missing of the corpus under `root`, and says what is there.
pub fn prepare(
    root: &Path,
    mode: Mode,
    seed: u64,
    seven_zip: Option<&Path>,
    seven_zip_version: &str,
    wanted: &dyn Fn(&str, Format) -> bool,
) -> io::Result<Vec<Archive>> {
    let mut archives = Vec::new();
    for (name, _) in DATASETS {
        let folder = root.join(mode.name()).join(name);
        let mut builder = Builder {
            name,
            mode,
            seed,
            folder: folder.clone(),
            files: None,
        };
        for &format in formats(name, mode) {
            if !wanted(name, format) {
                continue;
            }
            fs::create_dir_all(&folder)?;
            let path = folder.join(format.file_name());
            let stamp = path.with_extension("done");
            let manifest_path = folder.join("manifest.txt");
            let is_sevenz = format.file_name().ends_with(".7z");
            let header = format!("version {VERSION} seed {seed}\n");
            let version = if is_sevenz { seven_zip_version } else { "" };
            let kept = fs::read_to_string(&stamp)
                .ok()
                .and_then(|s| writer_in(&s, &header, version));
            let written_by = match kept {
                Some(writer) if path.exists() && manifest_path.exists() => writer,
                _ => {
                    eprintln!("making {}/{}", name, format.name());
                    let _ = fs::remove_file(&stamp);
                    let _ = fs::remove_file(&path);
                    let Some(writer) = builder.build(format, &path, seven_zip)? else {
                        eprintln!("  skipped: it takes 7-Zip");
                        continue;
                    };
                    write_manifest(&manifest_path, &manifest(builder.files()))?;
                    fs::write(&stamp, stamp_of(&header, version, &writer))?;
                    writer
                }
            };
            let expected = read_manifest(&manifest_path)
                .ok_or_else(|| io::Error::other("a manifest cannot be read"))?;
            archives.push(Archive {
                dataset: name.to_owned(),
                format,
                packed: fs::metadata(&path)?.len(),
                path,
                expected,
                written_by,
                left_out: Vec::new(),
            });
        }
        // The tree is only for making archives, and doubles what is kept.
        let tree = folder.join("tree");
        if tree.exists() {
            fs::remove_file(folder.join("tree.done"))?;
            fs::remove_dir_all(tree)?;
        }
    }
    Ok(archives)
}

/// The RAR samples worth timing: the largest in the repository, and one solid
/// PPMd archive. All were made by other projects with RAR.
const RAR_SAMPLES: [(&str, &str, &[&str], Mode); 4] = [
    (
        "rar-multi-lzss",
        "libarchive/test_read_format_rar_multi_lzss_blocks.rar",
        &[],
        Mode::Quick,
    ),
    (
        "rar-ppmd-solid",
        "sharpcompress/Rar4.mixed.ppm_solid.rar",
        &[],
        Mode::Full,
    ),
    (
        "rar-multivolume",
        "libarchive/test_read_format_rar_multivolume.part0001.rar",
        &[
            "libarchive/test_read_format_rar_multivolume.part0002.rar",
            "libarchive/test_read_format_rar_multivolume.part0003.rar",
            "libarchive/test_read_format_rar_multivolume.part0004.rar",
        ],
        Mode::Full,
    ),
    (
        "rar-filtered",
        "sharpcompress/Rar5.filtered_entry.rar",
        &[],
        Mode::Full,
    ),
];

/// What the record the engine's tests keep says about one sample.
fn about<'a>(record: &'a str, sample: &'a str) -> impl Iterator<Item = &'a str> {
    record
        .lines()
        .skip_while(move |line| line.strip_prefix("== ") != Some(sample))
        .skip(1)
        .take_while(|line| !line.starts_with("== "))
}

/// The symbolic links of one sample.
fn links(record: &str, sample: &str) -> Vec<String> {
    about(record, sample)
        .filter_map(|line| line.strip_prefix("symlink \"")?.split_once('"'))
        .map(|(path, _)| path.to_owned())
        .collect()
}

/// The `data` lines of one sample: its files and their contents.
fn recorded(record: &str, sample: &str) -> Vec<Expected> {
    about(record, sample)
        .filter_map(|line| {
            let line = line.strip_prefix("data \"")?;
            let (path, rest) = line.split_once("\" ")?;
            let (size, sha) = rest.split_once(' ')?;
            Some(Expected {
                path: path.to_owned(),
                size: size.parse().ok()?,
                sha256: unhex(sha)?,
            })
        })
        .collect()
}

/// The RAR samples, copied to `root` so that nothing is read from the
/// repository while it is timed.
pub fn rar_samples(
    root: &Path,
    mode: Mode,
    wanted: &dyn Fn(&str, Format) -> bool,
) -> io::Result<Vec<Archive>> {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/data/rar");
    let Ok(record) = fs::read_to_string(data.join("expected.txt")) else {
        eprintln!("the RAR samples of the repository are not here; leaving RAR out");
        return Ok(Vec::new());
    };
    let mut archives = Vec::new();
    for (name, first, others, from) in RAR_SAMPLES {
        if (from == Mode::Full && mode == Mode::Quick) || !wanted(name, Format::Rar) {
            continue;
        }
        let folder = root.join("rar").join(name);
        fs::create_dir_all(&folder)?;
        let mut packed = 0;
        let mut path = None;
        for sample in [first].iter().chain(others) {
            let file_name = sample.rsplit('/').next().unwrap_or(sample);
            let to = folder.join(file_name);
            let mut contents = Vec::new();
            File::open(data.join(sample))?.read_to_end(&mut contents)?;
            fs::write(&to, &contents)?;
            packed += contents.len() as u64;
            path.get_or_insert(to);
        }
        let expected = recorded(&record, first);
        if expected.is_empty() {
            return Err(io::Error::other(format!("nothing is recorded for {first}")));
        }
        let left_out = links(&record, first);
        let mut written_by = String::from("RAR (a sample of another project)");
        if !left_out.is_empty() {
            written_by.push_str("; its symbolic link is left out");
        }
        archives.push(Archive {
            dataset: name.to_owned(),
            format: Format::Rar,
            path: path.unwrap_or_default(),
            packed,
            expected,
            written_by,
            left_out,
        });
    }
    Ok(archives)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seed_gives_the_same_files_again_and_another_gives_others() {
        let digests = |seed| -> Vec<[u8; 32]> {
            manifest(&dataset("small", Mode::Quick, seed))
                .into_iter()
                .map(|file| file.sha256)
                .collect()
        };
        assert_eq!(digests(1), digests(1));
        assert_ne!(digests(1), digests(2));
    }

    #[test]
    fn a_stamp_names_the_writer_and_dates_with_the_version() {
        let header = "version 1 seed 1\n";
        let stamp = stamp_of(header, "7-Zip 24.09", "7-Zip");
        // Kept by the same 7-Zip, and by a run that finds none.
        for version in ["7-Zip 24.09", ""] {
            assert_eq!(writer_in(&stamp, header, version).as_deref(), Some("7-Zip"));
        }
        assert_eq!(writer_in(&stamp, header, "7-Zip 25.00"), None);
        assert_eq!(writer_in(&stamp, "version 1 seed 2\n", ""), None);
        let own = stamp_of(header, "", "the testkit");
        assert_eq!(writer_in(&own, header, "").as_deref(), Some("the testkit"));
        assert_eq!(writer_in(&own, header, "7-Zip 24.09"), None);
    }

    #[test]
    fn every_dataset_of_each_mode_has_files_and_archives() {
        for (name, _) in DATASETS {
            assert!(!formats(name, Mode::Full).is_empty(), "{name}");
        }
    }

    #[test]
    fn the_rar_samples_are_there_and_recorded() {
        let folder = tempfile::tempdir().unwrap();
        let wanted = |_: &str, _: Format| true;
        let found = rar_samples(folder.path(), Mode::Full, &wanted).unwrap();
        assert_eq!(found.len(), RAR_SAMPLES.len());
        assert!(found.iter().all(|a| a.unpacked() > 1_000_000));
        let multivolume = found.iter().find(|a| a.dataset == "rar-multivolume");
        assert_eq!(multivolume.unwrap().left_out, ["testlink"]);
    }
}
