use std::collections::HashMap;
use std::path::PathBuf;

pub use xcvoxel_core::JvmPreset;
use xcvoxel_core::MemoryOptions;

/// Build heap sizing and garbage collector flags tailored to the target Java major version.
pub fn build_gc_flags(preset: JvmPreset, java_major: u32, memory: &MemoryOptions) -> Vec<String> {
    let min_mb = memory.min_mb.clamp(256, memory.max_mb.max(512));
    let max_mb = memory.max_mb.max(min_mb);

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
        // Everything comes from the user's own argument list.
        JvmPreset::Manual => {}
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generational_zgc_adapts_to_java_21_and_java_25() {
        let memory = MemoryOptions::up_to(4096);
        let j25 = build_gc_flags(JvmPreset::GenerationalZgc, 25, &memory);
        assert_eq!(j25[..2], ["-Xms512M", "-Xmx4096M"]);
        assert!(j25.contains(&"-XX:+UseZGC".to_string()));
        assert!(!j25.contains(&"-XX:+ZGenerational".to_string()));

        let j21 = build_gc_flags(JvmPreset::GenerationalZgc, 21, &memory);
        assert!(j21.contains(&"-XX:+UseZGC".to_string()));
        assert!(j21.contains(&"-XX:+ZGenerational".to_string()));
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
