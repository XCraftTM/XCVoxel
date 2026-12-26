use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::Read;
use std::path::Path;

use md5::Md5;
use sha1::{Digest, Sha1};
use sha2::{Sha256, Sha512};

use crate::error::{NetError, NetResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HashAlgorithm {
    Sha1,
    Sha256,
    Sha512,
    Md5,
}

impl HashAlgorithm {
    pub fn dir_name(self) -> &'static str {
        match self {
            Self::Sha1 => "sha1",
            Self::Sha256 => "sha256",
            Self::Sha512 => "sha512",
            Self::Md5 => "md5",
        }
    }
}

/// Incremental hasher for data that arrives in chunks.
pub enum StreamHasher {
    Sha1(Sha1),
    Sha256(Sha256),
    Sha512(Sha512),
    Md5(Md5),
}

impl StreamHasher {
    pub fn new(algorithm: HashAlgorithm) -> Self {
        match algorithm {
            HashAlgorithm::Sha1 => Self::Sha1(Sha1::new()),
            HashAlgorithm::Sha256 => Self::Sha256(Sha256::new()),
            HashAlgorithm::Sha512 => Self::Sha512(Sha512::new()),
            HashAlgorithm::Md5 => Self::Md5(Md5::new()),
        }
    }

    pub fn update(&mut self, chunk: &[u8]) {
        match self {
            Self::Sha1(h) => h.update(chunk),
            Self::Sha256(h) => h.update(chunk),
            Self::Sha512(h) => h.update(chunk),
            Self::Md5(h) => h.update(chunk),
        }
    }

    /// Finish and return the digest as lowercase hex.
    pub fn finish(self) -> String {
        match self {
            Self::Sha1(h) => hex_encode(&h.finalize()),
            Self::Sha256(h) => hex_encode(&h.finalize()),
            Self::Sha512(h) => hex_encode(&h.finalize()),
            Self::Md5(h) => hex_encode(&h.finalize()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpectedHash {
    pub algorithm: HashAlgorithm,
    pub hex: String,
}

impl ExpectedHash {
    pub fn sha1(hex: impl Into<String>) -> Self {
        Self { algorithm: HashAlgorithm::Sha1, hex: hex.into().to_ascii_lowercase() }
    }

    pub fn sha256(hex: impl Into<String>) -> Self {
        Self { algorithm: HashAlgorithm::Sha256, hex: hex.into().to_ascii_lowercase() }
    }

    pub fn sha512(hex: impl Into<String>) -> Self {
        Self { algorithm: HashAlgorithm::Sha512, hex: hex.into().to_ascii_lowercase() }
    }

    pub fn md5(hex: impl Into<String>) -> Self {
        Self { algorithm: HashAlgorithm::Md5, hex: hex.into().to_ascii_lowercase() }
    }
}

/// Every checksum known for one file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileHashes {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha512: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha1: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub md5: Option<String>,
}

impl FileHashes {
    /// The strongest known hash.
    pub fn best(&self) -> Option<ExpectedHash> {
        self.sha512
            .as_ref()
            .map(ExpectedHash::sha512)
            .or_else(|| self.sha256.as_ref().map(ExpectedHash::sha256))
            .or_else(|| self.sha1.as_ref().map(ExpectedHash::sha1))
            .or_else(|| self.md5.as_ref().map(ExpectedHash::md5))
    }

    pub fn is_empty(&self) -> bool {
        self.best().is_none()
    }
}

/// Fingerprint used by CurseForge: MurmurHash2 with seed 1 over all bytes that are not blanks.
pub fn curseforge_fingerprint(data: &[u8]) -> u32 {
    const M: u32 = 0x5bd1_e995;
    let kept: Vec<u8> =
        data.iter().copied().filter(|byte| !matches!(byte, 0x09 | 0x0a | 0x0d | 0x20)).collect();
    let mut hash = 1 ^ kept.len() as u32;
    let (chunks, rest) = kept.as_chunks::<4>();
    for chunk in chunks {
        let mut k = u32::from_le_bytes(*chunk).wrapping_mul(M);
        k = (k ^ (k >> 24)).wrapping_mul(M);
        hash = hash.wrapping_mul(M) ^ k;
    }
    if !rest.is_empty() {
        let tail = rest.iter().rev().fold(0, |tail, byte| (tail << 8) | u32::from(*byte));
        hash = (hash ^ tail).wrapping_mul(M);
    }
    hash = (hash ^ (hash >> 13)).wrapping_mul(M);
    hash ^ (hash >> 15)
}

pub fn hash_bytes(data: &[u8], algorithm: HashAlgorithm) -> String {
    match algorithm {
        HashAlgorithm::Sha1 => hex_encode(&Sha1::digest(data)),
        HashAlgorithm::Sha256 => hex_encode(&Sha256::digest(data)),
        HashAlgorithm::Sha512 => hex_encode(&Sha512::digest(data)),
        HashAlgorithm::Md5 => hex_encode(&Md5::digest(data)),
    }
}

pub fn hash_file(path: &Path, algorithm: HashAlgorithm) -> NetResult<String> {
    let io_error = |source| NetError::Io { path: path.to_path_buf(), source };
    let mut file = File::open(path).map_err(io_error)?;
    let mut hasher = StreamHasher::new(algorithm);
    let mut buf = vec![0_u8; 128 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(io_error)?;
        if n == 0 {
            return Ok(hasher.finish());
        }
        hasher.update(&buf[..n]);
    }
}

pub fn verify_file(path: &Path, expected: &ExpectedHash) -> NetResult<bool> {
    if !path.is_file() {
        return Ok(false);
    }
    let actual = hash_file(path, expected.algorithm)?;
    Ok(actual.eq_ignore_ascii_case(&expected.hex))
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_known_vectors_accurately() {
        assert_eq!(
            hash_bytes(b"hello", HashAlgorithm::Sha1),
            "aaf4c61ddcc5e8a2dabede0f3b482cd9aea9434d"
        );
        assert_eq!(
            hash_bytes(b"hello", HashAlgorithm::Sha256),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }

    #[test]
    fn curseforge_fingerprints_ignore_blanks() {
        // Reference values of MurmurHash2 with seed 1.
        assert_eq!(curseforge_fingerprint(b""), 1_540_447_798);
        assert_eq!(curseforge_fingerprint(b"a b\tc\r\nd"), curseforge_fingerprint(b"abcd"));
        assert_ne!(curseforge_fingerprint(b"abcde"), curseforge_fingerprint(b"abcd"));
    }
}
