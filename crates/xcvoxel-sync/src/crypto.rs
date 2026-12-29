//! Optional end-to-end encryption (Argon2id + XChaCha20-Poly1305) and deflate compression for
//! vault blobs and device manifests.

use std::io::{Read as _, Write as _};

use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;

use crate::error::{SyncError, SyncResult};

const VERIFIER_PLAINTEXT: &[u8] = b"xcvoxel-sync-vault-v1";
const MAGIC_PLAIN_DEFLATE: u8 = 0x01;
const MAGIC_ENCRYPTED_DEFLATE: u8 = 0x02;
const NONCE_LEN: usize = 24;
const SALT_LEN: usize = 16;

/// Short, easy-to-type wordlist for optional passphrase generation.
const WORDS: &[&str] = &[
    "amber", "anvil", "aqua", "arrow", "aspen", "atlas", "basalt", "beacon", "birch", "blaze",
    "breeze", "brook", "canyon", "cedar", "cinder", "cloud", "cobalt", "comet", "copper", "coral",
    "crater", "creek", "crystal", "delta", "drift", "dune", "echo", "ember", "emerald", "falcon",
    "fern", "fjord", "flint", "forest", "forge", "frost", "glacier", "granite", "grove", "harbor",
    "haven", "horizon", "island", "ivory", "jade", "jasper", "kelp", "lagoon", "lantern", "lapis",
    "laurel", "lotus", "lunar", "maple", "marble", "meadow", "meteor", "mist", "moss", "nebula",
    "nordic", "oak", "obsidian", "ocean", "olive", "onyx", "opal", "orbit", "otter", "peak",
    "pebble", "pine", "pixel", "planet", "prism", "quartz", "raven", "reef", "ridge", "river",
    "ruby", "sage", "sapphire", "shadow", "shell", "sierra", "silver", "slate", "solar", "spark",
    "spruce", "star", "stone", "storm", "summit", "tide", "timber", "topaz", "trail", "tundra",
    "valley", "velvet", "vertex", "voxel", "wave", "willow", "winter", "zephyr",
];

/// Generate a readable 5-word passphrase (e.g. `voxel-cobalt-lantern-fjord-spark`).
pub fn generate_passphrase() -> String {
    let mut rand = [0u8; 10];
    let _ = getrandom::fill(&mut rand);
    (0..5)
        .map(|i| {
            let idx = u16::from_le_bytes([rand[i * 2], rand[i * 2 + 1]]) as usize % WORDS.len();
            WORDS[idx]
        })
        .collect::<Vec<_>>()
        .join("-")
}

/// Generate a random 16-byte KDF salt encoded as standard Base64.
pub fn generate_salt_b64() -> SyncResult<String> {
    let mut salt = [0u8; SALT_LEN];
    getrandom::fill(&mut salt).map_err(|err| SyncError::Crypto(err.to_string()))?;
    Ok(BASE64_STANDARD.encode(salt))
}

/// Codec handling compression and optional authenticated encryption for a sync vault.
#[derive(Clone)]
pub struct VaultCodec {
    key: Option<[u8; 32]>,
}

impl VaultCodec {
    pub fn plain() -> Self {
        Self { key: None }
    }

    pub fn from_passphrase(passphrase: &str, salt_b64: &str) -> SyncResult<Self> {
        let salt = BASE64_STANDARD
            .decode(salt_b64.trim())
            .map_err(|err| SyncError::Crypto(format!("invalid salt: {err}")))?;
        let key = derive_key(passphrase.as_bytes(), &salt)?;
        Ok(Self { key: Some(key) })
    }

    pub fn is_encrypted(&self) -> bool {
        self.key.is_some()
    }

    /// Create a verifier token stored in `vault.json` so other devices can validate the passphrase
    /// immediately before reading or writing any vault data.
    pub fn create_verifier_b64(&self) -> SyncResult<String> {
        let sealed = self.encrypt_raw(VERIFIER_PLAINTEXT)?;
        Ok(BASE64_STANDARD.encode(sealed))
    }

    /// Verify that this codec's key decrypts `verifier_b64` to the expected magic token.
    pub fn verify_token(&self, verifier_b64: &str) -> SyncResult<()> {
        let raw =
            BASE64_STANDARD.decode(verifier_b64.trim()).map_err(|_| SyncError::WrongPassphrase)?;
        let opened = self.decrypt_raw(&raw).map_err(|_| SyncError::WrongPassphrase)?;
        if opened.as_slice() == VERIFIER_PLAINTEXT {
            Ok(())
        } else {
            Err(SyncError::WrongPassphrase)
        }
    }

    /// Compress and (if enabled) encrypt bytes for storage in the vault.
    pub fn encode(&self, plaintext: &[u8]) -> SyncResult<Vec<u8>> {
        let compressed = deflate_compress(plaintext)?;
        match self.key {
            None => {
                let mut out = Vec::with_capacity(1 + compressed.len());
                out.push(MAGIC_PLAIN_DEFLATE);
                out.extend_from_slice(&compressed);
                Ok(out)
            }
            Some(_) => {
                let cipher = self.encrypt_raw(&compressed)?;
                let mut out = Vec::with_capacity(1 + cipher.len());
                out.push(MAGIC_ENCRYPTED_DEFLATE);
                out.extend_from_slice(&cipher);
                Ok(out)
            }
        }
    }

    /// Decrypt (if needed) and decompress bytes loaded from the vault.
    pub fn decode(&self, payload: &[u8]) -> SyncResult<Vec<u8>> {
        let (&magic, rest) =
            payload.split_first().ok_or_else(|| SyncError::Crypto("empty vault payload".into()))?;
        match magic {
            MAGIC_PLAIN_DEFLATE => deflate_decompress(rest),
            MAGIC_ENCRYPTED_DEFLATE => {
                if self.key.is_none() {
                    return Err(SyncError::EncryptionRequired);
                }
                let compressed = self.decrypt_raw(rest)?;
                deflate_decompress(&compressed)
            }
            other => Err(SyncError::Crypto(format!("unknown payload header byte {other:#x}"))),
        }
    }

    fn encrypt_raw(&self, plaintext: &[u8]) -> SyncResult<Vec<u8>> {
        let key = self.key.ok_or(SyncError::EncryptionRequired)?;
        let cipher = XChaCha20Poly1305::new((&key).into());
        let mut nonce_bytes = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce_bytes).map_err(|err| SyncError::Crypto(err.to_string()))?;
        let nonce = XNonce::from_slice(&nonce_bytes);
        let ciphertext =
            cipher.encrypt(nonce, plaintext).map_err(|err| SyncError::Crypto(err.to_string()))?;
        let mut out = Vec::with_capacity(NONCE_LEN + ciphertext.len());
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ciphertext);
        Ok(out)
    }

    fn decrypt_raw(&self, payload: &[u8]) -> SyncResult<Vec<u8>> {
        let key = self.key.ok_or(SyncError::EncryptionRequired)?;
        if payload.len() <= NONCE_LEN {
            return Err(SyncError::WrongPassphrase);
        }
        let (nonce_bytes, ciphertext) = payload.split_at(NONCE_LEN);
        let cipher = XChaCha20Poly1305::new((&key).into());
        cipher
            .decrypt(XNonce::from_slice(nonce_bytes), ciphertext)
            .map_err(|_| SyncError::WrongPassphrase)
    }
}

fn derive_key(passphrase: &[u8], salt: &[u8]) -> SyncResult<[u8; 32]> {
    // 19 MiB memory, 2 iterations, 1 lane — OWASP-recommended interactive Argon2id baseline.
    let params =
        Params::new(19 * 1024, 2, 1, Some(32)).map_err(|err| SyncError::Crypto(err.to_string()))?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut out = [0u8; 32];
    argon2
        .hash_password_into(passphrase, salt, &mut out)
        .map_err(|err| SyncError::Crypto(err.to_string()))?;
    Ok(out)
}

fn deflate_compress(data: &[u8]) -> SyncResult<Vec<u8>> {
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(data).map_err(|err| SyncError::Crypto(err.to_string()))?;
    encoder.finish().map_err(|err| SyncError::Crypto(err.to_string()))
}

fn deflate_decompress(data: &[u8]) -> SyncResult<Vec<u8>> {
    let mut decoder = DeflateDecoder::new(data);
    let mut out = Vec::new();
    decoder.read_to_end(&mut out).map_err(|err| SyncError::Crypto(err.to_string()))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_and_encrypted_round_trip_and_wrong_passphrase_fails_fast() {
        let data = b"Hello XCVoxel Sync! ".repeat(50);

        let plain = VaultCodec::plain();
        let encoded = plain.encode(&data).expect("encode plain");
        assert!(encoded.len() < data.len(), "deflate compresses repetitive data");
        assert_eq!(plain.decode(&encoded).expect("decode plain"), data);

        let salt = generate_salt_b64().expect("salt");
        let enc = VaultCodec::from_passphrase("correct-horse-battery", &salt).expect("kdf");
        let verifier = enc.create_verifier_b64().expect("verifier");
        enc.verify_token(&verifier).expect("valid passphrase");

        let wrong = VaultCodec::from_passphrase("wrong-passphrase", &salt).expect("kdf");
        assert!(matches!(wrong.verify_token(&verifier), Err(SyncError::WrongPassphrase)));

        let sealed = enc.encode(&data).expect("seal");
        assert_eq!(enc.decode(&sealed).expect("open"), data);
        assert!(matches!(plain.decode(&sealed), Err(SyncError::EncryptionRequired)));
        assert!(matches!(wrong.decode(&sealed), Err(SyncError::WrongPassphrase)));
    }
}
