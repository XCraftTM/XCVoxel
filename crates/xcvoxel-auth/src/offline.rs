use md5::{Digest, Md5};
use uuid::Uuid;

use crate::error::{AuthError, AuthResult};
use crate::store::LaunchAuth;

/// Compute the exact Minecraft: Java Edition offline player UUID, matching Java's
/// `UUID.nameUUIDFromBytes(("OfflinePlayer:" + username).getBytes(UTF_8))`.
pub fn offline_uuid(username: &str) -> Uuid {
    let input = format!("OfflinePlayer:{username}");
    let mut digest: [u8; 16] = Md5::digest(input.as_bytes()).into();
    // Set UUID version 3 (MD5 name-based) and RFC 4122 variant bits.
    digest[6] = (digest[6] & 0x0F) | 0x30;
    digest[8] = (digest[8] & 0x3F) | 0x80;
    Uuid::from_bytes(digest)
}

/// Build ready-to-launch credentials for an offline profile.
pub fn offline_launch_auth(username: &str) -> AuthResult<LaunchAuth> {
    let clean = username.trim();
    if clean.is_empty() || clean.len() > 16 {
        return Err(AuthError::InvalidUsername(username.to_string()));
    }
    Ok(LaunchAuth {
        username: clean.to_string(),
        uuid: offline_uuid(clean).hyphenated().to_string(),
        access_token: "0".to_string(),
        user_type: "legacy".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_uuid_matches_minecraft_java_name_uuid() {
        // Canonical Minecraft Java `UUID.nameUUIDFromBytes("OfflinePlayer:Notch")`
        assert_eq!(
            offline_uuid("Notch").hyphenated().to_string(),
            "b50ad385-829d-3141-a216-7e7d7539ba7f"
        );
    }
}
