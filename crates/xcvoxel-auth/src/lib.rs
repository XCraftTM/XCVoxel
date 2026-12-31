//! Sign-in with Microsoft (device code, Xbox Live, XSTS, Minecraft services), the check that an
//! account owns the game, and secrets in the keyring of the system. There is no way to play
//! without such an account.

pub mod error;
pub mod msa;
pub mod profile;
pub mod store;
pub mod vault;

pub use error::{
    APP_NOT_APPROVED, AuthError, AuthResult, BROWSER_REDIRECT_UNCONFIGURED, NO_LICENSE,
    NO_PLAYER_NAME, SIGN_IN_EXPIRED,
};
pub use msa::{
    BrowserAuthListener, BrowserCallbackPage, CompletedMinecraftAuth, DeviceCodePrompt,
    MsaTokenResponse, complete_minecraft_auth, msa_client_id, poll_device_code, refresh_msa_token,
    start_browser_auth, start_device_code,
};
pub use profile::{PlayerProfile, ProfileCape, ProfileSkin};
pub use store::{AccountManager, AccountRecord, LaunchAuth};
pub use vault::{MemoryVault, OsKeyringVault, SecretVault};
