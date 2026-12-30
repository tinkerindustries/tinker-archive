//! Damage, the same for the same seed, for tests that feed parsers bad input.
//!
//! [`crate::rar::Damage`] does the same for RAR samples, whose header checksums
//! it knows how to repair.

/// A source of damage.
pub struct Damage(u64);

impl Damage {
    /// The source for one case.
    pub fn new(seed: u64) -> Self {
        let mut damage = Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        damage.next();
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

    /// A value that header arithmetic tends to get wrong.
    fn extreme(&mut self) -> u64 {
        const VALUES: [u64; 14] = [
            0,
            1,
            0x7f,
            0x80,
            0xff,
            0xffff,
            0x7fff_ffff,
            0x8000_0000,
            0xffff_fffe,
            0xffff_ffff,
            0x1_0000_0000,
            0x7fff_ffff_ffff_ffff,
            0x8000_0000_0000_0000,
            u64::MAX,
        ];
        VALUES[self.below(VALUES.len())]
    }

    /// Damages a few places of `data` from `from` on.
    pub fn apply(&mut self, data: &mut Vec<u8>, from: usize) {
        for _ in 0..=self.below(3) {
            let length = data.len();
            if length <= from {
                return;
            }
            let at = from + self.below(length - from);
            let span = (at + 1 + self.below(64)).min(length);
            match self.below(12) {
                0..=2 => data[at] ^= 1 << self.below(8),
                3 => data[at] = self.extreme() as u8,
                4 => {
                    let value = self.extreme();
                    let width = [2, 4, 8][self.below(3)];
                    let mut bytes = value.to_le_bytes()[..width].to_vec();
                    if self.below(4) == 0 {
                        bytes.reverse();
                    }
                    for (byte, new) in data[at..].iter_mut().zip(bytes) {
                        *byte = new;
                    }
                }
                5 => data.truncate(at),
                6 => {
                    data.drain(at..span);
                }
                7 => {
                    let piece = data[at..span].to_vec();
                    data.splice(at..at, piece);
                }
                8 => data[at..span].fill([0, 0xff, b'7', b'/', b'.'][self.below(5)]),
                9 => {
                    for byte in &mut data[at..span] {
                        *byte = self.next() as u8;
                    }
                }
                // A piece from elsewhere in the file, over this one.
                10 => {
                    let other = from + self.below(length - from);
                    let take = (span - at).min(length - other);
                    data.copy_within(other..other + take, at);
                }
                // A large number written in digits, as tar and pax have them.
                _ => {
                    let digits: &[u8] = [
                        &b"77777777777"[..],
                        b"18446744073709551615",
                        b"9223372036854775807",
                        b"-1",
                        b"99999999",
                    ][self.below(5)];
                    for (byte, &new) in data[at..].iter_mut().zip(digits) {
                        *byte = new;
                    }
                }
            }
        }
    }
}

/// Makes the checksum of every tar header block right again, so that damage in
/// a header gets past the first check.
pub fn fix_tar_checksums(tar: &mut [u8]) {
    for block in tar.as_chunks_mut::<512>().0 {
        if block[257..262] != *b"ustar" {
            continue;
        }
        block[148..156].fill(b' ');
        let sum: u32 = block.iter().map(|&b| u32::from(b)).sum();
        block[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    }
}
