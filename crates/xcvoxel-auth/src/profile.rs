//! The player's skins and capes at Minecraft Services.

use reqwest::multipart::{Form, Part};
use serde::Deserialize;
use serde_json::json;

use crate::error::{AuthError, AuthResult};

const PROFILE_URL: &str = "https://api.minecraftservices.com/minecraft/profile";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PlayerProfile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub skins: Vec<ProfileSkin>,
    #[serde(default)]
    pub capes: Vec<ProfileCape>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ProfileSkin {
    pub url: String,
    #[serde(default)]
    pub state: String,
    /// `CLASSIC` or `SLIM`.
    #[serde(default)]
    pub variant: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ProfileCape {
    pub id: String,
    pub url: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub alias: String,
}

impl PlayerProfile {
    pub fn active_skin(&self) -> Option<&ProfileSkin> {
        self.skins.iter().find(|skin| skin.state == "ACTIVE")
    }

    pub fn active_cape(&self) -> Option<&ProfileCape> {
        self.capes.iter().find(|cape| cape.state == "ACTIVE")
    }
}

async fn send(request: reqwest::RequestBuilder, token: &str) -> AuthResult<PlayerProfile> {
    let response = request.bearer_auth(token).send().await?;
    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Err(AuthError::ReauthRequired);
    }
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        return Err(AuthError::HttpStatus { status: status.as_u16(), body });
    }
    Ok(response.json().await?)
}

pub async fn fetch_profile(http: &reqwest::Client, token: &str) -> AuthResult<PlayerProfile> {
    send(http.get(PROFILE_URL), token).await
}

/// Upload a skin and wear it. Returns the changed profile.
pub async fn upload_skin(
    http: &reqwest::Client,
    token: &str,
    png: Vec<u8>,
    slim: bool,
) -> AuthResult<PlayerProfile> {
    let file = Part::bytes(png).file_name("skin.png").mime_str("image/png")?;
    let form =
        Form::new().text("variant", if slim { "slim" } else { "classic" }).part("file", file);
    send(http.post(format!("{PROFILE_URL}/skins")).multipart(form), token).await
}

/// Wear one of the account's capes, or none.
pub async fn set_cape(
    http: &reqwest::Client,
    token: &str,
    cape_id: Option<&str>,
) -> AuthResult<PlayerProfile> {
    let url = format!("{PROFILE_URL}/capes/active");
    let request = match cape_id {
        Some(id) => http.put(url).json(&json!({ "capeId": id })),
        None => http.delete(url),
    };
    send(request, token).await
}
