use std::fs;
use std::path::Path;

use xcvoxel_core::{GraphicsBackend, McVersion, write_file_atomic};

use crate::error::{LaunchError, LaunchResult};

const GRAPHICS_OPTION_KEY: &str = "preferredGraphicsBackend";

/// Apply the per-instance Vulkan/OpenGL graphics preference to `minecraft/options.txt`
/// for Minecraft 26.x+ releases without modifying any other user setting. `Auto` leaves the
/// choice to the game, where the player can change it.
pub fn apply_graphics_backend_option(
    game_dir: &Path,
    mc_version: &str,
    backend: GraphicsBackend,
) -> LaunchResult<()> {
    let desired_value = match backend {
        GraphicsBackend::Auto => return Ok(()),
        GraphicsBackend::Vulkan => "\"vulkan\"",
        GraphicsBackend::OpenGl => "\"opengl\"",
    };
    let supports_vulkan =
        mc_version.parse::<McVersion>().map(|v| v.supports_vulkan_backend()).unwrap_or(false);
    if !supports_vulkan {
        return Ok(());
    }

    let options_path = game_dir.join("options.txt");
    let wanted = format!("{GRAPHICS_OPTION_KEY}:{desired_value}");
    let existing = match fs::read_to_string(&options_path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        read => read.map_err(LaunchError::io(&options_path))?,
    };
    let prefix = format!("{GRAPHICS_OPTION_KEY}:");
    let mut lines: Vec<&str> = existing.lines().collect();
    match lines.iter_mut().find(|line| line.starts_with(&prefix)) {
        Some(line) => *line = &wanted,
        None => lines.push(&wanted),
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

        // The player's own choice in the game.
        fs::write(&opts, "preferredGraphicsBackend:\"vulkan\"\n").unwrap();
        apply_graphics_backend_option(tmp.path(), "26.4.1", GraphicsBackend::Auto).unwrap();
        let kept = fs::read_to_string(&opts).unwrap();
        assert_eq!(kept, "preferredGraphicsBackend:\"vulkan\"\n");

        // Classic 1.21.11 is untouched.
        let tmp_legacy = TempDir::new().expect("legacy tmp");
        apply_graphics_backend_option(tmp_legacy.path(), "1.21.11", GraphicsBackend::OpenGl)
            .unwrap();
        assert!(!tmp_legacy.path().join("options.txt").exists());
    }
}
