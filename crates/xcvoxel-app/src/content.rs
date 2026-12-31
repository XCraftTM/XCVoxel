//! Mods, resource packs, shaders and data packs of an instance.

use std::path::{Path, PathBuf};

use futures_util::{StreamExt as _, stream};
use serde::{Deserialize, Serialize};
use xcvoxel_core::{ContentType, InstanceRecord, ModUpdateChannel, StoreConfigRecord};
use xcvoxel_instance::content::{DISABLED_SUFFIX, detect_kind, import_file, set_enabled};
use xcvoxel_instance::index::enabled_name;
use xcvoxel_instance::worlds::{import_world, is_world_path};
use xcvoxel_instance::{
    ContentIndex, ContentItem, ContentKind, InstanceError, InstanceSettings, TrackedFile,
    pack_format,
};
use xcvoxel_net::DownloadProgress;
use xcvoxel_store::install::{InstallReport, download_main_file, go_back, install_items};
use xcvoxel_store::manual::{find_downloaded, import_downloaded};
use xcvoxel_store::{
    ContentUpdates, InstallPlan, InstanceDirs, ManualDownload, PlannedItem, ProjectSummary,
    ReleaseChannel, Target, Unresolved, UpdateCandidate, Version, complete_origins,
    find_updates_with_channel, plan_install, plan_missing_mods,
};

use crate::busy::InstanceGuard;
use crate::deletion::{Deletion, delete};
use crate::error::{AppError, AppResult, blocking};
use crate::instances::write_json;
use crate::launcher::Launcher;

/// Files the user still has to download in the browser.
const MANUAL_FILE: &str = ".index/manual.json";
/// Projects whose versions are looked up at the same time.
const VERSION_REQUESTS: usize = 6;

#[derive(Serialize, Deserialize)]
struct ManualList(Vec<ManualDownload>);

/// What a file or folder dropped onto the launcher is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DroppedItem {
    Pack(PathBuf),
    Plugin(PathBuf),
    World(PathBuf),
    Content(ContentKind, PathBuf),
}

/// Summary of importing a batch of dropped files or folders into an instance.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DropImportReport {
    pub content: Vec<ContentKind>,
    pub worlds: usize,
    pub packs: Vec<PathBuf>,
    pub plugins: Vec<PathBuf>,
    pub skipped: Vec<String>,
}

/// Inspect a dropped file or folder to decide how to handle it.
pub fn classify_drop(path: &Path) -> Option<DroppedItem> {
    if path.is_file() && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("xcvplugin")) {
        return Some(DroppedItem::Plugin(path.to_path_buf()));
    }
    if xcvoxel_pack::detect_format(path).is_some() {
        return Some(DroppedItem::Pack(path.to_path_buf()));
    }
    if is_world_path(path) {
        return Some(DroppedItem::World(path.to_path_buf()));
    }
    detect_kind(path).map(|kind| DroppedItem::Content(kind, path.to_path_buf()))
}

/// What the instance needs from mods and packs (primary version and loader only).
pub fn target_of(inst: &InstanceRecord) -> Target {
    Target::new(&inst.mc_version, inst.loader)
}

/// What the instance needs from mods and packs, including extra compatible Minecraft versions.
pub fn target_for(inst: &InstanceRecord, settings: &InstanceSettings) -> Target {
    Target::new(&inst.mc_version, inst.loader)
        .with_extra_mc_versions(settings.compatible_mc_versions.iter().cloned())
}

impl Launcher {
    /// What the instance needs from mods and packs, reading its extra compatible versions.
    pub fn target_of(&self, inst: &InstanceRecord) -> Target {
        match self.settings(inst) {
            Ok(settings) => target_for(inst, &settings),
            Err(_) => target_of(inst),
        }
    }

    /// Content of one kind. Reads many files, so call it on a worker thread.
    pub fn scan_content(&self, inst: &InstanceRecord, kind: ContentKind) -> Vec<ContentItem> {
        self.learn_pack_formats(inst);
        let (instance_dir, game_dir) = (self.instance_dir(inst), self.game_dir(inst));
        self.inner.scanner.scan(&instance_dir, &game_dir, kind, inst.loader)
    }

    /// Packs are compared with the formats of the instance's Minecraft.
    fn learn_pack_formats(&self, inst: &InstanceRecord) {
        if let Ok(jar) = xcvoxel_launch::client_file(self.paths(), &inst.mc_version) {
            pack_format::learn(&inst.mc_version, &jar);
        }
    }

    /// Data packs of a single world.
    pub fn scan_world_packs(&self, inst: &InstanceRecord, world: &Path) -> Vec<ContentItem> {
        self.learn_pack_formats(inst);
        let index = ContentIndex::new(&self.instance_dir(inst));
        let folder = world.join("datapacks");
        self.inner.scanner.scan_dir(&folder, ContentKind::DataPack, inst.loader, &index)
    }

    /// Everything in the instance that came from a store.
    pub fn tracked_files(&self, inst: &InstanceRecord) -> Vec<TrackedFile> {
        let (index, game_dir) = (ContentIndex::new(&self.instance_dir(inst)), self.game_dir(inst));
        let files = |kind: ContentKind| {
            let folder = game_dir.join(kind.dir_name());
            // Other programs can delete a file, but not what is known about it.
            let exists = move |file: &TrackedFile| {
                let name = enabled_name(&file.file_name);
                let disabled = format!("{name}{DISABLED_SUFFIX}");
                folder.join(name).exists() || folder.join(disabled).exists()
            };
            index.list(kind).into_iter().filter(exists)
        };
        ContentKind::ALL.into_iter().flat_map(files).collect()
    }

    /// Tracked entries from `.index` whose files are not on disk (for example after cross-device
    /// sync before store files have been downloaded on this machine).
    pub fn missing_tracked(&self, inst: &InstanceRecord, kind: ContentKind) -> Vec<TrackedFile> {
        let index = ContentIndex::new(&self.instance_dir(inst));
        let folder = self.game_dir(inst).join(kind.dir_name());
        index
            .list(kind)
            .into_iter()
            .filter(|file| {
                let name = enabled_name(&file.file_name);
                let disabled = format!("{name}{DISABLED_SUFFIX}");
                !folder.join(name).exists() && !folder.join(disabled).exists()
            })
            .collect()
    }

    /// Number of tracked files missing locally across mods, resource packs, shaders and data packs.
    pub fn missing_tracked_count(&self, inst: &InstanceRecord) -> usize {
        ContentKind::ALL.into_iter().map(|kind| self.missing_tracked(inst, kind).len()).sum()
    }

    /// Remove `.index` entries for files the user does not want to re-download.
    pub fn forget_missing_tracked(
        &self,
        inst: &InstanceRecord,
        kind: ContentKind,
        files: &[TrackedFile],
    ) -> AppResult<()> {
        let index = ContentIndex::new(&self.instance_dir(inst));
        for file in files {
            index.remove(kind, &file.file_name)?;
            index.forget_previous(kind, file, None)?;
        }
        Ok(())
    }

    /// Plan downloading missing tracked files from their stores. Uses the exact recorded version
    /// when still compatible with the instance, otherwise falls back to the newest compatible one.
    pub async fn plan_restore_tracked(
        &self,
        inst: &InstanceRecord,
        kind: ContentKind,
        files: Vec<TrackedFile>,
    ) -> AppResult<InstallPlan> {
        let target = self.target_of(inst);
        let content_type = kind.content_type();
        let registry = self.registry();
        let resolve = |file: TrackedFile| {
            let (registry, target) = (registry.clone(), target.clone());
            async move {
                let label =
                    if file.name.is_empty() { file.file_name.clone() } else { file.name.clone() };
                let Ok(store) = registry.get(&file.store_id) else {
                    return Ok(Err(label));
                };
                let summary = match store.project(&file.project_id).await {
                    Ok(details) => details.summary,
                    Err(_) => {
                        ProjectSummary::new(&file.store_id, &file.project_id, &label, content_type)
                    }
                };
                let version = store.version(&file.project_id, content_type, &file.version_id);
                if let Ok(version) = version.await
                    && target.accepts(&version, content_type)
                {
                    return Ok(Ok((summary, version)));
                }
                match store.versions(&file.project_id, content_type, &target).await {
                    Ok(versions) => match xcvoxel_store::resolve::pick_for(versions, &target) {
                        Some(version) => Ok(Ok((summary, version))),
                        None => Ok(Err(summary.title)),
                    },
                    Err(xcvoxel_store::StoreError::NotFound(_)) => Ok(Err(summary.title)),
                    Err(err) => Err(AppError::from(err)),
                }
            }
        };
        let mut results = stream::iter(files).map(resolve).buffered(VERSION_REQUESTS);
        let (mut wanted, mut unresolved) = (Vec::new(), Vec::new());
        while let Some(res) = results.next().await {
            match res? {
                Ok(pair) => wanted.push(pair),
                Err(name) => unresolved.push(Unresolved { name, needed_by: String::new() }),
            }
        }
        let installed = self.installed(inst).await?;
        let mut plan = plan_install(&registry, wanted, &target, &installed).await?;
        plan.unresolved.append(&mut unresolved);
        // The instance had them before, so they are what the user wants.
        plan.items.iter_mut().for_each(|item| item.picked = true);
        Ok(plan)
    }

    /// Everything in the folders for content.
    async fn installed(&self, inst: &InstanceRecord) -> AppResult<Vec<ContentItem>> {
        let (launcher, inst) = (self.clone(), inst.clone());
        let scan = move |kind| launcher.scan_content(&inst, kind);
        blocking(move || Ok(ContentKind::ALL.into_iter().flat_map(scan).collect())).await
    }

    /// The newest version of a project, for an instance if there is one.
    pub async fn newest_version(
        &self,
        inst: Option<&InstanceRecord>,
        project: &ProjectSummary,
    ) -> AppResult<Version> {
        let target = inst.map(|inst| self.target_of(inst)).unwrap_or_default();
        self.newest_version_for(&target, inst, project).await
    }

    pub async fn newest_version_for(
        &self,
        target: &Target,
        inst: Option<&InstanceRecord>,
        project: &ProjectSummary,
    ) -> AppResult<Version> {
        let registry = self.registry();
        let store = registry.get(&project.store_id)?;
        let versions = store.versions(&project.id, project.content_type, target).await?;
        xcvoxel_store::resolve::pick_for(versions, target).ok_or_else(|| AppError::NoVersion {
            project: project.title.clone(),
            target: inst.map_or_else(
                || "any Minecraft".into(),
                |inst| {
                    let all = target.all_mc_versions();
                    if all.len() > 1 {
                        format!("{} {}", inst.loader, all.join(" / "))
                    } else {
                        format!("{} {}", inst.loader, inst.mc_version)
                    }
                },
            ),
        })
    }

    /// Work out what has to be installed for these projects. Without a version the newest is
    /// used.
    pub async fn plan_content(
        &self,
        inst: &InstanceRecord,
        projects: Vec<(ProjectSummary, Option<Version>)>,
    ) -> AppResult<InstallPlan> {
        self.plan_content_with_fallback(inst, projects, None).await
    }

    /// Like [`Self::plan_content`], falling back to `fallback_target` (for example when the user
    /// unlocked Discover version/loader filters) if no build fits the instance's own target.
    pub async fn plan_content_with_fallback(
        &self,
        inst: &InstanceRecord,
        projects: Vec<(ProjectSummary, Option<Version>)>,
        fallback_target: Option<Target>,
    ) -> AppResult<InstallPlan> {
        let primary = self.target_of(inst);
        let picked: Vec<_> = projects
            .iter()
            .filter(|(_, version)| version.is_some())
            .map(|(project, _)| project.clone())
            .collect();
        let (mut wanted, mut unresolved, mut last) = (Vec::new(), Vec::new(), None);
        {
            let fallback_ref = fallback_target.as_ref();
            let find = async |(project, version): (ProjectSummary, Option<Version>)| {
                let version = match version {
                    Some(version) => Ok(version),
                    None => match self.newest_version_for(&primary, Some(inst), &project).await {
                        Ok(v) => Ok(v),
                        Err(AppError::NoVersion { .. }) if fallback_ref.is_some() => {
                            self.newest_version_for(
                                fallback_ref.expect("checked"),
                                Some(inst),
                                &project,
                            )
                            .await
                        }
                        Err(err) => Err(err),
                    },
                };
                (project, version)
            };
            let mut found = stream::iter(projects).map(find).buffered(VERSION_REQUESTS);
            while let Some((project, version)) = found.next().await {
                match version {
                    Ok(version) => wanted.push((project, version)),
                    Err(err @ AppError::NoVersion { .. }) => {
                        let needed_by = String::new();
                        unresolved.push(Unresolved { name: project.title, needed_by });
                        last = Some(err);
                    }
                    Err(err) => return Err(err),
                }
            }
        }
        if let Some(err) = last.filter(|_| wanted.is_empty()) {
            return Err(err);
        }
        let dep_target = match fallback_target {
            Some(fallback) => {
                let mut merged = primary.clone();
                merged = merged.with_extra_mc_versions(
                    fallback.all_mc_versions().into_iter().map(str::to_string),
                );
                for loader in fallback.loaders {
                    if !merged.loaders.contains(&loader) {
                        merged.loaders.push(loader);
                    }
                }
                merged
            }
            None => primary,
        };
        let installed = self.installed(inst).await?;
        let mut plan = plan_install(&self.registry(), wanted, &dep_target, &installed).await?;
        plan.unresolved.append(&mut unresolved);
        for item in &mut plan.items {
            item.picked = picked.iter().any(|project| project.is(&item.project));
        }
        Ok(plan)
    }

    /// Work out how to install newer versions, together with anything new they require.
    pub async fn plan_updates(
        &self,
        inst: &InstanceRecord,
        content_type: ContentType,
        updates: Vec<UpdateCandidate>,
    ) -> AppResult<InstallPlan> {
        let wanted = |UpdateCandidate { tracked: old, version, .. }| {
            let project =
                ProjectSummary::new(&old.store_id, old.project_id, old.name, content_type);
            (project, Some(version))
        };
        let mut plan = self.plan_content(inst, updates.into_iter().map(wanted).collect()).await?;
        // The launcher picked these versions, not the user.
        plan.items.iter_mut().for_each(|item| item.picked = false);
        Ok(plan)
    }

    /// Look for mods other mods are missing, first among those that are switched off.
    pub async fn plan_missing(
        &self,
        inst: &InstanceRecord,
        ids: &[String],
    ) -> AppResult<InstallPlan> {
        let installed = self.installed(inst).await?;
        Ok(plan_missing_mods(&self.registry(), ids, &self.target_of(inst), &installed).await)
    }

    /// Hold an instance to change content of these kinds. Only mods need the game to be closed:
    /// it can load packs again while it runs.
    fn hold_for_content(
        &self,
        inst: &InstanceRecord,
        kinds: impl IntoIterator<Item = ContentKind>,
    ) -> AppResult<InstanceGuard> {
        if kinds.into_iter().any(|kind| kind == ContentKind::Mod) {
            self.refuse_during_search(inst)?;
            return self.hold(&inst.id);
        }
        self.hold_for_start(&inst.id)
    }

    /// Install planned items. Files that need the browser are remembered for later.
    pub async fn install_content<P>(
        &self,
        inst: &InstanceRecord,
        items: &[PlannedItem],
        on_progress: P,
    ) -> AppResult<InstallReport>
    where
        P: Fn(DownloadProgress) + Send + Sync + Clone + 'static,
    {
        let _guard = self.hold_for_content(inst, items.iter().map(|item| item.kind))?;
        let staging = self.staging()?;
        let dirs = InstanceDirs {
            instance: &self.instance_dir(inst),
            game: &self.game_dir(inst),
            staging: staging.path(),
        };
        let (target, concurrency) = (self.target_of(inst), self.concurrency());
        let report =
            install_items(self.net(), dirs, items, &target, concurrency, on_progress).await?;
        self.remember_manual(inst, &report.manual)?;
        Ok(report)
    }

    /// Download a file that belongs to no instance as a whole, for example a data pack for one
    /// world. Returns its path.
    pub async fn download_file<P>(
        &self,
        version: &Version,
        folder: &Path,
        on_progress: P,
    ) -> AppResult<PathBuf>
    where
        P: Fn(DownloadProgress) + Send + Sync + Clone + 'static,
    {
        Ok(download_main_file(self.net(), version, folder, on_progress).await?)
    }

    /// Download a world and unpack it next to the instance's other worlds. Returns its folder.
    pub async fn install_world<P>(
        &self,
        inst: &InstanceRecord,
        version: &Version,
        on_progress: P,
    ) -> AppResult<PathBuf>
    where
        P: Fn(DownloadProgress) + Send + Sync + Clone + 'static,
    {
        let temp = tempfile::tempdir().map_err(AppError::io(std::env::temp_dir()))?;
        let archive = self.download_file(version, temp.path(), on_progress).await?;
        let game_dir = self.game_dir(inst);
        self.change(&inst.id, move |_, _| {
            // The folder is only removed once the world is unpacked.
            let _temp = temp;
            Ok(xcvoxel_instance::worlds::import_world(&archive, &game_dir)?)
        })
        .await
    }

    /// Find out where files come from, then look for newer versions of everything.
    pub async fn check_updates(
        &self,
        inst: &InstanceRecord,
        kind: ContentKind,
    ) -> AppResult<ContentUpdates> {
        let mut items = self.scan_in_background(inst, kind).await?;
        let registry = self.registry();
        let index = ContentIndex::new(&self.instance_dir(inst));
        let changed = complete_origins(&registry, &mut items).await;
        // Some may have been deleted meanwhile, or the whole instance.
        let left = changed.iter().map(|ix| &items[*ix]).filter(|item| item.path.exists());
        for file in left.filter_map(|item| item.tracked.as_ref()) {
            index.put(kind, file)?;
        }
        let min_channel = match self.config().mod_update_channel {
            ModUpdateChannel::Release => ReleaseChannel::Release,
            ModUpdateChannel::Beta => ReleaseChannel::Beta,
            ModUpdateChannel::Alpha => ReleaseChannel::Alpha,
        };
        let target = self.target_of(inst);
        let found =
            find_updates_with_channel(&registry, &items, kind.content_type(), &target, min_channel)
                .await;
        Ok(ContentUpdates { recognized: !changed.is_empty(), ..found })
    }

    pub(crate) async fn scan_in_background(
        &self,
        inst: &InstanceRecord,
        kind: ContentKind,
    ) -> AppResult<Vec<ContentItem>> {
        let (launcher, inst) = (self.clone(), inst.clone());
        blocking(move || Ok(launcher.scan_content(&inst, kind))).await
    }

    /// Copy files or folders dropped onto an instance into the matching folders, returning any
    /// modpacks or plugins separately so the UI can open their review dialogs.
    pub async fn import_dropped(
        &self,
        inst: &InstanceRecord,
        paths: Vec<PathBuf>,
    ) -> AppResult<DropImportReport> {
        let game_dir = self.game_dir(inst);
        let kinds = paths.iter().filter_map(|path| match classify_drop(path)? {
            DroppedItem::Content(kind, _) => Some(kind),
            _ => None,
        });
        let guard = self.hold_for_content(inst, kinds)?;
        self.change_held(guard, move |_, _| {
            let mut report = DropImportReport::default();
            for path in paths {
                match classify_drop(&path) {
                    Some(DroppedItem::Plugin(p)) => report.plugins.push(p),
                    Some(DroppedItem::Pack(p)) => report.packs.push(p),
                    Some(DroppedItem::World(p)) => {
                        import_world(&p, &game_dir)?;
                        report.worlds += 1;
                    }
                    Some(DroppedItem::Content(kind, p)) => {
                        match import_file(&game_dir, &p, kind) {
                            Ok(_) | Err(InstanceError::AlreadyExists(_)) => {}
                            Err(err) => return Err(err.into()),
                        }
                        report.content.push(kind);
                    }
                    None => {
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| path.display().to_string());
                        report.skipped.push(name);
                    }
                }
            }
            Ok(report)
        })
        .await
    }

    /// Copy files the user picked or dropped into the matching folders. Returns the kinds.
    pub async fn add_files(
        &self,
        inst: &InstanceRecord,
        files: Vec<PathBuf>,
    ) -> AppResult<Vec<ContentKind>> {
        let game_dir = self.game_dir(inst);
        let guard =
            self.hold_for_content(inst, files.iter().filter_map(|file| detect_kind(file)))?;
        self.change_held(guard, move |_, _| {
            let mut kinds = Vec::new();
            for file in files {
                let kind = detect_kind(&file).ok_or_else(|| {
                    let name = file.file_name().unwrap_or_default().to_string_lossy();
                    AppError::Other(format!("{name} is neither a mod nor a pack"))
                })?;
                match import_file(&game_dir, &file, kind) {
                    // Adding a file again changes nothing.
                    Ok(_) | Err(InstanceError::AlreadyExists(_)) => {}
                    Err(err) => return Err(err.into()),
                }
                kinds.push(kind);
            }
            Ok(kinds)
        })
        .await
    }

    /// Delete mods or packs, and forget where they came from.
    pub async fn remove_content(
        &self,
        inst: &InstanceRecord,
        items: Vec<ContentItem>,
        deletion: Deletion,
    ) -> AppResult<()> {
        let index = ContentIndex::new(&self.instance_dir(inst));
        let guard = self.hold_for_content(inst, items.iter().map(|item| item.kind))?;
        self.change_held(guard, move |_, _| {
            let paths: Vec<_> = items.iter().map(|item| item.path.clone()).collect();
            let result = delete(&paths, deletion);
            // Even if one of them could not be deleted, the others are gone.
            for item in items.iter().filter(|item| !item.path.exists()) {
                index.remove(item.kind, &item.file_name)?;
                if let Some(tracked) = &item.tracked {
                    index.forget_previous(item.kind, tracked, None)?;
                }
            }
            result
        })
        .await
    }

    /// Switch mods or packs on or off.
    pub async fn switch_content(
        &self,
        inst: &InstanceRecord,
        items: Vec<ContentItem>,
        on: bool,
    ) -> AppResult<()> {
        let guard = self.hold_for_content(inst, items.iter().map(|item| item.kind))?;
        self.change_held(guard, move |_, _| {
            let mut others = items.iter().filter(|item| item.enabled != on);
            Ok(others.try_for_each(|item| set_enabled(&item.path, on).map(drop))?)
        })
        .await
    }

    /// Versions that updates replaced and the user can go back to.
    pub fn previous_versions(&self, inst: &InstanceRecord, kind: ContentKind) -> Vec<TrackedFile> {
        let kept = ContentIndex::new(&self.instance_dir(inst)).previous_versions(kind);
        kept.into_iter().map(|(entry, _)| entry).collect()
    }

    /// Swap files with the versions that were there before.
    pub async fn go_back(&self, inst: &InstanceRecord, items: Vec<ContentItem>) -> AppResult<()> {
        let (staging, instance, game) =
            (self.staging()?, self.instance_dir(inst), self.game_dir(inst));
        let guard = self.hold_for_content(inst, items.iter().map(|item| item.kind))?;
        self.change_held(guard, move |_, _| {
            let dirs = InstanceDirs { instance: &instance, game: &game, staging: staging.path() };
            for item in &items {
                if let Some(tracked) = &item.tracked {
                    go_back(dirs, item.kind, tracked)?;
                }
            }
            Ok(())
        })
        .await
    }

    // ---- Files from the browser -------------------------------------------------------------

    /// Files the instance still waits for.
    pub fn manual_downloads(&self, inst: &InstanceRecord) -> Vec<ManualDownload> {
        std::fs::read(self.instance_dir(inst).join(MANUAL_FILE))
            .ok()
            .and_then(|raw| serde_json::from_slice::<ManualList>(&raw).ok())
            .map(|list| list.0)
            .unwrap_or_default()
    }

    pub(crate) fn save_manual(
        &self,
        inst: &InstanceRecord,
        list: Vec<ManualDownload>,
    ) -> AppResult<()> {
        let path = self.instance_dir(inst).join(MANUAL_FILE);
        if list.is_empty() {
            let _ = std::fs::remove_file(path);
            return Ok(());
        }
        write_json(&path, &ManualList(list))
    }

    pub(crate) fn remember_manual(
        &self,
        inst: &InstanceRecord,
        more: &[ManualDownload],
    ) -> AppResult<()> {
        if more.is_empty() {
            return Ok(());
        }
        let mut list = self.manual_downloads(inst);
        list.retain(|old| more.iter().all(|new| new.path != old.path));
        list.extend_from_slice(more);
        self.save_manual(inst, list)
    }

    /// Forget files the user does not want after all.
    pub fn skip_manual(&self, inst: &InstanceRecord) -> AppResult<()> {
        self.save_manual(inst, Vec::new())
    }

    /// Folder the browser saves files to.
    pub fn download_folder(&self) -> Option<PathBuf> {
        self.config()
            .download_folder
            .or_else(|| directories::UserDirs::new()?.download_dir().map(Path::to_path_buf))
    }

    /// Take over wanted files that have arrived in the download folder. Returns how many.
    pub async fn collect_manual(&self, inst: &InstanceRecord) -> AppResult<usize> {
        let Some(folder) = self.download_folder() else { return Ok(0) };
        let (launcher, inst) = (self.clone(), inst.clone());
        blocking(move || {
            let mut list = launcher.manual_downloads(&inst);
            let found = find_downloaded(&folder, &list);
            if found.is_empty() {
                return Ok(0);
            }
            let _guard = launcher.hold(&inst.id)?;
            let staging = launcher.staging()?;
            let dirs = InstanceDirs {
                instance: &launcher.instance_dir(&inst),
                game: &launcher.game_dir(&inst),
                staging: staging.path(),
            };
            for (index, path) in &found {
                import_downloaded(dirs, &list[*index], path)?;
            }
            let mut index = 0;
            list.retain(|_| {
                index += 1;
                found.iter().all(|(done, _)| *done != index - 1)
            });
            launcher.save_manual(&inst, list)?;
            Ok(found.len())
        })
        .await
    }

    /// `(id, name, address)` of all stores, for packs that refer to them.
    pub(crate) fn store_names(&self) -> AppResult<Vec<(String, String, Option<String>)>> {
        let name = |store: StoreConfigRecord| (store.id, store.name, store.base_url);
        Ok(self.db().list_stores()?.into_iter().map(name).collect())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use xcvoxel_core::LauncherConfig;

    use super::*;
    use crate::instances::tests::{fabric, launcher};

    #[tokio::test]
    async fn only_files_that_are_there_count_as_installed() {
        let (_tmp, launcher) = launcher();
        let inst = launcher.create_instance(fabric("A")).expect("create");
        let index = ContentIndex::new(&launcher.instance_dir(&inst));
        for name in ["gone.jar", "off.jar", "on.jar"] {
            let file = TrackedFile { file_name: name.into(), ..TrackedFile::default() };
            index.put(ContentKind::Mod, &file).expect("put");
        }
        for name in ["off.jar.disabled", "on.jar"] {
            fs::write(launcher.game_dir(&inst).join("mods").join(name), name).expect("file");
        }
        let names = || -> Vec<String> {
            launcher.tracked_files(&inst).into_iter().map(|file| file.file_name).collect()
        };
        assert_eq!(names(), ["off.jar", "on.jar"]);

        let mut mods = launcher.scan_content(&inst, ContentKind::Mod);
        mods.retain(|item| !item.enabled);
        launcher.remove_content(&inst, mods, Deletion::Final).await.expect("remove");
        assert_eq!(names(), ["on.jar"]);
        assert_eq!(index.get(ContentKind::Mod, "off.jar"), None);

        // `gone.jar` stayed in `.index` without a file on disk: detected as missing and forgettable.
        let missing = launcher.missing_tracked(&inst, ContentKind::Mod);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].file_name, "gone.jar");
        assert_eq!(launcher.missing_tracked_count(&inst), 1);

        // Restoring an entry whose store is unavailable reports it cleanly as unresolved.
        let plan = launcher
            .plan_restore_tracked(&inst, ContentKind::Mod, missing.clone())
            .await
            .expect("plan");
        assert!(plan.items.is_empty());
        assert_eq!(plan.unresolved.len(), 1);
        assert_eq!(plan.unresolved[0].name, "gone.jar");

        launcher.forget_missing_tracked(&inst, ContentKind::Mod, &missing).expect("forget");
        assert!(launcher.missing_tracked(&inst, ContentKind::Mod).is_empty());
        assert_eq!(launcher.missing_tracked_count(&inst), 0);
    }

    #[tokio::test]
    async fn files_from_the_browser_are_picked_up() {
        let (tmp, launcher) = launcher();
        let inst = launcher.create_instance(fabric("A")).expect("create");
        let downloads = tmp.path().join("downloads");
        fs::create_dir_all(&downloads).expect("dir");
        let config = LauncherConfig {
            download_folder: Some(downloads.clone()),
            ..LauncherConfig::default()
        };
        launcher.save_config(&config).expect("config");
        let wanted = |name: &str| ManualDownload {
            title: name.into(),
            page_url: "https://example.org".into(),
            file_name: format!("{name}.jar"),
            hashes: xcvoxel_net::FileHashes::default(),
            fingerprint: None,
            size: Some(3),
            path: format!("mods/{name}.jar"),
            tracked: None,
        };
        launcher.remember_manual(&inst, &[wanted("one"), wanted("two")]).expect("remember");
        assert_eq!(launcher.collect_manual(&inst).await.expect("nothing yet"), 0);

        fs::write(downloads.join("two.jar"), "two").expect("file");
        assert_eq!(launcher.collect_manual(&inst).await.expect("collect"), 1);
        assert!(launcher.game_dir(&inst).join("mods/two.jar").is_file());
        let left = launcher.manual_downloads(&inst);
        assert_eq!((left.len(), left[0].title.as_str()), (1, "one"));
        launcher.skip_manual(&inst).expect("skip");
        assert!(launcher.manual_downloads(&inst).is_empty());
    }
}
