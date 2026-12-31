use std::collections::HashMap;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use url::Url;
use uuid::Uuid;

use crate::error::{AuthError, AuthResult};

const MSA_AUTHORIZE_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize";
const MSA_DEVICE_CODE_URL: &str =
    "https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode";
const MSA_TOKEN_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/token";
const BROWSER_AUTH_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const MAX_CALLBACK_REQUEST_BYTES: usize = 16 * 1024;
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
    /// Page on which the user enters the code. `?otc=` with the code would fill it in, but Microsoft
    /// refuses that for this launcher: "users are not permitted to consent".
    pub verification_uri: String,
    pub expires_in: u64,
    #[serde(default = "default_interval")]
    pub interval: u64,
    #[serde(default)]
    pub message: String,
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

/// Localized texts rendered in the browser tab after Microsoft redirects back to localhost.
#[derive(Debug, Clone)]
pub struct BrowserCallbackPage {
    pub ok_title: String,
    pub ok_body: String,
    pub err_title: String,
    pub err_body: String,
}

impl Default for BrowserCallbackPage {
    fn default() -> Self {
        Self {
            ok_title: "Signed in to XCVoxel".into(),
            ok_body: "You can close this tab and return to XCVoxel.".into(),
            err_title: "Sign-in did not finish".into(),
            err_body: "Return to XCVoxel for details or try signing in with a code.".into(),
        }
    }
}

/// Active RFC 8252 loopback listener waiting for Microsoft OAuth2 PKCE callback on `localhost`.
pub struct BrowserAuthListener {
    authorize_url: String,
    redirect_uri: String,
    listener: TcpListener,
    state: String,
    code_verifier: String,
}

impl BrowserAuthListener {
    pub fn authorize_url(&self) -> &str {
        &self.authorize_url
    }

    pub fn redirect_uri(&self) -> &str {
        &self.redirect_uri
    }

    /// Wait for the browser callback, verify CSRF `state`, and exchange the authorization code
    /// using PKCE for Microsoft OAuth2 tokens.
    pub async fn complete(
        self,
        http: &reqwest::Client,
        client_id: &str,
        page: &BrowserCallbackPage,
    ) -> AuthResult<MsaTokenResponse> {
        let redirect_uri = self.redirect_uri.clone();
        let code_verifier = self.code_verifier.clone();
        let code = self.wait_for_code(page).await?;
        exchange_authorization_code_at(
            http,
            MSA_TOKEN_URL,
            client_id,
            &code,
            &redirect_uri,
            &code_verifier,
        )
        .await
    }

    async fn wait_for_code(self, page: &BrowserCallbackPage) -> AuthResult<String> {
        let deadline = tokio::time::Instant::now() + BROWSER_AUTH_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(AuthError::BrowserSignInTimeout);
            }
            let (mut stream, _) = tokio::time::timeout(remaining, self.listener.accept())
                .await
                .map_err(|_| AuthError::BrowserSignInTimeout)?
                .map_err(|err| AuthError::BrowserSignInFailed(err.to_string()))?;

            let Some(target) = read_http_target(&mut stream).await else {
                continue;
            };
            let query: HashMap<String, String> = Url::parse(&format!("http://localhost{target}"))
                .map(|url| url.query_pairs().into_owned().collect())
                .unwrap_or_default();
            // Browsers look for an icon, and other programs try open ports. Only Microsoft's
            // answer knows the state, so everything else must not end the sign-in.
            if query.get("state") != Some(&self.state) {
                let _ = stream
                    .write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await;
                let _ = stream.shutdown().await;
                continue;
            }

            if let Some(err_code) = query.get("error") {
                let detail = query.get("error_description").unwrap_or(err_code);
                let _ =
                    write_html_response(&mut stream, 200, &page.err_title, &page.err_body, false)
                        .await;
                return Err(classify_oauth_callback_error(err_code, detail));
            }

            if let Some(code) = query.get("code").filter(|code| !code.is_empty()) {
                let _ = write_html_response(&mut stream, 200, &page.ok_title, &page.ok_body, true)
                    .await;
                return Ok(code.clone());
            }

            let _ =
                write_html_response(&mut stream, 400, &page.err_title, &page.err_body, false).await;
        }
    }
}

/// Start Microsoft OAuth2 PKCE loopback authentication on an ephemeral `127.0.0.1` port.
pub async fn start_browser_auth(client_id: &str) -> AuthResult<BrowserAuthListener> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|err| AuthError::BrowserSignInFailed(err.to_string()))?;
    let port = listener
        .local_addr()
        .map_err(|err| AuthError::BrowserSignInFailed(err.to_string()))?
        .port();
    let redirect_uri = format!("http://localhost:{port}");

    let mut verifier_bytes = [0u8; 32];
    getrandom::fill(&mut verifier_bytes)
        .map_err(|err| AuthError::BrowserSignInFailed(err.to_string()))?;
    let code_verifier = URL_SAFE_NO_PAD.encode(verifier_bytes);
    let code_challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(code_verifier.as_bytes()));

    let mut state_bytes = [0u8; 16];
    getrandom::fill(&mut state_bytes)
        .map_err(|err| AuthError::BrowserSignInFailed(err.to_string()))?;
    let state = URL_SAFE_NO_PAD.encode(state_bytes);

    let authorize_url = Url::parse_with_params(
        MSA_AUTHORIZE_URL,
        &[
            ("client_id", client_id),
            ("response_type", "code"),
            ("redirect_uri", redirect_uri.as_str()),
            ("response_mode", "query"),
            ("scope", MSA_SCOPE),
            ("code_challenge", code_challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("state", state.as_str()),
            ("prompt", "select_account"),
        ],
    )
    .map_err(|err| AuthError::BrowserSignInFailed(err.to_string()))?
    .to_string();

    Ok(BrowserAuthListener { authorize_url, redirect_uri, listener, state, code_verifier })
}

async fn exchange_authorization_code_at(
    http: &reqwest::Client,
    token_url: &str,
    client_id: &str,
    code: &str,
    redirect_uri: &str,
    code_verifier: &str,
) -> AuthResult<MsaTokenResponse> {
    let resp = http
        .post(token_url)
        .form(&[
            ("client_id", client_id),
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect_uri),
            ("code_verifier", code_verifier),
            ("scope", MSA_SCOPE),
        ])
        .send()
        .await?;

    let status = resp.status();
    if status.is_success() {
        return Ok(resp.json().await?);
    }
    let body = resp.text().await.unwrap_or_default();
    if looks_like_redirect_unconfigured(&body) {
        return Err(AuthError::BrowserRedirectNotConfigured);
    }
    Err(AuthError::HttpStatus { status: status.as_u16(), body })
}

fn classify_oauth_callback_error(error: &str, description: &str) -> AuthError {
    if matches!(error, "access_denied" | "authorization_declined") {
        return AuthError::DeviceCodeDeclined;
    }
    if looks_like_redirect_unconfigured(description) || looks_like_redirect_unconfigured(error) {
        return AuthError::BrowserRedirectNotConfigured;
    }
    AuthError::BrowserSignInFailed(if description.is_empty() {
        error.to_string()
    } else {
        description.to_string()
    })
}

fn looks_like_redirect_unconfigured(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("aadsts50011")
        || lower.contains("aadsts7000218")
        || lower.contains("reply url")
        || (lower.contains("redirect")
            && (lower.contains("mismatch") || lower.contains("not match")))
}

async fn read_http_target(stream: &mut tokio::net::TcpStream) -> Option<String> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    let read_result = tokio::time::timeout(Duration::from_secs(5), async {
        while buf.len() < MAX_CALLBACK_REQUEST_BYTES {
            let n = stream.read(&mut chunk).await.ok()?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.windows(2).any(|w| w == b"\n\n") {
                break;
            }
        }
        Some(())
    })
    .await
    .ok()
    .flatten();
    read_result?;
    let text = String::from_utf8_lossy(&buf);
    let first_line = text.lines().next()?;
    let mut parts = first_line.split_whitespace();
    let method = parts.next()?;
    if !method.eq_ignore_ascii_case("GET") {
        return None;
    }
    parts.next().map(str::to_string)
}

fn escape_html(raw: &str) -> String {
    raw.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

async fn write_html_response(
    stream: &mut tokio::net::TcpStream,
    status: u16,
    title: &str,
    body: &str,
    ok: bool,
) -> std::io::Result<()> {
    let accent = if ok { "#00D8F0" } else { "#F2647E" };
    let title = escape_html(title);
    let body = escape_html(body);
    let html = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{title}</title>\
         <style>body{{margin:0;min-height:100vh;display:grid;place-items:center;\
         background:#0A111A;color:#E9F2FA;font:16px/1.5 -apple-system,Segoe UI,sans-serif;}}\
         .card{{max-width:440px;padding:32px;border-radius:12px;background:#192638;\
         border:1px solid rgba(156,200,232,.18);text-align:center;}}\
         h1{{margin:0 0 10px;font-size:20px;color:{accent};}}p{{margin:0;color:#A9BBCD;}}</style>\
         </head><body><div class=\"card\"><h1>{title}</h1><p>{body}</p></div></body></html>"
    );
    let reason = if status == 200 { "OK" } else { "Bad Request" };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{html}",
        html.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.shutdown().await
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
    poll_device_code_at(http, MSA_TOKEN_URL, client_id, prompt).await
}

async fn poll_device_code_at(
    http: &reqwest::Client,
    token_url: &str,
    client_id: &str,
    prompt: &DeviceCodePrompt,
) -> AuthResult<MsaTokenResponse> {
    let mut interval_secs = prompt.interval.max(2);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(prompt.expires_in.max(60));

    while tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_secs(interval_secs)).await;

        let sent = http
            .post(token_url)
            .form(&[
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ("client_id", client_id),
                ("device_code", prompt.device_code.as_str()),
            ])
            .send()
            .await;
        // The code stays valid, and the user may be entering it on another device right now.
        let resp = match sent.map_err(AuthError::from) {
            Err(err) if err.is_outage() => continue,
            sent => sent?,
        };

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
        let err = AuthError::HttpStatus { status, body };
        if !err.is_outage() {
            return Err(err);
        }
    }

    Err(AuthError::DeviceCodeExpired)
}

/// Refresh an existing Microsoft OAuth2 token silently using the stored refresh token.
pub async fn refresh_msa_token(
    http: &reqwest::Client,
    client_id: &str,
    refresh_token: &str,
) -> AuthResult<MsaTokenResponse> {
    refresh_msa_token_at(http, MSA_TOKEN_URL, client_id, refresh_token).await
}

async fn refresh_msa_token_at(
    http: &reqwest::Client,
    token_url: &str,
    client_id: &str,
    refresh_token: &str,
) -> AuthResult<MsaTokenResponse> {
    let resp = http
        .post(token_url)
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
        // Too old, taken back by the user, or Microsoft wants the password once more.
        if let Ok(OAuthErrorBody { error }) = serde_json::from_str(&body)
            && matches!(error.as_str(), "invalid_grant" | "interaction_required")
        {
            return Err(AuthError::ReauthRequired);
        }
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
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    #[test]
    fn maps_known_xsts_errors_cleanly() {
        let err = map_xsts_error(2148916233, "");
        assert!(err.to_string().contains("Xbox profile"));

        let child = map_xsts_error(2148916238, "");
        assert!(child.to_string().contains("Family"));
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

    #[tokio::test]
    async fn browser_pkce_loopback_only_listens_to_requests_with_its_state() {
        let listener = start_browser_auth("test-client").await.expect("start listener");
        let auth_url = Url::parse(listener.authorize_url()).expect("authorize url");
        let params: std::collections::HashMap<_, _> = auth_url.query_pairs().into_owned().collect();
        assert_eq!(params.get("code_challenge_method").map(String::as_str), Some("S256"));
        let state = params.get("state").expect("state").clone();
        let redirect = listener.redirect_uri().to_string();

        let page = BrowserCallbackPage::default();
        let wait_task = tokio::spawn(async move { listener.wait_for_code(&page).await });

        let http = reqwest::Client::new();
        for stray in ["favicon.ico", "", "?code=EVIL&state=wrong-state", "?error=access_denied"] {
            let answer = http.get(format!("{redirect}/{stray}")).send().await.expect(stray);
            assert_eq!(answer.status(), 404, "{stray}");
        }

        // Real callback with matching state succeeds and renders HTML.
        let ok = http
            .get(format!("{redirect}/?code=AUTH_CODE_123&state={state}"))
            .send()
            .await
            .expect("callback");
        assert_eq!(ok.status(), 200);
        let html = ok.text().await.expect("html");
        assert!(html.contains("XCVoxel"));

        let code = wait_task.await.expect("join").expect("code");
        assert_eq!(code, "AUTH_CODE_123");
    }

    #[tokio::test]
    async fn browser_pkce_detects_missing_entra_redirect_uri() {
        let listener = start_browser_auth("test-client").await.expect("start listener");
        let (redirect, state) = (listener.redirect_uri().to_string(), listener.state.clone());
        let page = BrowserCallbackPage::default();
        let wait_task = tokio::spawn(async move { listener.wait_for_code(&page).await });

        let http = reqwest::Client::new();
        let _ = http
            .get(format!(
                "{redirect}/?state={state}&error=invalid_request&error_description=AADSTS50011%3A+The+redirect+URI+does+not+match"
            ))
            .send()
            .await
            .expect("callback");

        let err = wait_task.await.expect("join").unwrap_err();
        assert!(matches!(err, AuthError::BrowserRedirectNotConfigured));
    }

    /// Answers of a token endpoint, one after the other. The last one stays.
    async fn token_endpoint(answers: &[(u16, &str)]) -> MockServer {
        let server = MockServer::start().await;
        for (ix, (status, body)) in answers.iter().enumerate() {
            let is_last = ix + 1 == answers.len();
            Mock::given(method("POST"))
                .respond_with(ResponseTemplate::new(*status).set_body_string(*body))
                .up_to_n_times(if is_last { u64::MAX } else { 1 })
                .mount(&server)
                .await;
        }
        server
    }

    const TOKENS: &str = r#"{ "access_token": "a", "refresh_token": "r", "expires_in": 3600 }"#;

    #[tokio::test]
    async fn waiting_for_the_code_survives_a_short_outage() {
        let server = token_endpoint(&[(503, "<html>"), (200, TOKENS)]).await;
        let prompt = DeviceCodePrompt {
            device_code: "device".into(),
            user_code: "user".into(),
            verification_uri: String::new(),
            expires_in: 900,
            interval: 2,
            message: String::new(),
        };
        let gone = std::net::TcpListener::bind("127.0.0.1:0").expect("port");
        let nowhere = format!("http://{}", gone.local_addr().expect("address"));
        drop(gone);
        let http = reqwest::Client::new();
        let refused = http.post(nowhere).send().await.expect_err("nobody listens");
        assert!(AuthError::from(refused).is_outage());

        let tokens = poll_device_code_at(&http, &server.uri(), "client", &prompt).await;
        assert_eq!(tokens.expect("tokens").access_token, "a");
    }

    #[tokio::test]
    async fn an_expired_sign_in_is_told_from_an_outage() {
        let http = reqwest::Client::new();
        let renew = async |status, body| {
            let server = token_endpoint(&[(status, body)]).await;
            refresh_msa_token_at(&http, &server.uri(), "client", "old").await.map(|_| ())
        };
        let expired = r#"{ "error": "invalid_grant", "error_description": "AADSTS70000" }"#;
        assert!(matches!(renew(400, expired).await, Err(AuthError::ReauthRequired)));
        let asks = r#"{ "error": "interaction_required" }"#;
        assert!(matches!(renew(400, asks).await, Err(AuthError::ReauthRequired)));
        for (status, body, is_outage) in
            [(503, "<html>", true), (429, "", true), (400, r#"{ "error": "x" }"#, false)]
        {
            let err = renew(status, body).await.expect_err("no tokens");
            assert_eq!(err.is_outage(), is_outage, "{err}");
        }
        for err in
            [AuthError::ReauthRequired, AuthError::NoMinecraftLicense, AuthError::AppNotApproved]
        {
            assert!(!err.is_outage(), "{err}");
        }
        renew(200, TOKENS).await.expect("tokens");
    }
}
