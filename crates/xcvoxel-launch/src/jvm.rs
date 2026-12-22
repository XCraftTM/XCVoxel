use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Garbage collector and heap tuning presets for Minecraft JVMs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JvmPreset {
    #[default]
    GenerationalZgc,
    G1GcBalanced,
    LowRam,
    Custom(Vec<String>),
}

/// Build heap sizing and garbage collector flags tailored to the target Java major version.
pub fn build_gc_flags(
    preset: &JvmPreset,
    java_major: u32,
    min_memory_mb: u32,
    max_memory_mb: u32,
) -> Vec<String> {
    let min_mb = min_memory_mb.clamp(256, max_memory_mb.max(512));
    let max_mb = max_memory_mb.max(min_mb);

    let mut flags = vec![format!("-Xms{min_mb}M"), format!("-Xmx{max_mb}M")];

    match preset {
        JvmPreset::GenerationalZgc => {
            if java_major >= 24 {
                // Generational ZGC is the default/only ZGC mode in Java 24+.
                flags.push("-XX:+UseZGC".to_string());
            } else if java_major >= 21 {
                flags.push("-XX:+UseZGC".to_string());
                flags.push("-XX:+ZGenerational".to_string());
            } else if java_major >= 17 {
                flags.extend(g1gc_flags());
            } else {
                flags.push("-XX:+UseG1GC".to_string());
            }
        }
        JvmPreset::G1GcBalanced => flags.extend(g1gc_flags()),
        JvmPreset::LowRam => flags.push("-XX:+UseSerialGC".to_string()),
        JvmPreset::Custom(extra) => flags.extend(extra.iter().cloned()),
    }

    flags
}

fn g1gc_flags() -> Vec<String> {
    [
        "-XX:+UseG1GC",
        "-XX:+UnlockExperimentalVMOptions",
        "-XX:G1NewSizePercent=20",
        "-XX:G1ReservePercent=20",
        "-XX:MaxGCPauseMillis=50",
        "-XX:G1HeapRegionSize=32M",
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}

/// Join JAR paths with the platform classpath separator (`;` on Windows, `:` on Unix).
pub fn join_classpath(paths: &[PathBuf]) -> String {
    let sep = if cfg!(target_os = "windows") { ";" } else { ":" };
    paths.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().join(sep)
}

/// Replace `${key}` placeholders inside a Mojang JVM or game argument string.
pub fn substitute_placeholders(template: &str, vars: &HashMap<&str, String>) -> String {
    let mut out = template.to_string();
    for (key, value) in vars {
        let needle = format!("${{{key}}}");
        if out.contains(&needle) {
            out = out.replace(&needle, value);
        }
    }
    out
}

/// Actionable diagnosis derived from non-zero game exit logs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashHint {
    pub title: String,
    pub detail: String,
    pub suggest_opengl_fallback: bool,
}

/// Inspect recent game log lines after an abnormal exit and surface common root causes.
pub fn analyze_crash_hint(exit_code: Option<i32>, tail_lines: &[String]) -> Option<CrashHint> {
    if exit_code == Some(0) {
        return None;
    }

    let joined = tail_lines.join("\n");
    if joined.contains("VK_ERROR_DEVICE_LOST")
        || joined.contains("Failed to create Vulkan")
        || joined.contains("VulkanException")
    {
        return Some(CrashHint {
            title: "Vulkan graphics driver crash detected".to_string(),
            detail: "Switch this instance's graphics backend to OpenGL fallback and relaunch."
                .to_string(),
            suggest_opengl_fallback: true,
        });
    }

    if joined.contains("UnsupportedClassVersionError") {
        return Some(CrashHint {
            title: "Incompatible Java version".to_string(),
            detail: "This Minecraft version requires a newer Java runtime (check Settings -> Minecraft & Java)."
                .to_string(),
            suggest_opengl_fallback: false,
        });
    }

    if joined.contains("java.lang.OutOfMemoryError") {
        return Some(CrashHint {
            title: "Out of memory".to_string(),
            detail: "Increase the maximum JVM memory allocation in Settings -> Minecraft & Java."
                .to_string(),
            suggest_opengl_fallback: false,
        });
    }

    if joined.contains("UnsatisfiedLinkError") {
        return Some(CrashHint {
            title: "Missing native library".to_string(),
            detail: "Relaunch to re-extract platform natives or verify your architecture matches the selected Java runtime."
                .to_string(),
            suggest_opengl_fallback: false,
        });
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generational_zgc_adapts_to_java_21_and_java_25() {
        let j25 = build_gc_flags(&JvmPreset::GenerationalZgc, 25, 512, 4096);
        assert!(j25.contains(&"-XX:+UseZGC".to_string()));
        assert!(!j25.contains(&"-XX:+ZGenerational".to_string()));

        let j21 = build_gc_flags(&JvmPreset::GenerationalZgc, 21, 512, 4096);
        assert!(j21.contains(&"-XX:+UseZGC".to_string()));
        assert!(j21.contains(&"-XX:+ZGenerational".to_string()));
    }

    #[test]
    fn detects_vulkan_device_lost_crash_hint() {
        let lines = vec![
            "[Render thread/ERROR]: Caught exception".to_string(),
            "org.lwjgl.vulkan.VulkanException: VK_ERROR_DEVICE_LOST".to_string(),
        ];
        let hint = analyze_crash_hint(Some(-1), &lines).expect("hint");
        assert!(hint.suggest_opengl_fallback);
    }

    #[test]
    fn substitutes_placeholders_accurately() {
        let mut vars = HashMap::new();
        vars.insert("natives_directory", "C:/mc/natives".to_string());
        assert_eq!(
            substitute_placeholders("-Djava.library.path=${natives_directory}", &vars),
            "-Djava.library.path=C:/mc/natives"
        );
    }
}
