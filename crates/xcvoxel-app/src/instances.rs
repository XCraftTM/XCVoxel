//! Creating, copying and removing instances.

use std::path::{Path, PathBuf};
use std::{fs, slice};

use uuid::Uuid;
use xcvoxel_core::{
    DEFAULT_GROUP_NAME, GraphicsBackend, InstanceRecord, LoaderKind, copy_game_dir,
    copy_game_dir_filtered, copy_game_dir_selected, unix_now, write_file_atomic,
};
use xcvoxel_instance::content::write_thumbnail;
use xcvoxel_instance::{ContentKind, InstanceSettings};
use xcvoxel_meta::loader_versions;
use xcvoxel_net::{HashAlgorithm, hash_bytes};
use xcvoxel_pack::{FoundInstance, copy_instance};

use crate::components::is_outdated;
use crate::culprit::SEARCH_FILE;
use crate::deletion::{Deletion, delete};
use crate::diagnosis::GOOD_MODS_FILE;
use crate::error::{AppError, AppResult, blocking};
use crate::launcher::Launcher;

/// Icons larger than this are scaled down.
pub(crate) const ICON_SIZE: u32 = 256;

/// High-level folder categories toggled by the quick checkboxes in the duplicate dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DuplicateGroup {
    ModsAndConfigs,
    Worlds,
    Packs,
    Screenshots,
    Logs,
}

impl DuplicateGroup {
    pub fn folders(self) -> &'static [&'static str] {
        match self {
            Self::ModsAndConfigs => &[
                "mods",
                "config",
                "defaultconfigs",
                "kubejs",
                "scripts",
                "datapacks",
                "global_packs",
                "openloader",
                "coremods",
            ],
            Self::Worlds => &["saves", "backups"],
            Self::Packs => &["resourcepacks", "shaderpacks"],
            Self::Screenshots => &["screenshots"],
            Self::Logs => &["logs", "crash-reports", "debug"],
        }
    }

    pub fn matches(self, top_level: &str) -> bool {
        self.folders().iter().any(|folder| folder.eq_ignore_ascii_case(top_level))
    }
}

/// Top-level entries of a game folder and whether they are selected by default when duplicating.
pub fn duplicate_entries(game_dir: &Path) -> Vec<(String, bool)> {
    let Ok(entries) = fs::read_dir(game_dir) else {
        return Vec::new();
    };
    let mut list: Vec<(String, bool, bool)> = entries
        .flatten()
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
            let selected = !DuplicateGroup::Logs.matches(&name);
            (name, is_dir, selected)
        })
        .collect();
    list.sort_by_cached_key(|(name, is_dir, _)| (!*is_dir, name.to_lowercase()));
    list.into_iter().map(|(name, _, selected)| (name, selected)).collect()
}

/// What parts of an instance to include when duplicating it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateOptions {
    pub name: String,
    /// `None` keeps the original instance's category.
    pub group: Option<String>,
    pub mods_and_configs: bool,
    pub worlds: bool,
    pub packs: bool,
    pub screenshots: bool,
    pub logs: bool,
    pub copy_playtime: bool,
    /// Explicit relative paths inside `minecraft/` to copy. When `Some`, replaces the category
    /// toggles above; each entry may be a file or a whole directory.
    pub selected_files: Option<Vec<String>>,
}

impl DuplicateOptions {
    /// Copy everything except logs and playtime (sensible default for the UI dialog).
    pub fn standard(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            group: None,
            mods_and_configs: true,
            worlds: true,
            packs: true,
            screenshots: true,
            logs: false,
            copy_playtime: false,
            selected_files: None,
        }
    }

    /// Copy every file of the instance (playtime starts at zero).
    pub fn all(name: impl Into<String>) -> Self {
        Self { logs: true, ..Self::standard(name) }
    }
}

#[derive(Debug, Clone, Default)]
pub struct NewInstance {
    /// Empty for a name made from the version.
    pub name: String,
    pub mc_version: String,
    pub loader: LoaderKind,
    /// `None` follows the recommended build.
    pub loader_version: Option<String>,
    /// Empty for the default category.
    pub group: String,
    /// Empty for the loader's icon.
    pub icon_key: String,
    /// `None` for the launcher's default.
    pub graphics: Option<GraphicsBackend>,
}

impl Launcher {
    pub fn instances(&self) -> AppResult<Vec<InstanceRecord>> {
        Ok(self.db().list_instances()?)
    }

    pub fn instance(&self, id: &str) -> AppResult<InstanceRecord> {
        self.db().get_instance(id)?.ok_or_else(|| AppError::NoInstance(id.to_string()))
    }

    /// Find an instance by id, folder or name, for the command line.
    pub fn find_instance(&self, text: &str) -> AppResult<InstanceRecord> {
        let all = self.instances()?;
        let exact = all.iter().find(|inst| inst.id == text || inst.slug == text);
        let found = exact.or_else(|| {
            let wanted = text.to_lowercase();
            let mut named = all.iter().filter(|inst| inst.name.to_lowercase() == wanted);
            // Two instances with the same name cannot be told apart.
            named.next().filter(|_| named.next().is_none())
        });
        found.cloned().ok_or_else(|| AppError::NoInstance(text.to_string()))
    }

    pub fn instance_dir(&self, inst: &InstanceRecord) -> PathBuf {
        self.paths().instances_dir().join(&inst.slug)
    }

    pub fn game_dir(&self, inst: &InstanceRecord) -> PathBuf {
        self.instance_dir(inst).join("minecraft")
    }

    pub fn settings(&self, inst: &InstanceRecord) -> AppResult<InstanceSettings> {
        Ok(InstanceSettings::load(&self.instance_dir(inst))?)
    }

    pub fn save_settings(
        &self,
        inst: &InstanceRecord,
        settings: &InstanceSettings,
    ) -> AppResult<()> {
        Ok(settings.save(&self.instance_dir(inst))?)
    }

    /// A record with a free name, folder and place. Nothing is saved yet.
    pub(crate) fn new_record(&self, new: NewInstance) -> AppResult<InstanceRecord> {
        let all = self.instances()?;
        let id = Uuid::new_v4().to_string();
        let base = match new.name.trim() {
            "" if new.loader == LoaderKind::Vanilla => format!("Minecraft {}", new.mc_version),
            "" => format!("{} {}", new.loader.display_name(), new.mc_version),
            name => name.to_string(),
        };
        let taken = |name: &str| all.iter().any(|inst| inst.name == name);
        let mut name = base.clone();
        for number in 2.. {
            if !taken(&name) {
                break;
            }
            name = format!("{base} {number}");
        }
        let group = match new.group.trim() {
            "" => DEFAULT_GROUP_NAME.to_string(),
            group => group.to_string(),
        };
        let places = all.iter().filter(|inst| inst.group_name == group).map(|inst| inst.sort_order);
        let now = unix_now();
        Ok(InstanceRecord {
            slug: format!("{}-{}", slug(&name), &id[..4]),
            sort_order: places.max().map_or(0, |last| last + 1),
            icon_key: InstanceRecord::resolved_icon_key(Some(&new.icon_key), new.loader),
            plate: String::new(),
            banner: String::new(),
            graphics_backend: new.graphics.unwrap_or(self.config().default_graphics_backend),
            group_name: group,
            mc_version: new.mc_version,
            loader: new.loader,
            loader_version: new.loader_version,
            playtime_secs: 0,
            last_played_at: None,
            created_at: now,
            updated_at: now,
            pinned: false,
            name,
            id,
        })
    }

    pub(crate) fn save_record(&self, record: &InstanceRecord) -> AppResult<()> {
        Ok(self.db().upsert_instance(record)?)
    }

    /// Change the record of an instance, for example its name.
    pub fn edit_instance(
        &self,
        id: &str,
        edit: impl FnOnce(&mut InstanceRecord),
    ) -> AppResult<InstanceRecord> {
        let mut inst = self.instance(id)?;
        edit(&mut inst);
        inst.updated_at = unix_now();
        self.save_record(&inst)?;
        Ok(inst)
    }

    /// Make sure that these versions exist and belong together.
    pub async fn check_versions(
        &self,
        mc_version: &str,
        loader: LoaderKind,
        build: Option<&str>,
    ) -> AppResult<()> {
        let known = self.minecraft_versions().await?;
        if known.versions.iter().all(|version| version.id != mc_version) {
            return Err(AppError::Other(format!("there is no Minecraft '{mc_version}'")));
        }
        if loader == LoaderKind::Vanilla {
            return Ok(());
        }
        let builds = loader_versions(self.net(), loader, mc_version).await?;
        let is_there = match build {
            Some(build) => builds.iter().any(|known| known.version == build),
            None => !builds.is_empty(),
        };
        is_there.then_some(()).ok_or_else(|| AppError::NoVersion {
            project: format!("{} {}", loader.display_name(), build.unwrap_or_default()),
            target: format!("Minecraft {mc_version}"),
        })
    }

    pub fn create_instance(&self, new: NewInstance) -> AppResult<InstanceRecord> {
        let record = self.new_record(new)?;
        let game_dir = self.game_dir(&record);
        fs::create_dir_all(&game_dir).map_err(AppError::io(&game_dir))?;
        self.adjust_folders(&record);
        self.save_record(&record)?;
        let _ = self.sync_instance_now(&record.id);
        Ok(record)
    }

    /// Folders that only make sense with a mod loader come and go with it. Those with something
    /// in them stay.
    fn adjust_folders(&self, inst: &InstanceRecord) {
        let game_dir = self.game_dir(inst);
        if inst.loader != LoaderKind::Vanilla {
            let _ = fs::create_dir_all(game_dir.join("mods"));
            return;
        }
        for folder in ["mods", "config", "shaderpacks"] {
            // Only deletes empty folders.
            let _ = fs::remove_dir(game_dir.join(folder));
        }
    }

    /// Copy an instance with all its files.
    pub async fn duplicate_instance(&self, id: &str, name: &str) -> AppResult<InstanceRecord> {
        self.duplicate_instance_with(id, DuplicateOptions::all(name)).await
    }

    /// Copy an instance with selective folder and metadata options.
    pub async fn duplicate_instance_with(
        &self,
        id: &str,
        options: DuplicateOptions,
    ) -> AppResult<InstanceRecord> {
        let original = self.instance(id)?;
        let group = options
            .group
            .as_deref()
            .map(str::trim)
            .filter(|g| !g.is_empty())
            .unwrap_or(&original.group_name)
            .to_string();
        let record = InstanceRecord {
            graphics_backend: original.graphics_backend,
            plate: original.plate.clone(),
            banner: original.banner.clone(),
            playtime_secs: if options.copy_playtime { original.playtime_secs } else { 0 },
            ..self.new_record(NewInstance {
                name: options.name.clone(),
                mc_version: original.mc_version.clone(),
                loader: original.loader,
                loader_version: original.loader_version.clone(),
                group,
                icon_key: original.icon_key.clone(),
                graphics: None,
            })?
        };
        let guard = self.hold(id)?;
        let folder = self.new_instance_dir(&record)?;
        let (source, target, copying) =
            (self.instance_dir(&original), self.instance_dir(&record), folder.clone());
        let (launcher, copy) = (self.clone(), record.clone());
        blocking(move || {
            let _held = (guard, copying);
            match &options.selected_files {
                Some(selected) => copy_game_dir_selected(
                    &source.join("minecraft"),
                    &target.join("minecraft"),
                    selected,
                )?,
                None => {
                    let mut skip: Vec<&str> = Vec::new();
                    if !options.mods_and_configs {
                        skip.extend(DuplicateGroup::ModsAndConfigs.folders());
                    }
                    if !options.worlds {
                        skip.extend(DuplicateGroup::Worlds.folders());
                    }
                    if !options.packs {
                        skip.extend(DuplicateGroup::Packs.folders());
                    }
                    if !options.screenshots {
                        skip.extend(DuplicateGroup::Screenshots.folders());
                    }
                    if !options.logs {
                        skip.extend(DuplicateGroup::Logs.folders());
                    }
                    copy_game_dir_filtered(
                        &source.join("minecraft"),
                        &target.join("minecraft"),
                        &skip,
                    )?;
                }
            }
            for sub in ["patches", "jarmods", "libraries", ".index"] {
                if source.join(sub).is_dir() {
                    copy_game_dir(&source.join(sub), &target.join(sub))?;
                }
            }
            launcher.forget_absent(&original, &copy)?;
            Ok(InstanceSettings::load(&source)?.save(&target)?)
        })
        .await?;
        self.db().ensure_group(&record.group_name)?;
        self.save_record(&record)?;
        folder.finish();
        Ok(record)
    }

    /// Forget everything about content that was not copied, or it would count as missing.
    fn forget_absent(&self, original: &InstanceRecord, copy: &InstanceRecord) -> AppResult<()> {
        for kind in ContentKind::ALL {
            let absent = self.missing_tracked(copy, kind);
            self.forget_missing_tracked(copy, kind, &absent)?;
        }
        let (from, to) = (self.game_dir(original), self.game_dir(copy));
        let was_left_out = |folder: &Path| from.join(folder).is_dir() && !to.join(folder).is_dir();
        let mut waiting = self.manual_downloads(copy);
        waiting.retain(|file| !Path::new(&file.path).parent().is_some_and(was_left_out));
        self.save_manual(copy, waiting)?;
        if was_left_out(Path::new(ContentKind::Mod.dir_name())) {
            for file in [SEARCH_FILE, GOOD_MODS_FILE] {
                let _ = fs::remove_file(self.instance_dir(copy).join(file));
            }
        }
        Ok(())
    }

    /// Take an instance out of the library. Its folder stays, unless `files` tells how to delete
    /// it.
    pub async fn delete_instance(&self, id: &str, files: Option<Deletion>) -> AppResult<()> {
        let inst = self.instance(id)?;
        let guard = self.hold(id)?;
        let (launcher, dir) = (self.clone(), self.instance_dir(&inst));
        blocking(move || {
            let _guard = guard;
            if let Some(deletion) = files {
                delete(slice::from_ref(&dir), deletion)?;
            }
            launcher.db().delete_instance(&inst.id)?;
            // They would lead nowhere. The instance is gone, even if they are not.
            let _ = delete(&launcher.shortcuts_to(&dir), Deletion::Recycle);
            Ok(())
        })
        .await
    }

    /// Change Minecraft or the mod loader of an existing instance. Its files stay as they are.
    /// Only empty folders may go. Components made for the old versions are switched off. Returns
    /// their names.
    pub fn change_version(
        &self,
        id: &str,
        mc_version: &str,
        loader: LoaderKind,
        loader_version: Option<String>,
    ) -> AppResult<(InstanceRecord, Vec<String>)> {
        let _guard = self.hold(id)?;
        let mut inst = self.instance(id)?;
        let old = inst.clone();
        // An icon that only showed the old loader follows the new one.
        if inst.icon_key == inst.loader.default_icon_key() {
            inst.icon_key = loader.default_icon_key().to_string();
        }
        inst.mc_version = mc_version.to_string();
        inst.loader = loader;
        inst.loader_version = loader_version.filter(|_| loader != LoaderKind::Vanilla);
        inst.updated_at = unix_now();

        let mut settings = self.settings(&inst)?;
        if old.mc_version != inst.mc_version && settings.lwjgl_version.take().is_some() {
            // Another Minecraft may need another generation of it.
            self.save_settings(&inst, &settings)?;
        }
        let switched_off = self.switch_off_outdated(&old, &inst)?;
        self.save_record(&inst)?;
        self.adjust_folders(&inst);
        Ok((inst, switched_off))
    }

    /// Switch off components that were made for what an instance had before. Returns their names.
    pub(crate) fn switch_off_outdated(
        &self,
        old: &InstanceRecord,
        inst: &InstanceRecord,
    ) -> AppResult<Vec<String>> {
        let mut settings = self.settings(inst)?;
        let mut switched_off = Vec::new();
        for (ix, component) in self.components(inst)?.iter().enumerate() {
            if component.patch.enabled && is_outdated(old, inst, component) {
                settings.patches[ix].enabled = false;
                switched_off.push(component.patch.name.clone());
            }
        }
        if !switched_off.is_empty() {
            self.save_settings(inst, &settings)?;
        }
        Ok(switched_off)
    }

    /// Save a picture for the look of instances, with at most `size` pixels per side, and return
    /// its key.
    pub fn add_picture(&self, bytes: &[u8], size: u32) -> AppResult<String> {
        let name = format!("{}.png", hash_bytes(bytes, HashAlgorithm::Sha1));
        write_thumbnail(bytes, &self.paths().icons_dir().join(&name), size)?;
        Ok(format!("file:{name}"))
    }

    /// Keys of the pictures the user added.
    pub fn own_pictures(&self) -> Vec<String> {
        let files = fs::read_dir(self.paths().icons_dir()).into_iter().flatten().flatten();
        let names = files.filter_map(|file| file.file_name().into_string().ok());
        let is_own = |name: &String| !name.contains('-') && name.ends_with(".png");
        names.filter(is_own).map(|name| format!("file:{name}")).collect()
    }

    /// File with the picture of a key, unless it is missing or part of the launcher.
    pub fn icon_file(&self, icon_key: &str) -> Option<PathBuf> {
        let file = self.paths().icons_dir().join(icon_file_name(icon_key)?);
        file.is_file().then_some(file)
    }

    /// Copy an instance of another launcher into the library.
    pub async fn import_instance(
        &self,
        found: FoundInstance,
        on_progress: impl Fn(usize, usize) + Send + 'static,
    ) -> AppResult<InstanceRecord> {
        let own_icon = || self.add_picture(&fs::read(found.icon.as_ref()?).ok()?, ICON_SIZE).ok();
        let icon_key = found.icon_key.clone().or_else(own_icon).unwrap_or_default();
        let record = InstanceRecord {
            playtime_secs: found.playtime_secs,
            last_played_at: found.last_played,
            ..self.new_record(NewInstance {
                name: found.name.clone(),
                mc_version: found.mc_version.clone(),
                loader: found.loader,
                loader_version: found.loader_version.clone(),
                group: found.group.clone().unwrap_or_default(),
                icon_key,
                graphics: None,
            })?
        };
        let folder = self.new_instance_dir(&record)?;
        let (copying, game_dir) = (folder.clone(), self.game_dir(&record));
        blocking(move || Ok(copy_instance(&found, copying.path(), &game_dir, on_progress)?))
            .await?;
        self.db().ensure_group(&record.group_name)?;
        self.save_record(&record)?;
        folder.finish();
        Ok(record)
    }
}

/// Name of the file with the picture of a key, unless the picture is part of the launcher.
pub fn icon_file_name(key: &str) -> Option<String> {
    let (kind, name) = key.split_once(':')?;
    let is_plain = !name.contains(['/', '\\', ':']) && name != "..";
    is_plain.then(|| match kind {
        "file" => name.to_string(),
        _ => format!("{kind}-{name}.png"),
    })
}

/// Folder names stay readable: `Better MC [FORGE]` becomes `better-mc-forge`.
fn slug(name: &str) -> String {
    let mut slug = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
        if slug.len() >= 40 {
            break;
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() { "instance".to_string() } else { slug.to_string() }
}

/// Write a file the launcher made next to the instance's own files.
pub(crate) fn write_json(path: &Path, value: &impl serde::Serialize) -> AppResult<()> {
    Ok(write_file_atomic(path, &serde_json::to_vec_pretty(value)?)?)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;

    use tempfile::TempDir;
    use xcvoxel_auth::MemoryVault;
    use xcvoxel_core::LauncherPaths;
    use xcvoxel_instance::{ContentIndex, TrackedFile};

    use super::*;

    pub(crate) fn launcher() -> (TempDir, Launcher) {
        let tmp = TempDir::new().expect("temp dir");
        let paths = LauncherPaths::from_root(tmp.path(), true);
        let vault = Arc::new(MemoryVault::default());
        let launcher = Launcher::with_vault(paths, vault).expect("launcher");
        (tmp, launcher)
    }

    pub(crate) fn fabric(name: &str) -> NewInstance {
        NewInstance {
            name: name.into(),
            mc_version: "1.21.1".into(),
            loader: LoaderKind::Fabric,
            ..NewInstance::default()
        }
    }

    #[tokio::test]
    async fn the_folder_of_a_deleted_instance_only_goes_if_wanted() {
        let (_tmp, launcher) = launcher();
        for (files, stays) in [(None, true), (Some(Deletion::Final), false)] {
            let inst = launcher.create_instance(fabric("A")).expect("create");
            launcher.delete_instance(&inst.id, files).await.expect("delete");
            assert!(launcher.instance(&inst.id).is_err());
            assert_eq!(launcher.instance_dir(&inst).is_dir(), stays);
        }
    }

    #[tokio::test]
    async fn copies_have_their_own_files_and_statistics() {
        let (_tmp, launcher) = launcher();
        let first = launcher.create_instance(fabric("Mein Übungs-Pack!")).expect("create");
        assert!(first.slug.starts_with("mein-bungs-pack-"), "{}", first.slug);
        fs::write(launcher.game_dir(&first).join("options.txt"), "a").expect("file");
        let settings =
            InstanceSettings { sync_group: Some("PvP".into()), ..InstanceSettings::default() };
        launcher.save_settings(&first, &settings).expect("settings");

        let copy = launcher.duplicate_instance(&first.id, &first.name).await.expect("copy");
        assert_eq!(copy.name, "Mein Übungs-Pack! 2");
        assert_eq!(launcher.settings(&copy).expect("settings"), settings);
        fs::write(launcher.game_dir(&copy).join("options.txt"), "b").expect("file");
        let original = fs::read_to_string(launcher.game_dir(&first).join("options.txt"));
        assert_eq!(original.expect("read"), "a");
        let found = launcher.find_instance("mein übungs-pack!").expect("found by name");
        assert_eq!(found.id, first.id);
    }

    #[test]
    fn empty_folders_for_mods_go_with_the_loader() {
        let (_tmp, launcher) = launcher();
        let vanilla = NewInstance { loader: LoaderKind::Vanilla, ..fabric("A") };
        let inst = launcher.create_instance(vanilla).expect("create");
        let mods = launcher.game_dir(&inst).join("mods");
        let change = |loader| launcher.change_version(&inst.id, "1.21.4", loader, None);
        assert!(!mods.exists());
        change(LoaderKind::Fabric).expect("fabric");
        assert!(mods.is_dir());
        change(LoaderKind::Vanilla).expect("vanilla");
        assert!(!mods.exists());

        change(LoaderKind::Fabric).expect("fabric");
        fs::write(mods.join("a.jar"), "").expect("mod");
        change(LoaderKind::Vanilla).expect("vanilla");
        assert!(mods.join("a.jar").is_file());
    }

    #[test]
    fn icons_follow_the_loader_until_the_user_picks_one() {
        let (_tmp, launcher) = launcher();
        let inst = launcher.create_instance(fabric("")).expect("create");
        assert_eq!((inst.name.as_str(), inst.icon_key.as_str()), ("Fabric 1.21.1", "fabricmc"));
        let changed = launcher
            .change_version(&inst.id, "1.21.4", LoaderKind::NeoForge, Some("21.4.1".into()))
            .expect("change");
        assert_eq!(changed.0.icon_key, "neoforged");
        let (vanilla, _) = launcher
            .change_version(&inst.id, "1.21.4", LoaderKind::Vanilla, Some("x".into()))
            .expect("change");
        assert_eq!(vanilla.loader_version, None);
        assert_eq!(launcher.icon_file("file:../xcvoxel.db"), None);
    }

    #[tokio::test]
    async fn copies_know_nothing_about_content_they_lack() {
        let (_tmp, launcher) = launcher();
        let orig = launcher.create_instance(fabric("Base")).expect("create");
        let index = ContentIndex::new(&launcher.instance_dir(&orig));
        for (kind, name) in [(ContentKind::Mod, "a.jar"), (ContentKind::ResourcePack, "b.zip")] {
            let file = TrackedFile { file_name: name.into(), ..TrackedFile::default() };
            index.put(kind, &file).expect("put");
            let folder = launcher.game_dir(&orig).join(kind.dir_name());
            fs::create_dir_all(&folder).expect("folder");
            fs::write(folder.join(name), "x").expect("file");
        }
        let kept = async |options: DuplicateOptions| {
            let copy = launcher.duplicate_instance_with(&orig.id, options).await.expect("copy");
            assert_eq!(launcher.missing_tracked_count(&copy), 0);
            let files = launcher.tracked_files(&copy).into_iter();
            files.map(|file| file.file_name).collect::<Vec<_>>()
        };
        let all = DuplicateOptions::standard("Copy");
        assert_eq!(kept(all.clone()).await, ["a.jar", "b.zip"]);
        let only_mods = DuplicateOptions { packs: false, ..all.clone() };
        assert_eq!(kept(only_mods).await, ["a.jar"]);
        let only_packs = DuplicateOptions { mods_and_configs: false, ..all.clone() };
        assert_eq!(kept(only_packs).await, ["b.zip"]);
        let picked = DuplicateOptions { selected_files: Some(vec!["mods/a.jar".into()]), ..all };
        assert_eq!(kept(picked).await, ["a.jar"]);
    }

    #[tokio::test]
    async fn selective_duplication_skips_unchecked_folders() {
        let (_tmp, launcher) = launcher();
        let orig = launcher.create_instance(fabric("Base")).expect("create");
        launcher.edit_instance(&orig.id, |inst| inst.playtime_secs = 3600).expect("playtime");
        let game = launcher.game_dir(&orig);
        for rel in [
            "mods/a.jar",
            "saves/World/level.dat",
            "screenshots/shot.png",
            "logs/latest.log",
            "options.txt",
        ] {
            let p = game.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "x").unwrap();
        }
        let copy = launcher
            .duplicate_instance_with(
                &orig.id,
                DuplicateOptions {
                    name: "Slim Copy".into(),
                    group: None,
                    mods_and_configs: true,
                    worlds: false,
                    packs: true,
                    screenshots: false,
                    logs: false,
                    copy_playtime: true,
                    selected_files: None,
                },
            )
            .await
            .expect("dup");
        let copy_game = launcher.game_dir(&copy);
        assert_eq!(copy.playtime_secs, 3600);
        assert!(copy_game.join("mods/a.jar").is_file());
        assert!(copy_game.join("options.txt").is_file());
        assert!(!copy_game.join("saves/World/level.dat").exists());
        assert!(!copy_game.join("screenshots/shot.png").exists());
        assert!(!copy_game.join("logs/latest.log").exists());

        let custom = launcher
            .duplicate_instance_with(
                &orig.id,
                DuplicateOptions {
                    selected_files: Some(vec!["saves/World".into(), "logs/latest.log".into()]),
                    ..DuplicateOptions::standard("Custom Picks")
                },
            )
            .await
            .expect("custom dup");
        let custom_game = launcher.game_dir(&custom);
        assert!(custom_game.join("saves/World/level.dat").is_file());
        assert!(custom_game.join("logs/latest.log").is_file());
        assert!(!custom_game.join("mods/a.jar").exists());
        assert!(!custom_game.join("options.txt").exists());
    }
}
