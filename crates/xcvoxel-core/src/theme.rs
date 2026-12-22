use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::error::{CoreError, CoreResult};

const BUNDLED_MIDNIGHT_AQUA: &str = include_str!("../../../themes/midnight-aqua.toml");
const BUNDLED_ABYSS_OLED: &str = include_str!("../../../themes/abyss-oled.toml");
const BUNDLED_GRAPHITE_AQUA: &str = include_str!("../../../themes/graphite-aqua.toml");

/// RGBA color decoded from `#RRGGBB` or `#RRGGBBAA`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RgbaColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl RgbaColor {
    pub fn parse_hex(value: &str) -> CoreResult<Self> {
        let hex = value.trim().strip_prefix('#').unwrap_or(value.trim());
        let parse_byte = |slice: &str| {
            u8::from_str_radix(slice, 16)
                .map_err(|_| CoreError::InvalidHexColor { value: value.to_string() })
        };

        match hex.len() {
            6 => Ok(Self {
                r: parse_byte(&hex[0..2])?,
                g: parse_byte(&hex[2..4])?,
                b: parse_byte(&hex[4..6])?,
                a: 0xFF,
            }),
            8 => Ok(Self {
                r: parse_byte(&hex[0..2])?,
                g: parse_byte(&hex[2..4])?,
                b: parse_byte(&hex[4..6])?,
                a: parse_byte(&hex[6..8])?,
            }),
            _ => Err(CoreError::InvalidHexColor { value: value.to_string() }),
        }
    }

    pub fn to_u32_rgba(self) -> u32 {
        u32::from_be_bytes([self.r, self.g, self.b, self.a])
    }

    pub fn to_f32_rgba(self) -> [f32; 4] {
        [
            f32::from(self.r) / 255.0,
            f32::from(self.g) / 255.0,
            f32::from(self.b) / 255.0,
            f32::from(self.a) / 255.0,
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThemeManifest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_dark_base")]
    pub base: String,
    pub colors: ThemeColors,
    #[serde(default)]
    pub shape: ThemeShape,
}

fn default_dark_base() -> String {
    "dark".to_string()
}

impl ThemeManifest {
    pub fn is_dark(&self) -> bool {
        !self.base.eq_ignore_ascii_case("light")
    }

    pub fn parse_toml(raw: &str, source_name: &Path) -> CoreResult<Self> {
        let manifest: Self = toml::from_str(raw)
            .map_err(|source| CoreError::TomlParse { path: source_name.to_path_buf(), source })?;
        manifest.colors.validate()?;
        Ok(manifest)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeColors {
    pub bg_void: String,
    pub bg_base: String,
    pub bg_surface: String,
    pub bg_elevated: String,
    pub bg_input: String,
    pub border_subtle: String,
    pub border_default: String,
    pub border_strong: String,
    pub accent_aqua: String,
    pub accent_aqua_hover: String,
    pub accent_aqua_soft: String,
    pub accent_blue: String,
    pub status_play: String,
    pub status_play_hover: String,
    pub status_warn: String,
    pub status_danger: String,
    pub status_info: String,
    pub text_primary: String,
    pub text_secondary: String,
    pub text_muted: String,
    pub text_on_accent: String,
}

impl ThemeColors {
    pub fn validate(&self) -> CoreResult<()> {
        for hex in [
            &self.bg_void,
            &self.bg_base,
            &self.bg_surface,
            &self.bg_elevated,
            &self.bg_input,
            &self.border_subtle,
            &self.border_default,
            &self.border_strong,
            &self.accent_aqua,
            &self.accent_aqua_hover,
            &self.accent_aqua_soft,
            &self.accent_blue,
            &self.status_play,
            &self.status_play_hover,
            &self.status_warn,
            &self.status_danger,
            &self.status_info,
            &self.text_primary,
            &self.text_secondary,
            &self.text_muted,
            &self.text_on_accent,
        ] {
            RgbaColor::parse_hex(hex)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeShape {
    pub radius_sm: f32,
    pub radius_md: f32,
    pub radius_lg: f32,
}

impl Default for ThemeShape {
    fn default() -> Self {
        Self { radius_sm: 6.0, radius_md: 10.0, radius_lg: 14.0 }
    }
}

/// Collection of bundled and user-installed `.toml` themes.
#[derive(Debug, Clone)]
pub struct ThemeRegistry {
    themes: Vec<ThemeManifest>,
}

impl ThemeRegistry {
    /// Load bundled XC themes plus any valid user `.toml` themes from `user_themes_dir`.
    pub fn load(user_themes_dir: Option<&Path>) -> Self {
        let mut themes = Vec::new();
        for (name, raw) in [
            ("bundled/midnight-aqua.toml", BUNDLED_MIDNIGHT_AQUA),
            ("bundled/abyss-oled.toml", BUNDLED_ABYSS_OLED),
            ("bundled/graphite-aqua.toml", BUNDLED_GRAPHITE_AQUA),
        ] {
            match ThemeManifest::parse_toml(raw, Path::new(name)) {
                Ok(theme) => themes.push(theme),
                Err(err) => warn!(theme = name, %err, "failed to parse bundled theme"),
            }
        }

        if let Some(dir) = user_themes_dir
            && let Ok(entries) = fs::read_dir(dir)
        {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("toml") {
                    continue;
                }
                match fs::read_to_string(&path)
                    .map_err(|source| CoreError::Io { path: path.clone(), source })
                    .and_then(|raw| ThemeManifest::parse_toml(&raw, &path))
                {
                    Ok(theme) => {
                        if let Some(existing) = themes.iter_mut().find(|t| t.id == theme.id) {
                            *existing = theme;
                        } else {
                            themes.push(theme);
                        }
                    }
                    Err(err) => warn!(?path, %err, "skipping invalid user theme file"),
                }
            }
        }

        Self { themes }
    }

    pub fn list(&self) -> &[ThemeManifest] {
        &self.themes
    }

    pub fn get(&self, id: &str) -> &ThemeManifest {
        self.themes
            .iter()
            .find(|t| t.id == id)
            .or_else(|| self.themes.first())
            .expect("bundled themes must contain at least midnight-aqua")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_themes_parse_and_validate() {
        let registry = ThemeRegistry::load(None);
        assert_eq!(registry.list().len(), 3);
        let default_theme = registry.get("midnight-aqua");
        assert_eq!(default_theme.name, "XC Midnight Aqua");
        assert!(default_theme.is_dark());
        assert_eq!(
            RgbaColor::parse_hex(&default_theme.colors.accent_aqua).unwrap(),
            RgbaColor { r: 0x00, g: 0xD8, b: 0xF0, a: 0xFF }
        );
    }

    #[test]
    fn hex_parser_handles_alpha_and_rejects_bad_values() {
        assert_eq!(
            RgbaColor::parse_hex("#00E5FF1C").unwrap(),
            RgbaColor { r: 0x00, g: 0xE5, b: 0xFF, a: 0x1C }
        );
        assert!(RgbaColor::parse_hex("#12345").is_err());
        assert!(RgbaColor::parse_hex("#GGGGGG").is_err());
    }
}
