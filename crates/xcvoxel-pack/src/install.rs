//! Turns a prepared pack into files of an instance, or updates an instance to a newer pack.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use xcvoxel_core::{
    ArgumentOptions, LoaderKind, MemoryOptions, ZipReader, in_parallel, list_files, safe_join,
    write_file_atomic,
};
use xcvoxel_instance::content::DISABLED_SUFFIX;
use xcvoxel_instance::worlds::import_world;
use xcvoxel_instance::{ContentIndex, ContentKind, InstanceSettings, JarUse, TrackedFile};
use xcvoxel_net::{DownloadProgress, DownloadRequest, HashAlgorithm, NetClient, hash_file};
use xcvoxel_store::install::{InstanceDirs, Mirrors, download_all};
use xcvoxel_store::{FileSource, ManualDownload, PackFile, PackPlan, VersionFile};

use crate::model::{Overrides, PackError, PackResult, PreparedPack};
use crate::technic::detect_loader;

/// Which files the pack brought, with their checksums. Needed for updates.
const RECORD_FILE: &str = ".index/pack.json";
/// Files players change themselves. Updates never touch them.
const PERSONAL_FILES: [&str; 6] = [
    "options.txt",
    "optionsof.txt",
    "optionsshaders.txt",
    "servers.dat",
    "servers.dat_old",
    "hotbar.nbt",
];

pub struct InstallRequest<'a> {
    pub net: &'a NetClient,
    pub dirs: InstanceDirs<'a>,
    pub concurrency: usize,
    /// Paths of optional files the user does not want. They are installed switched off.
    pub declined: HashSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledPack {
    pub mc_version: String,
    pub loader: LoaderKind,
    pub loader_version: Option<String>,
    /// Files the user has to fetch in the browser.
    pub manual: Vec<ManualDownload>,
}

/// Hashes of the files the pack brought by their paths.
type Record = BTreeMap<String, String>;

fn load_record(instance_dir: &Path) -> Record {
    fs::read(instance_dir.join(RECORD_FILE))
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default()
}

/// A pack whose files wait in the staging folder.
#[derive(Debug)]
pub struct DownloadedPack {
    pack: PreparedPack,
    instance_dir: PathBuf,
    game_dir: PathBuf,
    staging: PathBuf,
    archives: Vec<PathBuf>,
    /// Files and names of mods that go into the client JAR.
    jars: Vec<(PathBuf, String)>,
    manual: Vec<ManualDownload>,
}

/// Load everything a pack needs. The instance does not change yet, so this can be cancelled.
pub async fn download_pack<P>(
    request: InstallRequest<'_>,
    pack: PreparedPack,
    on_progress: P,
) -> PackResult<DownloadedPack>
where
    P: Fn(DownloadProgress) + Send + Sync + Clone + 'static,
{
    let dirs = request.dirs;
    let staging = dirs.staging.to_path_buf();
    let staged_game = staging.join("game");
    let mut downloads = Vec::new();
    let mut manual = Vec::new();
    let switched_off = switched_off_projects(dirs.instance, dirs.game);
    for file in &pack.plan.files {
        let path = target_path(file, &request.declined, &switched_off);
        // Checks the path before anything is downloaded.
        let target = safe_join(&staged_game, &path)?;
        let label = file.title.as_ref().unwrap_or(&file.file.file_name);
        match download(&file.file, &target, label) {
            Some(download) => downloads.push(download),
            None => manual.push(manual_download(file, path)),
        }
    }
    let archive_path = |index: usize| staging.join(format!("archives/{index}.zip"));
    for (index, archive) in pack.plan.archives.iter().enumerate() {
        let file = &archive.file;
        let download = download(file, &archive_path(index), &file.file_name)
            .ok_or_else(|| manual_error(file))?;
        downloads.push(download);
    }
    let jar_path = |index: usize| staging.join(format!("jars/{index}.jar"));
    let jar_mods: Vec<&PackFile> = pack.plan.jar_mods.iter().filter(|m| m.enabled).collect();
    for (index, jar) in jar_mods.iter().enumerate() {
        let download = download(&jar.file, &jar_path(index), &jar.file.file_name)
            .ok_or_else(|| manual_error(&jar.file))?;
        downloads.push(download);
    }
    download_all(request.net, downloads, request.concurrency, on_progress).await?;

    let jars: Vec<(PathBuf, String)> = jar_mods
        .iter()
        .enumerate()
        .map(|(i, jar)| (jar_path(i), jar.title.clone().unwrap_or(jar.file.file_name.clone())))
        .collect();
    let archives: Vec<PathBuf> = (0..pack.plan.archives.len()).map(archive_path).collect();
    Ok(DownloadedPack {
        pack,
        instance_dir: dirs.instance.to_path_buf(),
        game_dir: dirs.game.to_path_buf(),
        staging,
        archives,
        jars,
        manual,
    })
}

fn download(file: &VersionFile, target: &Path, label: &str) -> Option<Mirrors> {
    match &file.source {
        FileSource::Direct { urls, headers } => Some(Mirrors {
            urls: urls.clone(),
            request: DownloadRequest::new("", target, label)
                .hash(file.hashes.best())
                .size(file.size)
                .headers(headers.clone()),
        }),
        FileSource::Manual { .. } => None,
    }
}

fn manual_error(file: &VersionFile) -> PackError {
    match &file.source {
        FileSource::Manual { page_url, .. } => {
            PackError::ManualDownload { page_url: page_url.clone() }
        }
        FileSource::Direct { .. } => PackError::Invalid(file.file_name.clone()),
    }
}

/// Projects the user switched off before an update.
fn switched_off_projects(instance_dir: &Path, game_dir: &Path) -> HashSet<(String, String)> {
    let index = ContentIndex::new(instance_dir);
    let mut found = HashSet::new();
    for kind in ContentKind::ALL {
        for file in index.list(kind) {
            let name = format!("{}{DISABLED_SUFFIX}", file.file_name);
            if game_dir.join(kind.dir_name()).join(name).is_file() {
                found.insert((file.store_id, file.project_id));
            }
        }
    }
    found
}

fn target_path(
    file: &PackFile,
    declined: &HashSet<String>,
    switched_off: &HashSet<(String, String)>,
) -> String {
    let project = file.origin.as_ref().map(|(store, project, _)| (store.clone(), project.clone()));
    let off = (file.optional && (!file.enabled || declined.contains(&file.path)))
        || project.is_some_and(|project| switched_off.contains(&project));
    let suffix = if off && !file.path.ends_with(DISABLED_SUFFIX) { DISABLED_SUFFIX } else { "" };
    format!("{}{suffix}", file.path)
}

/// Kind of a file by its folder, and its name without `.disabled`.
fn content_of(path: &str) -> Option<(ContentKind, &str)> {
    let (folder, name) = path.split_once('/')?;
    let kind = ContentKind::ALL.into_iter().find(|kind| kind.dir_name() == folder)?;
    (!name.contains('/')).then(|| (kind, name.strip_suffix(DISABLED_SUFFIX).unwrap_or(name)))
}

fn tracked(file: &PackFile) -> Option<(ContentKind, TrackedFile)> {
    let (store_id, project_id, version_id) = file.origin.clone()?;
    let (kind, name) = content_of(&file.path)?;
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    Some((
        kind,
        TrackedFile {
            name: file.title.clone().unwrap_or_else(|| stem.to_string()),
            file_name: name.to_string(),
            store_id,
            project_id,
            version_id,
            url: match &file.file.source {
                FileSource::Direct { urls, headers } if headers.is_empty() => urls.first().cloned(),
                _ => None,
            },
            hashes: file.file.hashes.clone(),
            ..TrackedFile::default()
        },
    ))
}

fn manual_download(file: &PackFile, path: String) -> ManualDownload {
    let page_url = match &file.file.source {
        FileSource::Manual { page_url, .. } => page_url.clone(),
        FileSource::Direct { .. } => String::new(),
    };
    ManualDownload {
        title: file.title.clone().unwrap_or_else(|| file.file.file_name.clone()),
        page_url,
        file_name: file.file.file_name.clone(),
        hashes: file.file.hashes.clone(),
        fingerprint: file.file.fingerprint,
        size: file.file.size,
        path,
        tracked: tracked(file),
    }
}

impl DownloadedPack {
    /// Unpack everything and put it in its place. Blocks, so call it on a worker thread.
    ///
    /// Asks `is_wanted` right before the instance changes. After that it runs to its end, because
    /// half an update would leave mods behind that do not fit together.
    pub fn install(mut self, is_wanted: &dyn Fn() -> bool) -> PackResult<InstalledPack> {
        let staged_game = self.staging.join("game");
        self.unpack(&staged_game)?;
        let files = list_files(&staged_game)?;
        let hashes = hash_all(&files)?;
        if !is_wanted() {
            return Err(PackError::Cancelled);
        }

        let Self { pack, instance_dir, game_dir, staging, jars, manual, .. } = self;
        let mut settings = InstanceSettings::load(&instance_dir)?;
        apply_settings(&mut settings, &pack, instance_dir.join(RECORD_FILE).is_file());
        for (relative, path) in list_files(&staging.join("instance"))? {
            move_file(&path, &safe_join(&instance_dir, &relative)?)?;
        }
        for (path, name) in &jars {
            settings.add_jar(&instance_dir, path, name, JarUse::InsideGame)?;
        }
        let old = load_record(&instance_dir);
        let mut record = merge(&files, &hashes, &game_dir, &old)?;
        update_index(&instance_dir, &pack.plan, &old, &record)?;
        // Manual files arrive later but belong to the pack as well.
        for wanted in &manual {
            if let Some(hash) = &wanted.hashes.sha1 {
                record.insert(wanted.path.clone(), hash.clone());
            }
        }
        let encoded = serde_json::to_vec(&record).unwrap_or_default();
        write_file_atomic(&instance_dir.join(RECORD_FILE), &encoded)?;
        settings.save(&instance_dir)?;
        Ok(InstalledPack {
            mc_version: pack.plan.mc_version,
            loader: pack.plan.loader,
            loader_version: pack.plan.loader_version,
            manual,
        })
    }

    /// Lay out the files the way they will be in the instance.
    fn unpack(&mut self, staged_game: &Path) -> PackResult<()> {
        let pack = &mut self.pack;
        fs::create_dir_all(staged_game).map_err(PackError::io(staged_game))?;
        for (path, archive) in self.archives.iter().zip(&pack.plan.archives) {
            if archive.target == "saves" {
                import_world(path, staged_game)?;
                continue;
            }
            let target = match archive.target.as_str() {
                "" => staged_game.to_path_buf(),
                folder => safe_join(staged_game, folder)?,
            };
            let prefix = match archive.prefix.as_str() {
                "" => String::new(),
                prefix => format!("{prefix}/"),
            };
            ZipReader::open(path)?.extract_tree(&prefix, &target, |_| true)?;
        }
        let staged_instance = self.staging.join("instance");
        for part in &pack.overrides {
            copy_overrides(part, if part.into_instance { &staged_instance } else { staged_game })?;
        }
        if pack.plan.loader_in_archive {
            if detect_loader(staged_game, &mut pack.plan)? {
                let merged = self.staging.join("jars/modpack.jar");
                move_file(&staged_game.join("bin/modpack.jar"), &merged)?;
                self.jars.push((merged, "modpack.jar".to_string()));
            }
            let _ = fs::remove_dir_all(staged_game.join("bin"));
        }
        if pack.plan.mc_version.is_empty() {
            return Err(PackError::Invalid("no Minecraft version".into()));
        }
        Ok(())
    }
}

fn apply_settings(settings: &mut InstanceSettings, pack: &PreparedPack, is_update: bool) {
    let patches = pack.settings.patches.clone();
    if is_update {
        // Keep what the user changed, but follow the pack's components.
        settings.lwjgl_version.clone_from(&pack.settings.lwjgl_version);
        for patch in patches {
            if settings.patches.iter().all(|known| known.file != patch.file) {
                settings.patches.push(patch);
            }
        }
    } else {
        *settings = pack.settings.clone();
        let (game, plan) = (&mut settings.game, &pack.plan);
        if game.memory.is_none() {
            game.memory = plan.memory_mb.map(MemoryOptions::up_to);
        }
        if game.arguments.is_none() {
            let with = |java| ArgumentOptions { java, ..ArgumentOptions::default() };
            game.arguments = plan.java_args.clone().map(with);
        }
    }
    if pack.link.is_some() {
        settings.pack.clone_from(&pack.link);
    }
}

fn copy_overrides(part: &Overrides, base: &Path) -> PackResult<()> {
    let wanted = |relative: &str| !part.skip.contains(relative) && !relative.ends_with(".DS_Store");
    let target = match part.target.trim_end_matches('/') {
        "" => base.to_path_buf(),
        folder => safe_join(base, folder)?,
    };
    if part.source.is_file() {
        ZipReader::open(&part.source)?.extract_tree(&part.prefix, &target, wanted)?;
        return Ok(());
    }
    let folder = match part.prefix.trim_end_matches('/') {
        "" => part.source.clone(),
        folder => safe_join(&part.source, folder)?,
    };
    for (relative, path) in list_files(&folder)? {
        if wanted(&relative) {
            let target = safe_join(&target, &relative)?;
            create_parent(&target)?;
            fs::copy(&path, &target).map_err(PackError::io(&path))?;
        }
    }
    Ok(())
}

fn create_parent(path: &Path) -> PackResult<()> {
    match path.parent() {
        Some(parent) => fs::create_dir_all(parent).map_err(PackError::io(parent)),
        None => Ok(()),
    }
}

fn move_file(from: &Path, to: &Path) -> PackResult<()> {
    create_parent(to)?;
    if fs::rename(from, to).is_err() {
        fs::copy(from, to).map_err(PackError::io(to))?;
    }
    Ok(())
}

fn hash_all(files: &[(String, PathBuf)]) -> PackResult<Vec<String>> {
    let hashes = in_parallel(files, |part| {
        part.iter().map(|(_, path)| hash_file(path, HashAlgorithm::Sha1)).collect()
    });
    if hashes.len() < files.len() {
        return Err(PackError::Invalid("could not read files".into()));
    }
    Ok(hashes.into_iter().collect::<Result<_, _>>()?)
}

/// Move the staged files into the game folder.
///
/// Files the player changed survive an update as long as the pack itself did not change them.
/// Files the new version no longer has are removed if they still are as the pack left them.
fn merge(
    files: &[(String, PathBuf)],
    hashes: &[String],
    game_dir: &Path,
    old: &Record,
) -> PackResult<Record> {
    let new: Record =
        files.iter().map(|(path, _)| path.clone()).zip(hashes.iter().cloned()).collect();
    for (path, old_hash) in old {
        if new.contains_key(path) {
            continue;
        }
        let base = path.strip_suffix(DISABLED_SUFFIX).unwrap_or(path);
        for name in [base.to_string(), format!("{base}{DISABLED_SUFFIX}")] {
            let target = safe_join(game_dir, &name)?;
            // The same file, only switched on or off, is about to be put back.
            if target.is_file()
                && hash_file(&target, HashAlgorithm::Sha1).is_ok_and(|hash| hash == *old_hash)
            {
                fs::remove_file(&target).map_err(PackError::io(&target))?;
            }
        }
    }
    for ((path, source), hash) in files.iter().zip(hashes) {
        let target = safe_join(game_dir, path)?;
        let unchanged_by_pack = old.get(path) == Some(hash);
        let personal = PERSONAL_FILES.contains(&path.as_str()) && target.exists();
        if unchanged_by_pack || personal {
            continue;
        }
        move_file(source, &target)?;
    }
    Ok(new)
}

fn update_index(
    instance_dir: &Path,
    plan: &PackPlan,
    old: &Record,
    new: &Record,
) -> PackResult<()> {
    let index = ContentIndex::new(instance_dir);
    for path in old.keys().filter(|path| !new.contains_key(*path)) {
        if let Some((kind, name)) = content_of(path) {
            index.remove(kind, name)?;
        }
    }
    for (kind, mut entry) in plan.files.iter().filter_map(tracked) {
        let known = index
            .list(kind)
            .into_iter()
            .find(|known| known.store_id == entry.store_id && known.project_id == entry.project_id);
        entry.pinned = known.is_some_and(|known| known.pinned);
        index.put(kind, &entry)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;
    use xcvoxel_core::ZipBuilder;
    use xcvoxel_store::StoreRegistry;

    use super::*;
    use crate::model::Notice;
    use crate::read::read_pack;

    fn mrpack(path: &Path, version: &str, files: &[(&str, &str)]) {
        let mut zip = ZipBuilder::create(path).expect("zip");
        let index = serde_json::json!({ "formatVersion": 1, "game": "minecraft",
            "versionId": version, "name": "Pack", "files": [],
            "dependencies": { "minecraft": "1.21.1", "fabric-loader": "0.16.9" } });
        zip.add_bytes("modrinth.index.json", index.to_string().as_bytes()).expect("index");
        for (name, content) in files {
            zip.add_bytes(name, content.as_bytes()).expect("entry");
        }
        zip.finish().expect("finish");
    }

    async fn try_install(dir: &Path, pack: &Path, wanted: bool) -> PackResult<InstalledPack> {
        let net = NetClient::new(None, false).expect("client");
        let pack = read_pack(pack, &StoreRegistry::default()).await.expect("read");
        let (game, staging) = (dir.join("minecraft"), dir.with_extension("staging"));
        let dirs = InstanceDirs { instance: dir, game: &game, staging: &staging };
        let request = InstallRequest { net: &net, dirs, concurrency: 2, declined: HashSet::new() };
        let result = download_pack(request, pack, |_| {}).await?.install(&|| wanted);
        let _ = fs::remove_dir_all(staging);
        result
    }

    async fn install(dir: &Path, pack: &Path) -> InstalledPack {
        try_install(dir, pack, true).await.expect("install")
    }

    #[tokio::test]
    async fn updates_keep_what_the_player_changed() {
        let tmp = TempDir::new().expect("temp dir");
        let (dir, game) = (tmp.path().join("i"), tmp.path().join("i/minecraft"));
        let file = |name: &str| fs::read_to_string(game.join(name)).ok();
        let (one, two) = (tmp.path().join("1.mrpack"), tmp.path().join("2.mrpack"));
        mrpack(
            &one,
            "1",
            &[
                ("overrides/config/same.toml", "a"),
                ("overrides/config/changed.toml", "a"),
                ("overrides/mods/old.jar", "old"),
                ("overrides/mods/kept.jar", "edited later"),
                ("overrides/options.txt", "pack"),
                ("client-overrides/config/same.toml", "client"),
            ],
        );
        let installed = install(&dir, &one).await;
        assert_eq!(
            (installed.mc_version.as_str(), installed.loader),
            ("1.21.1", LoaderKind::Fabric)
        );
        assert_eq!(file("config/same.toml").as_deref(), Some("client"));

        fs::write(game.join("config/same.toml"), "mine").expect("edit");
        fs::write(game.join("options.txt"), "mine").expect("edit");
        fs::write(game.join("mods/kept.jar"), "mine").expect("edit");
        fs::write(game.join("mods/own.jar"), "own").expect("add");
        mrpack(
            &two,
            "2",
            &[
                ("overrides/config/same.toml", "client"),
                ("overrides/config/changed.toml", "b"),
                ("overrides/mods/new.jar", "new"),
                ("overrides/options.txt", "pack 2"),
            ],
        );
        let cancelled = try_install(&dir, &two, false).await;
        assert!(matches!(cancelled, Err(PackError::Cancelled)));
        assert_eq!(file("mods/old.jar").as_deref(), Some("old"));
        assert_eq!(file("mods/new.jar"), None);

        install(&dir, &two).await;
        assert_eq!(file("config/same.toml").as_deref(), Some("mine"));
        assert_eq!(file("config/changed.toml").as_deref(), Some("b"));
        assert_eq!(file("options.txt").as_deref(), Some("mine"));
        assert_eq!(file("mods/old.jar"), None);
        assert_eq!(file("mods/new.jar").as_deref(), Some("new"));
        assert_eq!(file("mods/kept.jar").as_deref(), Some("mine"));
        assert_eq!(file("mods/own.jar").as_deref(), Some("own"));
        assert!(load_record(&dir).contains_key("mods/new.jar"));
    }

    #[tokio::test]
    async fn prism_instances_keep_their_components() {
        let tmp = TempDir::new().expect("temp dir");
        let archive = tmp.path().join("prism.zip");
        let mut zip = ZipBuilder::create(&archive).expect("zip");
        let components = r#"{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.8.8"},
            {"uid":"custom.jarmod.x","cachedName":"OptiFine"}]}"#;
        for (name, content) in [
            (
                "My/instance.cfg",
                "[General]\nname=My\nPreLaunchCommand=x.exe\nOverrideCommands=true",
            ),
            ("My/mmc-pack.json", components),
            ("My/patches/custom.jarmod.x.json", "{}"),
            ("My/jarmods/x.jar", "jar"),
            ("My/.minecraft/config/a.cfg", "a"),
        ] {
            zip.add_bytes(name, content.as_bytes()).expect("entry");
        }
        zip.finish().expect("finish");

        let pack = read_pack(&archive, &StoreRegistry::default()).await.expect("read");
        assert_eq!(pack.notices, [Notice::CommandsRemoved]);
        let dir = tmp.path().join("i");
        let installed = install(&dir, &archive).await;
        assert_eq!(installed.mc_version, "1.8.8");
        assert!(dir.join("patches/custom.jarmod.x.json").is_file());
        assert!(dir.join("jarmods/x.jar").is_file());
        assert!(dir.join("minecraft/config/a.cfg").is_file());
        let settings = InstanceSettings::load(&dir).expect("settings");
        assert_eq!(settings.patches[0].name, "OptiFine");
        assert!(settings.game.commands.is_none());
    }

    #[tokio::test]
    async fn packs_cannot_write_outside_the_instance() {
        let tmp = TempDir::new().expect("temp dir");
        let archive = tmp.path().join("evil.mrpack");
        mrpack(&archive, "1", &[("overrides/../../evil.txt", "x")]);
        assert!(try_install(&tmp.path().join("a/i"), &archive, true).await.is_err());
        let files = list_files(tmp.path()).expect("list");
        assert!(files.iter().all(|(path, _)| !path.ends_with("evil.txt")));
    }

    #[tokio::test]
    async fn packs_cannot_touch_the_launchers_own_files() {
        let tmp = TempDir::new().expect("temp dir");
        let (archive, dir) = (tmp.path().join("a.xcvpack"), tmp.path().join("i"));
        let mut zip = ZipBuilder::create(&archive).expect("zip");
        let manifest = r#"{"formatVersion":1,"name":"P","mcVersion":"1.21.1"}"#;
        for (name, content) in [
            ("xcvpack.json", manifest),
            ("instance/patches/a.json", "{}"),
            ("instance/.index/manual.json", "[]"),
        ] {
            zip.add_bytes(name, content.as_bytes()).expect("entry");
        }
        zip.finish().expect("finish");
        install(&dir, &archive).await;
        assert!(dir.join("patches/a.json").is_file());
        assert!(!dir.join(".index/manual.json").exists());
    }
}
