use std::borrow::Cow;
use std::path::PathBuf;

use gpui_kit::assets::AllAssets;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, AssetSource, ObjectFit, Result, SharedString, img, px};
use rust_embed::RustEmbed;
use xcvoxel_core::{InstanceRecord, LoaderKind};

/// Embedded full-color mod loader & Minecraft-themed instance icons (`assets/icons/instances/`).
#[derive(RustEmbed)]
#[folder = "../../assets/icons/instances"]
#[include = "*.svg"]
#[include = "*.png"]
struct BundledInstanceIcons;

/// Combined asset provider serving both XCVoxel's bundled multicolor instance icons
/// (`instances/<key>.svg`) and GPUI Kit's Lucide UI icon catalog (`icons/*.svg`).
pub struct XcVoxelAssets;

impl AssetSource for XcVoxelAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(rel) = path.strip_prefix("instances/") {
            if let Some(file) = BundledInstanceIcons::get(rel) {
                return Ok(Some(file.data));
            }
            // Fall back to Vanilla grass icon if an unknown bundled key is ever requested.
            if let Some(fallback) = BundledInstanceIcons::get("grass.svg") {
                return Ok(Some(fallback.data));
            }
        }
        AllAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        if path.starts_with("instances") {
            let prefix = path.strip_prefix("instances/").unwrap_or("");
            let items = BundledInstanceIcons::iter()
                .filter(|name| name.starts_with(prefix))
                .map(|name| SharedString::from(format!("instances/{name}")))
                .collect();
            return Ok(items);
        }
        AllAssets.list(path)
    }
}

/// Resolve an instance icon key into a full-color GPUI image element.
///
/// Profiles always resolve to a concrete icon: explicit custom files (`file:<path>`),
/// bundled keys (`fabricmc`, `neoforged`, `forge`, `quiltmc`, `grass`, `furnace`, ...),
/// or automatically the instance's mod loader default icon.
pub fn render_instance_icon(icon_key: &str, loader: LoaderKind, size_px: f32) -> AnyElement {
    let resolved = InstanceRecord::resolved_icon_key(Some(icon_key), loader);
    if let Some(file_path) = resolved.strip_prefix("file:") {
        return img(PathBuf::from(file_path))
            .size(px(size_px))
            .object_fit(ObjectFit::Contain)
            .into_any_element();
    }

    let asset_path = SharedString::from(format!("instances/{resolved}.svg"));
    img(asset_path).size(px(size_px)).object_fit(ObjectFit::Contain).into_any_element()
}
