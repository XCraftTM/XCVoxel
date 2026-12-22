use thiserror::Error;

pub type AuthResult<T> = Result<T, AuthError>;

#[derive(Debug, Error)]
pub enum AuthError {
    #[error(
        "Microsoft sign-in requires an Azure Client ID. Configure one in Settings -> Accounts (or build with XCVOXEL_MSA_CLIENT_ID), or add an Offline account."
    )]
    MissingMsaClientId,

    #[error("invalid username '{0}': expected 1-16 characters")]
    InvalidUsername(String),

    #[error("no active account selected; add or select an account first")]
    NoActiveAccount,

    #[error("account '{0}' not found")]
    AccountNotFound(String),

    #[error("stored session expired and no refresh token is available; please sign in again")]
    ReauthRequired,

    #[error("Microsoft device code flow expired before completion")]
    DeviceCodeExpired,

    #[error("Microsoft sign-in was declined by the user")]
    DeviceCodeDeclined,

    #[error("Xbox Live error ({code}): {message}")]
    XboxLive { code: u64, message: String },

    #[error(
        "Minecraft Services rejected this app registration (HTTP 403). Official Minecraft OAuth approval (aka.ms/mce-reviewappid) is required for the configured Azure Client ID."
    )]
    AppNotApproved,

    #[error("this Microsoft account does not own Minecraft: Java Edition")]
    NoMinecraftLicense,

    #[error("HTTP authentication request failed: {0}")]
    Http(#[from] reqwest::Error),

    #[error("authentication endpoint returned HTTP {status}: {body}")]
    HttpStatus { status: u16, body: String },

    #[error("OS keyring error: {0}")]
    Keyring(String),

    #[error("account storage error: {0}")]
    Core(#[from] xcvoxel_core::CoreError),

    #[error("failed to parse accounts file: {0}")]
    Json(#[from] serde_json::Error),
}
