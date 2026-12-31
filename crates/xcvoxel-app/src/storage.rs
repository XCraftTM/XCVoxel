//! Space on the disk.

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use tracing::info;
use xcvoxel_core::{InstanceRecord, unix_now};
use xcvoxel_db::HttpCache;

use crate::error::{AppResult, blocking};
use crate::launcher::Launcher;

/// Looking at every downloaded file takes a while on slow drives.
const CLEAN_EVERY: Duration = Duration::from_secs(7 * 24 * 3600);

/// Bytes that can be freed without losing anything.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Removable {
    /// Downloaded files that no instance uses any more.
    pub unused_files: u64,
    /// Answers of stores and pictures, which are fetched again when somebody looks at them.
    pub cache: u64,
}

/// Disk space used by a single instance, broken down by folder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstanceStorage {
    pub instance_id: String,
    pub name: String,
    pub mods: u64,
    pub worlds: u64,
    pub packs: u64,
    pub screenshots: u64,
    pub other: u64,
    pub total: u64,
}

fn dir_bytes(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    let mut sum = 0u64;
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            sum = sum.saturating_add(dir_bytes(&entry.path()));
        } else if kind.is_file() {
            sum = sum.saturating_add(entry.metadata().map_or(0, |m| m.len()));
        }
    }
    sum
}

fn measure_instance(inst: &InstanceRecord, instance_dir: &Path) -> InstanceStorage {
    let game_dir = instance_dir.join("minecraft");
    let total = dir_bytes(instance_dir);
    let mods = dir_bytes(&game_dir.join("mods"));
    let worlds =
        dir_bytes(&game_dir.join("saves")).saturating_add(dir_bytes(&game_dir.join("backups")));
    let packs = dir_bytes(&game_dir.join("resourcepacks"))
        .saturating_add(dir_bytes(&game_dir.join("shaderpacks")))
        .saturating_add(dir_bytes(&game_dir.join("datapacks")));
    let screenshots = dir_bytes(&game_dir.join("screenshots"));
    let known = mods.saturating_add(worlds).saturating_add(packs).saturating_add(screenshots);
    let other = total.saturating_sub(known);
    InstanceStorage {
        instance_id: inst.id.clone(),
        name: inst.name.clone(),
        mods,
        worlds,
        packs,
        screenshots,
        other,
        total,
    }
}

impl Launcher {
    pub async fn removable(&self) -> AppResult<Removable> {
        let launcher = self.clone();
        blocking(move || {
            let unused_files =
                launcher.unused_since(Duration::ZERO).iter().map(|(_, size)| size).sum();
            let pictures = fs::read_dir(launcher.web_images_dir()).into_iter().flatten().flatten();
            let pictures: u64 = pictures.filter_map(|file| Some(file.metadata().ok()?.len())).sum();
            let answers = launcher.http_cache()?.size()?;
            Ok(Removable { unused_files, cache: pictures + answers })
        })
        .await
    }

    /// Measure disk usage of one instance, broken down by content category.
    pub async fn instance_storage(&self, inst: &InstanceRecord) -> AppResult<InstanceStorage> {
        let dir = self.instance_dir(inst);
        let inst = inst.clone();
        blocking(move || Ok(measure_instance(&inst, &dir))).await
    }

    /// Measure disk usage of all instances, sorted largest first.
    pub async fn all_instances_storage(&self) -> AppResult<Vec<InstanceStorage>> {
        let launcher = self.clone();
        blocking(move || {
            let instances = launcher.instances()?;
            let mut list: Vec<InstanceStorage> = instances
                .iter()
                .map(|inst| measure_instance(inst, &launcher.instance_dir(inst)))
                .collect();
            list.sort_by(|a, b| b.total.cmp(&a.total).then_with(|| a.name.cmp(&b.name)));
            Ok(list)
        })
        .await
    }

    /// Delete what stores said, and pictures. Games still start without a connection after it.
    pub async fn clear_cache(&self) -> AppResult<()> {
        let launcher = self.clone();
        blocking(move || {
            for file in fs::read_dir(launcher.web_images_dir()).into_iter().flatten().flatten() {
                // One that is being written right now stays.
                let _ = fs::remove_file(file.path());
            }
            Ok(launcher.http_cache()?.clear()?)
        })
        .await
    }

    /// Delete unused files. Nothing should be installed at the same time.
    pub async fn delete_unused_files(&self) -> AppResult<()> {
        let launcher = self.clone();
        blocking(move || {
            launcher.delete_unused_since(Duration::ZERO);
            Ok(())
        })
        .await
    }

    /// Once a week, delete what nobody needed for a week. Call it on a worker thread.
    pub fn clean_up_downloads(&self) {
        let note = self.paths().cache_dir().join("cleaned");
        let age = fs::metadata(&note).and_then(|meta| meta.modified()).map(|at| at.elapsed());
        if age.is_ok_and(|age| age.is_ok_and(|age| age < CLEAN_EVERY))
            || fs::write(&note, []).is_err()
        {
            return;
        }
        self.delete_unused_since(CLEAN_EVERY);
        let _ = self.http_cache().map(|cache| cache.prune(unix_now()));
    }

    fn http_cache(&self) -> AppResult<HttpCache> {
        Ok(HttpCache::open(&self.paths().http_cache_file())?)
    }

    fn unused_since(&self, age: Duration) -> Vec<(std::path::PathBuf, u64)> {
        self.net().cas().map(|cas| cas.unused(SystemTime::now() - age)).unwrap_or_default()
    }

    fn delete_unused_since(&self, age: Duration) {
        let mut freed = 0;
        for (path, size) in self.unused_since(age) {
            if fs::remove_file(path).is_ok() {
                freed += size;
            }
        }
        info!(freed, "deleted downloads that nothing uses any more");
    }
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};
    use xcvoxel_net::Headers;

    use super::*;
    use crate::instances::tests::launcher;

    #[tokio::test]
    async fn unused_downloads_are_deleted_after_a_while() {
        let (_tmp, launcher) = launcher();
        let blob = launcher.paths().blobs_dir().join("sha1/aa/aa");
        fs::create_dir_all(blob.parent().expect("folder")).expect("dir");
        fs::write(&blob, "left over").expect("file");
        let old = SystemTime::now() - Duration::from_secs(8 * 24 * 3600);
        fs::File::options().write(true).open(&blob).expect("open").set_modified(old).expect("age");
        assert_eq!(launcher.removable().await.expect("size").unused_files, 9);
        launcher.clean_up_downloads();
        assert!(!blob.exists());

        // Not again so soon.
        fs::write(&blob, "left over").expect("file");
        fs::File::options().write(true).open(&blob).expect("open").set_modified(old).expect("age");
        launcher.clean_up_downloads();
        assert!(blob.exists());
        launcher.delete_unused_files().await.expect("delete");
        assert!(!blob.exists());
    }

    #[tokio::test]
    async fn the_cache_can_be_cleared() {
        let (_tmp, launcher) = launcher();
        let picture = launcher.web_images_dir().join("abc");
        fs::create_dir_all(launcher.web_images_dir()).expect("dir");
        fs::write(&picture, "picture").expect("file");
        // Answers of stores count as well, but are no change that views have to notice.
        let server = MockServer::start().await;
        let answer = ResponseTemplate::new(200).set_body_string("answer");
        Mock::given(method("GET")).respond_with(answer).mount(&server).await;
        let changes = launcher.db().changes_elsewhere().expect("changes");
        launcher
            .net()
            .get_bytes_cached_with(&server.uri(), &Headers::new(), 60)
            .await
            .expect("answer");
        assert_eq!(launcher.db().changes_elsewhere().expect("changes"), changes);
        assert_eq!(launcher.removable().await.expect("size").cache, 7 + 6);
        launcher.clear_cache().await.expect("clear");
        assert!(!picture.exists());
        assert_eq!(launcher.removable().await.expect("size").cache, 0);
    }

    #[tokio::test]
    async fn measures_instance_storage_breakdown() {
        let (_tmp, launcher) = launcher();
        let inst = launcher
            .create_instance(crate::NewInstance {
                name: "Sized".into(),
                mc_version: "1.21.1".into(),
                loader: xcvoxel_core::LoaderKind::Fabric,
                ..Default::default()
            })
            .expect("create");
        let game = launcher.game_dir(&inst);
        for (rel, len) in [
            ("mods/a.jar", 100usize),
            ("saves/w/level.dat", 250),
            ("resourcepacks/p.zip", 80),
            ("screenshots/s.png", 40),
            ("options.txt", 30),
        ] {
            let path = game.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, vec![0u8; len]).unwrap();
        }
        let usage = launcher.instance_storage(&inst).await.expect("measure");
        assert_eq!(usage.mods, 100);
        assert_eq!(usage.worlds, 250);
        assert_eq!(usage.packs, 80);
        assert_eq!(usage.screenshots, 40);
        assert_eq!(usage.other, 30);
        assert_eq!(usage.total, 500);
    }
}
