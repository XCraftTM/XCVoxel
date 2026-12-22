use std::collections::HashMap;
use std::sync::Mutex;

use keyring::Entry;

use crate::error::{AuthError, AuthResult};

pub const KEYRING_SERVICE: &str = "dev.xcrafttm.xcvoxel";

/// Secure secret storage abstraction (OS Keyring in production, in-memory in tests).
pub trait SecretVault: Send + Sync {
    fn set_secret(&self, key: &str, value: &str) -> AuthResult<()>;
    fn get_secret(&self, key: &str) -> AuthResult<Option<String>>;
    fn delete_secret(&self, key: &str) -> AuthResult<()>;
}

/// Production secret vault backed by Windows Credential Manager, macOS Keychain,
/// or Linux Secret Service via `keyring`.
#[derive(Debug, Default, Clone)]
pub struct OsKeyringVault;

impl OsKeyringVault {
    pub fn new() -> Self {
        Self
    }
}

impl SecretVault for OsKeyringVault {
    fn set_secret(&self, key: &str, value: &str) -> AuthResult<()> {
        let entry =
            Entry::new(KEYRING_SERVICE, key).map_err(|e| AuthError::Keyring(e.to_string()))?;
        entry.set_password(value).map_err(|e| AuthError::Keyring(e.to_string()))
    }

    fn get_secret(&self, key: &str) -> AuthResult<Option<String>> {
        let entry =
            Entry::new(KEYRING_SERVICE, key).map_err(|e| AuthError::Keyring(e.to_string()))?;
        match entry.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(AuthError::Keyring(err.to_string())),
        }
    }

    fn delete_secret(&self, key: &str) -> AuthResult<()> {
        let entry =
            Entry::new(KEYRING_SERVICE, key).map_err(|e| AuthError::Keyring(e.to_string()))?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(AuthError::Keyring(err.to_string())),
        }
    }
}

/// In-memory vault for deterministic unit tests without touching the host OS keyring.
#[derive(Debug, Default)]
pub struct MemoryVault {
    entries: Mutex<HashMap<String, String>>,
}

impl SecretVault for MemoryVault {
    fn set_secret(&self, key: &str, value: &str) -> AuthResult<()> {
        self.entries.lock().expect("vault lock").insert(key.to_string(), value.to_string());
        Ok(())
    }

    fn get_secret(&self, key: &str) -> AuthResult<Option<String>> {
        Ok(self.entries.lock().expect("vault lock").get(key).cloned())
    }

    fn delete_secret(&self, key: &str) -> AuthResult<()> {
        self.entries.lock().expect("vault lock").remove(key);
        Ok(())
    }
}
