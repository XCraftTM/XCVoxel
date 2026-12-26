//! Ed25519 signatures of files that a store or a release publishes.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use ed25519_dalek::{Signature, VerifyingKey};

use crate::error::{NetError, NetResult};

/// Check a signature that is stored next to a file. Key and signature are base64 text.
pub fn verify_signature(public_key: &str, signature: &str, data: &[u8]) -> NetResult<()> {
    check(public_key, signature, data).ok_or(NetError::BadSignature)
}

fn check(public_key: &str, signature: &str, data: &[u8]) -> Option<()> {
    let decode = |text: &str| BASE64.decode(text.trim()).ok();
    let key: [u8; 32] = decode(public_key)?.try_into().ok()?;
    let key = VerifyingKey::from_bytes(&key).ok()?;
    let signature = Signature::from_slice(&decode(signature)?).ok()?;
    key.verify_strict(data, &signature).ok()
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::{Signer, SigningKey};

    use super::*;

    #[test]
    fn only_the_signed_bytes_pass() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let public = BASE64.encode(key.verifying_key().as_bytes());
        let signature = BASE64.encode(key.sign(b"release").to_bytes());
        assert!(verify_signature(&public, &format!("{signature}\n"), b"release").is_ok());

        let other = BASE64.encode(SigningKey::from_bytes(&[8; 32]).verifying_key().as_bytes());
        for (key, signature, data) in [
            (public.as_str(), signature.as_str(), b"changed".as_slice()),
            (other.as_str(), signature.as_str(), b"release"),
            (public.as_str(), "", b"release"),
            ("not a key", signature.as_str(), b"release"),
        ] {
            assert!(verify_signature(key, signature, data).is_err());
        }
    }
}
