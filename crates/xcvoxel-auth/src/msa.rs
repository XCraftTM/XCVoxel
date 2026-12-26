use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::error::{AuthError, AuthResult};

const MSA_DEVICE_CODE_URL: &str =
    "https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode";
const MSA_TOKEN_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/token";
const XBL_AUTH_URL: &str = "https://user.auth.xboxlive.com/user/authenticate";
const XSTS_AUTH_URL: &str = "https://xsts.auth.xboxlive.com/xsts/authorize";
const MC_XBOX_LOGIN_URL: &str = "https://api.minecraftservices.com/authentication/login_with_xbox";
/// Unlike `entitlements/mcstore`, this one also knows Game Pass.
const MC_LICENSE_URL: &str = "https://api.minecraftservices.com/entitlements/license";
const MC_PROFILE_URL: &str = "https://api.minecraftservices.com/minecraft/profile";
const MSA_SCOPE: &str = "XboxLive.signin offline_access";

/// XCVoxel's own Entra ID app. A client ID names an app and is public by design: this app is a
/// public client without a secret. Forks have to register their own.
const DEFAULT_CLIENT_ID: &str = "6faaee1e-21de-4945-95f4-c56e1322816d";

/// The client ID to sign in with: the one given at build time in `XCVOXEL_MSA_CLIENT_ID`, else
/// XCVoxel's own.
pub fn msa_client_id() -> &'static str {
    option_env!("XCVOXEL_MSA_CLIENT_ID").filter(|id| !id.is_empty()).unwrap_or(DEFAULT_CLIENT_ID)
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DeviceCodePrompt {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    #[serde(default = "default_interval")]
    pub interval: u64,
    #[serde(default)]
    pub message: String,
}

impl DeviceCodePrompt {
    /// Address of the page to sign in on, with the code already filled in where that is possible.
    pub fn link(&self) -> String {
        let page = &self.verification_uri;
        if page == "https://www.microsoft.com/link" {
            format!("{page}?otc={}", self.user_code)
        } else {
            page.clone()
        }
    }
}

fn default_interval() -> u64 {
    5
}

#[derive(Debug, Clone, Deserialize)]
pub struct MsaTokenResponse {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_in: i64,
}

#[derive(Debug, Clone)]
pub struct CompletedMinecraftAuth {
    pub username: String,
    pub uuid: String,
    pub mc_access_token: String,
    pub mc_expires_in: i64,
    pub skin_url: Option<String>,
}

/// Begin Microsoft OAuth2 Device Code authentication.
pub async fn start_device_code(
    http: &reqwest::Client,
    client_id: &str,
) -> AuthResult<DeviceCodePrompt> {
    let resp = http
        .post(MSA_DEVICE_CODE_URL)
        .form(&[("client_id", client_id), ("scope", MSA_SCOPE)])
        .send()
        .await?;

    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(AuthError::HttpStatus { status: status.as_u16(), body });
    }
    Ok(resp.json().await?)
}

#[derive(Debug, Deserialize)]
struct OAuthErrorBody {
    error: String,
}

/// Poll Microsoft's token endpoint until the user completes device code sign-in or it expires.
pub async fn poll_device_code(
    http: &reqwest::Client,
    client_id: &str,
    prompt: &DeviceCodePrompt,
) -> AuthResult<MsaTokenResponse> {
    let mut interval_secs = prompt.interval.max(2);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(prompt.expires_in.max(60));

    while tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_secs(interval_secs)).await;

        let resp = http
            .post(MSA_TOKEN_URL)
            .form(&[
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ("client_id", client_id),
                ("device_code", prompt.device_code.as_str()),
            ])
            .send()
            .await?;

        if resp.status().is_success() {
            return Ok(resp.json().await?);
        }

        let status = resp.status().as_u16();
        let body = resp.text().await.unwrap_or_default();
        if let Ok(err) = serde_json::from_str::<OAuthErrorBody>(&body) {
            match err.error.as_str() {
                "authorization_pending" => continue,
                "slow_down" => {
                    interval_secs += 5;
                    continue;
                }
                "expired_token" => return Err(AuthError::DeviceCodeExpired),
                "access_denied" | "authorization_declined" => {
                    return Err(AuthError::DeviceCodeDeclined);
                }
                _ => return Err(AuthError::HttpStatus { status, body }),
            }
        }
        return Err(AuthError::HttpStatus { status, body });
    }

    Err(AuthError::DeviceCodeExpired)
}

/// Refresh an existing Microsoft OAuth2 token silently using the stored refresh token.
pub async fn refresh_msa_token(
    http: &reqwest::Client,
    client_id: &str,
    refresh_token: &str,
) -> AuthResult<MsaTokenResponse> {
    let resp = http
        .post(MSA_TOKEN_URL)
        .form(&[
            ("client_id", client_id),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("scope", MSA_SCOPE),
        ])
        .send()
        .await?;

    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(AuthError::HttpStatus { status: status.as_u16(), body });
    }
    Ok(resp.json().await?)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct XboxAuthResponse {
    token: String,
    display_claims: XboxDisplayClaims,
}

#[derive(Debug, Deserialize)]
struct XboxDisplayClaims {
    xui: Vec<XboxXui>,
}

#[derive(Debug, Deserialize)]
struct XboxXui {
    uhs: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct XstsErrorBody {
    #[serde(default)]
    x_err: u64,
    #[serde(default)]
    message: String,
}

#[derive(Debug, Deserialize)]
struct McLoginResponse {
    access_token: String,
    expires_in: i64,
}

/// What an account may play.
#[derive(Debug, Deserialize)]
struct McLicenses {
    #[serde(default)]
    items: Vec<McLicense>,
}

#[derive(Debug, Deserialize)]
struct McLicense {
    name: String,
}

impl McLicenses {
    /// `product_minecraft` would leave out Game Pass.
    fn include_java_edition(&self) -> bool {
        self.items.iter().any(|item| item.name == "game_minecraft")
    }
}

#[derive(Debug, Deserialize)]
struct McProfileResponse {
    id: String,
    name: String,
    #[serde(default)]
    skins: Vec<McSkin>,
}

#[derive(Debug, Deserialize)]
struct McSkin {
    state: Option<String>,
    url: String,
}

/// Exchange a Microsoft OAuth2 access token through Xbox Live -> XSTS -> Minecraft Services, make
/// sure that the account owns Minecraft: Java Edition, and load its profile.
pub async fn complete_minecraft_auth(
    http: &reqwest::Client,
    msa_access_token: &str,
) -> AuthResult<CompletedMinecraftAuth> {
    // 1. Xbox Live (XBL)
    let xbl_payload = json!({
        "Properties": {
            "AuthMethod": "RPS",
            "SiteName": "user.auth.xboxlive.com",
            "RpsTicket": format!("d={msa_access_token}"),
        },
        "RelyingParty": "http://auth.xboxlive.com",
        "TokenType": "JWT"
    });
    let xbl_resp = http
        .post(XBL_AUTH_URL)
        .header("Accept", "application/json")
        .json(&xbl_payload)
        .send()
        .await?;
    if !xbl_resp.status().is_success() {
        let status = xbl_resp.status().as_u16();
        let body = xbl_resp.text().await.unwrap_or_default();
        return Err(AuthError::HttpStatus { status, body });
    }
    let xbl: XboxAuthResponse = xbl_resp.json().await?;
    let uhs = xbl
        .display_claims
        .xui
        .into_iter()
        .next()
        .map(|x| x.uhs)
        .ok_or_else(|| AuthError::XboxLive { code: 0, message: "missing user hash".into() })?;

    // 2. XSTS
    let xsts_payload = json!({
        "Properties": {
            "SandboxId": "RETAIL",
            "UserTokens": [xbl.token],
        },
        "RelyingParty": "rp://api.minecraftservices.com/",
        "TokenType": "JWT"
    });
    let xsts_resp = http
        .post(XSTS_AUTH_URL)
        .header("Accept", "application/json")
        .json(&xsts_payload)
        .send()
        .await?;
    if !xsts_resp.status().is_success() {
        let status = xsts_resp.status().as_u16();
        let body = xsts_resp.text().await.unwrap_or_default();
        if let Ok(xerr) = serde_json::from_str::<XstsErrorBody>(&body)
            && xerr.x_err != 0
        {
            return Err(map_xsts_error(xerr.x_err, &xerr.message));
        }
        return Err(AuthError::HttpStatus { status, body });
    }
    let xsts: XboxAuthResponse = xsts_resp.json().await?;

    // 3. Minecraft Services login_with_xbox
    let mc_payload = json!({
        "identityToken": format!("XBL3.0 x={uhs};{}", xsts.token)
    });
    let mc_resp = http.post(MC_XBOX_LOGIN_URL).json(&mc_payload).send().await?;
    if mc_resp.status() == reqwest::StatusCode::FORBIDDEN {
        return Err(AuthError::AppNotApproved);
    }
    if !mc_resp.status().is_success() {
        let status = mc_resp.status().as_u16();
        let body = mc_resp.text().await.unwrap_or_default();
        return Err(AuthError::HttpStatus { status, body });
    }
    let mc_login: McLoginResponse = mc_resp.json().await?;

    // 4. Does the account own the game?
    let license_resp = http
        .get(MC_LICENSE_URL)
        .query(&[("requestId", Uuid::new_v4().to_string())])
        .bearer_auth(&mc_login.access_token)
        .send()
        .await?;
    if !license_resp.status().is_success() {
        let status = license_resp.status().as_u16();
        let body = license_resp.text().await.unwrap_or_default();
        return Err(AuthError::HttpStatus { status, body });
    }
    if !license_resp.json::<McLicenses>().await?.include_java_edition() {
        return Err(AuthError::NoMinecraftLicense);
    }

    // 5. The player
    let profile_resp = http.get(MC_PROFILE_URL).bearer_auth(&mc_login.access_token).send().await?;
    if profile_resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(AuthError::NoPlayerName);
    }
    if !profile_resp.status().is_success() {
        let status = profile_resp.status().as_u16();
        let body = profile_resp.text().await.unwrap_or_default();
        return Err(AuthError::HttpStatus { status, body });
    }
    let profile: McProfileResponse = profile_resp.json().await?;
    let formatted_uuid =
        Uuid::parse_str(&profile.id).map(|u| u.hyphenated().to_string()).unwrap_or(profile.id);
    let skin_url = profile
        .skins
        .iter()
        .find(|s| s.state.as_deref() == Some("ACTIVE"))
        .or_else(|| profile.skins.first())
        .map(|s| s.url.clone());

    Ok(CompletedMinecraftAuth {
        username: profile.name,
        uuid: formatted_uuid,
        mc_access_token: mc_login.access_token,
        mc_expires_in: mc_login.expires_in,
        skin_url,
    })
}

pub fn map_xsts_error(code: u64, raw_message: &str) -> AuthError {
    let message = match code {
        2148916233 => {
            "This Microsoft account does not have an Xbox profile yet. Sign in to xbox.com once to create one."
                .to_string()
        }
        2148916235 => "Xbox Live is not available in this account's country or region.".to_string(),
        2148916236 | 2148916237 => {
            "This Microsoft account requires adult verification on xbox.com.".to_string()
        }
        2148916238 => {
            "This account is a child account and must be added to a Microsoft Family group."
                .to_string()
        }
        _ => {
            if raw_message.is_empty() {
                "Xbox Live authentication rejected".to_string()
            } else {
                raw_message.to_string()
            }
        }
    };
    AuthError::XboxLive { code, message }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_known_xsts_errors_cleanly() {
        let err = map_xsts_error(2148916233, "");
        assert!(err.to_string().contains("Xbox profile"));

        let child = map_xsts_error(2148916238, "");
        assert!(child.to_string().contains("Family"));
    }

    #[test]
    fn the_link_brings_the_code_along() {
        let prompt = |page: &str| {
            let answer = format!(
                r#"{{ "device_code": "d", "user_code": "ABCD1234", "verification_uri": "{page}", "expires_in": 900 }}"#
            );
            serde_json::from_str::<DeviceCodePrompt>(&answer).expect("answer").link()
        };
        let page = "https://www.microsoft.com/link";
        assert_eq!(prompt(page), "https://www.microsoft.com/link?otc=ABCD1234");
        // Another page may not know that.
        assert_eq!(prompt("https://example.com/device"), "https://example.com/device");
    }

    #[test]
    fn only_java_edition_counts_as_owned() {
        for (items, owned) in [
            (r#"[{ "name": "product_minecraft" }, { "name": "game_minecraft" }]"#, true),
            (r#"[{ "name": "product_game_pass_pc" }, { "name": "game_minecraft" }]"#, true),
            (r#"[{ "name": "game_minecraft_bedrock" }]"#, false),
            ("[]", false),
        ] {
            let answer = format!(r#"{{ "items": {items}, "signature": "jwt" }}"#);
            let licenses: McLicenses = serde_json::from_str(&answer).expect("answer");
            assert_eq!(licenses.include_java_edition(), owned, "{items}");
        }
    }
}
