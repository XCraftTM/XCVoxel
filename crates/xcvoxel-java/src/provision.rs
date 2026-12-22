use std::collections::HashMap;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
use serde::Deserialize;
use tar::Archive;
use tracing::{info, warn};
use xcvoxel_core::{LauncherPaths, safe_join};
use xcvoxel_net::{DownloadProgress, DownloadRequest, ExpectedHash, NetClient};

use crate::detect::{
    JavaInstallation, detect_installations, java_binary_name, probe_java_executable,
    select_exact_runtime,
};
use crate::error::{JavaError, JavaResult};

pub const MOJANG_JAVA_RUNTIME_MANIFEST: &str = "https://launchermeta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";

/// Map a required Java major version to its canonical Mojang runtime component name.
pub fn component_for_java_major(major: u32) -> Option<&'static str> {
    match major {
        25 => Some("java-runtime-epsilon"),
        21 => Some("java-runtime-delta"),
        17 => Some("java-runtime-gamma"),
        16 => Some("java-runtime-alpha"),
        8 => Some("jre-legacy"),
        _ => None,
    }
}

fn mojang_platform_key() -> &'static str {
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    {
        "windows-arm64"
    }
    #[cfg(all(target_os = "windows", target_arch = "x86"))]
    {
        "windows-x86"
    }
    #[cfg(all(target_os = "windows", not(any(target_arch = "aarch64", target_arch = "x86"))))]
    {
        "windows-x64"
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "mac-os-arm64"
    }
    #[cfg(all(target_os = "macos", not(target_arch = "aarch64")))]
    {
        "mac-os"
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos"), target_arch = "x86"))]
    {
        "linux-i386"
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos"), not(target_arch = "x86")))]
    {
        "linux"
    }
}

fn adoptium_os_arch() -> (&'static str, &'static str) {
    let os = if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "mac"
    } else {
        "linux"
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "aarch64",
        "x86" => "x32",
        _ => "x64",
    };
    (os, arch)
}

/// Ensure a compatible Java runtime of `required_major` is installed locally,
/// checking existing installations first and auto-provisioning from Mojang (with Adoptium
/// fallback) when missing.
pub async fn ensure_java_runtime<F>(
    net: &NetClient,
    paths: &LauncherPaths,
    required_major: u32,
    preferred_component: Option<&str>,
    max_concurrency: usize,
    on_progress: F,
) -> JavaResult<JavaInstallation>
where
    F: Fn(DownloadProgress) + Send + Sync + Clone + 'static,
{
    let paths_clone = paths.clone();
    let existing = tokio::task::spawn_blocking(move || detect_installations(&paths_clone))
        .await
        .unwrap_or_default();

    if let Some(found) = select_exact_runtime(&existing, required_major) {
        return Ok(found.clone());
    }

    let component = preferred_component.or_else(|| component_for_java_major(required_major));
    if let Some(comp) = component {
        match provision_mojang_runtime(net, paths, comp, max_concurrency, on_progress.clone()).await
        {
            Ok(installed) => return Ok(installed),
            Err(err) => {
                warn!(component = comp, %err, "Mojang Java runtime provisioning failed; falling back to Eclipse Adoptium");
            }
        }
    }

    provision_adoptium_runtime(net, paths, required_major, on_progress).await
}

#[derive(Debug, Deserialize)]
struct MojangRuntimeEntry {
    manifest: MojangArtifactRef,
}

#[derive(Debug, Deserialize)]
struct MojangArtifactRef {
    sha1: String,
    size: u64,
    url: String,
}

#[derive(Debug, Deserialize)]
struct MojangComponentManifest {
    files: HashMap<String, MojangFileNode>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum MojangFileNode {
    Directory,
    File {
        downloads: MojangFileDownloads,
        #[serde(default)]
        executable: bool,
    },
    Link {
        target: String,
    },
}

#[derive(Debug, Deserialize)]
struct MojangFileDownloads {
    raw: MojangArtifactRef,
}

/// Download and materialize an official Mojang Java runtime component (e.g. `java-runtime-epsilon`).
pub async fn provision_mojang_runtime<F>(
    net: &NetClient,
    paths: &LauncherPaths,
    component: &str,
    max_concurrency: usize,
    on_progress: F,
) -> JavaResult<JavaInstallation>
where
    F: Fn(DownloadProgress) + Send + Sync + 'static,
{
    let platform = mojang_platform_key();
    let all: HashMap<String, HashMap<String, Vec<MojangRuntimeEntry>>> =
        net.get_json_cached(MOJANG_JAVA_RUNTIME_MANIFEST, 6 * 3600, None).await?;

    let entry = all
        .get(platform)
        .and_then(|comps| comps.get(component))
        .and_then(|list| list.first())
        .ok_or_else(|| JavaError::RuntimeUnavailable {
            major: 0,
            platform: format!("{platform}/{component}"),
        })?;

    let manifest: MojangComponentManifest = net
        .get_json_cached(&entry.manifest.url, 30 * 24 * 3600, Some(&entry.manifest.sha1))
        .await?;

    let runtime_root = paths.runtimes_dir().join(component);
    fs::create_dir_all(&runtime_root)
        .map_err(|source| JavaError::Io { path: runtime_root.clone(), source })?;

    let mut requests = Vec::new();
    let mut executable_paths = Vec::new();
    let mut symlinks: Vec<(PathBuf, String)> = Vec::new();

    for (rel_path, node) in manifest.files {
        let dest = safe_join(&runtime_root, &rel_path)?;
        match node {
            MojangFileNode::Directory => {
                fs::create_dir_all(&dest).map_err(|source| JavaError::Io { path: dest, source })?;
            }
            MojangFileNode::File { downloads, executable } => {
                if executable {
                    executable_paths.push(dest.clone());
                }
                requests.push(DownloadRequest {
                    url: downloads.raw.url,
                    dest,
                    expected_hash: Some(ExpectedHash::sha1(downloads.raw.sha1)),
                    expected_size: Some(downloads.raw.size),
                    label: format!("{component}: {rel_path}"),
                });
            }
            MojangFileNode::Link { target } => {
                symlinks.push((dest, target));
            }
        }
    }

    info!(component, files = requests.len(), "provisioning Mojang Java runtime");
    net.download_batch(requests, max_concurrency, on_progress).await?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        for exe in executable_paths {
            if let Ok(meta) = fs::metadata(&exe) {
                let mut perms = meta.permissions();
                perms.set_mode(perms.mode() | 0o111);
                let _ = fs::set_permissions(&exe, perms);
            }
        }
        for (link_path, target) in symlinks {
            if let Some(parent) = link_path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::remove_file(&link_path);
            let _ = symlink(target, &link_path);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (executable_paths, symlinks);
    }

    let java_bin = find_java_executable_in(&runtime_root)
        .ok_or_else(|| JavaError::MissingExecutable(runtime_root.clone()))?;
    probe_java_executable(&java_bin, true).ok_or_else(|| JavaError::MissingExecutable(runtime_root))
}

#[derive(Debug, Deserialize)]
struct AdoptiumAsset {
    binary: AdoptiumBinary,
}

#[derive(Debug, Deserialize)]
struct AdoptiumBinary {
    package: AdoptiumPackage,
}

#[derive(Debug, Deserialize)]
struct AdoptiumPackage {
    link: String,
    checksum: String,
    size: u64,
    name: String,
}

/// Download and safely extract a Temurin JRE from Eclipse Adoptium API v3.
pub async fn provision_adoptium_runtime<F>(
    net: &NetClient,
    paths: &LauncherPaths,
    major: u32,
    on_progress: F,
) -> JavaResult<JavaInstallation>
where
    F: Fn(DownloadProgress) + Send + Sync + 'static,
{
    let (os, arch) = adoptium_os_arch();
    let url = format!(
        "https://api.adoptium.net/v3/assets/latest/{major}/hotspot?os={os}&architecture={arch}&image_type=jre"
    );

    let assets: Vec<AdoptiumAsset> = net.get_json(&url).await?;
    let pkg =
        assets.into_iter().next().map(|a| a.binary.package).ok_or_else(|| {
            JavaError::RuntimeUnavailable { major, platform: format!("{os}-{arch}") }
        })?;

    let archive_path = paths.cache_dir().join("java").join(&pkg.name);
    on_progress(DownloadProgress {
        completed_files: 0,
        total_files: 1,
        downloaded_bytes: 0,
        total_bytes: pkg.size,
        current_label: format!("Eclipse Temurin Java {major}"),
    });

    net.download_file(&DownloadRequest {
        url: pkg.link,
        dest: archive_path.clone(),
        expected_hash: Some(ExpectedHash::sha256(pkg.checksum)),
        expected_size: Some(pkg.size),
        label: format!("Eclipse Temurin Java {major}"),
    })
    .await?;

    let dest_root = paths.runtimes_dir().join(format!("temurin-{major}"));
    let archive_for_extract = archive_path.clone();
    let dest_for_extract = dest_root.clone();
    let pkg_name = pkg.name.clone();
    tokio::task::spawn_blocking(move || -> JavaResult<()> {
        if dest_for_extract.exists() {
            let _ = fs::remove_dir_all(&dest_for_extract);
        }
        fs::create_dir_all(&dest_for_extract)
            .map_err(|source| JavaError::Io { path: dest_for_extract.clone(), source })?;

        if pkg_name.ends_with(".zip") {
            extract_zip_safely(&archive_for_extract, &dest_for_extract)?;
        } else {
            extract_targz_safely(&archive_for_extract, &dest_for_extract)?;
        }
        Ok(())
    })
    .await
    .unwrap_or_else(|e| {
        Err(JavaError::Io { path: dest_root.clone(), source: io::Error::other(e) })
    })?;

    on_progress(DownloadProgress {
        completed_files: 1,
        total_files: 1,
        downloaded_bytes: pkg.size,
        total_bytes: pkg.size,
        current_label: format!("Installed Temurin Java {major}"),
    });

    let java_bin = find_java_executable_in(&dest_root)
        .ok_or_else(|| JavaError::MissingExecutable(dest_root.clone()))?;
    probe_java_executable(&java_bin, true).ok_or_else(|| JavaError::MissingExecutable(dest_root))
}

fn find_java_executable_in(root: &Path) -> Option<PathBuf> {
    let direct = root.join("bin").join(java_binary_name());
    if direct.is_file() {
        return Some(direct);
    }
    let mac_bundle =
        root.join("jre.bundle").join("Contents").join("Home").join("bin").join(java_binary_name());
    if mac_bundle.is_file() {
        return Some(mac_bundle);
    }

    // Recurse up to 3 levels for top-level archive folder names like `jdk-21.0.5+11-jre/`.
    find_java_recursive(root, 4)
}

fn find_java_recursive(dir: &Path, depth: usize) -> Option<PathBuf> {
    let candidate = dir.join("bin").join(java_binary_name());
    if candidate.is_file() {
        return Some(candidate);
    }
    if depth == 0 {
        return None;
    }
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir()
            && let Some(found) = find_java_recursive(&p, depth - 1)
        {
            return Some(found);
        }
    }
    None
}

fn extract_zip_safely(archive_path: &Path, dest_root: &Path) -> JavaResult<()> {
    let file = File::open(archive_path)
        .map_err(|source| JavaError::Io { path: archive_path.to_path_buf(), source })?;
    let mut archive = zip::ZipArchive::new(file)?;

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let raw_name = entry.name()?.into_owned();
        if raw_name.ends_with('/') {
            let dir_path = safe_join(dest_root, raw_name.trim_end_matches('/'))?;
            fs::create_dir_all(&dir_path)
                .map_err(|source| JavaError::Io { path: dir_path, source })?;
            continue;
        }
        let out_path = safe_join(dest_root, &raw_name)?;
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|source| JavaError::Io { path: parent.to_path_buf(), source })?;
        }
        let mut out_file = File::create(&out_path)
            .map_err(|source| JavaError::Io { path: out_path.clone(), source })?;
        io::copy(&mut entry, &mut out_file)
            .map_err(|source| JavaError::Io { path: out_path.clone(), source })?;
    }
    Ok(())
}

fn extract_targz_safely(archive_path: &Path, dest_root: &Path) -> JavaResult<()> {
    let file = File::open(archive_path)
        .map_err(|source| JavaError::Io { path: archive_path.to_path_buf(), source })?;
    let decoder = GzDecoder::new(file);
    let mut archive = Archive::new(decoder);

    for entry_res in archive
        .entries()
        .map_err(|source| JavaError::Io { path: archive_path.to_path_buf(), source })?
    {
        let mut entry = entry_res
            .map_err(|source| JavaError::Io { path: archive_path.to_path_buf(), source })?;
        let rel = entry
            .path()
            .map_err(|source| JavaError::Io { path: archive_path.to_path_buf(), source })?
            .to_string_lossy()
            .into_owned();
        if rel.is_empty() || rel == "." {
            continue;
        }
        let out_path = safe_join(dest_root, &rel)?;
        if entry.header().entry_type().is_dir() {
            fs::create_dir_all(&out_path)
                .map_err(|source| JavaError::Io { path: out_path, source })?;
        } else if entry.header().entry_type().is_file() {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|source| JavaError::Io { path: parent.to_path_buf(), source })?;
            }
            let mut out_file = File::create(&out_path)
                .map_err(|source| JavaError::Io { path: out_path.clone(), source })?;
            io::copy(&mut entry, &mut out_file)
                .map_err(|source| JavaError::Io { path: out_path.clone(), source })?;
            #[cfg(unix)]
            if let Ok(mode) = entry.header().mode() {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&out_path, fs::Permissions::from_mode(mode));
            }
        }
    }
    Ok(())
}
