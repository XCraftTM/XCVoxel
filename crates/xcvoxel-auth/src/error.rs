use thiserror::Error;

pub type AuthResult<T> = Result<T, AuthError>;

#[derive(Debug, Error)]
pub enum AuthError {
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
        "Microsoft accepted the sign-in, but Mojang has not approved this launcher's client ID yet (aka.ms/mce-reviewappid). Use an offline account until then."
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
