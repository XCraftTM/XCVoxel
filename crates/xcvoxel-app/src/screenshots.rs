//! Global screenshot gallery across all instances and optional direct image upload.

use std::fs;
use std::path::Path;

use base64::Engine as _;
use reqwest::header::{HeaderName, HeaderValue};
use reqwest::multipart::{Form, Part};
use serde_json::Value;
use tracing::warn;
use url::Url;
use xcvoxel_core::{InstanceOverview, Screenshot, ScreenshotUploadConfig, ScreenshotUploadKind};

use crate::error::{AppError, AppResult, blocking};
use crate::launcher::Launcher;

/// Where the key was when all services shared one.
const OLD_SECRET_KEY: &str = "screenshot_upload_secret";
const MAX_UPLOAD_BYTES: u64 = 25 * 1024 * 1024;
const IMGBB_ENDPOINT: &str = "https://api.imgbb.com/1/upload";
const IMGUR_ENDPOINT: &str = "https://api.imgur.com/3/image";

/// Where the key of a service is. Each has its own, so none gets that of another one. Your own
/// servers are told apart by their address.
fn secret_key(upload: &ScreenshotUploadConfig) -> Option<String> {
    let service = match upload.kind {
        ScreenshotUploadKind::None => return None,
        ScreenshotUploadKind::ImgBb => "imgbb".to_string(),
        ScreenshotUploadKind::Imgur => "imgur".to_string(),
        ScreenshotUploadKind::CustomHttp => {
            Url::parse(upload.endpoint_url.trim()).ok()?.origin().ascii_serialization()
        }
    };
    Some(format!("screenshot_upload:{service}"))
}

/// Addresses can contain keys, so they are no part of messages.
fn failed(err: reqwest::Error) -> AppError {
    let err = err.without_url();
    AppError::Other(format!("upload failed: {err}"))
}

/// A screenshot paired with the instance it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalScreenshot {
    pub instance_id: String,
    pub instance_name: String,
    pub shot: Screenshot,
}

impl Launcher {
    /// Collect all screenshots across every instance in the library, newest first.
    pub fn all_screenshots(&self) -> AppResult<Vec<GlobalScreenshot>> {
        let instances = self.db().list_instances()?;
        let mut all = Vec::new();
        for inst in instances {
            let game_dir = self.game_dir(&inst);
            for shot in InstanceOverview::scan(&game_dir).screenshots {
                all.push(GlobalScreenshot {
                    instance_id: inst.id.clone(),
                    instance_name: inst.name.clone(),
                    shot,
                });
            }
        }
        all.sort_by(|a, b| (b.shot.taken_at, &b.shot.path).cmp(&(a.shot.taken_at, &a.shot.path)));
        Ok(all)
    }

    /// The key for a service from the OS keyring.
    fn upload_secret(&self, upload: &ScreenshotUploadConfig) -> Option<String> {
        if let Err(err) = self.move_old_upload_secret() {
            warn!(%err, "could not move the key for screenshots");
        }
        self.secret(&secret_key(upload)?)
    }

    /// The one key there was belongs to the service that is set up now.
    fn move_old_upload_secret(&self) -> AppResult<()> {
        let Some(secret) = self.secret(OLD_SECRET_KEY) else { return Ok(()) };
        // Without a service, nobody knows whose key it is.
        if let Some(key) = secret_key(&self.config().screenshot_upload) {
            self.inner.vault.set_secret(&key, &secret)?;
        }
        Ok(self.inner.vault.delete_secret(OLD_SECRET_KEY)?)
    }

    /// Whether the key or token for a service is stored in the OS keyring.
    pub fn has_screenshot_upload_secret(&self, upload: &ScreenshotUploadConfig) -> bool {
        self.upload_secret(upload).is_some()
    }

    /// Remove the key or token for a service from the OS keyring.
    pub fn forget_screenshot_upload_secret(
        &self,
        upload: &ScreenshotUploadConfig,
    ) -> AppResult<()> {
        self.move_old_upload_secret()?;
        match secret_key(upload) {
            Some(key) => Ok(self.inner.vault.delete_secret(&key)?),
            None => Ok(()),
        }
    }

    /// Save which service is used, and a new key or token for it in the OS keyring. `None` keeps
    /// the one the service has.
    pub fn set_screenshot_upload(
        &self,
        upload: ScreenshotUploadConfig,
        secret: Option<&str>,
    ) -> AppResult<()> {
        self.move_old_upload_secret()?;
        if let Some(secret) = secret {
            let key = secret_key(&upload)
                .ok_or_else(|| AppError::Other("invalid upload endpoint URL".into()))?;
            self.inner.vault.set_secret(&key, secret)?;
        }
        let mut config = self.config();
        config.screenshot_upload = upload;
        self.save_config(&config)
    }

    /// Upload a screenshot using the user's configured endpoint and return its public URL.
    pub async fn upload_screenshot(&self, path: &Path) -> AppResult<String> {
        let upload = self.config().screenshot_upload;
        let secret = self.upload_secret(&upload);
        self.upload_screenshot_with(
            path,
            &upload,
            secret.as_deref(),
            IMGBB_ENDPOINT,
            IMGUR_ENDPOINT,
        )
        .await
    }

    async fn upload_screenshot_with(
        &self,
        path: &Path,
        upload: &ScreenshotUploadConfig,
        secret: Option<&str>,
        imgbb_endpoint: &str,
        imgur_endpoint: &str,
    ) -> AppResult<String> {
        if upload.kind == ScreenshotUploadKind::None {
            return Err(AppError::Other("screenshot upload is not configured".into()));
        }
        let owned = path.to_path_buf();
        let (file_name, bytes) = blocking(move || {
            let meta = fs::metadata(&owned).map_err(AppError::io(&owned))?;
            if meta.len() > MAX_UPLOAD_BYTES {
                return Err(AppError::Other("screenshot file is too large to upload".into()));
            }
            let bytes = fs::read(&owned).map_err(AppError::io(&owned))?;
            let name = owned
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "screenshot.png".to_string());
            Ok((name, bytes))
        })
        .await?;

        let mime = if bytes.starts_with(&[0xFF, 0xD8]) { "image/jpeg" } else { "image/png" };
        let http = self.net().raw_client();

        let (resp, json_path): (reqwest::Response, &str) = match upload.kind {
            ScreenshotUploadKind::None => unreachable!(),
            ScreenshotUploadKind::CustomHttp => {
                let endpoint = validate_endpoint(&upload.endpoint_url)?;
                let field = match upload.field_name.trim() {
                    "" => "file",
                    custom => custom,
                };
                let part = Part::bytes(bytes)
                    .file_name(file_name)
                    .mime_str(mime)
                    .map_err(|err| AppError::Other(err.to_string()))?;
                let form = Form::new().part(field.to_string(), part);
                let mut req = http.post(endpoint).multipart(form);
                if let Some(secret) = secret.filter(|s| !s.is_empty()) {
                    let header_name = match upload.auth_header_name.trim() {
                        "" => "Authorization",
                        custom => custom,
                    };
                    let name = HeaderName::from_bytes(header_name.as_bytes())
                        .map_err(|_| AppError::Other("invalid auth header name".into()))?;
                    let value = HeaderValue::from_str(secret)
                        .map_err(|_| AppError::Other("invalid auth header value".into()))?;
                    req = req.header(name, value);
                }
                let resp = req.send().await.map_err(failed)?;
                (resp, upload.response_json_path.as_str())
            }
            ScreenshotUploadKind::ImgBb => {
                let key = secret
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::Other("ImgBB API key is required".into()))?;
                let mut url = Url::parse(imgbb_endpoint)
                    .map_err(|_| AppError::Other("invalid ImgBB endpoint".into()))?;
                url.query_pairs_mut().append_pair("key", key);
                let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
                let form = Form::new().text("image", encoded);
                let resp = http.post(url).multipart(form).send().await.map_err(failed)?;
                (resp, "data.url")
            }
            ScreenshotUploadKind::Imgur => {
                let token = secret.filter(|s| !s.is_empty()).ok_or_else(|| {
                    AppError::Other("Imgur Client-ID or token is required".into())
                })?;
                let auth = if token.contains(' ') {
                    token.to_string()
                } else {
                    format!("Client-ID {token}")
                };
                let part = Part::bytes(bytes)
                    .file_name(file_name)
                    .mime_str(mime)
                    .map_err(|err| AppError::Other(err.to_string()))?;
                let form = Form::new().part("image", part);
                let resp = http
                    .post(imgur_endpoint)
                    .header("Authorization", auth)
                    .multipart(form)
                    .send()
                    .await
                    .map_err(failed)?;
                (resp, "data.link")
            }
        };

        let status = resp.status();
        let body = resp.text().await.map_err(failed)?;
        if !status.is_success() {
            return Err(AppError::Other(format!(
                "upload server returned HTTP {}",
                status.as_u16()
            )));
        }
        extract_upload_url(&body, json_path).ok_or_else(|| {
            AppError::Other("upload succeeded, but no image URL was found in the response".into())
        })
    }
}

fn validate_endpoint(raw: &str) -> AppResult<Url> {
    let url = Url::parse(raw.trim())
        .map_err(|_| AppError::Other("invalid upload endpoint URL".into()))?;
    let is_local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "::1"));
    if url.scheme() != "https" && !(url.scheme() == "http" && is_local) {
        return Err(AppError::Other("upload endpoint must use HTTPS".into()));
    }
    Ok(url)
}

/// Extract a returned image URL from either plain text or a JSON response body.
pub fn extract_upload_url(body: &str, json_path: &str) -> Option<String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        let path = json_path.trim();
        if !path.is_empty() {
            return lookup_json_url(&value, path);
        }
        for candidate in ["url", "link", "data.url", "data.link", "files.0.url", "files.0"] {
            if let Some(found) = lookup_json_url(&value, candidate) {
                return Some(found);
            }
        }
        return None;
    }
    is_http_url(trimmed).then(|| trimmed.to_string())
}

fn lookup_json_url(root: &Value, path: &str) -> Option<String> {
    let mut cur = root;
    for segment in path.split('.').filter(|s| !s.is_empty()) {
        cur = match cur {
            Value::Object(map) => map.get(segment)?,
            Value::Array(arr) => arr.get(segment.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    let text = cur.as_str()?.trim();
    is_http_url(text).then(|| text.to_string())
}

fn is_http_url(text: &str) -> bool {
    Url::parse(text).is_ok_and(|u| matches!(u.scheme(), "https" | "http") && u.has_host())
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};
    use xcvoxel_core::LauncherConfig;

    use super::*;
    use crate::instances::tests::{fabric, launcher};

    #[test]
    fn extracts_urls_from_json_paths_and_plain_text() {
        assert_eq!(
            extract_upload_url("https://img.example.com/abc.png\n", "").as_deref(),
            Some("https://img.example.com/abc.png")
        );
        let share_x = r#"{"files":[{"url":"https://cdn.example.com/1.png"}]}"#;
        assert_eq!(
            extract_upload_url(share_x, "").as_deref(),
            Some("https://cdn.example.com/1.png")
        );
        assert_eq!(
            extract_upload_url(share_x, "files.0.url").as_deref(),
            Some("https://cdn.example.com/1.png")
        );
        assert_eq!(
            extract_upload_url(r#"{"nested":{"img":"https://x.test/a.jpg"}}"#, "nested.img")
                .as_deref(),
            Some("https://x.test/a.jpg")
        );
        assert_eq!(extract_upload_url("not a url", ""), None);
    }

    #[test]
    fn aggregates_screenshots_across_all_instances_newest_first() {
        let (_tmp, launcher) = launcher();
        let a = launcher.create_instance(fabric("Alpha")).expect("alpha");
        let b = launcher.create_instance(fabric("Beta")).expect("beta");
        let dir_a = launcher.game_dir(&a).join("screenshots");
        let dir_b = launcher.game_dir(&b).join("screenshots");
        fs::create_dir_all(&dir_a).expect("dir a");
        fs::create_dir_all(&dir_b).expect("dir b");
        fs::write(dir_a.join("2026-01-01_10.00.00.png"), b"a").expect("shot a");
        fs::write(dir_b.join("2026-02-01_10.00.00.png"), b"b").expect("shot b");

        let all = launcher.all_screenshots().expect("all");
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].instance_name, "Beta");
        assert_eq!(all[1].instance_name, "Alpha");
    }

    #[test]
    fn every_service_has_its_own_key() {
        let (_tmp, launcher) = launcher();
        let with = |kind, address: &str| ScreenshotUploadConfig {
            kind,
            endpoint_url: address.into(),
            ..ScreenshotUploadConfig::default()
        };
        let imgbb = with(ScreenshotUploadKind::ImgBb, "");
        let imgur = with(ScreenshotUploadKind::Imgur, "");
        let own = with(ScreenshotUploadKind::CustomHttp, "https://a.example.org/upload");
        let other = with(ScreenshotUploadKind::CustomHttp, "https://b.example.org/upload");
        let secret = |upload: &ScreenshotUploadConfig| launcher.upload_secret(upload);

        // From before: one key, which belongs to the service in use.
        let config = LauncherConfig { screenshot_upload: imgbb.clone(), ..launcher.config() };
        launcher.save_config(&config).expect("config");
        launcher.inner.vault.set_secret(OLD_SECRET_KEY, "old").expect("secret");
        launcher.set_screenshot_upload(own.clone(), Some("mine")).expect("save");
        assert_eq!(launcher.secret(OLD_SECRET_KEY), None);
        assert_eq!(secret(&imgbb).as_deref(), Some("old"));
        assert_eq!(secret(&own).as_deref(), Some("mine"));
        assert_eq!((secret(&imgur), secret(&other)), (None, None));

        launcher.forget_screenshot_upload_secret(&imgbb).expect("forget");
        assert_eq!((secret(&imgbb), secret(&own).as_deref()), (None, Some("mine")));
        assert_eq!(launcher.config().screenshot_upload, own);
    }

    #[tokio::test]
    async fn errors_do_not_contain_the_key() {
        let (tmp, launcher) = launcher();
        let shot = tmp.path().join("shot.png");
        fs::write(&shot, "png").expect("write");
        let imgbb = ScreenshotUploadConfig {
            kind: ScreenshotUploadKind::ImgBb,
            ..ScreenshotUploadConfig::default()
        };
        // Nothing listens there.
        let nowhere = "http://127.0.0.1:9/upload";
        let result = launcher.upload_screenshot_with(&shot, &imgbb, Some("bb-key"), nowhere, "");
        let message = result.await.expect_err("no server").to_string();
        assert!(message.starts_with("upload failed") && !message.contains("bb-key"), "{message}");
    }

    #[tokio::test]
    async fn uploads_to_custom_http_imgbb_and_imgur() {
        let (tmp, launcher) = launcher();
        let server = MockServer::start().await;
        let shot = tmp.path().join("shot.png");
        fs::write(&shot, [0x89, b'P', b'N', b'G', 0, 1, 2]).expect("write");

        Mock::given(method("POST"))
            .and(path("/upload"))
            .and(header("X-Api-Key", "secret-token"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "result": { "link": "https://host.test/shot.png" } })),
            )
            .mount(&server)
            .await;

        let custom = ScreenshotUploadConfig {
            kind: ScreenshotUploadKind::CustomHttp,
            endpoint_url: format!("{}/upload", server.uri()),
            field_name: "image".into(),
            response_json_path: "result.link".into(),
            auth_header_name: "X-Api-Key".into(),
        };
        let url = launcher
            .upload_screenshot_with(&shot, &custom, Some("secret-token"), "", "")
            .await
            .expect("custom upload");
        assert_eq!(url, "https://host.test/shot.png");

        // Rejects insecure remote HTTP endpoints.
        let insecure =
            ScreenshotUploadConfig { endpoint_url: "http://example.com/upload".into(), ..custom };
        assert!(launcher.upload_screenshot_with(&shot, &insecure, None, "", "").await.is_err());

        // ImgBB preset.
        Mock::given(method("POST"))
            .and(path("/imgbb"))
            .and(query_param("key", "bb-key"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "data": { "url": "https://i.ibb.co/test/shot.png" } })),
            )
            .mount(&server)
            .await;
        let imgbb = ScreenshotUploadConfig {
            kind: ScreenshotUploadKind::ImgBb,
            ..ScreenshotUploadConfig::default()
        };
        let bb_url = launcher
            .upload_screenshot_with(
                &shot,
                &imgbb,
                Some("bb-key"),
                &format!("{}/imgbb", server.uri()),
                "",
            )
            .await
            .expect("imgbb");
        assert_eq!(bb_url, "https://i.ibb.co/test/shot.png");

        // Imgur preset.
        Mock::given(method("POST"))
            .and(path("/imgur"))
            .and(header("Authorization", "Client-ID my-client"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "data": { "link": "https://i.imgur.com/abc.png" } })),
            )
            .mount(&server)
            .await;
        let imgur = ScreenshotUploadConfig {
            kind: ScreenshotUploadKind::Imgur,
            ..ScreenshotUploadConfig::default()
        };
        let imgur_url = launcher
            .upload_screenshot_with(
                &shot,
                &imgur,
                Some("my-client"),
                "",
                &format!("{}/imgur", server.uri()),
            )
            .await
            .expect("imgur");
        assert_eq!(imgur_url, "https://i.imgur.com/abc.png");
    }
}
