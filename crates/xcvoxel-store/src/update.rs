//! Finds out where files come from and looks for newer versions.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use futures_util::future::join_all;
use futures_util::{StreamExt as _, stream};
use tracing::warn;
use xcvoxel_core::{ContentType, in_parallel};
use xcvoxel_instance::index::enabled_name;
use xcvoxel_instance::{ContentItem, TrackedFile, broken_by_update, version_from_name};
use xcvoxel_net::FileHashes;

use crate::error::{StoreError, StoreResult};
use crate::model::{LocalFile, ReleaseChannel, Target, Version};
use crate::registry::StoreRegistry;
use crate::resolve::pick_with_channel;

/// Projects that are looked up at the same time. More would keep the user's own searches waiting
/// behind them.
const LOOKUPS: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateCandidate {
    /// Name on disk of the file that would be replaced.
    pub file_name: String,
    pub tracked: TrackedFile,
    pub version: Version,
}

/// What a look for newer versions brought up.
#[derive(Debug, Clone, Default)]
pub struct ContentUpdates {
    /// Whether more is known now about where files come from.
    pub recognized: bool,
    pub updates: Vec<UpdateCandidate>,
    /// Names on disk of files that stay as they are, because the mod with the given name does
    /// not work with any newer version.
    pub held_back: BTreeMap<String, String>,
    /// Stores that could not be asked about everything.
    pub errors: Vec<String>,
}

/// Hash files on worker threads. Unreadable ones are left out.
async fn read_files(paths: Vec<PathBuf>) -> Vec<LocalFile> {
    let work = move || {
        in_parallel(&paths, |part| {
            part.iter().filter_map(|path| LocalFile::read(path).ok()).collect()
        })
    };
    tokio::task::spawn_blocking(work).await.unwrap_or_default()
}

/// Find out which store projects local files belong to. The first store that knows a file wins.
pub async fn identify_files(
    registry: &StoreRegistry,
    paths: Vec<PathBuf>,
) -> Vec<(LocalFile, Version)> {
    let mut unknown = read_files(paths).await;
    let mut found = Vec::new();
    for store in registry.all().iter().filter(|store| store.info().capabilities.identify) {
        if unknown.is_empty() {
            break;
        }
        let mut known = match store.identify(&unknown).await {
            Ok(known) => known,
            Err(err) => {
                warn!(store = store.info().id, error = %err, "could not identify files");
                continue;
            }
        };
        let files = std::mem::take(&mut unknown);
        for (index, file) in files.into_iter().enumerate() {
            match known.remove(&index) {
                Some(version) => found.push((file, version)),
                None => unknown.push(file),
            }
        }
    }
    found
}

/// Complete what is known about where files come from: the user may have added some by hand, and
/// other launchers do not save the names of versions. Returns the places of items that changed.
pub async fn complete_origins(registry: &StoreRegistry, items: &mut [ContentItem]) -> Vec<usize> {
    let before: Vec<_> = items.iter().map(|item| item.tracked.clone()).collect();
    // Another store may know files from one that is switched off.
    let is_lost = |item: &&ContentItem| {
        let store = item.tracked.as_ref().map(|file| file.store_id.as_str());
        store.is_none_or(|id| registry.get(id).is_err()) && item.path.is_file()
    };
    let lost = items.iter().filter(is_lost).map(|item| item.path.clone()).collect();
    for (file, version) in identify_files(registry, lost).await {
        let Some(item) = items.iter_mut().find(|item| item.path == file.path) else {
            continue;
        };
        item.tracked = Some(TrackedFile {
            name: item.title().to_string(),
            file_name: enabled_name(&item.file_name).to_string(),
            store_id: version.store_id,
            project_id: version.project_id,
            version_id: version.id,
            version_name: version.name,
            hashes: FileHashes {
                sha512: Some(file.sha512),
                sha256: Some(file.sha256),
                sha1: Some(file.sha1),
                md5: None,
            },
            ..item.tracked.take().unwrap_or_default()
        });
    }

    let mut nameless: HashMap<String, Vec<&mut TrackedFile>> = HashMap::new();
    for item in items.iter_mut() {
        // Most mods say themselves what they are called, packs do not.
        let is_file_name = item.meta.is_none() && item.title() == item.stem();
        let needs_names = |file: &&mut TrackedFile| is_file_name || file.version_name.is_empty();
        if let Some(file) = item.tracked.as_mut().filter(needs_names) {
            nameless.entry(file.store_id.clone()).or_default().push(file);
        }
    }
    let lookups = nameless.into_iter().map(|(store_id, mut files)| async move {
        let Ok(store) = registry.get(&store_id) else { return Ok(()) };
        let ids = files.iter().map(|file| (file.project_id.clone(), file.version_id.clone()));
        for (project, version) in store.versions_by_id(&ids.collect::<Vec<_>>()).await? {
            for file in files.iter_mut().filter(|file| file.version_id == version.id) {
                file.name.clone_from(&project.title);
                file.version_name.clone_from(&version.name);
            }
        }
        StoreResult::Ok(())
    });
    for error in join_all(lookups).await.into_iter().filter_map(Result::err) {
        warn!(%error, "could not look up the names of versions");
    }
    (0..items.len()).filter(|ix| items[*ix].tracked != before[*ix]).collect()
}

/// Newer versions for tracked, unpinned files. Stores that fail are skipped; their errors are
/// returned next to the updates.
///
/// Stores do not know which versions of a mod others accept. That is only written in the files, so
/// an update another installed mod rules out is replaced by an older one or held back.
pub async fn find_updates(
    registry: &StoreRegistry,
    items: &[ContentItem],
    content_type: ContentType,
    target: &Target,
) -> ContentUpdates {
    find_updates_with_channel(registry, items, content_type, target, ReleaseChannel::Release).await
}

/// Like [`find_updates`], accepting updates down to `min_channel` (`Release`, `Beta`, or `Alpha`).
pub async fn find_updates_with_channel(
    registry: &StoreRegistry,
    items: &[ContentItem],
    content_type: ContentType,
    target: &Target,
    min_channel: ReleaseChannel,
) -> ContentUpdates {
    let mut by_store: HashMap<&str, Vec<(&ContentItem, &TrackedFile)>> = HashMap::new();
    for item in items {
        if let Some(tracked) = item.tracked.as_ref().filter(|tracked| !tracked.pinned) {
            by_store.entry(&tracked.store_id).or_default().push((item, tracked));
        }
    }
    let checks = by_store.into_iter().map(|(store_id, files)| async move {
        let mut failed = Vec::new();
        let args = (content_type, target, min_channel);
        let result = check_store(registry, store_id, &files, args, &mut failed).await;
        (store_id, result, failed)
    });
    let (mut updates, mut errors) = (Vec::new(), Vec::new());
    for (store_id, result, failed) in join_all(checks).await {
        match result {
            Ok(found) => updates.extend(found),
            Err(err) => errors.push(format!("{store_id}: {err}")),
        }
        if let Some((_, err)) = failed.first() {
            let names: Vec<&str> = failed.iter().map(|(name, _)| name.as_str()).collect();
            errors.push(format!("{store_id} ({}): {err}", names.join(", ")));
        }
    }
    updates.retain(|update| !is_rejected(update));
    updates.sort_by_key(|update| update.tracked.name.to_lowercase());

    // An enabled mod that does not even fit the target Minecraft version or loader (for example
    // right after changing an instance's MC version) must not hold back updates for other mods.
    let accepted_mc: Vec<String> =
        target.all_mc_versions().into_iter().map(str::to_string).collect();
    let compatible_for_target = |other: &&ContentItem| {
        let mc_ok = accepted_mc.is_empty() || other.fits_any(&accepted_mc) != Some(false);
        let loader_ok = target.loaders.is_empty()
            || other.meta.as_ref().is_none_or(|meta| {
                meta.loaders.is_empty() || meta.loaders.iter().any(|l| target.loaders.contains(l))
            });
        mc_ok && loader_ok
    };
    let compatible_items: Vec<ContentItem> =
        items.iter().filter(compatible_for_target).cloned().collect();
    let mut found = ContentUpdates { errors, ..ContentUpdates::default() };
    loop {
        // Mods that get an update themselves are expected to follow. Once one of them is held
        // back, the others have to work with the version that stays.
        let updated: HashSet<&str> = updates.iter().map(|update| &*update.file_name).collect();
        let stays = |item: &&ContentItem| !updated.contains(&*item.file_name);
        let others: Vec<ContentItem> = compatible_items.iter().filter(stays).cloned().collect();
        let before = updates.len();
        let mut left = Vec::with_capacity(before);
        for mut update in updates {
            let Some(item) = items.iter().find(|item| item.file_name == update.file_name) else {
                continue;
            };
            let version = new_version(item, &update.version);
            let blocked_by = version.and_then(|v| broken_by_update(&others, item, &v));
            if let Some(other) = blocked_by {
                let older = older_update(registry, &others, item, &update, content_type, target);
                let Some(version) = older.await else {
                    found.held_back.insert(update.file_name, other.title().to_string());
                    continue;
                };
                update.version = version;
            }
            if !is_rejected(&update) {
                left.push(update);
            }
        }
        updates = left;
        if updates.len() == before {
            break;
        }
    }
    found.updates = updates;
    found
}

/// Whether the user went back from this version, or it turned out not to fit.
fn is_rejected(update: &UpdateCandidate) -> bool {
    update.tracked.rejected.as_ref() == Some(&update.version.id)
}

/// Version the mod file of `version` declares, as far as its name tells.
fn new_version(item: &ContentItem, version: &Version) -> Option<String> {
    version_from_name(item, &version.files.first()?.file_name)
}

/// The newest version between the installed one and `update` that all other mods accept.
async fn older_update(
    registry: &StoreRegistry,
    items: &[ContentItem],
    item: &ContentItem,
    update: &UpdateCandidate,
    content_type: ContentType,
    target: &Target,
) -> Option<Version> {
    let store = registry.get(&update.tracked.store_id).ok()?;
    let versions = store.versions(&update.tracked.project_id, content_type, target).await.ok()?;
    let newer = versions.into_iter().take_while(|version| version.id != update.tracked.version_id);
    newer.filter(|version| version.channel >= update.version.channel).find(|version| {
        new_version(item, version)
            .is_some_and(|version| broken_by_update(items, item, &version).is_none())
    })
}

/// Look for updates in one store. Projects it could not be asked about go into `failed`, with
/// their names.
async fn check_store(
    registry: &StoreRegistry,
    store_id: &str,
    files: &[(&ContentItem, &TrackedFile)],
    (content_type, target, min_channel): (ContentType, &Target, ReleaseChannel),
    failed: &mut Vec<(String, StoreError)>,
) -> StoreResult<Vec<UpdateCandidate>> {
    let store = registry.get(store_id)?;
    let mut updates = Vec::new();
    let mut remaining: Vec<(&ContentItem, &TrackedFile)> = files.to_vec();
    if store.info().capabilities.batch_updates {
        let locals = read_files(files.iter().map(|(item, _)| item.path.clone()).collect()).await;
        let latest = store.latest_for(&locals, content_type, target).await?;
        for (index, version) in latest {
            let path = &locals[index].path;
            remaining.retain(|(item, tracked)| {
                if item.path != *path {
                    return true;
                }
                // A less-stable build must not silently replace a release unless allowed by `min_channel`.
                if version.channel < min_channel && version.id != tracked.version_id {
                    return true;
                }
                updates.extend(candidate(item, tracked, version.clone()));
                false
            });
        }
    }
    let lookups = remaining.into_iter().map(|(item, tracked)| async move {
        let versions = store.versions(&tracked.project_id, content_type, target).await;
        let mut versions = versions.map_err(|err| (tracked.name.clone(), err))?;
        // Files already on a pre-release may move on to newer pre-releases; otherwise follow `min_channel`.
        let current = versions.iter().position(|version| version.id == tracked.version_id);
        let on_pre_release = current.is_some_and(|i| versions[i].channel < min_channel);
        if let Some(current) = current {
            versions.truncate(current + 1);
        }
        let newest = if on_pre_release {
            let primary = target.mc_version.as_deref();
            let is_primary = |v: &Version| {
                primary.is_none_or(|mc| {
                    v.mc_versions.is_empty() || v.mc_versions.iter().any(|m| m == mc)
                })
            };
            let pos = versions.iter().position(is_primary).unwrap_or(0);
            versions.into_iter().nth(pos)
        } else {
            pick_with_channel(versions, target, min_channel)
        };
        Ok(newest.and_then(|version| candidate(item, tracked, version)))
    });
    let lookups: Vec<_> = lookups.collect();
    let mut results = stream::iter(lookups).buffer_unordered(LOOKUPS);
    while let Some(result) = results.next().await {
        match result {
            Ok(found) => updates.extend(found),
            Err((_, StoreError::NotFound(_))) => {}
            Err(error) => failed.push(error),
        }
    }
    Ok(updates)
}

fn candidate(
    item: &ContentItem,
    tracked: &TrackedFile,
    version: Version,
) -> Option<UpdateCandidate> {
    (version.id != tracked.version_id).then(|| UpdateCandidate {
        file_name: item.file_name.clone(),
        tracked: tracked.clone(),
        version,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use tempfile::TempDir;
    use xcvoxel_core::LoaderKind;
    use xcvoxel_instance::{ContentKind, ModDependency, ModMetadata};

    use super::*;
    use crate::model::{FileSource, VersionFile};
    use crate::registry::tests::FakeStore;
    use crate::resolve::tests::version;

    fn item(tmp: &TempDir, slug: &str, version: &str, pinned: bool) -> ContentItem {
        let path = tmp.path().join(format!("{slug}.jar"));
        std::fs::write(&path, slug).expect("write");
        ContentItem {
            kind: ContentKind::Mod,
            file_name: format!("{slug}.jar"),
            path,
            enabled: true,
            size: 1,
            modified: 0,
            meta: None,
            pack: None,
            icon: None,
            tracked: Some(TrackedFile {
                name: slug.into(),
                store_id: "one".into(),
                project_id: format!("one-{slug}"),
                version_id: version.into(),
                pinned,
                ..TrackedFile::default()
            }),
        }
    }

    #[tokio::test]
    async fn finds_updates_but_respects_pins_and_channels() {
        let tmp = TempDir::new().expect("temp dir");
        let mut store = FakeStore::new("one");
        let beta = Version {
            channel: ReleaseChannel::Beta,
            ..version("one", "a", "a3-beta", "1.21", &[])
        };
        store.versions = vec![
            beta,
            version("one", "a", "a2", "1.21", &[]),
            version("one", "a", "a1", "1.21", &[]),
            version("one", "b", "b2", "1.21", &[]),
            version("one", "b", "b1", "1.21", &[]),
            version("one", "c", "c2", "1.21", &[]),
            version("one", "c", "c1", "1.21", &[]),
            version("one", "d", "d1", "1.21", &[]),
        ];
        // The batch lookup knows `c` and would offer the beta for `a`.
        for (slug, id) in [("a", "a1"), ("c", "c1")] {
            let sha1 = xcvoxel_net::hash_bytes(slug.as_bytes(), xcvoxel_net::HashAlgorithm::Sha1);
            store.known_files.insert(sha1, id.into());
        }
        let registry = StoreRegistry::new(vec![Arc::new(store)]);
        let items = [
            item(&tmp, "a", "a1", false),
            item(&tmp, "b", "b1", true),
            item(&tmp, "c", "c1", false),
            item(&tmp, "d", "d1", false),
        ];
        let target = Target::new("1.21", LoaderKind::Fabric);
        let look = async |items: &[ContentItem]| {
            let found = find_updates(&registry, items, ContentType::Mod, &target).await;
            assert!(found.errors.is_empty() && found.held_back.is_empty());
            found.updates.into_iter().map(|update| update.version.id).collect::<Vec<_>>()
        };
        assert_eq!(look(&items).await, ["a2", "c2"]);

        // The user went back from one of them.
        let mut items = items;
        items[0].tracked.as_mut().expect("tracked").rejected = Some("a2".into());
        assert_eq!(look(&items).await, ["c2"]);
    }

    #[tokio::test]
    async fn one_failed_lookup_leaves_the_other_updates() {
        let tmp = TempDir::new().expect("temp dir");
        let mut store = FakeStore::new("one");
        store.versions =
            vec![version("one", "a", "a2", "1.21", &[]), version("one", "a", "a1", "1.21", &[])];
        store.broken_project = "one-b";
        let registry = StoreRegistry::new(vec![Arc::new(store)]);
        let items = [item(&tmp, "a", "a1", false), item(&tmp, "b", "b1", false)];
        let target = Target::new("1.21", LoaderKind::Fabric);
        let found = find_updates(&registry, &items, ContentType::Mod, &target).await;
        assert_eq!(found.updates[0].version.id, "a2");
        assert_eq!(found.errors, ["one (b): the store took too long to answer"]);
    }

    #[tokio::test]
    async fn unknown_files_and_versions_without_a_name_are_looked_up() {
        let tmp = TempDir::new().expect("temp dir");
        let mut store = FakeStore::new("one").with_project("a", "Mod A").with_project("p", "Pack");
        store.versions = vec![
            version("one", "a", "a1", "1.21", &[]),
            version("one", "p", "p1", "1.21", &[]),
            version("one", "gone", "g1", "1.21", &[]),
        ];
        for file in [b"p", b"q"] {
            let sha1 = xcvoxel_net::hash_bytes(file, xcvoxel_net::HashAlgorithm::Sha1);
            store.known_files.insert(sha1, "p1".into());
        }
        let registry = StoreRegistry::new(vec![Arc::new(store)]);
        let by_hand = |slug: &str| ContentItem {
            kind: ContentKind::ResourcePack,
            tracked: None,
            ..item(&tmp, slug, "", false)
        };
        let mut items = [
            item(&tmp, "a", "a1", true),
            by_hand("p"),
            by_hand("x"),
            item(&tmp, "gone", "g1", false),
            item(&tmp, "q", "other", true),
        ];
        items[4].tracked.as_mut().expect("tracked").store_id = "off".into();

        assert_eq!(complete_origins(&registry, &mut items).await, [0, 1, 4]);
        let names = |ix: usize| {
            let file: &TrackedFile = items[ix].tracked.as_ref()?;
            Some((file.name.as_str(), file.version_name.as_str(), file.pinned))
        };
        assert_eq!(names(0), Some(("Mod A", "a1", true)));
        assert_eq!(names(1), Some(("Pack", "p1", false)));
        assert_eq!(names(2), None);
        // The store it came from is switched off, but this one knows it as well.
        assert_eq!(names(4), Some(("Pack", "p1", true)));
        assert!(complete_origins(&registry, &mut items).await.is_empty());
    }

    #[tokio::test]
    async fn updates_another_mod_rules_out_are_held_back() {
        let tmp = TempDir::new().expect("temp dir");
        let named = |id: &str| {
            let file_name = format!("lib-{}.jar", id.trim_start_matches("lib"));
            let source = FileSource::url("https://example.org/lib.jar");
            Version {
                files: vec![VersionFile {
                    file_name,
                    source,
                    size: None,
                    hashes: Default::default(),
                    fingerprint: None,
                }],
                ..version("one", "lib", id, "1.21", &[])
            }
        };
        let with_meta = |mut item: ContentItem, meta: ModMetadata| {
            item.file_name = format!("{}-{}.jar", meta.id, meta.version);
            item.meta = Some(meta);
            item
        };
        let meta = |id: &str, version: &str| ModMetadata {
            id: id.into(),
            name: id.to_uppercase(),
            version: version.into(),
            ..ModMetadata::default()
        };
        let needs_old_lib = ModMetadata {
            dependencies: vec![ModDependency {
                id: "lib".into(),
                versions: vec!["0.8.x".into()],
                kind: xcvoxel_instance::DependencyKind::Required,
            }],
            ..meta("main", "1")
        };
        let items = [
            with_meta(item(&tmp, "lib", "lib0.8.1", false), meta("lib", "0.8.1")),
            with_meta(item(&tmp, "main", "main1", false), needs_old_lib),
        ];
        let target = Target::new("1.21", LoaderKind::Fabric);
        let needs = |items: &[ContentItem]| items[1].meta.clone().expect("metadata");
        let look = async |versions: &[&str]| {
            let mut store = FakeStore::new("one");
            store.versions = versions.iter().map(|id| named(id)).collect();
            let registry = StoreRegistry::new(vec![Arc::new(store)]);
            find_updates(&registry, &items, ContentType::Mod, &target).await
        };

        let found = look(&["lib0.9.0", "lib0.8.1"]).await;
        assert!(found.updates.is_empty());
        assert_eq!(found.held_back["lib-0.8.1.jar"], "MAIN");

        let found = look(&["lib0.9.0", "lib0.8.2", "lib0.8.1"]).await;
        assert_eq!(found.updates[0].version.id, "lib0.8.2");
        assert!(found.held_back.is_empty());

        // "Main" gets an update and is expected to follow, but "Second" stays as it is.
        let second = ModMetadata { id: "second".into(), name: "SECOND".into(), ..needs(&items) };
        let more = [&items[..], &[with_meta(item(&tmp, "second", "second1", false), second)]];
        let more = more.concat();
        let look = async |items: &[ContentItem]| {
            let mut store = FakeStore::new("one");
            store.versions = vec![
                named("lib0.9.0"),
                named("lib0.8.1"),
                version("one", "main", "main2", "1.21", &[]),
                version("one", "main", "main1", "1.21", &[]),
            ];
            let registry = StoreRegistry::new(vec![Arc::new(store)]);
            find_updates(&registry, items, ContentType::Mod, &target).await
        };
        assert_eq!(look(&items).await.updates.len(), 2);
        let found = look(&more).await;
        assert_eq!(found.held_back["lib-0.8.1.jar"], "SECOND");
        assert_eq!(found.updates.len(), 1);

        // An update the user went back from does not follow either.
        let mut items = items;
        items[1].tracked.as_mut().expect("tracked").rejected = Some("main2".into());
        let found = look(&items).await;
        assert_eq!((found.updates.len(), &*found.held_back["lib-0.8.1.jar"]), (0, "MAIN"));

        // After upgrading the instance to a newer Minecraft version, a mod stuck on an old MC
        // version must not hold back updates of other mods.
        let old_mc_mod = ModMetadata {
            dependencies: vec![
                ModDependency {
                    id: "minecraft".into(),
                    versions: vec!["~1.20.1".into()],
                    kind: xcvoxel_instance::DependencyKind::Required,
                },
                ModDependency {
                    id: "lib".into(),
                    versions: vec!["0.8.x".into()],
                    kind: xcvoxel_instance::DependencyKind::Required,
                },
            ],
            ..meta("stuck", "1")
        };
        let upgraded_items = [
            with_meta(item(&tmp, "lib", "lib0.8.1", false), meta("lib", "0.8.1")),
            with_meta(item(&tmp, "stuck", "stuck1", false), old_mc_mod),
        ];
        let mut store = FakeStore::new("one");
        store.versions = vec![named("lib0.9.0"), named("lib0.8.1")];
        let registry = StoreRegistry::new(vec![Arc::new(store)]);
        let found = find_updates(&registry, &upgraded_items, ContentType::Mod, &target).await;
        assert_eq!(found.updates.len(), 1);
        assert_eq!(found.updates[0].version.id, "lib0.9.0");
        assert!(found.held_back.is_empty());
    }

    #[tokio::test]
    async fn extra_compatible_mc_versions_find_updates_and_prefer_primary() {
        let tmp = TempDir::new().expect("temp dir");
        let items = [item(&tmp, "a", "a1", false), item(&tmp, "b", "b1", false)];
        let mut store = FakeStore::new("one");
        // Mod A only has updates marked for 26.4; Mod B has both a newer 26.4 and a 26.4.1 build.
        store.versions = vec![
            version("one", "a", "a2", "26.4", &[]),
            version("one", "a", "a1", "26.4", &[]),
            version("one", "b", "b2_extra", "26.4", &[]),
            version("one", "b", "b2_primary", "26.4.1", &[]),
            version("one", "b", "b1", "26.4", &[]),
        ];
        let registry = StoreRegistry::new(vec![Arc::new(store)]);

        // Without extra compatible versions, Mod A gets no update on 26.4.1.
        let strict = Target::new("26.4.1", LoaderKind::Fabric);
        let found = find_updates(&registry, &items, ContentType::Mod, &strict).await;
        assert_eq!(found.updates.len(), 1);
        assert_eq!(found.updates[0].version.id, "b2_primary");

        // With 26.4 added as compatible, Mod A updates to a2 while Mod B still prefers 26.4.1.
        let flexible = strict.with_extra_mc_versions(["26.4".to_string()]);
        let found = find_updates(&registry, &items, ContentType::Mod, &flexible).await;
        let ids: Vec<(&str, &str)> = found
            .updates
            .iter()
            .map(|u| (u.tracked.name.as_str(), u.version.id.as_str()))
            .collect();
        assert_eq!(ids, vec![("a", "a2"), ("b", "b2_primary")]);
    }
}
