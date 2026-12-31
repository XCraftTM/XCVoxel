//! Puts planned files into an instance and remembers where they came from.

use std::fs;
use std::path::{Path, PathBuf};

use xcvoxel_core::{ContentType, CoreError, LoaderKind, in_parallel, safe_join};
use xcvoxel_instance::content::{DISABLED_SUFFIX, set_enabled};
use xcvoxel_instance::index::enabled_name;
use xcvoxel_instance::{
    ContentIndex, ContentItem, ContentKind, InstanceError, ModMetadata, TrackedFile, inspect_mod,
};
use xcvoxel_net::{DownloadProgress, DownloadRequest, NetClient};

use crate::error::{StoreError, StoreResult};
use crate::manual::ManualDownload;
use crate::model::{FileSource, Target, Version, VersionFile};
use crate::resolve::PlannedItem;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstallReport {
    /// Files now in the instance.
    pub installed: Vec<(ContentKind, String)>,
    /// Files the user has to fetch in the browser.
    pub manual: Vec<ManualDownload>,
    /// Files that are not what their store said.
    pub left_out: Vec<LeftOut>,
}

/// A mod that was downloaded, but not installed after a look into its file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    pub name: String,
    pub version: String,
    pub reason: Misfit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Misfit {
    /// It is made for other versions of Minecraft or another loader, which these are.
    MadeFor(String),
    /// It does not contain the mod with this id.
    OtherMod(String),
}

impl std::fmt::Display for LeftOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { name, version, reason } = self;
        match reason {
            Misfit::MadeFor(target) => write!(f, "{name} {version} is really made for {target}"),
            Misfit::OtherMod(id) => write!(f, "{name} {version} does not contain {id}"),
        }
    }
}

/// The index entry for an item.
pub fn tracked_file(item: &PlannedItem, file: &VersionFile) -> TrackedFile {
    TrackedFile {
        name: item.project.title.clone(),
        file_name: file.file_name.clone(),
        store_id: item.version.store_id.clone(),
        project_id: item.version.project_id.clone(),
        version_id: item.version.id.clone(),
        version_name: item.version.name.clone(),
        // Links with a sign-in are useless later and may contain a secret.
        url: match &file.source {
            FileSource::Direct { urls, headers } if headers.is_empty() => urls.first().cloned(),
            _ => None,
        },
        hashes: file.hashes.clone(),
        pinned: false,
        dependency: item.dependency,
        rejected: None,
    }
}

/// Folders of the instance something is installed into.
#[derive(Debug, Clone, Copy)]
pub struct InstanceDirs<'a> {
    pub instance: &'a Path,
    pub game: &'a Path,
    /// Files wait here until all of them have arrived. The caller makes and deletes this folder,
    /// which nothing else may use and which should be on the drive of the instance.
    pub staging: &'a Path,
}

/// Download all items and replace older versions of the same projects.
///
/// Nothing in the instance changes before every download has arrived and was verified. Mods that
/// do not fit `target`, although their store said so, are left out.
pub async fn install_items<P>(
    net: &NetClient,
    dirs: InstanceDirs<'_>,
    items: &[PlannedItem],
    target: &Target,
    concurrency: usize,
    on_progress: P,
) -> StoreResult<InstallReport>
where
    P: Fn(DownloadProgress) + Send + Sync + Clone + 'static,
{
    let index = ContentIndex::new(dirs.instance);
    let mut report = InstallReport::default();
    let mut downloads = Vec::new();
    let mut arrivals = Vec::new();
    for (ix, item) in items.iter().enumerate() {
        if item.switch_on.is_some() {
            continue;
        }
        let file = item
            .version
            .files
            .first()
            .ok_or_else(|| StoreError::NotFound(item.version.name.clone()))?;
        check_file_name(&file.file_name)?;
        let tracked = tracked_file(item, file);
        match &file.source {
            FileSource::Direct { urls, headers } => {
                // Different projects may use the same file name.
                let staged = dirs.staging.join(ix.to_string()).join(&file.file_name);
                downloads.push(Mirrors {
                    urls: urls.clone(),
                    request: DownloadRequest::new("", &staged, &item.project.title)
                        .hash(file.hashes.best())
                        .size(file.size)
                        .headers(headers.clone()),
                });
                arrivals.push((item, staged, tracked));
            }
            FileSource::Manual { page_url, .. } => report.manual.push(ManualDownload {
                title: item.project.title.clone(),
                page_url: page_url.clone(),
                file_name: file.file_name.clone(),
                hashes: file.hashes.clone(),
                fingerprint: file.fingerprint,
                size: file.size,
                path: format!("{}/{}", item.kind.dir_name(), file.file_name),
                tracked: Some((item.kind, tracked)),
            }),
        }
    }
    download_all(net, downloads, concurrency, on_progress).await?;
    let misfits = in_parallel(&arrivals, |part| {
        part.iter().map(|(item, staged, _)| misfit(item, staged, target)).collect()
    });
    let is_asked_for = |item: &PlannedItem| item.needed_by.is_empty();
    let mut wanted = items.iter().filter(|item| is_asked_for(item)).count();
    let mut fitting = Vec::new();
    for ((item, staged, tracked), misfit) in arrivals.into_iter().zip(misfits) {
        let Some(reason) = misfit else {
            fitting.push((item, staged, tracked));
            continue;
        };
        // Otherwise it would be offered as an update again and again.
        for old in index.list(item.kind).into_iter().filter(|old| old.is_same_project(&tracked)) {
            let rejected = Some(tracked.version_id.clone());
            index.put(item.kind, &TrackedFile { rejected, ..old })?;
        }
        let (name, version) = (tracked.name, tracked.version_name);
        report.left_out.push(LeftOut { name, version, reason });
        wanted -= usize::from(is_asked_for(item));
    }
    if wanted == 0 && !report.left_out.is_empty() {
        // Nobody needs the rest either.
        return Ok(report);
    }
    for (item, staged, tracked) in fitting {
        let name = place_file(&index, dirs.game, item.kind, &staged, &tracked)?;
        report.installed.push((item.kind, name));
    }
    for item in items {
        let Some(name) = &item.switch_on else { continue };
        let path = safe_join(&dirs.game.join(item.kind.dir_name()), name)?;
        set_enabled(&path, true)?;
        report.installed.push((item.kind, enabled_name(name).to_string()));
    }
    Ok(report)
}

/// Why a downloaded mod cannot be used. `None` if it can, or if the file does not say.
fn misfit(item: &PlannedItem, file: &Path, target: &Target) -> Option<Misfit> {
    if item.kind != ContentKind::Mod {
        return None;
    }
    let loader = target.loaders.first().copied().unwrap_or(LoaderKind::Vanilla);
    let meta = inspect_mod(file, loader).ok().flatten()?;
    let contains = |id: &String| {
        meta.id == *id || meta.provides.contains(id) || meta.embedded.iter().any(|(e, _)| e == id)
    };
    if let Some(id) = item.mod_ids.first()
        && !item.mod_ids.iter().any(contains)
    {
        return Some(Misfit::OtherMod(id.clone()));
    }
    // The user knows about it if the store already says that it does not fit.
    if item.picked || !target.accepts(&item.version, ContentType::Mod) {
        return None;
    }
    made_for_others(file, meta, target).map(Misfit::MadeFor)
}

/// What a mod is made for, if that is something else than `target`.
fn made_for_others(file: &Path, meta: ModMetadata, target: &Target) -> Option<String> {
    let runs = |made_for: &LoaderKind| {
        target.loaders.iter().any(|loader| match (made_for, loader) {
            // The files do not tell these apart.
            (LoaderKind::Fabric, LoaderKind::Quilt | LoaderKind::LegacyFabric)
            | (LoaderKind::Fabric, LoaderKind::Babric | LoaderKind::Ornithe)
            | (LoaderKind::Forge, LoaderKind::NeoForge | LoaderKind::Cleanroom) => true,
            (made_for, loader) => made_for == loader,
        })
    };
    if !target.loaders.is_empty() && !meta.loaders.is_empty() && !meta.loaders.iter().any(runs) {
        let names: Vec<_> = meta.loaders.iter().map(|loader| loader.display_name()).collect();
        return Some(names.join(", "));
    }
    let item = ContentItem {
        kind: ContentKind::Mod,
        file_name: String::new(),
        path: file.to_path_buf(),
        enabled: true,
        size: 0,
        modified: 0,
        meta: Some(meta),
        pack: None,
        icon: None,
        tracked: None,
    };
    let versions: Vec<String> = target.all_mc_versions().into_iter().map(str::to_string).collect();
    (item.fits_any(&versions) == Some(false))
        .then(|| format!("Minecraft {}", item.mc_requirement().unwrap_or_default()))
}

/// Download the main file of a version into a folder, outside of any instance's index.
pub async fn download_main_file<P>(
    net: &NetClient,
    version: &Version,
    folder: &Path,
    on_progress: P,
) -> StoreResult<PathBuf>
where
    P: Fn(DownloadProgress) + Send + Sync + Clone + 'static,
{
    let file = version.files.first().ok_or_else(|| StoreError::NotFound(version.name.clone()))?;
    check_file_name(&file.file_name)?;
    let target = folder.join(&file.file_name);
    let (urls, headers) = match &file.source {
        FileSource::Direct { urls, headers } => (urls.clone(), headers.clone()),
        FileSource::Manual { page_url, .. } => {
            return Err(StoreError::BrowserOnly(page_url.clone()));
        }
    };
    let request = DownloadRequest::new("", &target, &version.name)
        .hash(file.hashes.best())
        .size(file.size)
        .headers(headers);
    download_all(net, vec![Mirrors { urls, request }], 1, on_progress).await?;
    Ok(target)
}

/// A download with alternatives in case the first address fails.
pub struct Mirrors {
    pub urls: Vec<String>,
    /// The request without its address.
    pub request: DownloadRequest,
}

/// Download everything from the first address each. What failed is tried again with the others.
pub async fn download_all<P>(
    net: &NetClient,
    downloads: Vec<Mirrors>,
    concurrency: usize,
    on_progress: P,
) -> StoreResult<()>
where
    P: Fn(DownloadProgress) + Send + Sync + Clone + 'static,
{
    let (simple, mirrored): (Vec<_>, Vec<_>) =
        downloads.into_iter().partition(|d| d.urls.len() <= 1);
    let requests = simple
        .into_iter()
        .map(|download| {
            let url = download.urls.into_iter().next();
            let url = url.ok_or_else(|| StoreError::NotFound(download.request.label.clone()))?;
            Ok(DownloadRequest { url, ..download.request })
        })
        .collect::<StoreResult<Vec<_>>>()?;
    net.download_batch(requests, concurrency, on_progress.clone()).await?;
    for download in mirrored {
        let mut last_error = None;
        for url in download.urls {
            let request = DownloadRequest { url, ..download.request.clone() };
            match net.download_batch(vec![request], 1, on_progress.clone()).await {
                Ok(()) => {
                    last_error = None;
                    break;
                }
                Err(err) => last_error = Some(err),
            }
        }
        if let Some(err) = last_error {
            return Err(err.into());
        }
    }
    Ok(())
}

/// Move a finished file into its folder, put the version it replaces aside and update the index.
/// Returns the final file name.
pub(crate) fn place_file(
    index: &ContentIndex,
    game_dir: &Path,
    kind: ContentKind,
    source: &Path,
    tracked: &TrackedFile,
) -> StoreResult<String> {
    let folder = game_dir.join(kind.dir_name());
    fs::create_dir_all(&folder).map_err(io_error(&folder))?;
    let mut tracked = tracked.clone();
    let mut disabled = false;
    let replaced: Vec<TrackedFile> =
        index.list(kind).into_iter().filter(|old| old.is_same_project(&tracked)).collect();
    for old in replaced {
        let path = safe_join(&folder, &old.file_name)?;
        let disabled_path = safe_join(&folder, &format!("{}{DISABLED_SUFFIX}", old.file_name))?;
        disabled |= disabled_path.is_file();
        tracked.pinned |= old.pinned;
        // Something the user installed on purpose stays theirs.
        tracked.dependency &= old.dependency;
        for path in [path, disabled_path].iter().filter(|path| path.is_file()) {
            match old.version_id == tracked.version_id {
                true => fs::remove_file(path).map_err(io_error(path))?,
                false => index.keep_previous(kind, path, &old)?,
            }
        }
        index.remove(kind, &old.file_name)?;
    }
    // Something else may have the same file name.
    for taken in [tracked.file_name.clone(), format!("{}{DISABLED_SUFFIX}", tracked.file_name)] {
        let path = safe_join(&folder, &taken)?;
        if !path.exists() {
            continue;
        }
        if is_same_file(&path, source) {
            fs::remove_file(&path).map_err(io_error(&path))?;
        } else if kind == ContentKind::Mod && is_same_mod(&path, source) {
            // Two files with the same mod do not work, so the user can go back to it instead.
            let old = index.get(kind, &taken).unwrap_or_else(|| TrackedFile {
                name: tracked.name.clone(),
                file_name: tracked.file_name.clone(),
                ..TrackedFile::default()
            });
            let old = TrackedFile {
                store_id: tracked.store_id.clone(),
                project_id: tracked.project_id.clone(),
                version_id: String::new(),
                ..old
            };
            index.keep_previous(kind, &path, &old)?;
        } else {
            tracked.file_name = free_name(&folder, &tracked.file_name);
            break;
        }
        disabled |= taken != tracked.file_name;
    }
    // An updated file stays switched off if the old one was.
    let suffix = if disabled { DISABLED_SUFFIX } else { "" };
    let name = format!("{}{suffix}", tracked.file_name);
    let target = safe_join(&folder, &name)?;
    if fs::rename(source, &target).is_err() {
        // Another drive, for example the user's download folder.
        fs::copy(source, &target).map_err(io_error(&target))?;
        let _ = fs::remove_file(source);
    }
    index.put(kind, &tracked)?;
    Ok(name)
}

fn is_same_file(a: &Path, b: &Path) -> bool {
    let size = |path: &Path| fs::metadata(path).ok().filter(|meta| meta.is_file()).map(|m| m.len());
    size(a).is_some_and(|len| size(b) == Some(len))
        && fs::read(a).is_ok_and(|a| fs::read(b).is_ok_and(|b| a == b))
}

fn is_same_mod(a: &Path, b: &Path) -> bool {
    let id =
        |path: &Path| inspect_mod(path, LoaderKind::Vanilla).ok().flatten().map(|meta| meta.id);
    id(a).is_some_and(|a| id(b) == Some(a))
}

/// `Pack (2).zip` if there is a `Pack.zip`.
fn free_name(folder: &Path, name: &str) -> String {
    let (stem, ending) = name.rsplit_once('.').unwrap_or((name, "zip"));
    let is_free = |name: &String| {
        !folder.join(name).exists() && !folder.join(format!("{name}{DISABLED_SUFFIX}")).exists()
    };
    (2..).map(|n: u32| format!("{stem} ({n}).{ending}")).find(is_free).unwrap_or_default()
}

/// Swap an installed file with the version of its project that was there before.
pub fn go_back(
    dirs: InstanceDirs<'_>,
    kind: ContentKind,
    installed: &TrackedFile,
) -> StoreResult<()> {
    let index = ContentIndex::new(dirs.instance);
    let kept = index.previous_versions(kind).into_iter();
    let Some((entry, file)) = kept.into_iter().find(|(old, _)| old.is_same_project(installed))
    else {
        return Err(StoreError::NotFound(installed.name.clone()));
    };
    // Both versions may have the same file name, so it has to make room for the other one.
    let staged = safe_join(dirs.staging, &entry.file_name)?;
    fs::rename(&file, &staged).map_err(io_error(&file))?;
    let entry = TrackedFile { rejected: Some(installed.version_id.clone()), ..entry };
    if let Err(err) = place_file(&index, dirs.game, kind, &staged, &entry) {
        let _ = fs::rename(&staged, &file);
        return Err(err);
    }
    Ok(())
}

/// Stores name files; a name must not reach outside its folder.
fn check_file_name(name: &str) -> StoreResult<()> {
    let plain = !name.is_empty() && !name.contains(['/', '\\', ':']) && !name.starts_with('.');
    if plain { Ok(()) } else { Err(CoreError::UnsafePath(name.to_string()).into()) }
}

fn io_error(path: &Path) -> impl FnOnce(std::io::Error) -> StoreError {
    let path: PathBuf = path.to_path_buf();
    move |source| InstanceError::Io { path, source }.into()
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;
    use xcvoxel_core::ZipBuilder;

    use super::*;
    use crate::model::ProjectSummary;

    fn write_mod(path: &Path, id: &str, minecraft: &str) {
        let mut zip = ZipBuilder::create(path).expect("create");
        let json = format!(r#"{{"id": "{id}", "depends": {{"minecraft": "{minecraft}"}}}}"#);
        zip.add_bytes("fabric.mod.json", json.as_bytes()).expect("add");
        zip.finish().expect("finish");
    }

    /// Install files as if they were just downloaded. `id` names project, file and mod.
    async fn install(
        root: &Path,
        files: &[(&str, &str)],
        change: impl Fn(usize, &mut PlannedItem),
    ) -> InstallReport {
        let (game, staging) = (root.join("minecraft"), root.join("staging"));
        let plan = |(ix, (id, minecraft)): (usize, &(&str, &str))| {
            let file = staging.join(format!("{ix}/{id}.jar"));
            write_mod(&file, id, minecraft);
            let version = Version {
                store_id: "s".into(),
                project_id: id.to_string(),
                id: "2".into(),
                name: "2".into(),
                mc_versions: vec!["1.21".into()],
                files: vec![VersionFile {
                    file_name: format!("{id}.jar"),
                    source: FileSource::url("http://127.0.0.1:9/"),
                    size: Some(fs::metadata(&file).expect("file").len()),
                    hashes: Default::default(),
                    fingerprint: None,
                }],
                ..Version::default()
            };
            let project = ProjectSummary::new("s", *id, *id, ContentType::Mod);
            let mut item = PlannedItem::new(project, version, ContentKind::Mod);
            change(ix, &mut item);
            item
        };
        let items: Vec<_> = files.iter().enumerate().map(plan).collect();
        let net = NetClient::new(None, false).expect("client");
        let dirs = InstanceDirs { instance: root, game: &game, staging: &staging };
        let target = Target::new("1.21", LoaderKind::Fabric);
        let report = install_items(&net, dirs, &items, &target, 1, |_| {}).await.expect("install");
        fs::remove_dir_all(staging).expect("clean up");
        report
    }

    fn mods(root: &Path) -> Vec<String> {
        let mods = fs::read_dir(root.join("minecraft/mods")).into_iter().flatten().flatten();
        let mut names: Vec<_> =
            mods.map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn updates_that_do_not_fit_leave_the_old_file() {
        let tmp = TempDir::new().expect("temp dir");
        let (root, index) = (tmp.path(), ContentIndex::new(tmp.path()));
        let version = |id: &'static str| {
            move |_: usize, item: &mut PlannedItem| {
                item.version.id = id.into();
            }
        };
        install(root, &[("a", "1.21"), ("b", "*")], version("1")).await;

        // The store says it is for 1.21. It needs something new, which nobody needs any more now.
        let report = install(root, &[("a", "~26.4"), ("new", "*")], |ix, item| {
            item.needed_by = vec![0; ix];
        })
        .await;
        assert_eq!((report.installed.len(), mods(root).len()), (0, 2));
        assert_eq!(report.left_out[0].to_string(), "a 2 is really made for Minecraft ~26.4");
        let entry = index.get(ContentKind::Mod, "a.jar").expect("entry");
        assert_eq!((entry.version_id.as_str(), entry.rejected.as_deref()), ("1", Some("2")));

        let report = install(root, &[("a", "~26.4")], |_, item| item.picked = true).await;
        assert_eq!((report.installed.len(), report.left_out.len()), (1, 0));
        // The store itself says that it is for something else, which the user saw.
        let other = |_: usize, item: &mut PlannedItem| {
            item.version.id = "3".into();
            item.version.mc_versions = vec!["26.4".into()];
        };
        assert_eq!(install(root, &[("a", "~26.4")], other).await.installed.len(), 1);
    }

    #[tokio::test]
    async fn missing_mods_have_to_be_in_the_file() {
        let tmp = TempDir::new().expect("temp dir");
        let report = install(tmp.path(), &[("a", "*"), ("b", "*")], |_, item| {
            item.mod_ids = vec!["b".into(), "c".into()];
        })
        .await;
        assert_eq!(mods(tmp.path()), ["b.jar"]);
        assert_eq!(report.left_out[0].reason, Misfit::OtherMod("b".into()));
    }

    #[tokio::test]
    async fn what_is_switched_off_is_switched_on_without_a_download() {
        let tmp = TempDir::new().expect("temp dir");
        install(tmp.path(), &[("a", "*")], |_, _| {}).await;
        let file = tmp.path().join("minecraft/mods/a.jar");
        set_enabled(&file, false).expect("off");
        let report = install(tmp.path(), &[("a", "*")], |_, item| {
            item.switch_on = Some("a.jar.disabled".into());
        })
        .await;
        assert_eq!(report.installed, [(ContentKind::Mod, "a.jar".to_string())]);
        assert!(file.is_file());
    }

    #[test]
    fn files_of_others_keep_their_place() {
        let tmp = TempDir::new().expect("temp dir");
        let (index, game) = (ContentIndex::new(tmp.path()), tmp.path().join("minecraft"));
        let packs = game.join("resourcepacks");
        fs::create_dir_all(&packs).expect("folder");
        fs::write(packs.join("Pack.zip"), "own").expect("own pack");
        let place = |kind: ContentKind, version: &str, write: &dyn Fn(&Path)| {
            let staged = tmp.path().join("staged");
            write(&staged);
            let name = if kind == ContentKind::Mod { "a.jar" } else { "Pack.zip" };
            place_file(&index, &game, kind, &staged, &tracked(name, version)).expect("place")
        };
        for version in ["1", "2"] {
            let write = |file: &Path| fs::write(file, version).expect("staged");
            assert_eq!(place(ContentKind::ResourcePack, version, &write), "Pack (2).zip");
        }
        assert_eq!(fs::read_to_string(packs.join("Pack.zip")).expect("own pack"), "own");
        assert_eq!(index.list(ContentKind::ResourcePack)[0].file_name, "Pack (2).zip");

        // The same mod twice would not work.
        let own = game.join("mods/a.jar");
        write_mod(&own, "a", "1.20");
        assert_eq!(place(ContentKind::Mod, "1", &|file| write_mod(file, "a", "1.21")), "a.jar");
        assert_eq!(mods(tmp.path()), ["a.jar"]);
        let kept = index.previous_versions(ContentKind::Mod);
        assert!(kept.len() == 1 && kept[0].0.is_same_project(&tracked("a.jar", "1")));
    }

    fn tracked(file: &str, version: &str) -> TrackedFile {
        TrackedFile {
            file_name: file.into(),
            store_id: "s".into(),
            project_id: "p".into(),
            version_id: version.into(),
            ..TrackedFile::default()
        }
    }

    #[test]
    fn updates_replace_the_old_file_and_keep_its_state() {
        let tmp = TempDir::new().expect("temp dir");
        let (index, game) = (ContentIndex::new(tmp.path()), tmp.path().join("minecraft"));
        let place = |name: &str, tracked: &TrackedFile| {
            let staged = tmp.path().join(name);
            fs::write(&staged, name).expect("staged");
            place_file(&index, &game, ContentKind::Mod, &staged, tracked).expect("place")
        };
        assert_eq!(place("a-1.jar", &tracked("a-1.jar", "1")), "a-1.jar");
        let old = game.join("mods/a-1.jar");
        xcvoxel_instance::content::set_enabled(&old, false).expect("disable");
        let mut entry = index.get(ContentKind::Mod, "a-1.jar").expect("entry");
        entry.pinned = true;
        index.put(ContentKind::Mod, &entry).expect("pin");

        let update = TrackedFile { dependency: true, ..tracked("a-2.jar", "2") };
        assert_eq!(place("a-2.jar", &update), "a-2.jar.disabled");
        let files: Vec<_> = fs::read_dir(game.join("mods"))
            .expect("mods")
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(files, ["a-2.jar.disabled"]);
        let entries = index.list(ContentKind::Mod);
        assert_eq!(entries.len(), 1);
        assert!(entries[0].pinned && !entries[0].dependency);
    }

    #[test]
    fn the_version_before_an_update_can_be_restored() {
        let tmp = TempDir::new().expect("temp dir");
        let (instance, staging) = (tmp.path().join("instance"), tmp.path().join("staging"));
        let game = instance.join("minecraft");
        let index = ContentIndex::new(&instance);
        fs::create_dir_all(&staging).expect("staging");
        // This author names the files of all versions alike.
        let place = |version: &str| {
            let staged = staging.join("new.jar");
            fs::write(&staged, version).expect("staged");
            let tracked = tracked("a.jar", version);
            place_file(&index, &game, ContentKind::Mod, &staged, &tracked).expect("place");
        };
        let installed = || {
            let entry = index.get(ContentKind::Mod, "a.jar").expect("entry");
            let content = fs::read_to_string(game.join("mods/a.jar")).expect("file");
            assert_eq!(content, entry.version_id);
            entry
        };
        let kept = || -> Vec<String> {
            let kept = index.previous_versions(ContentKind::Mod);
            kept.into_iter().map(|(entry, _)| entry.version_id).collect()
        };
        let dirs = InstanceDirs { instance: &instance, game: &game, staging: &staging };
        place("1");
        assert!(go_back(dirs, ContentKind::Mod, &installed()).is_err());
        place("2");
        place("3");
        // Installing the same version again changes nothing about it.
        place("3");
        assert_eq!(kept(), ["2"]);

        go_back(dirs, ContentKind::Mod, &installed()).expect("go back");
        assert_eq!((installed().version_id.as_str(), kept()), ("2", vec!["3".to_string()]));
        assert_eq!(installed().rejected.as_deref(), Some("3"));
        go_back(dirs, ContentKind::Mod, &installed()).expect("and forth");
        assert_eq!((installed().version_id.as_str(), kept()), ("3", vec!["2".to_string()]));
        index.forget_previous(ContentKind::Mod, &installed(), None).expect("forget");
        assert!(kept().is_empty());
    }

    #[test]
    fn dangerous_file_names_are_refused() {
        for name in ["../a.jar", "a/b.jar", "c:x.jar", "", ".hidden", "..\\a.jar"] {
            assert!(check_file_name(name).is_err(), "{name}");
        }
        assert!(check_file_name("sodium-fabric-0.8.15+mc1.21.1.jar").is_ok());
    }
}
