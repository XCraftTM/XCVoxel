//! Puts planned files into an instance and remembers where they came from.

use std::fs;
use std::path::{Path, PathBuf};

use xcvoxel_core::{CoreError, safe_join};
use xcvoxel_instance::content::DISABLED_SUFFIX;
use xcvoxel_instance::{ContentIndex, ContentKind, InstanceError, TrackedFile};
use xcvoxel_net::{DownloadProgress, DownloadRequest, NetClient};

use crate::error::{StoreError, StoreResult};
use crate::manual::ManualDownload;
use crate::model::{FileSource, Version, VersionFile};
use crate::resolve::PlannedItem;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstallReport {
    /// Files now in the instance.
    pub installed: Vec<(ContentKind, String)>,
    /// Files the user has to fetch in the browser.
    pub manual: Vec<ManualDownload>,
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
/// Nothing in the instance changes before every download has arrived and was verified.
pub async fn install_items<P>(
    net: &NetClient,
    dirs: InstanceDirs<'_>,
    items: &[PlannedItem],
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
    for item in items {
        let file = item
            .version
            .files
            .first()
            .ok_or_else(|| StoreError::NotFound(item.version.name.clone()))?;
        check_file_name(&file.file_name)?;
        let tracked = tracked_file(item, file);
        match &file.source {
            FileSource::Direct { urls, headers } => {
                let staged = dirs.staging.join(item.kind.dir_name()).join(&file.file_name);
                downloads.push(Mirrors {
                    urls: urls.clone(),
                    request: DownloadRequest::new("", &staged, &item.project.title)
                        .hash(file.hashes.best())
                        .size(file.size)
                        .headers(headers.clone()),
                });
                arrivals.push((item.kind, staged, tracked));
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
    for (kind, staged, tracked) in arrivals {
        let name = place_file(&index, dirs.game, kind, &staged, &tracked)?;
        report.installed.push((kind, name));
    }
    Ok(report)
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

    use super::*;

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
