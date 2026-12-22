use std::fs;
use std::path::Path;

use xcvoxel_core::{GraphicsBackend, McVersion, write_file_atomic};

use crate::error::{LaunchError, LaunchResult};

const GRAPHICS_OPTION_KEY: &str = "preferredGraphicsBackend";

/// Apply the per-instance Vulkan/OpenGL graphics preference to `minecraft/options.txt`
/// for Minecraft 26.x+ releases without modifying any other user setting.
pub fn apply_graphics_backend_option(
    game_dir: &Path,
    mc_version: &str,
    backend: GraphicsBackend,
) -> LaunchResult<()> {
    let supports_vulkan =
        mc_version.parse::<McVersion>().map(|v| v.supports_vulkan_backend()).unwrap_or(false);
    if !supports_vulkan {
        return Ok(());
    }

    let options_path = game_dir.join("options.txt");
    let desired_value = match backend {
        GraphicsBackend::Auto => "\"default\"",
        GraphicsBackend::Vulkan => "\"vulkan\"",
        GraphicsBackend::OpenGl => "\"opengl\"",
    };

    if !options_path.exists() {
        if backend == GraphicsBackend::Auto {
            return Ok(());
        }
        let line = format!("{GRAPHICS_OPTION_KEY}:{desired_value}\n");
        write_file_atomic(&options_path, line.as_bytes())?;
        return Ok(());
    }

    let existing = fs::read_to_string(&options_path)
        .map_err(|source| LaunchError::Io { path: options_path.clone(), source })?;

    let mut found = false;
    let mut lines: Vec<String> = existing
        .lines()
        .map(|line| {
            if line.starts_with(&format!("{GRAPHICS_OPTION_KEY}:")) {
                found = true;
                format!("{GRAPHICS_OPTION_KEY}:{desired_value}")
            } else {
                line.to_string()
            }
        })
        .collect();

    if !found {
        if backend == GraphicsBackend::Auto {
            return Ok(());
        }
        lines.push(format!("{GRAPHICS_OPTION_KEY}:{desired_value}"));
    }

    let mut updated = lines.join("\n");
    updated.push('\n');
    write_file_atomic(&options_path, updated.as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn patches_preferred_graphics_backend_without_clobbering_options() {
        let tmp = TempDir::new().expect("temp dir");
        let opts = tmp.path().join("options.txt");
        fs::write(&opts, "fov:0.5\nmaxFps:144\n").unwrap();

        apply_graphics_backend_option(tmp.path(), "26.4.1", GraphicsBackend::OpenGl).unwrap();
        let text = fs::read_to_string(&opts).unwrap();
        assert!(text.contains("fov:0.5"));
        assert!(text.contains("maxFps:144"));
        assert!(text.contains("preferredGraphicsBackend:\"opengl\""));

        apply_graphics_backend_option(tmp.path(), "26.4.1", GraphicsBackend::Vulkan).unwrap();
        let text2 = fs::read_to_string(&opts).unwrap();
        assert!(text2.contains("preferredGraphicsBackend:\"vulkan\""));
        assert!(!text2.contains("preferredGraphicsBackend:\"opengl\""));

        // Classic 1.21.11 is untouched.
        let tmp_legacy = TempDir::new().expect("legacy tmp");
        apply_graphics_backend_option(tmp_legacy.path(), "1.21.11", GraphicsBackend::OpenGl)
            .unwrap();
        assert!(!tmp_legacy.path().join("options.txt").exists());
    }
}
