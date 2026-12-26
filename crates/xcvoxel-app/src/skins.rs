//! The user's collection of skins.

use std::fs;
use std::path::{Path, PathBuf};

use image::RgbaImage;
use serde::{Deserialize, Serialize};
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
        let skins: Vec<SavedSkin> = fs::read(self.paths().skins_dir().join(LIBRARY_FILE))
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default();
        skins.into_iter().filter(|skin| self.skin_file(skin).is_file()).collect()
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
        write_file_atomic(&self.skin_file(&skin), png)?;
        let mut skins = self.saved_skins();
        if skins.iter().all(|known| known.file != skin.file) {
            skins.insert(0, skin.clone());
            self.save_skins(&skins)?;
        }
        Ok(skin)
    }

    pub fn update_skin(&self, changed: &SavedSkin) -> AppResult<()> {
        let mut skins = self.saved_skins();
        for skin in skins.iter_mut().filter(|skin| skin.file == changed.file) {
            skin.clone_from(changed);
        }
        self.save_skins(&skins)
    }

    pub fn delete_skin(&self, skin: &SavedSkin) -> AppResult<()> {
        let mut skins = self.saved_skins();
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
        let client_id = self.config().custom_msa_client_id;
        let http = self.net().raw_client();
        let auth = self.accounts().resolve_launch_auth(http, client_id.as_deref(), None).await?;
        Ok(auth.access_token)
    }

    /// Skins and capes of the active Microsoft account.
    pub async fn player_profile(&self) -> AppResult<PlayerProfile> {
        let profile = fetch_profile(self.net().raw_client(), &self.player_token().await?).await?;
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
        let profile = upload_skin(self.net().raw_client(), &token, png, slim).await?;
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
        Ok(set_cape(self.net().raw_client(), &token, cape_id).await?)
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
}
