//! Optional end-to-end encryption (Argon2id + XChaCha20-Poly1305) and deflate compression for
//! vault blobs and device manifests. What is encrypted is bound to its name in the vault, so
//! nobody can put one thing in the place of another.

use std::io::{Read as _, Write as _};

use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use xcvoxel_net::{HashAlgorithm, hash_bytes};

use crate::error::{SyncError, SyncResult};

const VERIFIER_PLAINTEXT: &[u8] = b"xcvoxel-sync-vault-v1";
const MAGIC_PLAIN_DEFLATE: u8 = 0x01;
/// Of vaults of format 1: not bound to a name.
const MAGIC_UNBOUND_DEFLATE: u8 = 0x02;
const MAGIC_ENCRYPTED_DEFLATE: u8 = 0x03;
/// More than anything XCVoxel writes, so that a small file cannot fill the memory.
const MAX_PLAIN: u64 = 256 * 1024 * 1024;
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

/// Whoever has the vault can try passphrases on their own computer. Ten of these words are as many
/// possibilities as 67 random bits.
const PASSPHRASE_WORDS: usize = 10;

/// Generate a readable passphrase (e.g. `voxel-cobalt-lantern-fjord-spark-...`).
pub fn generate_passphrase() -> SyncResult<String> {
    let mut rand = [0u8; PASSPHRASE_WORDS * 4];
    getrandom::fill(&mut rand).map_err(|err| SyncError::Crypto(err.to_string()))?;
    let (numbers, _) = rand.as_chunks::<4>();
    let words = numbers.iter().map(|raw| WORDS[u32::from_le_bytes(*raw) as usize % WORDS.len()]);
    Ok(words.collect::<Vec<_>>().join("-"))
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
        let sealed = self.encrypt_raw(VERIFIER_PLAINTEXT, &[])?;
        Ok(BASE64_STANDARD.encode(sealed))
    }

    /// Verify that this codec's key decrypts `verifier_b64` to the expected magic token.
    pub fn verify_token(&self, verifier_b64: &str) -> SyncResult<()> {
        let raw =
            BASE64_STANDARD.decode(verifier_b64.trim()).map_err(|_| SyncError::WrongPassphrase)?;
        let opened = self.decrypt_raw(&raw, &[]).map_err(|_| SyncError::WrongPassphrase)?;
        if opened.as_slice() == VERIFIER_PLAINTEXT {
            Ok(())
        } else {
            Err(SyncError::WrongPassphrase)
        }
    }

    /// Compress and (if enabled) encrypt bytes to be stored as `name`.
    pub fn encode(&self, name: &str, plaintext: &[u8]) -> SyncResult<Vec<u8>> {
        let compressed = deflate_compress(plaintext)?;
        let (magic, body) = match self.key {
            None => (MAGIC_PLAIN_DEFLATE, compressed),
            Some(_) => (MAGIC_ENCRYPTED_DEFLATE, self.encrypt_raw(&compressed, name.as_bytes())?),
        };
        let mut out = Vec::with_capacity(1 + body.len());
        out.push(magic);
        out.extend_from_slice(&body);
        Ok(out)
    }

    /// Decrypt (if needed) and decompress bytes loaded as `name`. With a passphrase, only what was
    /// encrypted with it is accepted.
    pub fn decode(&self, name: &str, payload: &[u8]) -> SyncResult<Vec<u8>> {
        self.open(payload, MAGIC_ENCRYPTED_DEFLATE, name.as_bytes())
    }

    /// The same for vaults of format 1, which did not bind anything to its name.
    pub fn decode_unbound(&self, payload: &[u8]) -> SyncResult<Vec<u8>> {
        self.open(payload, MAGIC_UNBOUND_DEFLATE, &[])
    }

    fn open(&self, payload: &[u8], encrypted: u8, bound_to: &[u8]) -> SyncResult<Vec<u8>> {
        let (&magic, rest) =
            payload.split_first().ok_or_else(|| SyncError::Crypto("empty vault payload".into()))?;
        match magic {
            MAGIC_PLAIN_DEFLATE if self.key.is_some() => {
                Err(SyncError::Crypto("something in this encrypted vault is not encrypted".into()))
            }
            MAGIC_PLAIN_DEFLATE => deflate_decompress(rest),
            _ if magic == encrypted => deflate_decompress(&self.decrypt_raw(rest, bound_to)?),
            other => Err(SyncError::Crypto(format!("unknown payload header byte {other:#x}"))),
        }
    }

    /// Name of the blob with this content. The hash itself would tell which well-known files are
    /// in an encrypted vault.
    pub fn blob_name(&self, sha256: &str) -> String {
        let Some(key) = &self.key else { return sha256.to_string() };
        hash_bytes(&[&key[..], b"blob", sha256.as_bytes()].concat(), HashAlgorithm::Sha256)
    }

    fn encrypt_raw(&self, plaintext: &[u8], bound_to: &[u8]) -> SyncResult<Vec<u8>> {
        let key = self.key.ok_or(SyncError::EncryptionRequired)?;
        let cipher = XChaCha20Poly1305::new((&key).into());
        let mut nonce_bytes = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce_bytes).map_err(|err| SyncError::Crypto(err.to_string()))?;
        let nonce = XNonce::from_slice(&nonce_bytes);
        let ciphertext = cipher
            .encrypt(nonce, Payload { msg: plaintext, aad: bound_to })
            .map_err(|err| SyncError::Crypto(err.to_string()))?;
        let mut out = Vec::with_capacity(NONCE_LEN + ciphertext.len());
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ciphertext);
        Ok(out)
    }

    fn decrypt_raw(&self, payload: &[u8], bound_to: &[u8]) -> SyncResult<Vec<u8>> {
        let key = self.key.ok_or(SyncError::EncryptionRequired)?;
        if payload.len() <= NONCE_LEN {
            return Err(SyncError::WrongPassphrase);
        }
        let (nonce_bytes, ciphertext) = payload.split_at(NONCE_LEN);
        let cipher = XChaCha20Poly1305::new((&key).into());
        cipher
            .decrypt(XNonce::from_slice(nonce_bytes), Payload { msg: ciphertext, aad: bound_to })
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
    let mut out = Vec::new();
    let read = DeflateDecoder::new(data).take(MAX_PLAIN + 1).read_to_end(&mut out);
    read.map_err(|err| SyncError::Crypto(err.to_string()))?;
    if out.len() as u64 > MAX_PLAIN {
        return Err(SyncError::Crypto("a vault payload is too large".into()));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payloads_round_trip_and_wrong_passphrases_fail_fast() {
        let data = b"Hello XCVoxel Sync! ".repeat(50);

        let plain = VaultCodec::plain();
        let encoded = plain.encode("a", &data).expect("encode plain");
        assert!(encoded.len() < data.len(), "deflate compresses repetitive data");
        assert_eq!(plain.decode("a", &encoded).expect("decode plain"), data);

        let salt = generate_salt_b64().expect("salt");
        let enc = VaultCodec::from_passphrase("correct-horse-battery", &salt).expect("kdf");
        let verifier = enc.create_verifier_b64().expect("verifier");
        enc.verify_token(&verifier).expect("valid passphrase");

        let wrong = VaultCodec::from_passphrase("wrong-passphrase", &salt).expect("kdf");
        assert!(matches!(wrong.verify_token(&verifier), Err(SyncError::WrongPassphrase)));

        let sealed = enc.encode("a", &data).expect("seal");
        assert_eq!(enc.decode("a", &sealed).expect("open"), data);
        assert!(matches!(plain.decode("a", &sealed), Err(SyncError::EncryptionRequired)));
        assert!(matches!(wrong.decode("a", &sealed), Err(SyncError::WrongPassphrase)));
    }

    #[test]
    fn encrypted_vaults_only_accept_what_belongs_there() {
        let salt = generate_salt_b64().expect("salt");
        let codec = VaultCodec::from_passphrase("pass", &salt).expect("kdf");
        let plain = VaultCodec::plain().encode("a", b"planted").expect("plain");
        assert!(codec.decode("a", &plain).is_err());
        assert!(codec.decode_unbound(&plain).is_err());
        let sealed = codec.encode("a", b"content").expect("seal");
        assert!(codec.decode("b", &sealed).is_err(), "moved to another name");
        let sha = hash_bytes(b"content", HashAlgorithm::Sha256);
        assert_ne!(codec.blob_name(&sha), sha);
        assert_eq!(VaultCodec::plain().blob_name(&sha), sha);
    }

    #[test]
    fn vaults_of_format_1_can_still_be_read() {
        let salt = generate_salt_b64().expect("salt");
        let codec = VaultCodec::from_passphrase("pass", &salt).expect("kdf");
        let mut old = vec![MAGIC_UNBOUND_DEFLATE];
        old.extend(codec.encrypt_raw(&deflate_compress(b"old").expect("deflate"), &[]).expect("x"));
        assert_eq!(codec.decode_unbound(&old).expect("open"), b"old");
        assert!(codec.decode("a", &old).is_err(), "only where old things are expected");
    }

    #[test]
    fn generated_passphrases_are_long_and_differ() {
        let [one, two] = [(); 2].map(|()| generate_passphrase().expect("random"));
        assert_eq!(one.split('-').count(), PASSPHRASE_WORDS);
        assert_ne!(one, two);
    }
}
