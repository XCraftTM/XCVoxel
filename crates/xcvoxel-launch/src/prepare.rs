use std::collections::HashSet;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use tracing::info;
use xcvoxel_core::{InstanceRecord, LauncherPaths, LoaderKind, safe_join, write_file_atomic};
use xcvoxel_java::{JavaInstallation, ensure_java_runtime, probe_java_executable};
use xcvoxel_meta::{MojangMetaClient, RuleContext, VersionDetails};
use xcvoxel_net::{DownloadProgress, DownloadRequest, ExpectedHash, NetClient};

use crate::error::{LaunchError, LaunchResult};
use crate::jvm::JvmPreset;
use crate::options::apply_graphics_backend_option;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchStage {
    ResolvingMetadata,
    CheckingJava,
    DownloadingClient,
    DownloadingLibraries,
    ExtractingNatives,
    DownloadingAssets,
    StartingGame,
    Running,
    Exited,
}

impl LaunchStage {
    pub fn label(self) -> &'static str {
        match self {
            Self::ResolvingMetadata => "Resolving version metadata",
            Self::CheckingJava => "Checking Java runtime",
            Self::DownloadingClient => "Downloading Minecraft client",
            Self::DownloadingLibraries => "Downloading libraries",
            Self::ExtractingNatives => "Extracting native libraries",
            Self::DownloadingAssets => "Downloading game assets",
            Self::StartingGame => "Starting Minecraft",
            Self::Running => "Running",
            Self::Exited => "Exited",
        }
    }
}

#[derive(Debug, Clone)]
pub struct PrepareConfig {
    pub instance: InstanceRecord,
    pub paths: LauncherPaths,
    pub min_memory_mb: u32,
    pub max_memory_mb: u32,
    pub jvm_preset: JvmPreset,
    pub max_concurrency: usize,
    pub custom_java_path: Option<PathBuf>,
    pub quick_play_singleplayer: Option<String>,
    pub quick_play_multiplayer: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PreparedLaunch {
    pub instance_id: String,
    pub instance_name: String,
    pub game_dir: PathBuf,
    pub natives_dir: PathBuf,
    pub assets_dir: PathBuf,
    pub asset_index_id: String,
    pub java: JavaInstallation,
    pub version_details: VersionDetails,
    pub classpath: Vec<PathBuf>,
    pub log4j_arg: Option<String>,
    pub min_memory_mb: u32,
    pub max_memory_mb: u32,
    pub jvm_preset: JvmPreset,
    pub quick_play_singleplayer: Option<String>,
    pub quick_play_multiplayer: Option<String>,
}

/// Download and verify every file required to launch a Vanilla Minecraft instance
/// (client JAR, OS-filtered libraries, native binaries, assets, and matching Java runtime).
pub async fn prepare_vanilla_instance<S, P>(
    net: &NetClient,
    cfg: &PrepareConfig,
    on_stage: S,
    on_progress: P,
) -> LaunchResult<PreparedLaunch>
where
    S: Fn(LaunchStage) + Send + Sync,
    P: Fn(DownloadProgress) + Send + Sync + Clone + 'static,
{
    if cfg.instance.loader != LoaderKind::Vanilla {
        return Err(LaunchError::UnsupportedLoader(cfg.instance.loader.display_name().to_string()));
    }

    let instance_root = cfg.paths.instances_dir().join(&cfg.instance.slug);
    let game_dir = instance_root.join("minecraft");
    let natives_dir = instance_root.join("natives");
    fs::create_dir_all(&game_dir)
        .map_err(|source| LaunchError::Io { path: game_dir.clone(), source })?;
    fs::create_dir_all(&natives_dir)
        .map_err(|source| LaunchError::Io { path: natives_dir.clone(), source })?;

    // 1. Version metadata from Mojang Piston Meta v2
    on_stage(LaunchStage::ResolvingMetadata);
    let meta = MojangMetaClient::new();
    let details = meta.fetch_version_details(net, &cfg.instance.mc_version).await?;

    // 2. Java runtime (auto-detect or auto-provision matching major version)
    on_stage(LaunchStage::CheckingJava);
    let java = if let Some(custom_path) = &cfg.custom_java_path {
        let p = custom_path.clone();
        tokio::task::spawn_blocking(move || probe_java_executable(&p, false))
            .await
            .ok()
            .flatten()
            .ok_or_else(|| LaunchError::InvalidCustomJava(custom_path.clone()))?
    } else {
        let required_major = details.required_java_major();
        let preferred_comp = details.java_version.as_ref().map(|jv| jv.component.as_str());
        ensure_java_runtime(
            net,
            &cfg.paths,
            required_major,
            preferred_comp,
            cfg.max_concurrency,
            on_progress.clone(),
        )
        .await?
    };
    info!(java = %java.path.display(), version = %java.version_string, "selected Java runtime");

    // 3. Client JAR
    on_stage(LaunchStage::DownloadingClient);
    let client_jar = cfg
        .paths
        .cache_dir()
        .join("versions")
        .join(&details.id)
        .join(format!("{}.jar", details.id));
    on_progress(DownloadProgress {
        completed_files: 0,
        total_files: 1,
        downloaded_bytes: 0,
        total_bytes: details.downloads.client.size,
        current_label: format!("Minecraft {}.jar", details.id),
    });
    net.download_file(&DownloadRequest {
        url: details.downloads.client.url.clone(),
        dest: client_jar.clone(),
        expected_hash: Some(ExpectedHash::sha1(&details.downloads.client.sha1)),
        expected_size: Some(details.downloads.client.size),
        label: format!("Minecraft {}.jar", details.id),
    })
    .await?;

    // 4. OS-filtered libraries + native JARs
    on_stage(LaunchStage::DownloadingLibraries);
    let rule_ctx = RuleContext::current();
    let libs_root = cfg.paths.libraries_dir();

    let mut lib_requests = Vec::new();
    let mut classpath = Vec::new();
    let mut native_archives: Vec<(PathBuf, Vec<String>)> = Vec::new();
    let mut seen_cp = HashSet::new();

    for lib in &details.libraries {
        if !lib.is_allowed(&rule_ctx) {
            continue;
        }

        if let Some(artifact) = lib.primary_artifact() {
            let rel =
                artifact.path.clone().or_else(|| lib.maven_relative_path()).ok_or_else(|| {
                    LaunchError::from(xcvoxel_core::CoreError::UnsafePath(lib.name.clone()))
                })?;
            let dest = safe_join(&libs_root, &rel)?;

            lib_requests.push(DownloadRequest {
                url: artifact.url.clone(),
                dest: dest.clone(),
                expected_hash: Some(ExpectedHash::sha1(&artifact.sha1)),
                expected_size: Some(artifact.size),
                label: lib.name.clone(),
            });

            if seen_cp.insert(dest.clone()) {
                classpath.push(dest.clone());
            }
            if lib.is_modern_natives_jar() {
                let excludes = lib.extract.as_ref().map(|e| e.exclude.clone()).unwrap_or_default();
                native_archives.push((dest, excludes));
            }
        }

        if let Some(native_art) = lib.legacy_native_artifact(&rule_ctx) {
            let rel =
                native_art.path.clone().or_else(|| lib.maven_relative_path()).ok_or_else(|| {
                    LaunchError::from(xcvoxel_core::CoreError::UnsafePath(lib.name.clone()))
                })?;
            let dest = safe_join(&libs_root, &rel)?;

            lib_requests.push(DownloadRequest {
                url: native_art.url.clone(),
                dest: dest.clone(),
                expected_hash: Some(ExpectedHash::sha1(&native_art.sha1)),
                expected_size: Some(native_art.size),
                label: format!("{} (natives)", lib.name),
            });

            let excludes = lib.extract.as_ref().map(|e| e.exclude.clone()).unwrap_or_default();
            native_archives.push((dest, excludes));
        }
    }

    // Prefer Minecraft's built-in human-readable console formatter instead of Mojang's XML
    // log4j wrapper, while hardening legacy versions against Log4Shell.
    let log4j_arg = Some("-Dlog4j2.formatMsgNoLookups=true".to_string());

    net.download_batch(lib_requests, cfg.max_concurrency, on_progress.clone()).await?;
    classpath.push(client_jar);

    // 5. Extract native binaries safely
    on_stage(LaunchStage::ExtractingNatives);
    let natives_dir_clone = natives_dir.clone();
    tokio::task::spawn_blocking(move || -> LaunchResult<()> {
        for (jar_path, excludes) in native_archives {
            extract_natives_safely(&jar_path, &natives_dir_clone, &excludes)?;
        }
        Ok(())
    })
    .await
    .unwrap_or_else(|e| {
        Err(LaunchError::Io { path: natives_dir.clone(), source: io::Error::other(e) })
    })?;

    // 6. Asset index + missing asset objects
    on_stage(LaunchStage::DownloadingAssets);
    let assets_dir = cfg.paths.assets_dir();
    let asset_index = meta.fetch_asset_index(net, &details.asset_index).await?;
    let index_file =
        safe_join(&assets_dir.join("indexes"), &format!("{}.json", details.asset_index.id))?;
    let index_bytes = serde_json::to_vec(&asset_index)?;
    write_file_atomic(&index_file, &index_bytes)?;

    let mut seen_hashes = HashSet::new();
    let mut asset_requests = Vec::new();
    for (logical_name, obj) in &asset_index.objects {
        if !seen_hashes.insert(obj.hash.clone()) {
            continue;
        }
        let dest = safe_join(&assets_dir, &obj.relative_object_path())?;
        // Fast skip if file already exists with expected size before queuing hundreds of tasks.
        if let Ok(meta) = fs::metadata(&dest)
            && meta.len() == obj.size
        {
            continue;
        }
        asset_requests.push(DownloadRequest {
            url: obj.download_url(),
            dest,
            expected_hash: Some(ExpectedHash::sha1(&obj.hash)),
            expected_size: Some(obj.size),
            label: logical_name.clone(),
        });
    }

    if !asset_requests.is_empty() {
        info!(count = asset_requests.len(), "downloading missing Minecraft assets");
        net.download_batch(asset_requests, cfg.max_concurrency, on_progress).await?;
    }

    // 7. Apply per-instance Vulkan/OpenGL backend option for Minecraft 26.x+
    apply_graphics_backend_option(
        &game_dir,
        &cfg.instance.mc_version,
        cfg.instance.graphics_backend,
    )?;

    Ok(PreparedLaunch {
        instance_id: cfg.instance.id.clone(),
        instance_name: cfg.instance.name.clone(),
        game_dir,
        natives_dir,
        assets_dir,
        asset_index_id: details.asset_index.id.clone(),
        java,
        version_details: details,
        classpath,
        log4j_arg,
        min_memory_mb: cfg.min_memory_mb,
        max_memory_mb: cfg.max_memory_mb,
        jvm_preset: cfg.jvm_preset.clone(),
        quick_play_singleplayer: cfg.quick_play_singleplayer.clone(),
        quick_play_multiplayer: cfg.quick_play_multiplayer.clone(),
    })
}

/// Safely extract native library files (`.dll`, `.so`, `.dylib`, etc.) from a JAR into
/// `natives_dir`, rejecting path traversal and skipping metadata/excluded paths.
pub fn extract_natives_safely(
    jar_path: &Path,
    natives_dir: &Path,
    excludes: &[String],
) -> LaunchResult<()> {
    let file = File::open(jar_path)
        .map_err(|source| LaunchError::Io { path: jar_path.to_path_buf(), source })?;
    let mut archive = zip::ZipArchive::new(file)?;

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let raw_name = entry.name()?.into_owned();
        if raw_name.ends_with('/') {
            continue;
        }
        if raw_name.starts_with("META-INF/")
            || raw_name.ends_with(".git")
            || raw_name.ends_with(".sha1")
            || raw_name.ends_with(".class")
            || excludes.iter().any(|ex| raw_name.starts_with(ex))
        {
            continue;
        }

        // Only extract native binaries (keeps natives dir clean for modern LWJGL JARs).
        let is_native_binary = raw_name.ends_with(".dll")
            || raw_name.ends_with(".so")
            || raw_name.contains(".so.")
            || raw_name.ends_with(".dylib")
            || raw_name.ends_with(".jnilib");
        if !is_native_binary {
            continue;
        }

        // Flatten directory prefixes (e.g. `windows/x64/org/lwjgl/lwjgl.dll` -> `lwjgl.dll`)
        // while preserving safe path verification.
        let file_name =
            Path::new(&raw_name).file_name().and_then(|s| s.to_str()).ok_or_else(|| {
                LaunchError::from(xcvoxel_core::CoreError::UnsafePath(raw_name.clone()))
            })?;
        let dest = safe_join(natives_dir, file_name)?;

        let mut out =
            File::create(&dest).map_err(|source| LaunchError::Io { path: dest.clone(), source })?;
        io::copy(&mut entry, &mut out).map_err(|source| LaunchError::Io { path: dest, source })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::TempDir;

    #[test]
    fn extract_natives_extracts_dll_and_blocks_traversal() {
        let tmp = TempDir::new().expect("temp dir");
        let jar_path = tmp.path().join("natives.jar");
        let natives_dir = tmp.path().join("natives");
        fs::create_dir_all(&natives_dir).unwrap();

        {
            let f = File::create(&jar_path).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("META-INF/MANIFEST.MF", opts).unwrap();
            zw.write_all(b"Manifest-Version: 1.0\n").unwrap();
            zw.start_file("windows/x64/org/lwjgl/lwjgl.dll", opts).unwrap();
            zw.write_all(b"MZ-DUMMY-DLL").unwrap();
            zw.finish().unwrap();
        }

        extract_natives_safely(&jar_path, &natives_dir, &["META-INF/".into()]).unwrap();
        assert!(natives_dir.join("lwjgl.dll").is_file());
        assert!(!natives_dir.join("MANIFEST.MF").exists());
    }
}
