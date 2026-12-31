//! Modpacks: installing, updating and sharing.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use tracing::warn;
use xcvoxel_core::{ContentType, InstanceRecord, StoreKind, in_parallel, list_files};
use xcvoxel_instance::content::DISABLED_SUFFIX;
use xcvoxel_instance::{ContentIndex, ContentKind};
use xcvoxel_net::{DownloadProgress, verify_file};
use xcvoxel_pack::{
    DownloadedPack, ExportFormat, ExportOptions, ExportSource, ExportSummary, InstallRequest,
    InstalledPack, PreparedPack, download_pack, export_instance, has_pack_record,
    prepare_store_pack, read_pack, read_pack_url, record_installed_pack,
};
use xcvoxel_store::{InstanceDirs, LocalFile, ReleaseChannel, Target, Version};

use crate::busy::InstanceGuard;
use crate::error::{AppError, AppResult, blocking, blocking_while_wanted};
use crate::instances::{ICON_SIZE, NewInstance};
use crate::launcher::Launcher;
use crate::unfinished::Unfinished;

/// What the user decided before installing a pack.
#[derive(Debug, Clone, Default)]
pub struct PackOptions {
    /// Empty for the pack's name.
    pub name: String,
    pub group: String,
    /// Paths of optional files that are not wanted. `None` for the pack's own choice.
    pub declined: Option<HashSet<String>>,
}

impl Launcher {
    /// Load the description of a pack from a store. Nothing is installed yet.
    pub async fn prepare_store_pack(
        &self,
        store_id: &str,
        project_id: &str,
        version_id: &str,
    ) -> AppResult<PreparedPack> {
        let registry = self.registry();
        Ok(prepare_store_pack(&registry, self.net(), store_id, project_id, version_id).await?)
    }

    /// Read a pack from a file, a folder or the address of a `pack.toml`.
    pub async fn read_pack(&self, source: &str) -> AppResult<PreparedPack> {
        let registry = self.registry();
        if source.starts_with("https://") || source.starts_with("http://") {
            return Ok(read_pack_url(source, self.net(), &registry).await?);
        }
        Ok(read_pack(Path::new(source), &registry).await?)
    }

    /// Install a pack as a new instance. If it fails or is cancelled, nothing is left behind.
    pub async fn install_pack<P>(
        &self,
        mut pack: PreparedPack,
        options: PackOptions,
        on_progress: P,
    ) -> AppResult<(InstanceRecord, InstalledPack)>
    where
        P: Fn(DownloadProgress) + Send + Sync + Clone + 'static,
    {
        let name = match options.name.trim() {
            "" => pack.plan.name.clone(),
            name => name.to_string(),
        };
        let icon = pack.icon.take().and_then(|raw| self.add_picture(&raw, ICON_SIZE).ok());
        let mut record = self.new_record(NewInstance {
            name,
            group: options.group,
            mc_version: pack.plan.mc_version.clone(),
            loader: pack.plan.loader,
            loader_version: pack.plan.loader_version.clone(),
            icon_key: icon.clone().unwrap_or_default(),
            graphics: None,
        })?;
        // Nobody else knows the instance yet, but the launcher must not be replaced meanwhile.
        let guard = self.hold(&record.id)?;
        let folder = self.new_instance_dir(&record)?;
        let declined = options.declined.unwrap_or_else(|| pack.declined_by_default());
        let (staging, pack) =
            self.download_pack(&record, pack, declined, false, on_progress).await?;
        let launcher = self.clone();
        blocking_while_wanted(move |is_wanted| {
            let _held = (guard, staging);
            let installed = pack.install(is_wanted)?;
            take_versions(&mut record, &installed);
            // Technic packs only tell their loader once they are unpacked.
            record.icon_key = InstanceRecord::resolved_icon_key(icon.as_deref(), record.loader);
            launcher.remember_manual(&record, &installed.manual)?;
            if !is_wanted() {
                return Err(AppError::Cancelled);
            }
            launcher.db().ensure_group(&record.group_name)?;
            launcher.save_record(&record)?;
            folder.finish();
            Ok((record, installed))
        })
        .await
    }

    /// Install another version of a pack over an existing instance. Cancelling it leaves either
    /// the old or the new version, but nothing in between.
    pub async fn update_pack<P>(
        &self,
        id: &str,
        pack: PreparedPack,
        on_progress: P,
    ) -> AppResult<InstalledPack>
    where
        P: Fn(DownloadProgress) + Send + Sync + Clone + 'static,
    {
        let guard = self.hold(id)?;
        let record = self.instance(id)?;
        self.refuse_during_search(&record)?;
        if !has_pack_record(&self.instance_dir(&record))
            && let Err(err) = self.record_installed_pack(&record, guard.clone()).await
        {
            // Its files stay then, except for mods the new version brings as well.
            warn!(%err, "could not find out which files belong to the installed pack");
        }
        let declined = pack.declined_by_default();
        let (staging, pack) =
            self.download_pack(&record, pack, declined, true, on_progress).await?;
        let launcher = self.clone();
        blocking_while_wanted(move |is_wanted| {
            let _held = (guard, staging);
            let installed = pack.install(is_wanted)?;
            let now =
                launcher.edit_instance(&record.id, |record| take_versions(record, &installed))?;
            launcher.switch_off_outdated(&record, &now)?;
            launcher.remember_manual(&record, &installed.manual)?;
            Ok(installed)
        })
        .await
    }

    /// Instances from other launchers do not say which files are the pack's, but the version of the
    /// pack they have does.
    async fn record_installed_pack(
        &self,
        inst: &InstanceRecord,
        guard: InstanceGuard,
    ) -> AppResult<()> {
        let Some(link) = self.settings(inst)?.pack else { return Ok(()) };
        let pack =
            self.prepare_store_pack(&link.store_id, &link.project_id, &link.version_id).await?;
        let staging = self.staging()?;
        let (instance, game) = (self.instance_dir(inst), self.game_dir(inst));
        blocking(move || {
            let _guard = guard;
            let dirs = InstanceDirs { instance: &instance, game: &game, staging: staging.path() };
            Ok(record_installed_pack(dirs, &pack)?)
        })
        .await
    }

    async fn download_pack<P>(
        &self,
        record: &InstanceRecord,
        pack: PreparedPack,
        declined: HashSet<String>,
        is_update: bool,
        on_progress: P,
    ) -> AppResult<(Unfinished, DownloadedPack)>
    where
        P: Fn(DownloadProgress) + Send + Sync + Clone + 'static,
    {
        let staging = self.staging()?;
        let dirs = InstanceDirs {
            instance: &self.instance_dir(record),
            game: &self.game_dir(record),
            staging: staging.path(),
        };
        let concurrency = self.concurrency();
        let request = InstallRequest { net: self.net(), dirs, concurrency, declined, is_update };
        let downloaded = download_pack(request, pack, on_progress).await?;
        Ok((staging, downloaded))
    }

    /// Versions of the pack an instance was made from, newest first.
    pub async fn pack_versions(&self, inst: &InstanceRecord) -> AppResult<Vec<Version>> {
        let Some(link) = self.settings(inst)?.pack.filter(|link| !link.project_id.is_empty())
        else {
            return Ok(Vec::new());
        };
        let registry = self.registry();
        let store = registry.get(&link.store_id)?;
        let content = ContentType::Modpack;
        Ok(store.versions(&link.project_id, content, &Target::default()).await?)
    }

    /// The newest version of the instance's pack, if it is not installed yet.
    pub async fn pack_update(&self, inst: &InstanceRecord) -> AppResult<Option<Version>> {
        let Some(link) = self.settings(inst)?.pack else { return Ok(None) };
        let versions = self.pack_versions(inst).await?;
        let current = versions.iter().position(|version| version.id == link.version_id);
        let on_pre_release =
            current.is_some_and(|index| versions[index].channel < ReleaseChannel::Release);
        let newer = versions.into_iter().take(current.unwrap_or(usize::MAX));
        Ok(newer
            .into_iter()
            .find(|version| on_pre_release || version.channel == ReleaseChannel::Release))
    }

    /// Unlink an instance from its upstream modpack without removing any files.
    pub fn unlink_pack(&self, id: &str) -> AppResult<()> {
        let _guard = self.hold(id)?;
        let inst = self.instance(id)?;
        let mut settings = self.settings(&inst)?;
        settings.pack = None;
        self.save_settings(&inst, &settings)
    }

    /// Whether an enabled CurseForge store with an API key is available.
    pub fn has_curseforge_store(&self) -> bool {
        self.registry().all().iter().any(|store| store.info().kind == StoreKind::BuiltinCurseForge)
    }

    /// Write an instance to a pack file.
    pub async fn export_instance(
        &self,
        inst: &InstanceRecord,
        options: ExportOptions,
        target: PathBuf,
    ) -> AppResult<ExportSummary> {
        let instance_dir = self.instance_dir(inst);
        let game_dir = self.game_dir(inst);
        let cf_matches = if options.format == ExportFormat::CurseForge {
            self.resolve_curseforge_matches(&instance_dir, &game_dir, &options.selected).await
        } else {
            HashMap::new()
        };
        let source = ExportSource {
            instance_dir,
            game_dir,
            mc_version: inst.mc_version.clone(),
            loader: inst.loader,
            loader_version: self.exact_loader_version(inst).await?,
            icon: self.icon_file(&inst.icon_key),
            stores: self.store_names()?,
            cf_matches,
        };
        blocking(move || Ok(export_instance(&source, &options, &target)?)).await
    }

    /// Resolve CurseForge `(project_id, file_id)` pairs for selected content files via tracked
    /// origin metadata and (when a CurseForge API key is active) batch Murmur2 fingerprint lookup.
    async fn resolve_curseforge_matches(
        &self,
        instance_dir: &Path,
        game_dir: &Path,
        selected: &[String],
    ) -> HashMap<String, (u32, u32)> {
        let mut matches = HashMap::new();
        let cf_store = self
            .registry()
            .all()
            .iter()
            .find(|store| store.info().kind == StoreKind::BuiltinCurseForge)
            .cloned();
        let cf_store_id = cf_store.as_ref().map(|store| store.info().id.clone());

        let (instance_dir_owned, game_dir_owned, selected_owned) =
            (instance_dir.to_path_buf(), game_dir.to_path_buf(), selected.to_vec());
        let (tracked_matches, to_identify) = blocking(move || {
            let index = ContentIndex::new(&instance_dir_owned);
            let mut tracked = HashMap::new();
            for kind in ContentKind::ALL {
                for file in index.list(kind) {
                    tracked.insert(format!("{}/{}", kind.dir_name(), file.file_name), file);
                }
            }
            let is_selected = |path: &str| {
                selected_owned.iter().any(|entry| {
                    path.strip_prefix(entry.as_str())
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
                })
            };
            let is_content = |path: &str| {
                ContentKind::ALL
                    .iter()
                    .any(|kind| path.starts_with(&format!("{}/", kind.dir_name())))
            };
            let mut found = HashMap::new();
            let mut candidates: Vec<(String, PathBuf)> = Vec::new();
            for (relative, path) in list_files(&game_dir_owned).unwrap_or_default() {
                if !is_selected(&relative) || !is_content(&relative) || !path.is_file() {
                    continue;
                }
                let enabled = relative.strip_suffix(DISABLED_SUFFIX).unwrap_or(&relative);
                let is_cf_tracked = tracked.get(enabled).filter(|t| {
                    let from_cf = t.store_id == "curseforge"
                        || cf_store_id.as_deref() == Some(t.store_id.as_str());
                    from_cf
                        && t.hashes
                            .best()
                            .is_some_and(|hash| verify_file(&path, &hash).unwrap_or(false))
                });
                if let Some(t) = is_cf_tracked
                    && let (Ok(project_id), Ok(file_id)) =
                        (t.project_id.parse::<u32>(), t.version_id.parse::<u32>())
                {
                    found.insert(enabled.to_string(), (project_id, file_id));
                } else {
                    candidates.push((enabled.to_string(), path));
                }
            }
            let locals: Vec<(String, LocalFile)> = in_parallel(&candidates, |part| {
                part.iter()
                    .filter_map(|(rel, path)| Some((rel.clone(), LocalFile::read(path).ok()?)))
                    .collect()
            });
            Ok((found, locals))
        })
        .await
        .unwrap_or_default();

        matches.extend(tracked_matches);
        let Some(store) = cf_store.filter(|_| !to_identify.is_empty()) else {
            return matches;
        };
        let files: Vec<LocalFile> = to_identify.iter().map(|(_, file)| file.clone()).collect();
        match store.identify(&files).await {
            Ok(identified) => {
                for (ix, version) in identified {
                    if let (Some((rel, _)), Ok(project_id), Ok(file_id)) = (
                        to_identify.get(ix),
                        version.project_id.parse::<u32>(),
                        version.id.parse::<u32>(),
                    ) {
                        matches.insert(rel.clone(), (project_id, file_id));
                    }
                }
            }
            Err(err) => {
                warn!(error = %err, "CurseForge fingerprint lookup failed during export; embedding unmatched files in overrides");
            }
        }
        matches
    }

    /// The loader build an instance uses, also when it follows the recommended one.
    pub async fn exact_loader_version(&self, inst: &InstanceRecord) -> AppResult<Option<String>> {
        if inst.loader == xcvoxel_core::LoaderKind::Vanilla || inst.loader_version.is_some() {
            return Ok(inst.loader_version.clone());
        }
        let versions =
            xcvoxel_meta::loader_versions(self.net(), inst.loader, &inst.mc_version).await?;
        Ok(xcvoxel_meta::preferred_version(&versions).map(|version| version.version.clone()))
    }

    /// Whether a store offers modpacks at all, to decide which stores to show.
    pub fn offers(&self, kind: StoreKind, content: ContentType) -> bool {
        let registry = self.registry();
        registry
            .all()
            .iter()
            .any(|store| store.info().kind == kind && store.info().content_types.contains(&content))
    }
}

fn take_versions(record: &mut InstanceRecord, installed: &InstalledPack) {
    record.mc_version.clone_from(&installed.mc_version);
    record.loader = installed.loader;
    record.loader_version.clone_from(&installed.loader_version);
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use serde_json::json;
    use xcvoxel_core::{LoaderKind, ZipBuilder};
    use xcvoxel_pack::ExportFormat;

    use super::*;
    use crate::instances::tests::{fabric, launcher};

    #[tokio::test]
    async fn packs_become_instances_or_leave_nothing_behind() {
        let (tmp, launcher) = launcher();
        let inst = launcher.create_instance(NewInstance {
            loader_version: Some("0.16.9".into()),
            ..fabric("Original")
        });
        let inst = inst.expect("create");
        let config = launcher.game_dir(&inst).join("config");
        fs::create_dir_all(&config).expect("dir");
        fs::write(config.join("a.toml"), "a").expect("file");
        let target = tmp.path().join("pack.mrpack");
        let options = ExportOptions {
            format: ExportFormat::Mrpack,
            name: "Shared".into(),
            version: "1".into(),
            summary: String::new(),
            selected: vec!["config".into()],
        };
        launcher.export_instance(&inst, options, target.clone()).await.expect("export");

        let pack = launcher.read_pack(&target.to_string_lossy()).await.expect("read");
        let (made, _) =
            launcher.install_pack(pack, PackOptions::default(), |_| {}).await.expect("install");
        assert_eq!((made.name.as_str(), made.loader), ("Shared", LoaderKind::Fabric));
        assert_eq!(made.loader_version.as_deref(), Some("0.16.9"));
        assert!(launcher.game_dir(&made).join("config/a.toml").is_file());

        // A file cannot be a folder as well, so unpacking stops half way.
        let broken = tmp.path().join("broken.mrpack");
        let mut zip = ZipBuilder::create(&broken).expect("zip");
        let index = json!({ "formatVersion": 1, "game": "minecraft", "versionId": "1", "name": "B",
            "dependencies": { "minecraft": "1.21.1" }, "files": [] });
        zip.add_bytes("modrinth.index.json", index.to_string().as_bytes()).expect("entry");
        zip.add_bytes("overrides/a", b"file").expect("entry");
        zip.add_bytes("overrides/a/b", b"file").expect("entry");
        zip.finish().expect("finish");
        let before = launcher.instances().expect("list").len();
        let folders = fs::read_dir(launcher.paths().instances_dir()).expect("dir").count();
        let pack = launcher.read_pack(&broken.to_string_lossy()).await.expect("read");
        assert!(launcher.install_pack(pack, PackOptions::default(), |_| {}).await.is_err());
        assert_eq!(launcher.instances().expect("list").len(), before);
        let after = fs::read_dir(launcher.paths().instances_dir()).expect("dir").count();
        assert_eq!(after, folders);

        // Cancelled while it is unpacked on another thread, which goes on for a moment.
        let pack = launcher.read_pack(&target.to_string_lossy()).await.expect("read");
        let work = launcher.install_pack(pack, PackOptions::default(), |_| {});
        assert!(tokio::time::timeout(Duration::ZERO, work).await.is_err());
        let is_clean = || {
            let dir = launcher.paths().instances_dir();
            fs::read_dir(dir).expect("dir").count() == folders
        };
        for _ in 0..100 {
            if is_clean() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(is_clean());
        assert_eq!(launcher.instances().expect("list").len(), before);
    }
}
