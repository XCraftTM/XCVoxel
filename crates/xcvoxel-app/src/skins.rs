//! The user's collection of skins.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use tracing::warn;
use url::Url;
use xcvoxel_auth::PlayerProfile;
use xcvoxel_auth::profile::{fetch_profile, set_cape, upload_skin};
use xcvoxel_core::write_file_atomic;
use xcvoxel_net::{HashAlgorithm, hash_bytes};

use crate::default_skins::{DEFAULT_SKINS, DefaultSkin, default_skin};
use crate::error::{AppError, AppResult};
use crate::instances::write_json;
use crate::launcher::Launcher;
use crate::render::draw_head;

const LIBRARY_FILE: &str = "library.json";
const MAX_SKIN: usize = 1024 * 1024;
const MOJANG_PROFILE_API: &str = "https://api.mojang.com";
const MOJANG_SESSION_API: &str = "https://sessionserver.mojang.com";
/// Seconds a texture from Mojang's server stays on disk.
const KEEP_TEXTURE: i64 = 90 * 24 * 60 * 60;
/// Larger than any head on screen, and a multiple of the eight pixels it consists of.
const HEAD_SIZE: u32 = 128;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSkin {
    /// Name of the image in the skins folder.
    pub file: String,
    pub name: String,
    /// Arms that are three pixels wide.
    pub slim: bool,
}

impl Launcher {
    pub fn saved_skins(&self) -> Vec<SavedSkin> {
        self.read_skins().unwrap_or_else(|err| {
            warn!(%err, "could not read the list of skins");
            Vec::new()
        })
    }

    /// Fails if there is a list that cannot be read, so that nobody replaces it.
    fn read_skins(&self) -> AppResult<Vec<SavedSkin>> {
        let path = self.paths().skins_dir().join(LIBRARY_FILE);
        let raw = match fs::read(&path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(AppError::io(path)(err)),
        };
        let skins: Vec<SavedSkin> = serde_json::from_slice(&raw).map_err(|err| {
            AppError::Other(format!("{} has mistakes and was not changed: {err}", path.display()))
        })?;
        Ok(skins.into_iter().filter(|skin| self.skin_file(skin).is_file()).collect())
    }

    pub fn skin_file(&self, skin: &SavedSkin) -> PathBuf {
        self.skin_path(&skin.file)
    }

    fn skin_path(&self, file: &str) -> PathBuf {
        let name = PathBuf::from(file);
        self.paths().skins_dir().join(name.file_name().unwrap_or_default())
    }

    fn save_skins(&self, skins: &[SavedSkin]) -> AppResult<()> {
        write_json(&self.paths().skins_dir().join(LIBRARY_FILE), &skins)
    }

    /// Add a skin image. The arm width is recognized from the picture.
    pub fn add_skin(&self, name: &str, png: &[u8]) -> AppResult<SavedSkin> {
        if png.len() > MAX_SKIN {
            return Err(AppError::NotASkin);
        }
        let image = read_texture(png)?;
        let size = image.dimensions();
        if size != (64, 64) && size != (64, 32) {
            return Err(AppError::NotASkin);
        }
        // The fourth column of the right arm is unused with slim arms.
        let slim = size.1 == 64 && (20..32).all(|y| image.get_pixel(54, y).0[3] == 0);
        let skin = SavedSkin {
            file: format!("{}.png", hash_bytes(png, HashAlgorithm::Sha1)),
            name: name.trim().to_string(),
            slim,
        };
        let mut skins = self.read_skins()?;
        write_file_atomic(&self.skin_file(&skin), png)?;
        if skins.iter().all(|known| known.file != skin.file) {
            skins.insert(0, skin.clone());
            self.save_skins(&skins)?;
        }
        Ok(skin)
    }

    pub fn update_skin(&self, changed: &SavedSkin) -> AppResult<()> {
        let mut skins = self.read_skins()?;
        for skin in skins.iter_mut().filter(|skin| skin.file == changed.file) {
            skin.clone_from(changed);
        }
        self.save_skins(&skins)
    }

    pub fn delete_skin(&self, skin: &SavedSkin) -> AppResult<()> {
        let mut skins = self.read_skins()?;
        skins.retain(|known| known.file != skin.file);
        self.save_skins(&skins)?;
        let path = self.skin_file(skin);
        fs::remove_file(&path).map_err(AppError::io(path))
    }

    /// Add an image file. It is called like the file at first.
    pub fn add_skin_file(&self, file: &Path) -> AppResult<SavedSkin> {
        let png = fs::read(file).map_err(AppError::io(file))?;
        self.add_skin(&file.file_stem().unwrap_or_default().to_string_lossy(), &png)
    }

    /// Put a skin from Mojang's server into the library.
    pub async fn keep_skin(&self, name: &str, url: &str) -> AppResult<SavedSkin> {
        self.add_skin(name, &self.download_texture(url).await?)
    }

    /// Import a skin from either an HTTPS skin PNG URL or a Minecraft username.
    pub async fn import_skin_from_input(&self, input: &str) -> AppResult<SavedSkin> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(AppError::Other("enter a Minecraft username or skin URL".into()));
        }
        if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
            self.import_skin_from_url("", trimmed).await
        } else {
            self.import_skin_from_username(trimmed).await
        }
    }

    /// Download a PNG skin from a direct HTTPS URL and add it to the library.
    pub async fn import_skin_from_url(&self, name: &str, url: &str) -> AppResult<SavedSkin> {
        let parsed =
            Url::parse(url.trim()).map_err(|_| AppError::Other("invalid skin URL".into()))?;
        let is_local = matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "::1"));
        if parsed.scheme() != "https" && !(parsed.scheme() == "http" && is_local) {
            return Err(AppError::Other("skin URL must use HTTPS".into()));
        }
        let bytes = self.net().get_bytes_limited(parsed.as_str(), &Vec::new(), MAX_SKIN).await?;
        let fallback_name = parsed
            .path_segments()
            .and_then(|mut s| s.next_back())
            .and_then(|seg| seg.rsplit_once('.').map(|(stem, _)| stem).or(Some(seg)))
            .filter(|stem| !stem.is_empty())
            .unwrap_or("Skin");
        let label = if name.trim().is_empty() { fallback_name } else { name.trim() };
        self.add_skin(label, &bytes)
    }

    /// Look up a Minecraft player by username via Mojang's public API and save their current skin.
    pub async fn import_skin_from_username(&self, username: &str) -> AppResult<SavedSkin> {
        self.import_skin_from_username_with_bases(username, MOJANG_PROFILE_API, MOJANG_SESSION_API)
            .await
    }

    async fn import_skin_from_username_with_bases(
        &self,
        username: &str,
        profile_api: &str,
        session_api: &str,
    ) -> AppResult<SavedSkin> {
        let clean = username.trim();
        let valid = !clean.is_empty()
            && clean.len() <= 16
            && clean.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid {
            return Err(AppError::Other("invalid Minecraft username".into()));
        }
        #[derive(Deserialize)]
        struct NameLookup {
            id: String,
            name: String,
        }
        #[derive(Deserialize)]
        struct SessionProfile {
            #[serde(default)]
            properties: Vec<SessionProperty>,
        }
        #[derive(Deserialize)]
        struct SessionProperty {
            name: String,
            value: String,
        }
        #[derive(Deserialize)]
        struct TexturesPayload {
            textures: TexturesMap,
        }
        #[derive(Deserialize)]
        struct TexturesMap {
            #[serde(rename = "SKIN")]
            skin: Option<TextureEntry>,
        }
        #[derive(Deserialize)]
        struct TextureEntry {
            url: String,
            #[serde(default)]
            metadata: Option<TextureMetadata>,
        }
        #[derive(Deserialize)]
        struct TextureMetadata {
            #[serde(default)]
            model: Option<String>,
        }

        let lookup_url =
            format!("{}/users/profiles/minecraft/{clean}", profile_api.trim_end_matches('/'));
        let lookup: NameLookup =
            self.net().get_json(&lookup_url).await.map_err(|err| match err {
                xcvoxel_net::NetError::HttpStatus { status: 404 | 204, .. } => {
                    AppError::Other(format!("Minecraft player '{clean}' was not found"))
                }
                other => AppError::Net(other),
            })?;

        let session_url = format!(
            "{}/session/minecraft/profile/{}",
            session_api.trim_end_matches('/'),
            lookup.id
        );
        let profile: SessionProfile = self.net().get_json(&session_url).await?;
        let raw_b64 = profile
            .properties
            .into_iter()
            .find(|p| p.name == "textures")
            .map(|p| p.value)
            .ok_or_else(|| AppError::Other(format!("{} has no custom skin", lookup.name)))?;
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(raw_b64.trim())
            .map_err(|_| AppError::NotASkin)?;
        let payload: TexturesPayload =
            serde_json::from_slice(&decoded).map_err(|_| AppError::NotASkin)?;
        let skin_entry = payload
            .textures
            .skin
            .ok_or_else(|| AppError::Other(format!("{} has no custom skin", lookup.name)))?;
        let explicit_slim = skin_entry
            .metadata
            .and_then(|m| m.model)
            .is_some_and(|model| model.eq_ignore_ascii_case("slim"));

        let texture_url = if skin_entry.url.starts_with("http://textures.minecraft.net/") {
            skin_entry.url.replacen("http://", "https://", 1)
        } else {
            skin_entry.url
        };
        let mut saved = self.import_skin_from_url(&lookup.name, &texture_url).await?;
        if explicit_slim && !saved.slim {
            saved.slim = true;
            self.update_skin(&saved)?;
        }
        Ok(saved)
    }

    /// Pixels of a skin or cape, which is either a file in the library or on Mojang's server.
    pub async fn texture(&self, source: &str) -> AppResult<RgbaImage> {
        if source.starts_with("http") {
            return read_texture(&self.download_texture(source).await?);
        }
        let path = self.skin_path(source);
        read_texture(&fs::read(&path).map_err(AppError::io(path))?)
    }

    async fn download_texture(&self, url: &str) -> AppResult<Vec<u8>> {
        // The profile still names the server without encryption. The address is made from the
        // content, so a texture never changes.
        let url = url.replacen("http://", "https://", 1);
        Ok(self.net().get_bytes_cached(&url, KEEP_TEXTURE, None).await?)
    }

    /// Face of a player. Without a skin, it is the one the game gives them.
    pub async fn player_head(&self, uuid: &str, skin_url: Option<&str>) -> AppResult<RgbaImage> {
        let url = match skin_url {
            Some(url) => url.to_string(),
            None => {
                let (skin, slim) = default_skin(uuid.parse().unwrap_or_default());
                DEFAULT_SKINS[skin].url(slim)
            }
        };
        Ok(draw_head(&self.texture(&url).await?, HEAD_SIZE))
    }

    async fn player_token(&self) -> AppResult<String> {
        let http = self.net().raw_client();
        let auth = self.accounts().resolve_launch_auth(&http, None).await?;
        Ok(auth.access_token)
    }

    /// Skins and capes of the active Microsoft account.
    pub async fn player_profile(&self) -> AppResult<PlayerProfile> {
        let http = self.net().raw_client();
        let profile = fetch_profile(&http, &self.player_token().await?).await?;
        self.remember_skin(&profile)?;
        Ok(profile)
    }

    pub async fn wear_skin(&self, skin: &SavedSkin) -> AppResult<PlayerProfile> {
        let path = self.skin_file(skin);
        self.upload(fs::read(&path).map_err(AppError::io(path))?, skin.slim).await
    }

    /// Wear one of the skins that come with Minecraft.
    pub async fn wear_default_skin(
        &self,
        skin: &DefaultSkin,
        slim: bool,
    ) -> AppResult<PlayerProfile> {
        self.upload(self.download_texture(&skin.url(slim)).await?, slim).await
    }

    async fn upload(&self, png: Vec<u8>, slim: bool) -> AppResult<PlayerProfile> {
        let token = self.player_token().await?;
        let http = self.net().raw_client();
        let profile = upload_skin(&http, &token, png, slim).await?;
        self.remember_skin(&profile)?;
        Ok(profile)
    }

    /// The list of accounts shows the player's face.
    fn remember_skin(&self, profile: &PlayerProfile) -> AppResult<()> {
        let url = profile.active_skin().map(|skin| skin.url.as_str());
        if let Some(account) = self.accounts().active_account()? {
            self.accounts().set_skin_url(&account.id, url)?;
        }
        Ok(())
    }

    pub async fn wear_cape(&self, cape_id: Option<&str>) -> AppResult<PlayerProfile> {
        let token = self.player_token().await?;
        let http = self.net().raw_client();
        Ok(set_cape(&http, &token, cape_id).await?)
    }
}

fn read_texture(png: &[u8]) -> AppResult<RgbaImage> {
    let image = image::load_from_memory_with_format(png, image::ImageFormat::Png);
    let mut image = image.map_err(|_| AppError::NotASkin)?.to_rgba8();
    if image.dimensions() == (64, 32) {
        // Many old skins fill the unused hat with a color. The game ignores such a hat, too.
        let hat = || (32..64).flat_map(|x| (0..16).map(move |y| (x, y)));
        if hat().all(|(x, y)| image.get_pixel(x, y).0[3] >= 128) {
            hat().for_each(|(x, y)| image.get_pixel_mut(x, y).0[3] = 0);
        }
    }
    Ok(image)
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    #[test]
    fn a_hat_without_any_gap_is_not_worn() {
        let encode = |image: &RgbaImage| {
            let mut png = std::io::Cursor::new(Vec::new());
            image.write_to(&mut png, image::ImageFormat::Png).expect("encode");
            read_texture(&png.into_inner()).expect("decode")
        };
        let mut skin = RgbaImage::from_pixel(64, 32, Rgba([1, 2, 3, 255]));
        assert_eq!(encode(&skin).get_pixel(40, 8).0[3], 0);
        assert_eq!(encode(&skin).get_pixel(8, 8).0[3], 255);
        skin.put_pixel(63, 0, Rgba([0, 0, 0, 0]));
        assert_eq!(encode(&skin).get_pixel(40, 8).0[3], 255);
    }

    #[test]
    fn a_list_with_mistakes_is_not_replaced() {
        let (_tmp, launcher) = crate::instances::tests::launcher();
        let mut png = std::io::Cursor::new(Vec::new());
        RgbaImage::new(64, 64).write_to(&mut png, image::ImageFormat::Png).expect("encode");
        let skin = launcher.add_skin("a", png.get_ref()).expect("add");
        assert_eq!(launcher.saved_skins(), std::slice::from_ref(&skin));

        let file = launcher.paths().skins_dir().join(LIBRARY_FILE);
        fs::write(&file, "[{").expect("write");
        assert!(launcher.saved_skins().is_empty());
        assert!(launcher.add_skin("b", png.get_ref()).is_err());
        assert!(launcher.update_skin(&skin).is_err() && launcher.delete_skin(&skin).is_err());
        assert_eq!(fs::read_to_string(&file).expect("read"), "[{");
        assert!(launcher.skin_file(&skin).is_file());
    }

    #[tokio::test]
    async fn imports_skin_by_url_and_mojang_username() {
        use serde_json::json;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        use crate::instances::tests::launcher;

        let (_tmp, launcher) = launcher();
        let server = MockServer::start().await;

        let mut png_bytes = std::io::Cursor::new(Vec::new());
        let img = RgbaImage::from_pixel(64, 64, Rgba([10, 200, 220, 255]));
        img.write_to(&mut png_bytes, image::ImageFormat::Png).expect("encode");
        let png = png_bytes.into_inner();

        Mock::given(method("GET"))
            .and(path("/skins/alex.png"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(png.clone()))
            .mount(&server)
            .await;

        let direct_url = format!("{}/skins/alex.png", server.uri());
        let from_url = launcher.import_skin_from_input(&direct_url).await.expect("url import");
        assert_eq!(from_url.name, "alex");

        let textures_json = json!({
            "textures": {
                "SKIN": {
                    "url": direct_url,
                    "metadata": { "model": "slim" }
                }
            }
        });
        let textures_b64 =
            base64::engine::general_purpose::STANDARD.encode(textures_json.to_string());
        Mock::given(method("GET"))
            .and(path("/users/profiles/minecraft/Notch"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({ "id": "069a79f444e94726a5befca90e38aaf5", "name": "Notch" }),
            ))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/session/minecraft/profile/069a79f444e94726a5befca90e38aaf5"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "properties": [{ "name": "textures", "value": textures_b64 }]
            })))
            .mount(&server)
            .await;

        let from_user = launcher
            .import_skin_from_username_with_bases("Notch", &server.uri(), &server.uri())
            .await
            .expect("username import");
        assert_eq!(from_user.name, "Notch");
        assert!(from_user.slim);
        assert!(launcher.import_skin_from_url("", "http://example.com/skin.png").await.is_err());
    }
}
