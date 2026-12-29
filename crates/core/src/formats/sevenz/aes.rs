//! 7z's encryption: AES-256 in CBC mode, with a key that is SHA-256 run over
//! the salt and the password many times.
//!
//! No cryptography is written here. AES comes from the `aes` crate, CBC from
//! `cbc` and SHA-256 from `sha2`; this only reads 7z's parameters and feeds
//! them. The header library derives its own keys for an encrypted header.

use std::collections::HashMap;
use std::io::{self, Read};
use std::sync::Mutex;

use aes::Aes256;
use aes::cipher::array::Array;
use aes::cipher::{BlockModeDecrypt, KeyIvInit};
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, Zeroizing};

use super::coders::{Stream, read_full};
use crate::error::{Error, Result};
use crate::job::JobContext;
use crate::password::Password;
use crate::util::lock;

/// The library's limit too. 7-Zip writes 19.
const MAX_POWER: u8 = 24;
/// A key that is not derived, but is the salt and password as they are.
const RAW_KEY: u8 = 0x3F;
/// Rounds of SHA-256 one archive may ask for: a minute or so of them.
const MAX_ROUNDS: u64 = 1 << 30;
const BLOCK: usize = 16;
const BUFFER: usize = 64 * 1024;

pub(super) struct Key {
    key: Zeroizing<[u8; 32]>,
    iv: [u8; 16],
}

/// What a key was derived from: the number of the password, the salt and the
/// power.
type Origin = (usize, Vec<u8>, u8);

#[derive(Default)]
struct Derived {
    /// The passwords seen, in UTF-16. There are only as many as were tried.
    passwords: Vec<Zeroizing<Vec<u8>>>,
    keys: HashMap<Origin, Zeroizing<[u8; 32]>>,
    rounds: u64,
}

impl Derived {
    fn number(&mut self, password: &Zeroizing<Vec<u8>>) -> usize {
        match self.passwords.iter().position(|known| known == password) {
            Some(number) => number,
            None => {
                self.passwords.push(password.clone());
                self.passwords.len() - 1
            }
        }
    }
}

/// The keys derived for one archive. Blocks mostly share theirs, and each
/// takes many rounds, so whoever asks for one waits for whoever is making it.
#[derive(Default)]
pub(super) struct KeyCache(Mutex<Derived>);

struct Parameters<'a> {
    power: u8,
    salt: &'a [u8],
    iv: [u8; 16],
}

fn parameters(properties: &[u8]) -> Result<Parameters<'_>> {
    let short = || Error::corrupt("the encryption properties are too short");
    let &first = properties.first().ok_or_else(short)?;
    let second = properties.get(1).copied().unwrap_or(0);
    let salt_size = usize::from((first >> 7) & 1) + usize::from(second >> 4);
    let iv_size = usize::from((first >> 6) & 1) + usize::from(second & 15);
    let rest = properties.get(2..).unwrap_or_default();
    let (salt, rest) = rest.split_at_checked(salt_size).ok_or_else(short)?;
    let mut iv = [0; 16];
    iv.get_mut(..iv_size)
        .ok_or_else(short)?
        .copy_from_slice(rest.get(..iv_size).ok_or_else(short)?);
    let power = first & 0x3F;
    if power > MAX_POWER && power != RAW_KEY {
        return Err(Error::UnsupportedMethod {
            method: format!("aes256 with 2^{power} key rounds"),
        });
    }
    Ok(Parameters { power, salt, iv })
}

impl KeyCache {
    pub(super) fn key(
        &self,
        properties: &[u8],
        password: &Password,
        job: &JobContext,
    ) -> Result<Key> {
        let Parameters { power, salt, iv } = parameters(properties)?;
        let mut text = Zeroizing::new(Vec::with_capacity(password.expose().len() * 2));
        for unit in password.expose().encode_utf16() {
            text.extend_from_slice(&unit.to_le_bytes());
        }

        if power == RAW_KEY {
            let mut key = Zeroizing::new([0; 32]);
            for (to, &from) in key.iter_mut().zip(salt.iter().chain(text.iter())) {
                *to = from;
            }
            return Ok(Key { key, iv });
        }

        let mut derived = lock(&self.0);
        let origin = (derived.number(&text), salt.to_vec(), power);
        if let Some(key) = derived.keys.get(&origin) {
            return Ok(Key {
                key: key.clone(),
                iv,
            });
        }
        derived.rounds = derived.rounds.saturating_add(1 << power);
        if derived.rounds > MAX_ROUNDS {
            return Err(Error::corrupt(
                "the archive asks for too many keys to be derived",
            ));
        }
        let key = derive(&text, salt, power, job)?;
        derived.keys.insert(origin, key.clone());
        Ok(Key { key, iv })
    }
}

/// SHA-256 over 2^power copies of the salt, the password and a counter.
fn derive(
    password: &[u8],
    salt: &[u8],
    power: u8,
    job: &JobContext,
) -> Result<Zeroizing<[u8; 32]>> {
    let mut round = Zeroizing::new(Vec::with_capacity(salt.len() + password.len() + 8));
    round.extend_from_slice(salt);
    round.extend_from_slice(password);
    let counter = round.len();
    round.extend_from_slice(&[0; 8]);

    let mut hash = Sha256::new();
    for number in 0..1_u64 << power {
        if number % 0x1_0000 == 0 {
            job.check_cancelled()?;
        }
        round[counter..].copy_from_slice(&number.to_le_bytes());
        hash.update(&round[..]);
    }
    let mut digest = hash.finalize();
    let mut key = Zeroizing::new([0; 32]);
    key.copy_from_slice(&digest);
    digest.as_mut_slice().zeroize();
    Ok(key)
}

/// Decrypts a stream of whole blocks. Its end is padding, which whoever reads
/// it leaves behind by stopping at the declared size.
pub(super) struct Decrypt {
    input: Stream,
    cipher: cbc::Decryptor<Aes256>,
    buffer: Box<[u8]>,
    start: usize,
    end: usize,
}

impl Decrypt {
    pub(super) fn new(input: Stream, key: &Key) -> Self {
        Self {
            input,
            cipher: cbc::Decryptor::<Aes256>::new(&Array::from(*key.key), &Array::from(key.iv)),
            buffer: vec![0; BUFFER].into_boxed_slice(),
            start: 0,
            end: 0,
        }
    }
}

impl Read for Decrypt {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.start == self.end {
            let n = read_full(&mut self.input, &mut self.buffer)?;
            if n % BLOCK != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "the encrypted data is not a whole number of blocks",
                ));
            }
            let (blocks, _) = Array::slice_as_chunks_mut(&mut self.buffer[..n]);
            self.cipher.decrypt_blocks(blocks);
            (self.start, self.end) = (0, n);
        }
        let n = buf.len().min(self.end - self.start);
        buf[..n].copy_from_slice(&self.buffer[self.start..self.start + n]);
        self.start += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_parameters_7_zip_writes() {
        // 2^19 rounds, no salt, a 16-byte vector.
        let mut properties = vec![0x53, 0x0F];
        properties.extend(1..=16);
        let parsed = parameters(&properties).unwrap();
        assert_eq!((parsed.power, parsed.salt.len()), (19, 0));
        assert_eq!(parsed.iv[0], 1);
        assert_eq!(parsed.iv[15], 16);
    }

    #[test]
    fn refuses_parameters_that_do_not_fit() {
        assert!(parameters(&[]).is_err());
        assert!(parameters(&[0x53, 0x0F, 1]).is_err());
        assert!(parameters(&[0xD3, 0xFF]).is_err());
        assert!(matches!(
            parameters(&[30, 0]),
            Err(Error::UnsupportedMethod { .. })
        ));
    }
}
