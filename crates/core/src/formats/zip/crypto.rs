//! The two kinds of ZIP encryption: the old PKWARE cipher ("ZipCrypto") and
//! WinZip's AES. PKWARE's own strong encryption is not supported.

use aes::{Aes128, Aes192, Aes256};
use ctr::Ctr128LE;
use ctr::cipher::{KeyIvInit, StreamCipher};
use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;
use zeroize::Zeroizing;

/// Bytes ZipCrypto puts before the data.
pub(super) const ZIPCRYPTO_HEADER: usize = 12;
/// Bytes of the authentication code after AES data.
pub(super) const AES_MAC: usize = 10;
/// Bytes of the password check value.
pub(super) const AES_VERIFIER: usize = 2;

/// The salt is half as long as the key.
pub(super) fn aes_salt_length(strength: u8) -> usize {
    4 + 4 * usize::from(strength)
}

/// Bytes of an AES entry that are not the encrypted data.
pub(super) fn aes_overhead(strength: u8) -> u64 {
    (aes_salt_length(strength) + AES_VERIFIER + AES_MAC) as u64
}

const fn crc_table() -> [u32; 256] {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let mut value = i as u32;
        let mut bit = 0;
        while bit < 8 {
            value = if value & 1 == 1 {
                (value >> 1) ^ 0xedb8_8320
            } else {
                value >> 1
            };
            bit += 1;
        }
        table[i] = value;
        i += 1;
    }
    table
}

static CRC_TABLE: [u32; 256] = crc_table();

fn crc_step(crc: u32, byte: u8) -> u32 {
    CRC_TABLE[usize::from((crc as u8) ^ byte)] ^ (crc >> 8)
}

/// The state of the PKWARE stream cipher.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct ZipCrypto {
    keys: [u32; 3],
}

impl Drop for ZipCrypto {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.keys);
    }
}

impl ZipCrypto {
    pub(super) fn new(password: &[u8]) -> Self {
        let mut cipher = Self {
            keys: [0x1234_5678, 0x2345_6789, 0x3456_7890],
        };
        for &byte in password {
            cipher.update(byte);
        }
        cipher
    }

    fn update(&mut self, plain: u8) {
        let [a, b, c] = &mut self.keys;
        *a = crc_step(*a, plain);
        *b = b
            .wrapping_add(*a & 0xff)
            .wrapping_mul(0x0808_8405)
            .wrapping_add(1);
        *c = crc_step(*c, (*b >> 24) as u8);
    }

    fn key_byte(&self) -> u8 {
        let t = (self.keys[2] | 2) & 0xffff;
        ((t.wrapping_mul(t ^ 1)) >> 8) as u8
    }

    pub(super) fn decrypt(&mut self, data: &mut [u8]) {
        for byte in data {
            *byte ^= self.key_byte();
            self.update(*byte);
        }
    }

    #[cfg(test)]
    fn encrypt(&mut self, data: &mut [u8]) {
        for byte in data {
            let plain = *byte;
            *byte ^= self.key_byte();
            self.update(plain);
        }
    }

    /// Runs the 12 header bytes through the cipher for `password`, and returns
    /// it ready for the data if the last byte is `check`. One wrong password in
    /// 256 passes, so this alone proves nothing.
    pub(super) fn open(
        password: &[u8],
        header: &[u8; ZIPCRYPTO_HEADER],
        check: u8,
    ) -> Option<Self> {
        let mut cipher = Self::new(password);
        let mut header = *header;
        cipher.decrypt(&mut header);
        (header[ZIPCRYPTO_HEADER - 1] == check).then_some(cipher)
    }
}

enum AesCtr {
    Aes128(Box<Ctr128LE<Aes128>>),
    Aes192(Box<Ctr128LE<Aes192>>),
    Aes256(Box<Ctr128LE<Aes256>>),
}

/// WinZip AES: counter mode with a little-endian counter starting at 1, and an
/// HMAC-SHA1 of the encrypted data.
pub(super) struct AesReader {
    cipher: AesCtr,
    mac: Hmac<Sha1>,
}

impl AesReader {
    /// Derives the keys for `password`, and returns them if its check value
    /// matches. One wrong password in 65536 passes; the authentication code
    /// catches it.
    pub(super) fn open(
        password: &[u8],
        salt: &[u8],
        verifier: &[u8; AES_VERIFIER],
        strength: u8,
    ) -> Option<Self> {
        let key_length = aes_salt_length(strength) * 2;
        let mut keys = Zeroizing::new(vec![0; 2 * key_length + AES_VERIFIER]);
        pbkdf2::pbkdf2_hmac::<Sha1>(password, salt, 1000, &mut keys);
        let (encryption, rest) = keys.split_at(key_length);
        let (authentication, check) = rest.split_at(key_length);
        if check != verifier {
            return None;
        }
        let counter = 1u128.to_le_bytes();
        let cipher = match strength {
            1 => AesCtr::Aes128(Box::new(
                Ctr128LE::new_from_slices(encryption, &counter).ok()?,
            )),
            2 => AesCtr::Aes192(Box::new(
                Ctr128LE::new_from_slices(encryption, &counter).ok()?,
            )),
            _ => AesCtr::Aes256(Box::new(
                Ctr128LE::new_from_slices(encryption, &counter).ok()?,
            )),
        };
        let mac = <Hmac<Sha1> as KeyInit>::new_from_slice(authentication).ok()?;
        Some(Self { cipher, mac })
    }

    /// Takes `data` into the authentication code and decrypts it in place.
    pub(super) fn decrypt(&mut self, data: &mut [u8]) {
        self.mac.update(data);
        match &mut self.cipher {
            AesCtr::Aes128(c) => c.apply_keystream(data),
            AesCtr::Aes192(c) => c.apply_keystream(data),
            AesCtr::Aes256(c) => c.apply_keystream(data),
        }
    }

    /// Whether the code of everything decrypted is `expected`.
    pub(super) fn authentic(self, expected: &[u8; AES_MAC]) -> bool {
        self.mac.verify_truncated_left(expected).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_crc_table_is_the_usual_one() {
        let crc = b"123456789"
            .iter()
            .fold(u32::MAX, |crc, &b| crc_step(crc, b));
        assert_eq!(!crc, 0xcbf4_3926);
    }

    #[test]
    fn zipcrypto_round_trip_and_check_byte() {
        let mut header = *b"random bytes";
        header[11] = 0x5a;
        let mut data = b"the data".to_vec();
        let mut cipher = ZipCrypto::new(b"pw");
        cipher.encrypt(&mut header);
        cipher.encrypt(&mut data);

        assert!(ZipCrypto::open(b"pw", &header, 0x5b).is_none());
        let mut opened = ZipCrypto::open(b"pw", &header, 0x5a).unwrap();
        opened.decrypt(&mut data);
        assert_eq!(data, b"the data");
    }

    #[test]
    fn aes_keys_follow_the_salt_and_the_strength() {
        for strength in 1..=3 {
            let key = aes_salt_length(strength) * 2;
            assert_eq!(key, 8 + 8 * usize::from(strength));
            let salt = vec![7; aes_salt_length(strength)];
            let mut keys = vec![0; 2 * key + AES_VERIFIER];
            pbkdf2::pbkdf2_hmac::<Sha1>(b"pw", &salt, 1000, &mut keys);
            let verifier = [keys[2 * key], keys[2 * key + 1]];
            assert!(AesReader::open(b"pw", &salt, &verifier, strength).is_some());
            let other = [verifier[0] ^ 1, verifier[1]];
            assert!(AesReader::open(b"pw", &salt, &other, strength).is_none());
        }
    }
}
