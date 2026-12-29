//! Damaging RAR samples. Nothing here creates an archive, and nothing may:
//! see the licence of UnRAR in `crates/unrar`. The samples come from elsewhere
//! and are only cut, bent and lengthened here.

const RAR4: &[u8] = b"Rar!\x1a\x07\x00";
const RAR5: &[u8] = b"Rar!\x1a\x07\x01\x00";

fn crc32(data: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(data);
    crc.sum()
}

/// `archive` behind the start of a program, as a self-extracting file has it.
pub fn self_extracting(archive: &[u8], stub: usize) -> Vec<u8> {
    let mut file = b"MZ".to_vec();
    file.resize(stub.max(2), 0x90);
    file.extend_from_slice(archive);
    file
}

/// A RAR 5 variable length integer and the bytes it takes.
fn vint(data: &[u8]) -> Option<(u64, usize)> {
    let mut value = 0;
    for (at, &byte) in data.iter().take(10).enumerate() {
        value |= u64::from(byte & 0x7f).checked_shl(7 * at as u32)?;
        if byte & 0x80 == 0 {
            return Some((value, at + 1));
        }
    }
    None
}

fn put_vint(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

/// Where one RAR 5 header is.
struct Block {
    /// Of the checksum.
    start: usize,
    /// Of what follows the size field.
    body: usize,
    end: usize,
    /// Past the data that follows the header.
    next: usize,
}

fn rar5_block(data: &[u8], start: usize) -> Option<Block> {
    let (size, size_length) = vint(data.get(start.checked_add(4)?..)?)?;
    let body = start + 4 + size_length;
    let end = body.checked_add(usize::try_from(size).ok()?)?;
    let mut fields = data.get(body..end)?;
    let mut field = || {
        let (value, length) = vint(fields)?;
        fields = &fields[length..];
        Some(value)
    };
    let _type = field()?;
    let flags = field()?;
    if flags & 1 != 0 {
        field()?;
    }
    let data_size = if flags & 2 != 0 { field()? } else { 0 };
    let next = end.checked_add(usize::try_from(data_size).ok()?)?;
    Some(Block {
        start,
        body,
        end,
        next,
    })
}

/// Sets every header checksum to what its header now holds, as far as the
/// headers can be followed, so that damage reaches what reads the fields.
pub fn fix_checksums(data: &mut [u8]) {
    if data.starts_with(RAR5) {
        let mut at = RAR5.len();
        while let Some(block) = rar5_block(data, at) {
            let sum = crc32(&data[block.start + 4..block.end]);
            data[block.start..block.start + 4].copy_from_slice(&sum.to_le_bytes());
            if block.next <= at {
                return;
            }
            at = block.next;
        }
    } else if data.starts_with(RAR4) {
        let mut at = RAR4.len();
        while let Some(header) = data.get(at..at + 7) {
            let flags = u16::from_le_bytes([header[3], header[4]]);
            let size = usize::from(u16::from_le_bytes([header[5], header[6]]));
            if size < 7 || at + size > data.len() {
                return;
            }
            let sum = crc32(&data[at + 2..at + size]) as u16;
            data[at..at + 2].copy_from_slice(&sum.to_le_bytes());
            let mut next = at + size;
            if flags & 0x8000 != 0
                && let Some(length) = data.get(at + 7..at + 11)
            {
                next = next.saturating_add(u32::from_le_bytes([
                    length[0], length[1], length[2], length[3],
                ]) as usize);
            }
            at = next;
        }
    }
}

/// A RAR 5 archive whose compressed files claim to need `128 KiB << power` of
/// dictionary, in the RAR 7 format, which goes up to 1 TiB (`power` 23).
/// `None` if the archive has no compressed file to say it of.
pub fn claim_dictionary(data: &[u8], power: u32) -> Option<Vec<u8>> {
    if !data.starts_with(RAR5) {
        return None;
    }
    let mut out = RAR5.to_vec();
    let mut at = RAR5.len();
    let mut changed = false;
    while let Some(block) = rar5_block(data, at) {
        let body = &data[block.body..block.end];
        let mut body_out = body.to_vec();
        if let Some((from, to, info)) = compression_info(body) {
            let method = info >> 7 & 7;
            if method != 0 {
                let claimed = 1 | (info & 0x40) | (method << 7) | u64::from(power) << 10;
                let mut bytes = Vec::new();
                put_vint(&mut bytes, claimed);
                body_out.splice(from..to, bytes);
                changed = true;
            }
        }
        let mut sized = Vec::new();
        put_vint(&mut sized, body_out.len() as u64);
        sized.extend_from_slice(&body_out);
        out.extend_from_slice(&crc32(&sized).to_le_bytes());
        out.extend_from_slice(&sized);
        out.extend_from_slice(data.get(block.end..block.next.min(data.len()))?);
        if block.next <= at {
            break;
        }
        at = block.next;
    }
    changed.then_some(out)
}

/// Where the compression field of a file header is, and its value.
fn compression_info(body: &[u8]) -> Option<(usize, usize, u64)> {
    let mut at = 0;
    let field = |at: &mut usize| {
        let (value, length) = vint(body.get(*at..)?)?;
        *at += length;
        Some(value)
    };
    let kind = field(&mut at)?;
    let flags = field(&mut at)?;
    if kind != 2 {
        return None;
    }
    if flags & 1 != 0 {
        field(&mut at)?;
    }
    if flags & 2 != 0 {
        field(&mut at)?;
    }
    let file_flags = field(&mut at)?;
    let _unpacked = field(&mut at)?;
    let _attributes = field(&mut at)?;
    if file_flags & 2 != 0 {
        at += 4;
    }
    if file_flags & 4 != 0 {
        at += 4;
    }
    let from = at;
    let info = field(&mut at)?;
    Some((from, at, info))
}

/// A small deterministic source of randomness, so that a failing case can be
/// had again from its number.
pub struct Damage(u64);

impl Damage {
    /// The source for one case.
    pub fn new(seed: u64) -> Self {
        let mut damage = Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        damage.below(2);
        damage
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A number below `limit`, or 0.
    pub fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit.max(1) as u64) as usize
    }

    /// `sample` with a few things wrong with it: bits flipped, a length made
    /// extreme, a piece removed or repeated, the end cut off. Half the time the
    /// header checksums are then made to match again.
    pub fn apply(&mut self, sample: &[u8]) -> Vec<u8> {
        let mut data = sample.to_vec();
        for _ in 0..=self.below(3) {
            // The signature is left alone, or nothing is learned.
            let from = 8 + self.below(data.len().saturating_sub(8));
            if from >= data.len() {
                break;
            }
            match self.below(8) {
                0..=2 => data[from] ^= 1 << self.below(8),
                3 => data[from] = [0, 1, 0x7f, 0x80, 0xff][self.below(5)],
                4 => {
                    let value =
                        [0u32, 0xffff_ffff, 0x7fff_ffff, 0x8000_0000, 0x4000_0000][self.below(5)];
                    for (byte, new) in data[from..].iter_mut().zip(value.to_le_bytes()) {
                        *byte = new;
                    }
                }
                5 => data.truncate(from),
                6 => {
                    let to = (from + 1 + self.below(64)).min(data.len());
                    data.drain(from..to);
                }
                _ => {
                    let to = (from + 1 + self.below(64)).min(data.len());
                    let piece = data[from..to].to_vec();
                    data.splice(from..from, piece);
                }
            }
        }
        if self.below(2) == 0 {
            fix_checksums(&mut data);
        }
        data
    }
}
