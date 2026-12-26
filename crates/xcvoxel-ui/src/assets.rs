use std::borrow::Cow;
use std::path::PathBuf;

use gpui_kit::assets::AllAssets;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, AssetSource, Corners, Empty, ImgResourceLoader, ObjectFit, Pixels, Rems,
    Resource, Result, SharedString, div, img,
};
use image::imageops::{self, FilterType};
use image::{DynamicImage, RgbaImage};
use rust_embed::RustEmbed;
use xcvoxel_app::instances::icon_file_name;
use xcvoxel_app::scaled;
use xcvoxel_core::InstanceRecord;

use crate::components::{cover, u};
use crate::plates::{Backdrop, colored, logo_tint, picture_tint, textured};

pub const UI_FONT: &str = "Inter";
pub const MONO_FONT: &str = "JetBrains Mono";

/// Logos of the mod loaders, and a grass block until the game's own one is there.
#[derive(RustEmbed)]
#[folder = "../../assets/icons/instances"]
#[include = "*.svg"]
struct BundledIcons;

#[derive(RustEmbed)]
#[folder = "../../assets/fonts"]
#[include = "*.ttf"]
struct BundledFonts;

/// Width at which the blocks of a banner are as large as they get.
const BANNER_WIDTH: f32 = 1216.0;

const LOGO: &[u8] = include_bytes!("../../../assets/brand/logo.svg");

/// Everything the interface draws: GPUI Kit's icons (`icons/*.svg`), logos of mod loaders
/// (`logos/<key>.svg`), pictures in the icons folder (`own/<file>`) and the backgrounds made of
/// them (`plates/<name>` and `banners/<name>`).
pub struct XcVoxelAssets {
    pub icons_dir: PathBuf,
}

impl XcVoxelAssets {
    fn picture(&self, file: &str) -> Option<Vec<u8>> {
        std::fs::read(self.icons_dir.join(PathBuf::from(file).file_name()?)).ok()
    }

    /// `name` is a color as `rrggbb`, a file in the icons folder or the key of a logo.
    fn backdrop(&self, kind: Backdrop, name: &str) -> Vec<u8> {
        let picture = self.picture(name);
        if name.starts_with("texture-")
            && let Some(wall) = picture.as_deref().and_then(|texture| textured(kind, texture))
        {
            return wall;
        }
        let tint = match (u32::from_str_radix(name, 16), picture) {
            (_, Some(picture)) => picture_tint(&picture),
            (Ok(color), None) if name.len() == 6 => {
                let [_, tint @ ..] = color.to_be_bytes();
                tint
            }
            _ => logo_tint(name),
        };
        colored(kind, tint).into_bytes()
    }
}

impl AssetSource for XcVoxelAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let bundled = |name: &str| BundledIcons::get(name).map(|file| file.data);
        Ok(match path.split_once('/') {
            Some(("logos", name)) => bundled(name),
            Some(("own", file)) => {
                self.picture(file).map(Cow::Owned).or_else(|| bundled("grass.svg"))
            }
            Some(("plates", name)) => Some(self.backdrop(Backdrop::Plate, name).into()),
            Some(("banners", name)) => Some(self.backdrop(Backdrop::Banner, name).into()),
            _ if path == "brand/logo.svg" => Some(Cow::Borrowed(LOGO)),
            _ => return AllAssets.load(path),
        })
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        AllAssets.list(path)
    }
}

/// Register the bundled Inter and JetBrains Mono faces.
pub fn register_fonts(cx: &App) -> Result<()> {
    let fonts =
        BundledFonts::iter().filter_map(|name| BundledFonts::get(&name)).map(|f| f.data).collect();
    cx.text_system().add_fonts(fonts)
}

/// Path of the picture of a key.
fn picture_path(key: &str) -> SharedString {
    match icon_file_name(key) {
        Some(file) => format!("own/{file}").into(),
        None => format!("logos/{key}.svg").into(),
    }
}

/// Load these pictures again, after they were saved for the first time.
pub fn reload_pictures(keys: &[String], cx: &mut App) {
    for key in keys {
        let file = icon_file_name(key).unwrap_or_default();
        for folder in ["own", "plates", "banners"] {
            let path = SharedString::from(format!("{folder}/{file}"));
            cx.remove_asset::<ImgResourceLoader>(&Resource::Embedded(path));
        }
    }
    cx.refresh_windows();
}

/// Icon of an instance without its background.
pub fn instance_icon(key: &str, size: Rems) -> AnyElement {
    let icon = img(picture_path(key)).size(size).flex_none();
    icon.object_fit(ObjectFit::Contain).into_any_element()
}

/// Whether the icon is a picture of the user, which needs no background.
pub fn is_complete(key: &str) -> bool {
    key.starts_with("file:")
}

/// Background that fills its (relative) parent. Without a choice of the user it fits the icon.
pub fn backdrop(
    kind: Backdrop,
    choice: &str,
    icon_key: &str,
    corners: impl Into<Corners<Pixels>>,
) -> AnyElement {
    let Some(path) = backdrop_path(kind, choice, icon_key) else {
        return Empty.into_any_element();
    };
    let picture = cover(path, corners);
    match kind {
        // Its blocks do not grow with wide windows. There is nothing to see on the left anyway.
        Backdrop::Banner if !is_complete(choice) => {
            let right = div().absolute().top_0().right_0().size_full().max_w(u(BANNER_WIDTH));
            right.child(picture).into_any_element()
        }
        _ => picture.into_any_element(),
    }
}

/// `None` if the user wants no background.
fn backdrop_path(kind: Backdrop, choice: &str, icon_key: &str) -> Option<SharedString> {
    let folder = match kind {
        Backdrop::Plate => "plates",
        Backdrop::Banner => "banners",
    };
    Some(match choice {
        "none" => return None,
        choice if is_complete(choice) => picture_path(choice),
        choice => {
            let key = if choice.is_empty() { icon_key } else { choice };
            let name = icon_file_name(key).unwrap_or_else(|| key.trim_start_matches('#').into());
            format!("{folder}/{name}").into()
        }
    })
}

/// Icon of an instance with what is behind it as a picture, for places outside of the launcher.
pub fn instance_picture(inst: &InstanceRecord, cx: &App) -> RgbaImage {
    const SIZE: u32 = 256;
    let load = |path: SharedString| {
        let raw = cx.asset_source().load(&path).ok()??;
        if let Ok(picture) = image::load_from_memory(&raw) {
            return Some(picture);
        }
        let drawn = cx.svg_renderer().render_single_frame(&raw, 1.0).ok()?;
        let size = drawn.size(0).map(|side| side.0 as u32);
        let mut pixels = drawn.as_bytes(0)?.to_vec();
        pixels.as_chunks_mut::<4>().0.iter_mut().for_each(|pixel| pixel.swap(0, 2));
        RgbaImage::from_raw(size.width, size.height, pixels).map(DynamicImage::from)
    };
    let plate = backdrop_path(Backdrop::Plate, &inst.plate, &inst.icon_key).and_then(load);
    // Without a background there is no need for a margin.
    let is_large = plate.is_none() || is_complete(&inst.icon_key);
    let icon_size = if is_large { SIZE } else { SIZE * 3 / 4 };
    let mut picture = match plate {
        Some(plate) => plate.resize_to_fill(SIZE, SIZE, FilterType::Nearest).into_rgba8(),
        None => RgbaImage::new(SIZE, SIZE),
    };
    if let Some(icon) = load(picture_path(&inst.icon_key)) {
        let scale = icon_size as f32 / icon.width().max(icon.height()) as f32;
        let size = [icon.width(), icon.height()].map(|side| (side as f32 * scale).max(1.0) as u32);
        let icon = scaled(icon.into_rgba8(), size.into(), FilterType::CatmullRom);
        let [x, y] = size.map(|side| i64::from((SIZE - side) / 2));
        imageops::overlay(&mut picture, &icon, x, y);
    }
    round_corners(&mut picture, SIZE as f32 / 6.0);
    picture
}

fn round_corners(picture: &mut RgbaImage, radius: f32) {
    let (width, height) = (picture.width() as f32, picture.height() as f32);
    for (x, y, pixel) in picture.enumerate_pixels_mut() {
        let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
        let corner =
            (x - x.clamp(radius, width - radius)).hypot(y - y.clamp(radius, height - radius));
        pixel.0[3] = (f32::from(pixel.0[3]) * (radius - corner + 0.5).clamp(0.0, 1.0)) as u8;
    }
}

/// XCVoxel's logo.
pub fn logo(size: Rems) -> AnyElement {
    img("brand/logo.svg").size(size).flex_none().into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_that_are_gone_do_not_leave_a_hole() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("abc.png"), "picture").unwrap();
        let assets = XcVoxelAssets { icons_dir: dir.path().to_path_buf() };
        let load = |path: &str| assets.load(path).unwrap().unwrap_or_default();

        // A colon would make the path look like the address of a remote image.
        assert_eq!(picture_path("minecraft:stone"), "own/minecraft-stone.png");
        assert_eq!(load(&picture_path("file:abc.png")), b"picture".as_slice());
        assert_eq!(load(&picture_path("minecraft:stone")), load("logos/grass.svg"));
        assert_ne!(load("plates/00ff00"), load("plates/ff0000"));
        assert_ne!(load("plates/fabricmc"), load("plates/quiltmc"));
        assert_eq!(load("banners/texture-gone.png"), load("banners/unknown"));
    }
}
