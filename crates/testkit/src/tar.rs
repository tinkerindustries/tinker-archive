//! Writes tar streams byte by byte, so that they can say anything, true or not.

pub const FILE: u8 = b'0';
pub const HARD_LINK: u8 = b'1';
pub const SYMLINK: u8 = b'2';
pub const CHARACTER_DEVICE: u8 = b'3';
pub const DIRECTORY: u8 = b'5';
pub const FIFO: u8 = b'6';

const BLOCK: usize = 512;

/// One member's header and data.
#[derive(Clone)]
pub struct Member {
    pub name: Vec<u8>,
    pub kind: u8,
    pub link: Vec<u8>,
    pub data: Vec<u8>,
    pub mode: u32,
    pub mtime: u64,
    /// The size the header claims, if not that of `data`.
    pub claimed_size: Option<u64>,
}

impl Member {
    pub fn new(kind: u8, name: impl AsRef<[u8]>) -> Self {
        Self {
            name: name.as_ref().to_vec(),
            kind,
            link: Vec::new(),
            data: Vec::new(),
            mode: if kind == DIRECTORY { 0o755 } else { 0o644 },
            mtime: 1_700_000_000,
            claimed_size: None,
        }
    }

    pub fn data(mut self, data: impl AsRef<[u8]>) -> Self {
        self.data = data.as_ref().to_vec();
        self
    }

    pub fn link(mut self, target: impl AsRef<[u8]>) -> Self {
        self.link = target.as_ref().to_vec();
        self
    }

    pub fn mode(mut self, mode: u32) -> Self {
        self.mode = mode;
        self
    }

    pub fn mtime(mut self, seconds: u64) -> Self {
        self.mtime = seconds;
        self
    }

    pub fn claimed_size(mut self, size: u64) -> Self {
        self.claimed_size = Some(size);
        self
    }
}

/// A tar being built.
#[derive(Clone, Default)]
pub struct Tar {
    bytes: Vec<u8>,
}

impl Tar {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn file(self, name: impl AsRef<[u8]>, data: impl AsRef<[u8]>) -> Self {
        self.member(Member::new(FILE, name).data(data))
    }

    pub fn dir(self, name: impl AsRef<[u8]>) -> Self {
        self.member(Member::new(DIRECTORY, name))
    }

    pub fn symlink(self, name: impl AsRef<[u8]>, target: impl AsRef<[u8]>) -> Self {
        self.member(Member::new(SYMLINK, name).link(target))
    }

    pub fn hardlink(self, name: impl AsRef<[u8]>, target: impl AsRef<[u8]>) -> Self {
        self.member(Member::new(HARD_LINK, name).link(target))
    }

    /// Adds a member, with pax records first for names too long for the header.
    pub fn member(mut self, member: Member) -> Self {
        let mut records = Vec::new();
        for (key, value) in [("path", &member.name), ("linkpath", &member.link)] {
            if value.len() > 100 {
                records.extend(pax_record(key, value));
            }
        }
        if !records.is_empty() {
            let mut header = Member::new(b'x', "pax").data(records);
            header.mtime = member.mtime;
            self.push(&header);
        }
        self.push(&member);
        self
    }

    /// Adds bytes as they are.
    pub fn raw(mut self, bytes: &[u8]) -> Self {
        self.bytes.extend_from_slice(bytes);
        self
    }

    fn push(&mut self, member: &Member) {
        let mut header = [0; BLOCK];
        let mut put = |at: usize, width: usize, value: &[u8]| {
            let length = value.len().min(width);
            header[at..at + length].copy_from_slice(&value[..length]);
        };
        put(0, 100, &member.name);
        put(100, 8, format!("{:07o}\0", member.mode).as_bytes());
        put(108, 8, b"0000000\0");
        put(116, 8, b"0000000\0");
        let size = member.claimed_size.unwrap_or(member.data.len() as u64);
        put(124, 12, format!("{size:011o}\0").as_bytes());
        put(136, 12, format!("{:011o}\0", member.mtime).as_bytes());
        put(148, 8, b"        ");
        put(156, 1, &[member.kind]);
        put(157, 100, &member.link);
        put(257, 8, b"ustar\x0000");
        let sum: u32 = header.iter().map(|&b| u32::from(b)).sum();
        header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        self.bytes.extend_from_slice(&header);
        self.bytes.extend_from_slice(&member.data);
        let padded = self.bytes.len().next_multiple_of(BLOCK);
        self.bytes.resize(padded, 0);
    }

    /// The archive, with its end marker.
    pub fn finish(mut self) -> Vec<u8> {
        self.bytes.resize(self.bytes.len() + 2 * BLOCK, 0);
        self.bytes
    }

    /// The archive compressed.
    pub fn gz(self) -> Vec<u8> {
        crate::gzip::compress(&self.finish())
    }
}

/// `length key=value\n`, where the length counts itself.
pub fn pax_record(key: &str, value: &[u8]) -> Vec<u8> {
    let rest = key.len() + value.len() + 3;
    let mut length = rest + 1;
    while length != rest + length.to_string().len() {
        length = rest + length.to_string().len();
    }
    let mut record = format!("{length} {key}=").into_bytes();
    record.extend_from_slice(value);
    record.push(b'\n');
    record
}
