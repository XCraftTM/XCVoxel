//! Collects everything an instance needs to start: metadata, Java, the client, libraries, the
//! mod loader and assets.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tracing::info;
use xcvoxel_core::{
    GameOptions, InstanceRecord, JavaOptions, LauncherConfig, LauncherPaths, LoaderKind, McVersion,
    ProxyConfig, ProxyKind, safe_join, write_file_atomic,
};
use xcvoxel_instance::InstanceSettings;
use xcvoxel_java::{JavaInstallation, ensure_java_runtime, probe_java_executable};
use xcvoxel_meta::{
    ArchKind, AssetIndex, ComponentPatch, InstallerRun, LaunchProfile, Library, LibraryFile,
    LoaderInstaller, MINECRAFT_UID, MavenCoord, MojangMetaClient, OsKind, RuleContext,
    TRAIT_LEGACY_FML, fetch_component, fetch_loader, library_downloads, loader_versions, lwjgl_uid,
    lwjgl_version, preferred_version,
};
use xcvoxel_net::{DownloadProgress, DownloadRequest, ExpectedHash, NetClient, verify_file};

use crate::error::{LaunchError, LaunchResult};
use crate::files::{
    hardened_log_config, legacy_fix, legacy_fml_downloads, legacy_home, merge_jar_mods,
    unpack_legacy_assets, unpack_natives,
};
use crate::options::apply_graphics_backend_option;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchStage {
    ResolvingMetadata,
    CheckingJava,
    DownloadingClient,
    DownloadingLibraries,
    InstallingLoader,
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
            Self::InstallingLoader => "Installing mod loader",
            Self::ExtractingNatives => "Extracting native libraries",
            Self::DownloadingAssets => "Downloading game assets",
            Self::StartingGame => "Starting Minecraft",
            Self::Running => "Running",
            Self::Exited => "Exited",
        }
    }
}

/// Where the game goes right after starting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum QuickPlay {
    /// Folder name of a world.
    World(String),
    /// Server address, optionally with a port.
    Server(String),
}

#[derive(Debug, Clone)]
pub struct PrepareConfig {
    pub instance: InstanceRecord,
    pub settings: InstanceSettings,
    pub launcher: LauncherConfig,
    pub paths: LauncherPaths,
    pub quick_play: Option<QuickPlay>,
    /// Optional proxy password read from OS Keyring when `launcher.proxy.apply_to_minecraft` is true.
    pub proxy_password: Option<String>,
    /// Force strict verification and rebuild of natives, loader processors, and assets.
    pub repair: bool,
}

#[derive(Debug, Clone)]
pub struct PreparedLaunch {
    pub instance: InstanceRecord,
    /// The loader build in use, also when the instance follows the recommended one.
    pub loader_version: Option<String>,
    pub instance_dir: PathBuf,
    pub game_dir: PathBuf,
    pub natives_dir: PathBuf,
    pub libraries_dir: PathBuf,
    pub assets_dir: PathBuf,
    /// Same as `assets_dir`, except for versions that need assets under their real names.
    pub game_assets_dir: PathBuf,
    /// Replacement for the user's home folder, for versions that insist on `.minecraft`.
    pub home_dir: Option<PathBuf>,
    pub java: JavaInstallation,
    pub profile: LaunchProfile,
    pub classpath: Vec<PathBuf>,
    /// Complete `-javaagent` arguments.
    pub agent_args: Vec<String>,
    /// JVM proxy arguments (`-Dhttp.proxyHost=...`, `-DsocksProxyHost=...`, etc.).
    pub proxy_args: Vec<String>,
    /// Secrets embedded in JVM args (such as proxy passwords) that must never appear in logs.
    pub secrets: Vec<String>,
    pub log_config_arg: Option<String>,
    pub options: GameOptions,
    pub quick_play: Option<QuickPlay>,
}

/// Where the game's own file of a version is kept.
pub fn client_file(paths: &LauncherPaths, mc_version: &str) -> LaunchResult<PathBuf> {
    let name = format!("{mc_version}/{mc_version}.jar");
    Ok(safe_join(&paths.cache_dir().join("versions"), &name)?)
}

/// Download and verify every file an instance needs, and install its mod loader.
///
/// Dropping the returned future cancels the work; a later call continues where it stopped.
pub async fn prepare_instance<S, P>(
    net: &NetClient,
    cfg: &PrepareConfig,
    on_stage: S,
    on_progress: P,
) -> LaunchResult<PreparedLaunch>
where
    S: Fn(LaunchStage) + Send + Sync,
    P: Fn(DownloadProgress) + Send + Sync + Clone + 'static,
{
    let paths = &cfg.paths;
    let instance_dir = safe_join(&paths.instances_dir(), &cfg.instance.slug)?;
    let game_dir = instance_dir.join("minecraft");
    let natives_dir = instance_dir.join("natives");
    let libraries_dir = paths.libraries_dir();
    let assets_dir = paths.assets_dir();
    let concurrency = usize::from(cfg.launcher.max_concurrent_downloads).max(1);
    let options = cfg.settings.game.over(&cfg.launcher.game);
    fs::create_dir_all(&game_dir).map_err(LaunchError::io(&game_dir))?;

    // 1. Metadata: Minecraft itself, then every component on top.
    on_stage(LaunchStage::ResolvingMetadata);
    let meta = MojangMetaClient::new();
    let details = meta.fetch_version_details(net, &cfg.instance.mc_version).await?;
    let mut profile = LaunchProfile::from_vanilla(&details);
    let mut patches = load_patches(&instance_dir, &cfg.settings)?;
    // A file with the name of a published part takes its place.
    let mut own = |uid: &str| {
        let ix = patches.iter().position(|(file, _)| file.strip_suffix(".json") == Some(uid))?;
        Some(patches.remove(ix).1)
    };
    if let Some(minecraft) = own(MINECRAFT_UID) {
        profile.apply(&minecraft);
    }
    let uid = lwjgl_uid(&profile.libraries);
    let mut system = RuleContext::current();
    if let Some(lwjgl) = own(uid) {
        profile.replace_lwjgl(&lwjgl);
    } else if let Some(version) = cfg.settings.lwjgl_version.as_deref().filter(|v| !v.is_empty()) {
        profile.replace_lwjgl(&fetch_component(net, uid, version).await?);
    } else if (system.os, system.arch) == (OsKind::Linux, ArchKind::Arm64)
        && let Some(version) = lwjgl_version(&profile.libraries, &system)
    {
        // Mojang has no files for these computers.
        profile.replace_lwjgl(&fetch_component(net, uid, &version).await?);
    }
    let own_loader = cfg.instance.loader.component_uid().and_then(own);
    let (loader_version, installer) = apply_loader(net, cfg, own_loader, &mut profile).await?;
    for (_, patch) in &patches {
        profile.apply(patch);
    }

    // 2. Java
    on_stage(LaunchStage::CheckingJava);
    system.arch = profile.arch(&system);
    let java = find_java(net, cfg, &options.java, &profile, &system, on_progress.clone()).await?;
    info!(java = %java.path.display(), version = %java.version_string, "selected Java runtime");

    // 3. Client JAR. The file name has to match `${version_name}`: Forge ignores the JAR of that
    // name on the class path.
    on_stage(LaunchStage::DownloadingClient);
    let mc_version = &profile.mc_version;
    let client_name = format!("{mc_version}.jar");
    let mut client_jar = client_file(paths, mc_version)?;
    let client = DownloadRequest::new(&profile.client.url, &client_jar, &client_name)
        .hash(Some(ExpectedHash::sha1(&profile.client.sha1)))
        .size(Some(profile.client.size));
    net.download_batch(vec![client], 1, on_progress.clone()).await?;

    // 4. Libraries
    on_stage(LaunchStage::DownloadingLibraries);
    let mut plan = LibraryPlan::default();
    for library in profile.libraries.iter().filter(|library| library.is_allowed(&system)) {
        plan.add(library, &system, &libraries_dir, &instance_dir)?;
    }
    let local_dir = instance_dir.join("libraries");
    let own_jar = match &profile.main_jar {
        Some(jar) => plan.file(jar, &libraries_dir, &local_dir)?,
        None => None,
    };
    let mut jar_mods = Vec::new();
    for library in &profile.jar_mods {
        jar_mods.extend(plan.file(library, &libraries_dir, &instance_dir.join("jarmods"))?);
    }
    let mut agent_args = Vec::new();
    for agent in &profile.agents {
        if let Some(path) = plan.file(&agent.library, &libraries_dir, &local_dir)? {
            agent_args.push(agent_argument(&path, agent.argument.as_deref().unwrap_or_default()));
        }
    }
    if let Some(installer) = &installer {
        let (installer, dir) = (installer.clone(), libraries_dir.clone());
        let unpacked = blocking(move || Ok(installer.unpack_libraries(&dir)?)).await?;
        plan.downloads.retain(|file| !unpacked.contains(&file.path));
    }
    let needs_install = installer
        .as_ref()
        .filter(|installer| installer.has_processors() && !installer.is_done(&libraries_dir));
    if let Some(installer) = needs_install {
        plan.downloads
            .extend(installer.tool_libraries().iter().filter_map(Library::class_path_file));
    }
    let mut seen = HashSet::new();
    plan.downloads.retain(|file| seen.insert(file.path.clone()));
    let mut requests = library_downloads(net, &libraries_dir, plan.downloads).await?;
    if profile.traits.contains(TRAIT_LEGACY_FML) || cfg.instance.loader == LoaderKind::Forge {
        requests.extend(legacy_fml_downloads(mc_version, &game_dir));
    }
    // Mod loaders change the same code, so this is only for the game itself.
    if options.tweaks.old_versions
        && cfg.instance.loader == LoaderKind::Vanilla
        && lost_its_servers(&profile)
    {
        let fix = legacy_fix(&libraries_dir);
        agent_args.push(agent_argument(&fix.dest, ""));
        requests.push(fix);
    }
    net.download_batch(requests, concurrency, on_progress.clone()).await?;

    // 5. Files the loader builds on this computer
    if let Some(installer) = needs_install {
        on_stage(LaunchStage::InstallingLoader);
        let run = InstallerRun {
            java: &java.path,
            mc_version,
            minecraft_jar: &client_jar,
            root: paths.root(),
            libraries_dir: &libraries_dir,
        };
        installer
            .run(&run, |step, steps, tool| {
                on_progress(DownloadProgress {
                    completed_files: step,
                    total_files: steps,
                    downloaded_bytes: 0,
                    total_bytes: 0,
                    current_label: tool.to_string(),
                });
            })
            .await?;
    }
    if let Some(missing) = plan.classpath.iter().find(|path| !path.is_file()) {
        return Err(LaunchError::MissingFile(missing.clone()));
    }
    if cfg.repair {
        let _ = fs::remove_dir_all(&natives_dir);
        let _ = fs::remove_dir_all(instance_dir.join("bin"));
    }
    if own_jar.is_some() || !jar_mods.is_empty() {
        let source = own_jar.unwrap_or(client_jar);
        let target = instance_dir.join("bin").join(&client_name);
        client_jar = target.clone();
        blocking(move || merge_jar_mods(&source, &jar_mods, &target)).await?;
    }
    plan.classpath.push(client_jar);

    // 6. Natives
    on_stage(LaunchStage::ExtractingNatives);
    let (natives, target) = (plan.natives, natives_dir.clone());
    blocking(move || unpack_natives(&natives, &target)).await?;

    // 7. Assets
    on_stage(LaunchStage::DownloadingAssets);
    let index = meta.fetch_asset_index(net, &profile.asset_index).await?;
    let index_id = profile.asset_index.id.clone();
    let index_file = safe_join(&assets_dir.join("indexes"), &format!("{index_id}.json"))?;
    write_file_atomic(&index_file, &serde_json::to_vec(&index)?)?;
    let requests = {
        let (idx, dir, strict) = (index.clone(), assets_dir.clone(), cfg.repair);
        blocking(move || missing_assets(&idx, &dir, strict)).await?
    };
    if !requests.is_empty() {
        info!(count = requests.len(), "downloading missing assets");
        net.download_batch(requests, concurrency, on_progress).await?;
    }
    let home_dir =
        if index.map_to_resources { Some(legacy_home(&instance_dir, &game_dir)?) } else { None };
    let (assets, game) = (assets_dir.clone(), game_dir.clone());
    let game_assets_dir =
        blocking(move || unpack_legacy_assets(&index, &index_id, &assets, &game)).await?;

    // 8. Settings that live in files
    apply_graphics_backend_option(&game_dir, mc_version, cfg.instance.graphics_backend)?;
    let log_config_id = details.logging.and_then(|l| l.client).map(|c| c.file.id);
    let log_config_arg = match log_config_id {
        Some(id) => hardened_log_config(&id, &paths.cache_dir())?,
        None => None,
    };

    let (proxy_args, secrets) =
        build_proxy_args(&cfg.launcher.proxy, cfg.proxy_password.as_deref());

    Ok(PreparedLaunch {
        options,
        instance: cfg.instance.clone(),
        loader_version,
        instance_dir,
        game_dir,
        natives_dir,
        libraries_dir,
        assets_dir,
        game_assets_dir,
        home_dir,
        java,
        profile,
        classpath: plan.classpath,
        agent_args,
        proxy_args,
        secrets,
        log_config_arg,
        quick_play: cfg.quick_play.clone(),
    })
}

/// Build JVM `-D` flags for the configured launcher proxy when `apply_to_minecraft` is enabled.
/// Returns `(args, secrets)` where `secrets` lists values that must be redacted from log previews.
pub(crate) fn build_proxy_args(
    proxy: &ProxyConfig,
    password: Option<&str>,
) -> (Vec<String>, Vec<String>) {
    if !proxy.apply_to_minecraft {
        return (Vec::new(), Vec::new());
    }
    let mut args = Vec::new();
    let mut secrets = Vec::new();
    match proxy.kind {
        ProxyKind::None => {}
        ProxyKind::System => {
            args.push("-Djava.net.useSystemProxies=true".to_string());
        }
        ProxyKind::Http => {
            let host = proxy.clean_host();
            if !host.is_empty() && proxy.port > 0 {
                args.push(format!("-Dhttp.proxyHost={host}"));
                args.push(format!("-Dhttp.proxyPort={}", proxy.port));
                args.push(format!("-Dhttps.proxyHost={host}"));
                args.push(format!("-Dhttps.proxyPort={}", proxy.port));
                let user = proxy.username.trim();
                if !user.is_empty() {
                    args.push(format!("-Dhttp.proxyUser={user}"));
                    args.push(format!("-Dhttps.proxyUser={user}"));
                    if let Some(pass) = password.filter(|p| !p.is_empty()) {
                        args.push(format!("-Dhttp.proxyPassword={pass}"));
                        args.push(format!("-Dhttps.proxyPassword={pass}"));
                        secrets.push(pass.to_string());
                    }
                }
            }
        }
        ProxyKind::Socks5 => {
            let host = proxy.clean_host();
            if !host.is_empty() && proxy.port > 0 {
                args.push(format!("-DsocksProxyHost={host}"));
                args.push(format!("-DsocksProxyPort={}", proxy.port));
                let user = proxy.username.trim();
                if !user.is_empty() {
                    args.push(format!("-Djava.net.socks.username={user}"));
                    if let Some(pass) = password.filter(|p| !p.is_empty()) {
                        args.push(format!("-Djava.net.socks.password={pass}"));
                        secrets.push(pass.to_string());
                    }
                }
            }
        }
    }
    (args, secrets)
}

/// Apply the instance's mod loader, or `own` instead of its published profile. Without a chosen
/// build the recommended one is used.
async fn apply_loader(
    net: &NetClient,
    cfg: &PrepareConfig,
    own: Option<ComponentPatch>,
    profile: &mut LaunchProfile,
) -> LaunchResult<(Option<String>, Option<LoaderInstaller>)> {
    let (loader, mc_version) = (cfg.instance.loader, &cfg.instance.mc_version);
    if loader == LoaderKind::Vanilla {
        return Ok((None, None));
    }
    let no_build = || LaunchError::NoLoaderBuild {
        loader: loader.display_name().to_string(),
        mc_version: mc_version.clone(),
    };
    let version = match cfg.instance.loader_version.as_deref().filter(|v| !v.is_empty()) {
        Some(version) => version.to_string(),
        None => {
            let versions = loader_versions(net, loader, mc_version).await?;
            preferred_version(&versions).ok_or_else(no_build)?.version.clone()
        }
    };
    let bundle =
        fetch_loader(net, loader, mc_version, &version, &cfg.paths.cache_dir(), cfg.repair)
            .await?
            .ok_or_else(no_build)?;
    profile.apply(own.as_ref().unwrap_or(&bundle.patch));
    Ok((Some(version), bundle.installer))
}

/// The components of an instance with the names of their files.
fn load_patches(
    dir: &Path,
    settings: &InstanceSettings,
) -> LaunchResult<Vec<(String, ComponentPatch)>> {
    settings
        .patches
        .iter()
        .filter(|patch| patch.enabled)
        .map(|patch| {
            let path = InstanceSettings::patch_path(dir, &patch.file)?;
            let raw = fs::read(&path).map_err(LaunchError::io(&path))?;
            let content = ComponentPatch::parse(&raw).map_err(|err| LaunchError::InvalidPatch {
                file: patch.file.clone(),
                message: err.to_string(),
            })?;
            Ok((patch.file.clone(), content))
        })
        .collect()
}

/// Newer versions of Java also run what was made for Java 16 and up. Everything older is picky.
fn is_fit(java: u32, needed: u32) -> bool {
    java == needed || (needed >= 16 && java > needed)
}

async fn find_java<P>(
    net: &NetClient,
    cfg: &PrepareConfig,
    options: &JavaOptions,
    profile: &LaunchProfile,
    system: &RuleContext,
    on_progress: P,
) -> LaunchResult<JavaInstallation>
where
    P: Fn(DownloadProgress) + Send + Sync + Clone + 'static,
{
    let needed = profile.java_major;
    let chosen = options.path.as_ref().or_else(|| cfg.launcher.java_paths.get(&needed.to_string()));
    if let Some(path) = chosen {
        let probe = path.clone();
        let java = blocking(move || Ok(probe_java_executable(&probe, false)))
            .await?
            .ok_or_else(|| LaunchError::InvalidCustomJava(path.clone()))?;
        if !options.any_version && !is_fit(java.major, needed) {
            return Err(LaunchError::UnfitJava { found: java.major, needed });
        }
        return Ok(java);
    }
    Ok(ensure_java_runtime(
        net,
        &cfg.paths,
        needed,
        profile.java_component.as_deref(),
        system.arch.name(),
        usize::from(cfg.launcher.max_concurrent_downloads).max(1),
        on_progress,
    )
    .await?)
}

#[derive(Default)]
struct LibraryPlan {
    downloads: Vec<LibraryFile>,
    classpath: Vec<PathBuf>,
    natives: Vec<(PathBuf, Vec<String>)>,
}

impl LibraryPlan {
    fn add(
        &mut self,
        library: &Library,
        ctx: &RuleContext,
        libraries_dir: &Path,
        instance_dir: &Path,
    ) -> LaunchResult<()> {
        if let Some(path) = self.file(library, libraries_dir, &instance_dir.join("libraries"))?
            && !self.classpath.contains(&path)
        {
            self.classpath.push(path);
        }
        if let Some(file) = library.natives_file(ctx) {
            let path = safe_join(libraries_dir, &file.path)?;
            let excludes = library.extract.as_ref().map(|e| e.exclude.clone()).unwrap_or_default();
            self.natives.push((path, excludes));
            self.downloads.push(file);
        }
        Ok(())
    }

    /// Where the JAR of `library` lies. Queues the download, unless the file belongs to the
    /// instance (`local_dir`).
    fn file(
        &mut self,
        library: &Library,
        libraries_dir: &Path,
        local_dir: &Path,
    ) -> LaunchResult<Option<PathBuf>> {
        if library.is_local() {
            let name = library
                .filename
                .clone()
                .or_else(|| MavenCoord::parse(&library.name).map(|coord| coord.file_name()));
            let Some(name) = name else { return Ok(None) };
            let path = safe_join(local_dir, &name)?;
            return if path.is_file() {
                Ok(Some(path))
            } else {
                Err(LaunchError::MissingFile(path))
            };
        }
        let Some(file) = library.class_path_file() else { return Ok(None) };
        let path = safe_join(libraries_dir, &file.path)?;
        self.downloads.push(file);
        Ok(Some(path))
    }
}

/// Whether skins, sounds and sign-ins of a version come from addresses that are gone.
fn lost_its_servers(profile: &LaunchProfile) -> bool {
    let parse = |version: &str| version.parse::<McVersion>().ok();
    matches!(profile.version_type.as_str(), "old_alpha" | "old_beta")
        || parse(&profile.mc_version).is_some_and(|version| Some(version) < parse("1.7.6"))
}

fn agent_argument(path: &Path, argument: &str) -> String {
    if argument.is_empty() {
        format!("-javaagent:{}", path.display())
    } else {
        format!("-javaagent:{}={argument}", path.display())
    }
}

/// Downloads for assets that are missing or (when `verify_hashes` is set) fail SHA-1 check.
fn missing_assets(
    index: &AssetIndex,
    assets_dir: &Path,
    verify_hashes: bool,
) -> LaunchResult<Vec<DownloadRequest>> {
    let mut seen = HashSet::new();
    let mut requests = Vec::new();
    for (name, object) in &index.objects {
        if !seen.insert(&object.hash) {
            continue;
        }
        let dest = safe_join(assets_dir, &object.relative_object_path())?;
        let size_ok = fs::metadata(&dest).is_ok_and(|meta| meta.len() == object.size);
        let valid = if verify_hashes {
            size_ok && verify_file(&dest, &ExpectedHash::sha1(&object.hash)).unwrap_or(false)
        } else {
            size_ok
        };
        if valid {
            continue;
        }
        if verify_hashes && dest.is_file() {
            let _ = fs::remove_file(&dest);
        }
        requests.push(
            DownloadRequest::new(object.download_url(), dest, name)
                .hash(Some(ExpectedHash::sha1(&object.hash)))
                .size(Some(object.size)),
        );
    }
    Ok(requests)
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> LaunchResult<T> + Send + 'static,
) -> LaunchResult<T> {
    tokio::task::spawn_blocking(work).await.unwrap_or_else(|err| {
        Err(LaunchError::Io { path: PathBuf::new(), source: std::io::Error::other(err) })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chosen_java_has_to_fit() {
        assert!(is_fit(21, 21) && is_fit(25, 21) && is_fit(17, 16));
        assert!(!is_fit(17, 21) && !is_fit(21, 8) && !is_fit(8, 17));
    }
}
