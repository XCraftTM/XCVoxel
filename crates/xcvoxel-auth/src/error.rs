use thiserror::Error;

pub type AuthResult<T> = Result<T, AuthError>;

pub const APP_NOT_APPROVED: &str = "Microsoft accepted the sign-in, but Mojang has not approved this launcher's client ID yet (aka.ms/mce-reviewappid)";
pub const NO_LICENSE: &str = "this Microsoft account does not own Minecraft: Java Edition";
pub const SIGN_IN_EXPIRED: &str = "the sign-in has expired; please sign in again";
pub const NO_PLAYER_NAME: &str = "this account owns Minecraft: Java Edition, but has no player name yet; choose one on minecraft.net";
pub const BROWSER_REDIRECT_UNCONFIGURED: &str = "browser sign-in is not enabled on this Microsoft app registration yet (missing http://localhost redirect URI); use the code or QR sign-in instead";

#[derive(Debug, Error)]
pub enum AuthError {
    #[error("no active account selected; add or select an account first")]
    NoActiveAccount,

    #[error("account '{0}' not found")]
    AccountNotFound(String),

    #[error("{SIGN_IN_EXPIRED}")]
    ReauthRequired,

    #[error("Microsoft device code flow expired before completion")]
    DeviceCodeExpired,

    #[error("Microsoft sign-in was declined by the user")]
    DeviceCodeDeclined,

    #[error("{BROWSER_REDIRECT_UNCONFIGURED}")]
    BrowserRedirectNotConfigured,

    #[error("browser sign-in timed out before Microsoft redirected back")]
    BrowserSignInTimeout,

    #[error("browser sign-in failed: {0}")]
    BrowserSignInFailed(String),

    #[error("Xbox Live error ({code}): {message}")]
    XboxLive { code: u64, message: String },

    #[error("{APP_NOT_APPROVED}")]
    AppNotApproved,

    #[error("{NO_LICENSE}")]
    NoMinecraftLicense,

    #[error("{NO_PLAYER_NAME}")]
    NoPlayerName,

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

impl AuthError {
    /// Whether nobody could be asked: there is no connection, or the server is down or has too
    /// much to do. It says nothing about the account.
    pub(crate) fn is_outage(&self) -> bool {
        match self {
            Self::Http(err) => err.is_connect() || err.is_timeout() || err.is_request(),
            Self::HttpStatus { status, .. } => *status == 429 || *status >= 500,
            _ => false,
        }
    }
}
