use std::collections::HashMap;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use flate2::read::GzDecoder;
use serde::Deserialize;
use tar::Archive;
use tracing::{info, warn};
use xcvoxel_core::{LauncherPaths, safe_join};
use xcvoxel_net::{DownloadProgress, DownloadRequest, ExpectedHash, NetClient};

use crate::detect::{
    JavaInstallation, UNFINISHED_MARK, detect_installations, java_binary_name,
    probe_java_executable, select_exact_runtime,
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

/// The processor to install a Java version for. Java 8 and 16 were never made for Apple's
/// processors or Windows on ARM, but both also run programs for Intel.
pub fn arch_for_java(major: u32) -> &'static str {
    let own = std::env::consts::ARCH;
    let is_translated = own == "aarch64" && !cfg!(target_os = "linux") && major < 17;
    if is_translated { "x86_64" } else { own }
}

/// What Mojang calls this system on a processor. It has no Java for ARM on Linux.
fn mojang_platform_key(arch: &str) -> Option<&'static str> {
    Some(match (std::env::consts::OS, arch) {
        ("windows", "aarch64") => "windows-arm64",
        ("windows", "x86") => "windows-x86",
        ("windows", _) => "windows-x64",
        ("macos", "aarch64") => "mac-os-arm64",
        ("macos", _) => "mac-os",
        (_, "x86") => "linux-i386",
        (_, "x86_64") => "linux",
        _ => return None,
    })
}

fn adoptium_os_arch(arch: &str) -> (&'static str, &'static str) {
    let os = match std::env::consts::OS {
        "windows" => "windows",
        "macos" => "mac",
        _ => "linux",
    };
    let arch = match arch {
        "aarch64" => "aarch64",
        "x86" => "x32",
        _ => "x64",
    };
    (os, arch)
}

/// Folder of a runtime. Those for another processor than the computer's have it in their name.
fn runtime_dir(paths: &LauncherPaths, name: &str, arch: &str) -> PathBuf {
    let is_own = arch == std::env::consts::ARCH;
    paths.runtimes_dir().join(if is_own { name.into() } else { format!("{name}-{arch}") })
}

/// Ensure a compatible Java runtime of `required_major` is installed locally,
/// checking existing installations first and auto-provisioning from Mojang (with Adoptium
/// fallback) when missing.
pub async fn ensure_java_runtime<F>(
    net: &NetClient,
    paths: &LauncherPaths,
    required_major: u32,
    preferred_component: Option<&str>,
    arch: &str,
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

    if let Some(found) = select_exact_runtime(&existing, required_major, arch) {
        return Ok(found.clone());
    }

    let component = preferred_component.or_else(|| component_for_java_major(required_major));
    if let Some(comp) = component {
        let progress = on_progress.clone();
        match provision_mojang_runtime(net, paths, comp, arch, max_concurrency, progress).await {
            Ok(installed) => return Ok(installed),
            Err(err) => {
                warn!(component = comp, %err, "Mojang Java runtime provisioning failed; falling back to Eclipse Adoptium");
            }
        }
    }

    // Nobody has Java 16 for ARM. Games that ask for it also run with the next one.
    let major = if arch == "aarch64" && required_major == 16 { 17 } else { required_major };
    if let Some(found) = select_exact_runtime(&existing, major, arch) {
        return Ok(found.clone());
    }
    provision_adoptium_runtime(net, paths, major, arch, on_progress).await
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
    arch: &str,
    max_concurrency: usize,
    on_progress: F,
) -> JavaResult<JavaInstallation>
where
    F: Fn(DownloadProgress) + Send + Sync + 'static,
{
    let platform = mojang_platform_key(arch).unwrap_or(arch);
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

    let runtime_root = runtime_dir(paths, component, arch);
    let _lock = lock(&runtime_root).await;
    if let Some(installed) = finished(&runtime_root) {
        return Ok(installed);
    }
    begin(&runtime_root)?;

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
                requests.push(
                    DownloadRequest::new(
                        downloads.raw.url,
                        dest,
                        format!("{component}: {rel_path}"),
                    )
                    .hash(Some(ExpectedHash::sha1(downloads.raw.sha1)))
                    .size(Some(downloads.raw.size)),
                );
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

    finish(&runtime_root)
}

/// Wait until nobody else installs a runtime, in this program or another one, and keep others out
/// as long as the file is open. `None` on drives without locks.
async fn lock(root: &Path) -> Option<Arc<File>> {
    let path = root.with_file_name(format!("{}.lock", root.file_name()?.to_str()?));
    let wait = move || {
        fs::create_dir_all(path.parent()?).ok()?;
        let file = File::options().write(true).create(true).truncate(false).open(&path).ok()?;
        file.lock().ok()?;
        Some(Arc::new(file))
    };
    tokio::task::spawn_blocking(wait).await.ok()?
}

/// The runtime somebody else has installed meanwhile.
fn finished(root: &Path) -> Option<JavaInstallation> {
    if root.join(UNFINISHED_MARK).exists() {
        return None;
    }
    probe_java_executable(&find_java_executable_in(root)?, true)
}

/// Mark a runtime as incomplete, so nobody uses it if its download is cut off.
fn begin(root: &Path) -> JavaResult<()> {
    let mark = root.join(UNFINISHED_MARK);
    fs::create_dir_all(root)
        .and_then(|()| fs::write(&mark, []))
        .map_err(|source| JavaError::Io { path: mark, source })
}

/// Check that a runtime works and let it be used from now on.
fn finish(root: &Path) -> JavaResult<JavaInstallation> {
    let missing = || JavaError::MissingExecutable(root.to_path_buf());
    let java_bin = find_java_executable_in(root).ok_or_else(missing)?;
    let found = probe_java_executable(&java_bin, true).ok_or_else(missing)?;
    let mark = root.join(UNFINISHED_MARK);
    fs::remove_file(&mark).map_err(|source| JavaError::Io { path: mark, source })?;
    Ok(found)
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
    arch: &str,
    on_progress: F,
) -> JavaResult<JavaInstallation>
where
    F: Fn(DownloadProgress) + Send + Sync + 'static,
{
    let dest_root = runtime_dir(paths, &format!("temurin-{major}"), arch);
    let lock = lock(&dest_root).await;
    if let Some(installed) = finished(&dest_root) {
        return Ok(installed);
    }
    let (os, arch) = adoptium_os_arch(arch);
    let url = format!(
        "https://api.adoptium.net/v3/assets/latest/{major}/hotspot?os={os}&architecture={arch}&image_type=jre"
    );

    let assets: Vec<AdoptiumAsset> = net.get_json(&url).await?;
    let pkg =
        assets.into_iter().next().map(|a| a.binary.package).ok_or_else(|| {
            JavaError::RuntimeUnavailable { major, platform: format!("{os}-{arch}") }
        })?;

    let archive_path = paths.cache_dir().join("java").join(&pkg.name);
    let label = format!("Eclipse Temurin Java {major}");
    let archive = DownloadRequest::new(pkg.link, archive_path.clone(), label)
        .hash(Some(ExpectedHash::sha256(pkg.checksum)))
        .size(Some(pkg.size));
    net.download_batch(vec![archive], 1, on_progress).await?;

    let archive_for_extract = archive_path.clone();
    let dest_for_extract = dest_root.clone();
    let pkg_name = pkg.name.clone();
    let held = lock.clone();
    tokio::task::spawn_blocking(move || -> JavaResult<()> {
        // This goes on if somebody cancels the installation.
        let _held = held;
        if dest_for_extract.exists() {
            let _ = fs::remove_dir_all(&dest_for_extract);
        }
        begin(&dest_for_extract)?;
        if pkg_name.ends_with(".zip") {
            extract_zip_safely(&archive_for_extract, &dest_for_extract)?;
        } else {
            extract_targz_safely(&archive_for_extract, &dest_for_extract)?;
        }
        let _ = fs::remove_file(&archive_for_extract);
        Ok(())
    })
    .await
    .unwrap_or_else(|e| {
        Err(JavaError::Io { path: dest_root.clone(), source: io::Error::other(e) })
    })?;

    finish(&dest_root)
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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[tokio::test]
    async fn a_runtime_is_installed_by_one_at_a_time() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join("temurin-21");
        let first = lock(&root).await;
        assert!(first.is_some());
        assert!(lock(&tmp.path().join("temurin-17")).await.is_some());

        let waiting = tokio::spawn({
            let root = root.clone();
            async move {
                let _lock = lock(&root).await;
                finished(&root)
            }
        });
        begin(&root).unwrap();
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::write(root.join("bin").join(java_binary_name()), "").unwrap();
        fs::write(root.join("release"), "JAVA_VERSION=\"21.0.5\"\n").unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!waiting.is_finished());
        finish(&root).unwrap();
        drop(first);
        assert_eq!(waiting.await.unwrap().expect("the one that was just installed").major, 21);
    }
}
