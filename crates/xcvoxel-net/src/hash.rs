use std::fs::File;
use std::io::{BufReader, Read};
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
    let file =
        File::open(path).map_err(|source| NetError::Io { path: path.to_path_buf(), source })?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut buf = [0_u8; 64 * 1024];

    match algorithm {
        HashAlgorithm::Sha1 => {
            let mut hasher = Sha1::new();
            feed_hasher(&mut reader, &mut buf, path, |chunk| hasher.update(chunk))?;
            Ok(hex_encode(&hasher.finalize()))
        }
        HashAlgorithm::Sha256 => {
            let mut hasher = Sha256::new();
            feed_hasher(&mut reader, &mut buf, path, |chunk| hasher.update(chunk))?;
            Ok(hex_encode(&hasher.finalize()))
        }
        HashAlgorithm::Sha512 => {
            let mut hasher = Sha512::new();
            feed_hasher(&mut reader, &mut buf, path, |chunk| hasher.update(chunk))?;
            Ok(hex_encode(&hasher.finalize()))
        }
        HashAlgorithm::Md5 => {
            let mut hasher = Md5::new();
            feed_hasher(&mut reader, &mut buf, path, |chunk| hasher.update(chunk))?;
            Ok(hex_encode(&hasher.finalize()))
        }
    }
}

pub fn verify_file(path: &Path, expected: &ExpectedHash) -> NetResult<bool> {
    if !path.is_file() {
        return Ok(false);
    }
    let actual = hash_file(path, expected.algorithm)?;
    Ok(actual.eq_ignore_ascii_case(&expected.hex))
}

fn feed_hasher(
    reader: &mut BufReader<File>,
    buf: &mut [u8],
    path: &Path,
    mut update: impl FnMut(&[u8]),
) -> NetResult<()> {
    loop {
        let n =
            reader.read(buf).map_err(|source| NetError::Io { path: path.to_path_buf(), source })?;
        if n == 0 {
            break;
        }
        update(&buf[..n]);
    }
    Ok(())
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
}
