//! Modular authentication subsystem supporting Microsoft OAuth2 (Device Code + XBL/XSTS/MC),
//! standard Offline accounts, and OS Keyring secret storage.

pub mod error;
pub mod msa;
pub mod offline;
pub mod profile;
pub mod store;
pub mod vault;

pub use error::{AuthError, AuthResult};
pub use msa::{
    CompletedMinecraftAuth, DeviceCodePrompt, MsaTokenResponse, complete_minecraft_auth,
    poll_device_code, refresh_msa_token, resolve_msa_client_id, start_device_code,
};
pub use offline::{offline_launch_auth, offline_uuid};
pub use profile::{PlayerProfile, ProfileCape, ProfileSkin};
pub use store::{AccountKind, AccountManager, AccountRecord, LaunchAuth};
pub use vault::{MemoryVault, OsKeyringVault, SecretVault};
