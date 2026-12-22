use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{CoreError, CoreResult};
use crate::model::GraphicsBackend;
use crate::paths::write_file_atomic;

/// Global UI spacing and hit-target density preset.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiDensity {
    Compact,
    #[default]
    Default,
    Touch,
}

impl UiDensity {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Compact => "Compact",
            Self::Default => "Default",
            Self::Touch => "Touch",
        }
    }

    pub fn scale_factor(self) -> f32 {
        match self {
            Self::Compact => 0.90,
            Self::Default => 1.00,
            Self::Touch => 1.15,
        }
    }
}

/// Global persisted launcher preferences (`config.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LauncherConfig {
    pub theme_id: String,
    pub locale: String,
    pub density: UiDensity,
    pub default_min_memory_mb: u32,
    pub default_max_memory_mb: u32,
    pub default_graphics_backend: GraphicsBackend,
    pub use_hardlinks: bool,
    pub max_concurrent_downloads: u8,
    /// Optional runtime Microsoft Azure Client ID override for development/self-builds.
    pub custom_msa_client_id: Option<String>,
}

impl Default for LauncherConfig {
    fn default() -> Self {
        Self {
            theme_id: "midnight-aqua".to_string(),
            locale: "en".to_string(),
            density: UiDensity::Default,
            default_min_memory_mb: 512,
            default_max_memory_mb: 4096,
            default_graphics_backend: GraphicsBackend::Auto,
            use_hardlinks: true,
            max_concurrent_downloads: 8,
            custom_msa_client_id: None,
        }
    }
}

impl LauncherConfig {
    /// Load configuration from `path`, returning defaults if the file does not yet exist.
    pub fn load_or_default(path: &Path) -> CoreResult<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)
            .map_err(|source| CoreError::Io { path: path.to_path_buf(), source })?;
        toml::from_str(&raw)
            .map_err(|source| CoreError::TomlParse { path: path.to_path_buf(), source })
    }

    /// Persist configuration atomically as human-readable TOML.
    pub fn save(&self, path: &Path) -> CoreResult<()> {
        let encoded = toml::to_string_pretty(self)?;
        write_file_atomic(path, encoded.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn config_roundtrip_persists_cleanly() {
        let tmp = TempDir::new().expect("temp dir");
        let path = tmp.path().join("config.toml");

        let default_cfg = LauncherConfig::load_or_default(&path).expect("default load");
        assert_eq!(default_cfg.theme_id, "midnight-aqua");
        assert_eq!(default_cfg.default_max_memory_mb, 4096);

        let updated = LauncherConfig {
            theme_id: "abyss-oled".to_string(),
            locale: "de".to_string(),
            density: UiDensity::Compact,
            default_graphics_backend: GraphicsBackend::OpenGl,
            ..default_cfg
        };
        updated.save(&path).expect("save");

        let reloaded = LauncherConfig::load_or_default(&path).expect("reload");
        assert_eq!(reloaded, updated);
    }
}
