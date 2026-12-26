//! File work before a start: natives, legacy assets, JAR mods and log configuration.

use std::fs;
use std::path::{Path, PathBuf};

use xcvoxel_core::{ZipBuilder, ZipReader, safe_join, write_file_atomic};
use xcvoxel_meta::AssetIndex;
use xcvoxel_net::{DownloadRequest, ExpectedHash};

use crate::error::{LaunchError, LaunchResult};

/// Unpack native libraries of Minecraft versions before 1.19. Newer versions load them straight
/// from the class path.
pub(crate) fn unpack_natives(
    archives: &[(PathBuf, Vec<String>)],
    natives_dir: &Path,
) -> LaunchResult<()> {
    // Start clean, so that files of another LWJGL version cannot be picked up. A failure here
    // means a second copy of the game still uses them, which is fine.
    let _ = fs::remove_dir_all(natives_dir);
    fs::create_dir_all(natives_dir).map_err(LaunchError::io(natives_dir))?;
    for (archive, excludes) in archives {
        ZipReader::open(archive)?.extract_tree("", natives_dir, |name| {
            !name.starts_with("META-INF/")
                && !name.ends_with(".sha1")
                && !name.ends_with(".git")
                && !excludes.iter().any(|exclude| name.starts_with(exclude.as_str()))
        })?;
    }
    Ok(())
}

/// Lay out assets by their real names for versions that cannot read the object store.
/// Returns the folder the game has to use.
pub(crate) fn unpack_legacy_assets(
    index: &AssetIndex,
    index_id: &str,
    assets_dir: &Path,
    game_dir: &Path,
) -> LaunchResult<PathBuf> {
    let target = if index.map_to_resources {
        game_dir.join("resources")
    } else if index.virtual_index {
        safe_join(&assets_dir.join("virtual"), index_id)?
    } else {
        return Ok(assets_dir.to_path_buf());
    };
    for (name, object) in &index.objects {
        let file = safe_join(&target, name)?;
        if fs::metadata(&file).is_ok_and(|meta| meta.len() == object.size) {
            continue;
        }
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent).map_err(LaunchError::io(parent))?;
        }
        let source = safe_join(assets_dir, &object.relative_object_path())?;
        fs::copy(&source, &file).map_err(LaunchError::io(&source))?;
    }
    Ok(target)
}

/// A home folder for Minecraft before 1.6, which ignores its arguments and always writes to
/// `.minecraft` in the user's home. The link in here leads it to the instance instead.
pub(crate) fn legacy_home(instance_dir: &Path, game_dir: &Path) -> LaunchResult<PathBuf> {
    let home = instance_dir.join("home");
    let link = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/minecraft")
    } else {
        home.join(".minecraft")
    };
    let io_error = |source| LaunchError::Io { path: link.clone(), source };
    if let (Ok(current), Ok(wanted)) = (link.canonicalize(), game_dir.canonicalize())
        && current == wanted
    {
        return Ok(home);
    }
    if let Some(parent) = link.parent() {
        fs::create_dir_all(parent).map_err(io_error)?;
    }
    // Left over from before the launcher's folder was moved.
    if link.symlink_metadata().is_ok() {
        fs::remove_dir(&link).or_else(|_| fs::remove_file(&link)).map_err(io_error)?;
    }
    #[cfg(windows)]
    junction::create(game_dir, &link).map_err(io_error)?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(game_dir, &link).map_err(io_error)?;
    Ok(home)
}

/// Build a client JAR with `mods` merged in, later ones on top. The signature files are left
/// out, because they no longer match.
pub(crate) fn merge_jar_mods(client: &Path, mods: &[PathBuf], target: &Path) -> LaunchResult<()> {
    let mut sources = Vec::with_capacity(mods.len() + 1);
    for path in mods.iter().rev().map(PathBuf::as_path).chain([client]) {
        sources.push(ZipReader::open(path)?);
    }
    let mut merged = ZipBuilder::create(target)?;
    let mut written = std::collections::HashSet::new();
    for source in &mut sources {
        let names: Vec<String> =
            source.files().filter(|n| !n.starts_with("META-INF/")).map(str::to_string).collect();
        for name in names {
            if written.insert(name.clone()) {
                merged.add_bytes(&name, &source.read(&name)?)?;
            }
        }
    }
    Ok(merged.finish()?)
}

/// LegacyFix from Betacraft, a Java agent that repairs old versions (GPL-3.0,
/// <https://github.com/betacraftuk/legacyfix>).
pub(crate) fn legacy_fix(libraries_dir: &Path) -> DownloadRequest {
    const VERSION: &str = "26.11.2";
    const SHA256: &str = "99a043abbb0c8d121ba467af059e6ceca3c5cc630633245a9a283782e14f8b7f";
    let name = format!("legacyfix-{VERSION}.jar");
    let url =
        format!("https://github.com/betacraftuk/legacyfix/releases/download/{VERSION}/{name}");
    let dest = libraries_dir.join("uk/betacraft/legacyfix").join(VERSION).join(&name);
    DownloadRequest::new(url, dest, name).hash(Some(ExpectedHash::sha256(SHA256)))
}

/// Libraries Forge before Minecraft 1.6 expects in `lib/`. Its own download server is gone.
pub(crate) fn legacy_fml_downloads(mc_version: &str, game_dir: &Path) -> Vec<DownloadRequest> {
    const BASE: &str = "https://files.prismlauncher.org/fmllibs";
    const ARGO: (&str, &str) = ("argo-2.25.jar", "bb672829fde76cb163004752b86b0484bd0a7f4b");
    const GUAVA: (&str, &str) = ("guava-12.0.1.jar", "b8e78b9af7bf45900e14c6f958486b6ca682195f");
    const ASM: (&str, &str) = ("asm-all-4.0.jar", "98308890597acb64047f7e896638e0d98753ae82");
    const BCPROV: (&str, &str) =
        ("bcprov-jdk15on-147.jar", "b6f5d9926b0afbde9f4dbe3db88c5247be7794bb");
    const FOR_1_5: [(&str, &str); 5] = [
        ("argo-small-3.2.jar", "58912ea2858d168c50781f956fa5b59f0f7c6b51"),
        ("guava-14.0-rc3.jar", "931ae21fa8014c3ce686aaa621eae565fefb1a6a"),
        ("asm-all-4.1.jar", "054986e962b88d8660ae4566475658469595ef58"),
        ("bcprov-jdk15on-148.jar", "960dea7c9181ba0b17e8bab0c06a43f0a5f04e65"),
        ("scala-library.jar", "458d046151ad179c85429ed7420ffb1eaf6ddf85"),
    ];
    let with_mappings = |name, sha1| [&FOR_1_5[..], &[(name, sha1)]].concat();
    let files = match mc_version {
        "1.3.2" => vec![ARGO, GUAVA, ASM],
        "1.4" | "1.4.1" | "1.4.2" | "1.4.3" | "1.4.4" | "1.4.5" | "1.4.6" | "1.4.7" => {
            vec![ARGO, GUAVA, ASM, BCPROV]
        }
        "1.5" => {
            with_mappings("deobfuscation_data_1.5.zip", "5f7c142d53776f16304c0bbe10542014abad6af8")
        }
        "1.5.1" => with_mappings(
            "deobfuscation_data_1.5.1.zip",
            "22e221a0d89516c1f721d6cab056a7e37471d0a6",
        ),
        "1.5.2" => with_mappings(
            "deobfuscation_data_1.5.2.zip",
            "446e55cd986582c70fcf12cb27bc00114c5adfd9",
        ),
        _ => Vec::new(),
    };
    files
        .into_iter()
        .map(|(name, sha1)| {
            DownloadRequest::new(format!("{BASE}/{name}"), game_dir.join("lib").join(name), name)
                .hash(Some(ExpectedHash::sha1(sha1)))
        })
        .collect()
}

/// Write a logging configuration for versions whose Log4j can be attacked through chat messages
/// (Log4Shell). Mojang ships the same fix; ours prints plain text instead of XML.
pub(crate) fn hardened_log_config(
    mojang_config_id: &str,
    cache_dir: &Path,
) -> LaunchResult<Option<String>> {
    let (message, filter) = match mojang_config_id {
        // Log4j 2.0-beta9 cannot switch lookups off, so drop messages that contain one.
        "client-1.7.xml" => (
            "%msg",
            r#"<RegexFilter regex="(?s).*\$\{[^}]*\}.*" onMatch="DENY" onMismatch="NEUTRAL"/>"#,
        ),
        "client-1.12.xml" => ("%msg{nolookups}", ""),
        _ => return Ok(None),
    };
    let pattern = format!("[%d{{HH:mm:ss}}] [%t/%level]: {message}%n");
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<Configuration status="WARN">
    <Appenders>
        <Console name="SysOut" target="SYSTEM_OUT">
            <PatternLayout pattern="{pattern}" />
        </Console>
        <RollingRandomAccessFile name="File" fileName="logs/latest.log" filePattern="logs/%d{{yyyy-MM-dd}}-%i.log.gz">
            <PatternLayout pattern="{pattern}" />
            <Policies>
                <TimeBasedTriggeringPolicy />
                <OnStartupTriggeringPolicy />
            </Policies>
        </RollingRandomAccessFile>
    </Appenders>
    <Loggers>
        <Root level="info">
            <filters>
                <MarkerFilter marker="NETWORK_PACKETS" onMatch="DENY" onMismatch="NEUTRAL" />
                {filter}
            </filters>
            <AppenderRef ref="SysOut"/>
            <AppenderRef ref="File"/>
        </Root>
    </Loggers>
</Configuration>
"#
    );
    let path = safe_join(&cache_dir.join("logging"), mojang_config_id)?;
    write_file_atomic(&path, xml.as_bytes())?;
    Ok(Some(format!("-Dlog4j.configurationFile={}", path.display())))
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    fn zip(path: &Path, entries: &[(&str, &str)]) {
        let mut zip = ZipBuilder::create(path).expect("create");
        for (name, text) in entries {
            zip.add_bytes(name, text.as_bytes()).expect("add");
        }
        zip.finish().expect("finish");
    }

    #[test]
    fn natives_skip_metadata_and_replace_old_files() {
        let tmp = TempDir::new().expect("temp dir");
        let (jar, natives) = (tmp.path().join("natives.jar"), tmp.path().join("natives"));
        fs::create_dir_all(&natives).expect("dir");
        fs::write(natives.join("old.dll"), b"old").expect("old");
        zip(&jar, &[("META-INF/MANIFEST.MF", "x"), ("lwjgl.dll", "dll"), ("skip/a.dll", "x")]);
        unpack_natives(&[(jar, vec!["skip/".into()])], &natives).expect("unpack");
        let names: Vec<_> =
            fs::read_dir(&natives).expect("dir").flatten().map(|e| e.file_name()).collect();
        assert_eq!(names, ["lwjgl.dll"]);
    }

    #[test]
    fn jar_mods_override_the_client_in_order() {
        let tmp = TempDir::new().expect("temp dir");
        let path = |name: &str| tmp.path().join(name);
        zip(&path("client.jar"), &[("META-INF/MOJANG.RSA", "x"), ("a", "client"), ("b", "client")]);
        zip(&path("one.jar"), &[("a", "one"), ("c", "one")]);
        zip(&path("two.jar"), &[("a", "two")]);
        let target = path("bin/merged.jar");
        merge_jar_mods(&path("client.jar"), &[path("one.jar"), path("two.jar")], &target)
            .expect("merge");
        let mut merged = ZipReader::open(&target).expect("open");
        assert_eq!(merged.read_text("a").expect("a"), "two");
        assert_eq!(merged.read_text("b").expect("b"), "client");
        assert_eq!(merged.read_text("c").expect("c"), "one");
        assert!(!merged.contains("META-INF/MOJANG.RSA"));
    }

    #[test]
    fn legacy_assets_get_real_names() {
        let tmp = TempDir::new().expect("temp dir");
        let (assets, game) = (tmp.path().join("assets"), tmp.path().join("game"));
        let mut index: AssetIndex = serde_json::from_str(
            r#"{"objects": {"sound/a.ogg": {"hash": "abcdef", "size": 3}}, "virtual": true}"#,
        )
        .expect("index");
        let object = assets.join("objects/ab/abcdef");
        fs::create_dir_all(object.parent().expect("parent")).expect("dir");
        fs::write(&object, b"ogg").expect("object");
        let folder = unpack_legacy_assets(&index, "legacy", &assets, &game).expect("virtual");
        assert!(folder.join("sound/a.ogg").is_file() && folder.starts_with(&assets));

        index.map_to_resources = true;
        let folder = unpack_legacy_assets(&index, "pre-1.6", &assets, &game).expect("resources");
        assert_eq!(folder, game.join("resources"));
        assert!(folder.join("sound/a.ogg").is_file());

        (index.map_to_resources, index.virtual_index) = (false, false);
        assert_eq!(unpack_legacy_assets(&index, "26", &assets, &game).expect("plain"), assets);
    }

    #[test]
    fn the_legacy_home_leads_to_the_instance() {
        let tmp = TempDir::new().expect("temp dir");
        let (instance, game) = (tmp.path().join("i"), tmp.path().join("i/minecraft"));
        fs::create_dir_all(&game).expect("dir");
        let home = legacy_home(&instance, &game).expect("home");
        if !cfg!(target_os = "macos") {
            fs::write(home.join(".minecraft/a.txt"), b"x").expect("write through the link");
            assert!(game.join("a.txt").is_file());
        }
        legacy_home(&instance, &game).expect("reuse");

        // A moved folder gets a new link, and deleting the home never touches the game files.
        let moved = tmp.path().join("other");
        fs::create_dir_all(&moved).expect("dir");
        legacy_home(&instance, &moved).expect("relink");
        fs::remove_dir_all(&home).expect("delete");
        assert!(game.join("a.txt").is_file() || cfg!(target_os = "macos"));
        assert!(moved.is_dir());
    }

    #[test]
    fn only_old_versions_need_the_log_configuration() {
        let tmp = TempDir::new().expect("temp dir");
        for id in ["client-1.7.xml", "client-1.12.xml"] {
            let arg = hardened_log_config(id, tmp.path()).expect("write").expect("argument");
            assert!(arg.ends_with(id));
        }
        let old = fs::read_to_string(tmp.path().join("logging/client-1.7.xml")).expect("read");
        assert!(old.contains(r"(?s).*\$\{[^}]*\}.*"));
        assert_eq!(hardened_log_config("client-1.21.2.xml", tmp.path()).expect("none"), None);
    }
}
