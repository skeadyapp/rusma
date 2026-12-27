//! Client-side ID generators used by `@default(cuid())`, `@default(cuid(2))`,
//! `@default(nanoid())`, and `@default(uuid())`.
//!
//! Randomness comes from the UUID v4 generator, which is backed by the
//! operating system RNG. No extra dependency is needed.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static COUNTER: AtomicU64 = AtomicU64::new(0);

const BASE36: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
const NANOID_ALPHABET: &[u8] = b"_-0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";

/// Generate a random UUID v4 string.
pub fn uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Generate a time-ordered UUID v7 string.
pub fn uuid_v7() -> String {
    uuid::Uuid::now_v7().to_string()
}

/// CUID v1: `c` + timestamp + counter + fingerprint + random.
pub fn cuid() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed) % 1_679_616; // 36^4
    let mut out = String::with_capacity(25);
    out.push('c');
    out.push_str(&base36(millis));
    out.push_str(&pad_base36(counter, 4));
    out.push_str(&fingerprint4());
    out.push_str(&random_base36(8));
    out
}

/// CUID2, 24 characters by default. The first character is a letter.
pub fn cuid2() -> String {
    cuid2_with_length(24)
}

/// Generate a CUID2 with the given length. The first character is an ASCII letter.
pub fn cuid2_with_length(length: usize) -> String {
    let length = length.clamp(2, 32);
    let mut random = [0_u8; 32];
    fill_random(&mut random);
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);
    let mut input = Vec::with_capacity(64);
    input.extend_from_slice(&random);
    input.extend_from_slice(&millis.to_be_bytes());
    input.extend_from_slice(&counter.to_be_bytes());
    input.extend_from_slice(fingerprint().as_bytes());
    let digest = sha256(&input);
    let mut out = String::with_capacity(length);
    // A leading letter avoids IDs that start with a digit.
    out.push((b'a' + (digest[0] % 26)) as char);
    for byte in digest.iter().skip(1) {
        if out.len() == length {
            break;
        }
        out.push((b'a' + (byte % 26)) as char);
    }
    while out.len() < length {
        out.push((b'a' + (digest[out.len() % digest.len()] % 26)) as char);
    }
    out
}

/// Nanoid with the default length of 21.
pub fn nanoid() -> String {
    nanoid_with_length(21)
}

/// Generate a Nano ID with the given length using the standard alphabet.
pub fn nanoid_with_length(length: usize) -> String {
    let length = length.clamp(1, 256);
    let mut bytes = vec![0_u8; length];
    fill_random(&mut bytes);
    let mut out = String::with_capacity(length);
    for byte in bytes {
        out.push(NANOID_ALPHABET[(byte & 63) as usize] as char);
    }
    out
}

fn fill_random(out: &mut [u8]) {
    let mut offset = 0;
    while offset < out.len() {
        let bytes = uuid::Uuid::new_v4().into_bytes();
        let take = (out.len() - offset).min(bytes.len());
        out[offset..offset + take].copy_from_slice(&bytes[..take]);
        offset += take;
    }
}

fn base36(mut value: u64) -> String {
    if value == 0 {
        return "0".to_string();
    }
    let mut buffer = [0_u8; 13];
    let mut position = buffer.len();
    while value > 0 {
        position -= 1;
        buffer[position] = BASE36[(value % 36) as usize];
        value /= 36;
    }
    String::from_utf8_lossy(&buffer[position..]).into_owned()
}

fn pad_base36(value: u64, width: usize) -> String {
    let encoded = base36(value);
    if encoded.len() >= width {
        return encoded;
    }
    let mut out = String::with_capacity(width);
    for _ in 0..(width - encoded.len()) {
        out.push('0');
    }
    out.push_str(&encoded);
    out
}

fn random_base36(length: usize) -> String {
    let mut bytes = vec![0_u8; length];
    fill_random(&mut bytes);
    let mut out = String::with_capacity(length);
    for byte in bytes {
        out.push(BASE36[(byte % 36) as usize] as char);
    }
    out
}

fn fingerprint() -> String {
    fingerprint_value()
}

fn fingerprint4() -> String {
    let value = fingerprint_value();
    format!("{value}{value}")
}

fn fingerprint_value() -> String {
    let pid = std::process::id();
    let host = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "rusma".to_string());
    let mut hash = 5381_u64;
    for byte in host.bytes() {
        hash = hash.wrapping_mul(33) ^ (byte as u64);
    }
    hash ^= pid as u64;
    let first = BASE36[(hash % 36) as usize] as char;
    let second = BASE36[((hash / 36) % 36) as usize] as char;
    format!("{first}{second}")
}

/// SHA-256 digest, used for CUID2 and migration checksums.
pub fn sha256(input: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut message = input.to_vec();
    let bit_length = (message.len() as u64) * 8;
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_length.to_be_bytes());

    for chunk in message.as_chunks::<64>().0 {
        let mut w = [0_u32; 64];
        for (index, word) in w.iter_mut().take(16).enumerate() {
            let start = index * 4;
            *word = u32::from_be_bytes([
                chunk[start],
                chunk[start + 1],
                chunk[start + 2],
                chunk[start + 3],
            ]);
        }
        for index in 16..64 {
            let s0 = w[index - 15].rotate_right(7)
                ^ w[index - 15].rotate_right(18)
                ^ (w[index - 15] >> 3);
            let s1 = w[index - 2].rotate_right(17)
                ^ w[index - 2].rotate_right(19)
                ^ (w[index - 2] >> 10);
            w[index] = w[index - 16]
                .wrapping_add(s0)
                .wrapping_add(w[index - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for index in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[index])
                .wrapping_add(w[index]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    let mut out = [0_u8; 32];
    for (index, value) in state.iter().enumerate() {
        out[index * 4..index * 4 + 4].copy_from_slice(&value.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuid_has_expected_shape() {
        let value = cuid();
        assert!(value.starts_with('c'));
        assert!(value.len() >= 20);
        assert!(value.chars().all(|ch| ch.is_ascii_alphanumeric()));
        assert_ne!(value, cuid());
    }

    #[test]
    fn cuid2_is_letter_prefixed_and_stable_length() {
        let value = cuid2();
        assert_eq!(value.len(), 24);
        assert!(value.starts_with(|ch: char| ch.is_ascii_lowercase()));
        assert!(value.chars().all(|ch| ch.is_ascii_lowercase()));
        assert_ne!(value, cuid2());
    }

    #[test]
    fn nanoid_lengths_and_alphabet() {
        assert_eq!(nanoid().len(), 21);
        let custom = nanoid_with_length(12);
        assert_eq!(custom.len(), 12);
        assert!(
            custom
                .chars()
                .all(|ch| NANOID_ALPHABET.contains(&(ch as u8)))
        );
    }

    #[test]
    fn uuid_is_parseable() {
        assert!(uuid::Uuid::parse_str(&uuid()).is_ok());
        assert!(uuid::Uuid::parse_str(&uuid_v7()).is_ok());
    }

    #[test]
    fn sha256_known_vector() {
        let digest = sha256(b"abc");
        assert_eq!(
            digest[..8],
            [0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea]
        );
    }
}
