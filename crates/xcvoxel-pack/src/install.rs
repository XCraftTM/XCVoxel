//! Turns a prepared pack into files of an instance, or updates an instance to a newer pack.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use xcvoxel_core::{
    ArgumentOptions, LoaderKind, MemoryOptions, ZipReader, in_parallel, list_files, safe_join,
    write_file_atomic,
};
use xcvoxel_instance::content::DISABLED_SUFFIX;
use xcvoxel_instance::index::enabled_name;
use xcvoxel_instance::worlds::import_world;
use xcvoxel_instance::{ContentIndex, ContentKind, InstanceSettings, JarUse, TrackedFile};
use xcvoxel_net::{
    DownloadProgress, DownloadRequest, HashAlgorithm, NetClient, hash_file, verify_file,
};
use xcvoxel_store::install::{InstanceDirs, Mirrors, download_all};
use xcvoxel_store::{FileSource, ManualDownload, PackFile, VersionFile};

use crate::migrate::{is_prism_note, take_over_notes};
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
    /// The instance has an older version of the pack, whose files and settings make room.
    pub is_update: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledPack {
    pub mc_version: String,
    pub loader: LoaderKind,
    pub loader_version: Option<String>,
    /// Files the user has to fetch in the browser.
    pub manual: Vec<ManualDownload>,
}

/// SHA-1 of the files the pack brought by their paths, whether they are switched on or not.
type Record = BTreeMap<String, String>;

fn record_of(files: &[(String, PathBuf)], hashes: &[String]) -> Record {
    let paths = files.iter().map(|(path, _)| enabled_name(path).to_string());
    paths.zip(hashes.iter().cloned()).collect()
}

fn load_record(instance_dir: &Path) -> Option<Record> {
    let raw = fs::read(instance_dir.join(RECORD_FILE)).ok()?;
    let record: Record = serde_json::from_slice(&raw).ok()?;
    // Earlier versions wrote down every file of an instance that was imported from Prism.
    let is_import = |path: &String| is_prism_note(path) || path == "logs/latest.log";
    if record.keys().any(is_import) {
        return None;
    }
    let of_pack = record.into_iter().filter(|(path, _)| players_own(path).is_none());
    Some(of_pack.map(|(path, hash)| (enabled_name(&path).to_string(), hash)).collect())
}

fn save_record(instance_dir: &Path, record: &Record) -> PackResult<()> {
    let encoded = serde_json::to_vec(record).unwrap_or_default();
    Ok(write_file_atomic(&instance_dir.join(RECORD_FILE), &encoded)?)
}

/// Whether it is known which files of an instance are the pack's.
pub fn has_pack_record(instance_dir: &Path) -> bool {
    load_record(instance_dir).is_some()
}

/// Write down which files of an instance are the pack's, for instances other launchers made.
/// `pack` is the version they have. Archives of the pack are not downloaded again for this, so
/// what was in them does not count. Blocks, so call it on a worker thread.
pub fn record_installed_pack(dirs: InstanceDirs<'_>, pack: &PreparedPack) -> PackResult<()> {
    let folder = dirs.staging.join("installed");
    for part in pack.overrides.iter().filter(|part| !part.into_instance) {
        copy_overrides(part, &folder)?;
    }
    let files = list_files(&folder)?;
    let mut record = record_of(&files, &hash_all(&files)?);
    for file in &pack.plan.files {
        let found = on_disk(dirs.game, &file.path)?;
        let hash = file.file.hashes.sha1.clone().or_else(|| {
            let expected = file.file.hashes.best()?;
            let is_original = |path: &&PathBuf| verify_file(path, &expected).unwrap_or(false);
            hash_file(found.iter().find(is_original)?, HashAlgorithm::Sha1).ok()
        });
        if let Some(hash) = hash {
            let hash = hash.to_ascii_lowercase();
            record.entry(enabled_name(&file.path).to_string()).or_insert(hash);
        }
    }
    save_record(dirs.instance, &record)
}

/// What belongs to the player as soon as it is there, no matter who brought it: a whole world, or
/// a single file.
fn players_own(path: &str) -> Option<String> {
    let (folder, rest) = path.split_once('/').unwrap_or_default();
    if folder.eq_ignore_ascii_case("saves") {
        return Some(format!("{folder}/{}", rest.split('/').next().unwrap_or_default()));
    }
    let is_own = folder.eq_ignore_ascii_case("screenshots") || PERSONAL_FILES.contains(&path);
    is_own.then(|| path.to_string())
}

/// Where a file of the game folder is, switched on or off.
fn on_disk(game_dir: &Path, path: &str) -> PackResult<Vec<PathBuf>> {
    let name = enabled_name(path);
    let mut found = Vec::new();
    for name in [name.to_string(), format!("{name}{DISABLED_SUFFIX}")] {
        let file = safe_join(game_dir, &name)?;
        if file.is_file() {
            found.push(file);
        }
    }
    Ok(found)
}

fn has_sha1(path: &Path, sha1: &str) -> bool {
    hash_file(path, HashAlgorithm::Sha1).is_ok_and(|hash| hash.eq_ignore_ascii_case(sha1))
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
    is_update: bool,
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
    let switches = switches(dirs.instance, dirs.game);
    for file in &pack.plan.files {
        let path = target_path(file, &request.declined, &switches);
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
        is_update: request.is_update,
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

/// Whether the projects of an instance are switched on. An update leaves that as it is.
fn switches(instance_dir: &Path, game_dir: &Path) -> HashMap<(String, String), bool> {
    let index = ContentIndex::new(instance_dir);
    let mut found = HashMap::new();
    for kind in ContentKind::ALL {
        for file in index.list(kind) {
            let path = game_dir.join(kind.dir_name()).join(&file.file_name);
            let is_on = path.is_file();
            if is_on
                || path.with_file_name(format!("{}{DISABLED_SUFFIX}", file.file_name)).is_file()
            {
                found.insert((file.store_id, file.project_id), is_on);
            }
        }
    }
    found
}

fn target_path(
    file: &PackFile,
    declined: &HashSet<String>,
    switches: &HashMap<(String, String), bool>,
) -> String {
    let project = file.origin.as_ref().map(|(store, project, _)| (store.clone(), project.clone()));
    let is_on = match project.and_then(|project| switches.get(&project)) {
        Some(is_on) => *is_on,
        None => !(file.optional && declined.contains(&file.path)),
    };
    let suffix = if is_on || file.path.ends_with(DISABLED_SUFFIX) { "" } else { DISABLED_SUFFIX };
    format!("{}{suffix}", file.path)
}

/// Kind of a file by its folder, and its name without `.disabled`.
fn content_of(path: &str) -> Option<(ContentKind, &str)> {
    let (folder, name) = path.split_once('/')?;
    let kind = ContentKind::ALL.into_iter().find(|kind| kind.dir_name() == folder)?;
    (!name.contains('/')).then(|| (kind, enabled_name(name)))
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

        let Self { pack, instance_dir, game_dir, staging, jars, mut manual, is_update, .. } = self;
        let mut settings = InstanceSettings::load(&instance_dir)?;
        apply_settings(&mut settings, &pack, is_update);
        for (relative, path) in list_files(&staging.join("instance"))? {
            move_file(&path, &safe_join(&instance_dir, &relative)?)?;
        }
        for (path, name) in &jars {
            settings.add_jar(&instance_dir, path, name, JarUse::InsideGame)?;
        }
        let record = merge(&files, &hashes, &pack, &mut manual, &instance_dir, &game_dir)?;
        if pack.is_instance {
            take_over_notes(&game_dir, &instance_dir, &game_dir)?;
        } else {
            save_record(&instance_dir, &record)?;
        }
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
            copy_file(&path, &safe_join(&target, &relative)?)?;
        }
    }
    Ok(())
}

/// Copy a file over another one, which may be a link to a file others use as well.
fn copy_file(from: &Path, to: &Path) -> PackResult<()> {
    create_parent(to)?;
    let _ = fs::remove_file(to);
    fs::copy(from, to).map(drop).map_err(PackError::io(to))
}

fn create_parent(path: &Path) -> PackResult<()> {
    match path.parent() {
        Some(parent) => fs::create_dir_all(parent).map_err(PackError::io(parent)),
        None => Ok(()),
    }
}

fn move_file(from: &Path, to: &Path) -> PackResult<()> {
    create_parent(to)?;
    fs::rename(from, to).or_else(|_| copy_file(from, to))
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

/// Move the staged files into the game folder and update what is known about them.
///
/// Files the player changed survive an update as long as the pack itself did not change them.
/// Files the new version no longer has are removed if they still are as the pack left them.
/// `manual` only keeps what the user still has to fetch.
fn merge(
    files: &[(String, PathBuf)],
    hashes: &[String],
    pack: &PreparedPack,
    manual: &mut Vec<ManualDownload>,
    instance_dir: &Path,
    game_dir: &Path,
) -> PackResult<Record> {
    let index = ContentIndex::new(instance_dir);
    let path_of = |kind: ContentKind, file: &TrackedFile| {
        format!("{}/{}", kind.dir_name(), enabled_name(&file.file_name))
    };
    let known: Vec<(ContentKind, TrackedFile)> = ContentKind::ALL
        .into_iter()
        .flat_map(|kind| index.list(kind).into_iter().map(move |file| (kind, file)))
        .collect();
    let old = load_record(instance_dir).unwrap_or_default();
    let mut new = record_of(files, hashes);
    // Files from the browser arrive later but belong to the pack as well.
    for file in manual.iter() {
        let version = file.tracked.as_ref().map(|(_, tracked)| tracked.version_id.clone());
        let hash = file.hashes.sha1.clone().or(version).unwrap_or_default();
        new.entry(enabled_name(&file.path).to_string()).or_insert(hash);
    }

    // Look at everything before the first file changes.
    let mut arrivals: Vec<(&Path, PathBuf)> = Vec::new();
    let mut arriving: HashSet<&str> = HashSet::new();
    for ((path, source), hash) in files.iter().zip(hashes) {
        let is_kept = match players_own(path) {
            Some(own) => safe_join(game_dir, &own)?.exists(),
            None => old.get(enabled_name(path)) == Some(hash),
        };
        if !is_kept {
            // What is switched on or off stays that way.
            let target = match &on_disk(game_dir, path)?[..] {
                [only] => only.clone(),
                _ => safe_join(game_dir, path)?,
            };
            arrivals.push((source, target));
            arriving.insert(enabled_name(path));
        }
    }

    // Other versions of the same projects, which the user may have installed, make room.
    let mut entries = Vec::new();
    for (kind, mut entry) in pack.plan.files.iter().filter_map(tracked) {
        let path = path_of(kind, &entry);
        if !arriving.contains(path.as_str()) {
            // Nobody noted where the files of an instance from elsewhere come from.
            let there = on_disk(game_dir, &path)?;
            let is_same = |hash: &String| there.iter().any(|file| has_sha1(file, hash));
            if index.get(kind, &entry.file_name).is_none() && new.get(&path).is_some_and(is_same) {
                entries.push((kind, entry));
            }
            continue;
        }
        let is_other =
            |(k, other): &&(ContentKind, TrackedFile)| *k == kind && other.is_same_project(&entry);
        let others: Vec<&TrackedFile> =
            known.iter().filter(is_other).map(|(_, other)| other).collect();
        entry.pinned = others.iter().any(|other| other.pinned);
        for other in others {
            let place = path_of(kind, other);
            if place != path && new.contains_key(&place) {
                continue;
            }
            for file in on_disk(game_dir, &place)? {
                let is_packs = old.get(&place).is_some_and(|hash| has_sha1(&file, hash));
                if is_packs || other.version_id == entry.version_id {
                    fs::remove_file(&file).map_err(PackError::io(&file))?;
                } else {
                    index.keep_previous(kind, &file, other)?;
                }
            }
            index.remove(kind, &other.file_name)?;
        }
        entries.push((kind, entry));
    }

    // What is fetched in the browser takes the place of its old version once it arrives.
    let is_awaited = |(kind, file): &&(ContentKind, TrackedFile)| {
        let mut wanted = manual.iter().filter_map(|file| file.tracked.as_ref());
        wanted.any(|(k, wanted)| k == kind && wanted.is_same_project(file))
    };
    let awaited: HashSet<String> =
        known.iter().filter(is_awaited).map(|(kind, file)| path_of(*kind, file)).collect();
    for (path, hash) in &old {
        if new.contains_key(path) || awaited.contains(path) {
            continue;
        }
        for file in on_disk(game_dir, path)? {
            if has_sha1(&file, hash) {
                fs::remove_file(&file).map_err(PackError::io(&file))?;
            }
        }
        if let Some((kind, name)) = content_of(path)
            && on_disk(game_dir, path)?.is_empty()
        {
            index.remove(kind, name)?;
        }
    }

    for (source, target) in arrivals {
        move_file(source, &target)?;
    }
    for (kind, entry) in entries {
        index.put(kind, &entry)?;
    }

    manual.retain(|file| {
        let path = enabled_name(&file.path);
        let mut places = vec![path.to_string()];
        if let Some((kind, wanted)) = &file.tracked {
            let others =
                known.iter().filter(|(k, other)| k == kind && other.is_same_project(wanted));
            places.extend(others.map(|(kind, other)| path_of(*kind, other)));
        }
        let expected = file.hashes.best();
        // As long as the pack does not change its version, the user may have any other.
        let is_enough = |found: PathBuf| {
            old.get(path) == new.get(path)
                || expected.as_ref().is_some_and(|hash| verify_file(&found, hash).unwrap_or(false))
        };
        !places.iter().flat_map(|place| on_disk(game_dir, place).unwrap_or_default()).any(is_enough)
    });
    Ok(new)
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;
    use xcvoxel_core::ZipBuilder;
    use xcvoxel_net::{FileHashes, hash_bytes};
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
        let request = InstallRequest {
            net: &net,
            dirs,
            concurrency: 2,
            declined: pack.declined_by_default(),
            is_update: dir.join("instance.toml").is_file(),
        };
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
        assert!(load_record(&dir).expect("record").contains_key("mods/new.jar"));
    }

    #[tokio::test]
    async fn updates_never_touch_worlds_that_are_there() {
        let tmp = TempDir::new().expect("temp dir");
        let (dir, game) = (tmp.path().join("i"), tmp.path().join("i/minecraft"));
        let file = |name: &str| fs::read_to_string(game.join(name)).ok();
        let (one, two) = (tmp.path().join("1.mrpack"), tmp.path().join("2.mrpack"));
        mrpack(
            &one,
            "1",
            &[
                ("overrides/saves/Sky/level.dat", "1"),
                ("overrides/saves/Sky/region/r.0.0.mca", "1"),
                ("overrides/saves/Gone/level.dat", "same"),
                ("overrides/screenshots/a.png", "1"),
                ("overrides/servers.dat", "1"),
            ],
        );
        install(&dir, &one).await;
        fs::write(game.join("saves/Sky/level.dat"), "played").expect("play");
        fs::remove_dir_all(game.join("saves/Gone")).expect("delete");
        mrpack(
            &two,
            "2",
            &[
                ("overrides/saves/Sky/level.dat", "2"),
                ("overrides/saves/Sky/region/r.1.0.mca", "2"),
                ("overrides/saves/Gone/level.dat", "same"),
                ("overrides/saves/Gone/icon.png", "2"),
                ("overrides/saves/New/level.dat", "2"),
            ],
        );
        install(&dir, &two).await;
        assert_eq!(file("saves/Sky/level.dat").as_deref(), Some("played"));
        assert_eq!(file("saves/Sky/region/r.0.0.mca").as_deref(), Some("1"));
        assert_eq!(file("saves/Sky/region/r.1.0.mca"), None, "no parts of another world");
        assert_eq!(file("saves/New/level.dat").as_deref(), Some("2"));
        // A world comes back as a whole or not at all.
        assert_eq!(file("saves/Gone/level.dat").as_deref(), Some("same"));
        assert_eq!(file("saves/Gone/icon.png").as_deref(), Some("2"));
        assert_eq!(file("screenshots/a.png").as_deref(), Some("1"));
        assert_eq!(file("servers.dat").as_deref(), Some("1"));
    }

    #[tokio::test]
    async fn instances_from_elsewhere_keep_their_own_files_and_settings() {
        let tmp = TempDir::new().expect("temp dir");
        let (dir, game) = (tmp.path().join("i"), tmp.path().join("i/minecraft"));
        let exists = |name: &str| game.join(name).is_file();
        let archive = tmp.path().join("prism.zip");
        let mut zip = ZipBuilder::create(&archive).expect("zip");
        for (name, content) in [
            (
                "My/instance.cfg",
                "[General]\nname=My\nManagedPack=true\nManagedPackType=modrinth\n\
                 ManagedPackID=P\nManagedPackVersionID=1\nOverrideMemory=true\nMaxMemAlloc=3000",
            ),
            (
                "My/mmc-pack.json",
                r#"{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.21.1"}]}"#,
            ),
            ("My/minecraft/mods/pack.jar", "pack"),
            ("My/minecraft/mods/own.jar", "own"),
            ("My/minecraft/saves/World/region/r.0.0.mca", "chunks"),
            ("My/minecraft/servers.dat", "servers"),
        ] {
            zip.add_bytes(name, content.as_bytes()).expect("entry");
        }
        zip.finish().expect("finish");
        install(&dir, &archive).await;
        assert!(!has_pack_record(&dir));

        // This is what versions before 0.1.2 wrote down for such an instance.
        let all = list_files(&game).expect("files");
        let mut record = record_of(&all, &hash_all(&all).expect("hashes"));
        record.insert("mods/.index/own.pw.toml".into(), String::new());
        save_record(&dir, &record).expect("record");
        assert!(!has_pack_record(&dir));

        let (one, two) = (tmp.path().join("1.mrpack"), tmp.path().join("2.mrpack"));
        mrpack(&one, "1", &[("overrides/mods/pack.jar", "pack")]);
        mrpack(&two, "2", &[("overrides/mods/new.jar", "new")]);
        let installed = read_pack(&one, &StoreRegistry::default()).await.expect("read");
        let staging = tmp.path().join("staging");
        let dirs = InstanceDirs { instance: &dir, game: &game, staging: &staging };
        record_installed_pack(dirs, &installed).expect("record");
        install(&dir, &two).await;
        assert!(exists("mods/new.jar") && !exists("mods/pack.jar"));
        assert!(exists("mods/own.jar") && exists("servers.dat"));
        assert!(exists("saves/World/region/r.0.0.mca"));
        let settings = InstanceSettings::load(&dir).expect("settings");
        assert_eq!(settings.game.memory.expect("memory").max_mb, 3000);
    }

    /// A mod of a store project.
    fn pack_mod(project: &str, version: &str, content: &str) -> PackFile {
        let name = format!("{project}-{version}.jar");
        PackFile {
            path: format!("mods/{name}"),
            file: VersionFile {
                file_name: name,
                source: FileSource::url("https://example.org/a.jar"),
                size: None,
                hashes: FileHashes {
                    sha1: Some(hash_bytes(content.as_bytes(), HashAlgorithm::Sha1)),
                    ..FileHashes::default()
                },
                fingerprint: None,
            },
            optional: false,
            enabled: true,
            title: None,
            origin: Some(("s".into(), project.into(), version.into())),
        }
    }

    /// Update to a pack with `arrived` files and others that have to be fetched in the browser.
    fn update(tmp: &TempDir, arrived: &[(PackFile, &str)], by_hand: &[PackFile]) -> Vec<String> {
        let (dir, game) = (tmp.path().join("i"), tmp.path().join("i/minecraft"));
        let staged = tempfile::tempdir_in(tmp.path()).expect("staging");
        let mut pack = PreparedPack::default();
        for (file, content) in arrived {
            let path = staged.path().join(&file.path);
            fs::create_dir_all(path.parent().expect("parent")).expect("dir");
            fs::write(path, content).expect("file");
            pack.plan.files.push(file.clone());
        }
        pack.plan.files.extend_from_slice(by_hand);
        let mut manual: Vec<ManualDownload> =
            by_hand.iter().map(|file| manual_download(file, file.path.clone())).collect();
        let files = list_files(staged.path()).expect("files");
        let hashes = hash_all(&files).expect("hashes");
        let record = merge(&files, &hashes, &pack, &mut manual, &dir, &game).expect("merge");
        save_record(&dir, &record).expect("record");
        manual.into_iter().map(|file| file.path).collect()
    }

    fn mods(tmp: &TempDir) -> Vec<String> {
        let files = list_files(&tmp.path().join("i/minecraft/mods")).expect("mods");
        files.into_iter().map(|(name, _)| name).collect()
    }

    #[test]
    fn mods_the_user_updated_make_room_for_new_versions_of_the_pack() {
        let tmp = TempDir::new().expect("temp dir");
        let index = ContentIndex::new(&tmp.path().join("i"));
        let folder = tmp.path().join("i/minecraft/mods");
        let version = |project: &str, version: &str| (pack_mod(project, version, version), "x");
        update(&tmp, &[version("a", "1"), version("b", "1"), version("c", "1")], &[]);
        assert_eq!(mods(&tmp), ["a-1.jar", "b-1.jar", "c-1.jar"]);

        // The user updates two of them, and switches the third one off.
        for project in ["a", "b"] {
            let (kind, mut own) = tracked(&pack_mod(project, "3", "")).expect("tracked");
            own.pinned = true;
            fs::remove_file(folder.join(format!("{project}-1.jar"))).expect("remove");
            index.remove(kind, &format!("{project}-1.jar")).expect("remove");
            fs::write(folder.join(&own.file_name), "own").expect("write");
            index.put(kind, &own).expect("put");
        }
        fs::rename(folder.join("c-1.jar"), folder.join("c-1.jar.disabled")).expect("switch off");

        update(&tmp, &[version("a", "2"), version("b", "1"), version("c", "1")], &[]);
        assert_eq!(mods(&tmp), ["a-2.jar", "b-3.jar", "c-1.jar.disabled"]);
        let known: Vec<_> = index.list(ContentKind::Mod);
        let versions: Vec<_> = known.iter().map(|file| (&*file.version_id, file.pinned)).collect();
        assert_eq!(versions, [("2", true), ("3", true), ("1", false)]);
        // The user's own version can be put back.
        let previous = index.previous_versions(ContentKind::Mod);
        assert_eq!(previous.len(), 1);
        assert_eq!(fs::read_to_string(&previous[0].1).expect("previous"), "own");
    }

    #[test]
    fn files_from_the_browser_stay_until_the_pack_has_another_version() {
        let tmp = TempDir::new().expect("temp dir");
        let folder = tmp.path().join("i/minecraft/mods");
        let index = ContentIndex::new(&tmp.path().join("i"));
        assert_eq!(update(&tmp, &[], &[pack_mod("m", "1", "one")]), ["mods/m-1.jar"]);
        // Not fetched yet, so the next version still asks for it.
        assert_eq!(update(&tmp, &[], &[pack_mod("m", "1", "one")]), ["mods/m-1.jar"]);
        fs::create_dir_all(&folder).expect("dir");
        fs::write(folder.join("m-1.jar"), "one").expect("fetch");
        let (kind, entry) = tracked(&pack_mod("m", "1", "one")).expect("tracked");
        index.put(kind, &entry).expect("put");

        assert!(update(&tmp, &[], &[pack_mod("m", "1", "one")]).is_empty());
        assert_eq!(mods(&tmp), ["m-1.jar"]);
        // The old version is there until the new one was fetched.
        assert_eq!(update(&tmp, &[], &[pack_mod("m", "2", "two")]), ["mods/m-2.jar"]);
        assert_eq!(mods(&tmp), ["m-1.jar"]);
        assert_eq!(index.list(ContentKind::Mod).len(), 1);
    }

    #[test]
    fn only_the_user_decides_about_optional_files() {
        let mut pack = PreparedPack::default();
        for (project, enabled) in [("on", true), ("off", false)] {
            let file = pack_mod(project, "1", "");
            pack.plan.files.push(PackFile { optional: true, enabled, ..file });
        }
        let paths = |declined: &HashSet<String>, switches: &[(&str, bool)]| -> Vec<String> {
            let switches = switches.iter().map(|(p, on)| (("s".into(), (*p).into()), *on));
            let switches: HashMap<_, _> = switches.collect();
            pack.plan.files.iter().map(|file| target_path(file, declined, &switches)).collect()
        };
        let suggested = pack.declined_by_default();
        assert_eq!(paths(&suggested, &[]), ["mods/on-1.jar", "mods/off-1.jar.disabled"]);
        assert_eq!(paths(&HashSet::new(), &[]), ["mods/on-1.jar", "mods/off-1.jar"]);
        let changed = paths(&suggested, &[("on", false), ("off", true)]);
        assert_eq!(changed, ["mods/on-1.jar.disabled", "mods/off-1.jar"]);
    }

    #[test]
    fn copies_never_write_into_files_others_use() {
        let tmp = TempDir::new().expect("temp dir");
        let [new, shared, linked] = ["new", "shared", "i/linked"].map(|name| tmp.path().join(name));
        fs::write(&new, "new").expect("write");
        fs::write(&shared, "old").expect("write");
        fs::create_dir_all(tmp.path().join("i")).expect("dir");
        fs::hard_link(&shared, &linked).expect("link");
        copy_file(&new, &linked).expect("copy");
        assert_eq!(fs::read_to_string(&linked).expect("read"), "new");
        assert_eq!(fs::read_to_string(&shared).expect("read"), "old");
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
