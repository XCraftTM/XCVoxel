//! Works out what has to be installed together with projects.

use std::collections::{HashMap, HashSet};

use tracing::debug;
use xcvoxel_core::ContentType;
use xcvoxel_instance::{ContentItem, ContentKind};

use crate::error::{StoreError, StoreResult};
use crate::model::{DependencyKind, ProjectSummary, Target, Version};
use crate::provider::StoreProvider;
use crate::registry::{StoreRegistry, is_same_project, simplify};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedItem {
    pub project: ProjectSummary,
    pub version: Version,
    pub kind: ContentKind,
    /// Added because something else needs it.
    pub dependency: bool,
    /// Items of the plan that need this one. Empty for what the user asked for.
    pub needed_by: Vec<usize>,
    /// Name of the installed version that gets replaced, or of its file.
    pub replaces: Option<String>,
    /// The user picked this very version, so it is installed even if it turns out not to fit.
    pub picked: bool,
    /// Ids of mods it is needed for. A file with none of them is the wrong one.
    pub mod_ids: Vec<String>,
    /// The file is there already, under this name, and only has to be switched on.
    pub switch_on: Option<String>,
}

impl PlannedItem {
    pub(crate) fn new(project: ProjectSummary, version: Version, kind: ContentKind) -> Self {
        Self {
            project,
            version,
            kind,
            dependency: false,
            needed_by: Vec::new(),
            replaces: None,
            picked: false,
            mod_ids: Vec::new(),
            switch_on: None,
        }
    }

    /// Something in the instance that is switched off.
    fn switched_off(item: &ContentItem) -> Self {
        let tracked = item.tracked.clone().unwrap_or_default();
        let content = item.kind.content_type();
        let project =
            ProjectSummary::new(&tracked.store_id, &tracked.project_id, item.title(), content);
        let version = Version {
            store_id: tracked.store_id,
            project_id: tracked.project_id,
            id: tracked.version_id,
            name: item.version().unwrap_or_default().to_string(),
            ..Version::default()
        };
        let switch_on = Some(item.file_name.clone());
        Self { switch_on, ..Self::new(project, version, item.kind) }
    }
}

/// A project without a fitting version in any store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unresolved {
    pub name: String,
    /// Empty if the user asked for it.
    pub needed_by: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstallPlan {
    pub items: Vec<PlannedItem>,
    pub unresolved: Vec<Unresolved>,
    /// Projects that do not get along, as `(new, other)`.
    pub conflicts: Vec<(String, String)>,
}

impl InstallPlan {
    /// What is left to install without some of the items. Things only these need go as well.
    pub fn without(&self, left_out: &HashSet<usize>) -> Vec<usize> {
        let asked_for = |ix: &usize| self.items[*ix].needed_by.is_empty();
        let mut rest: Vec<usize> =
            (0..self.items.len()).filter(|ix| asked_for(ix) && !left_out.contains(ix)).collect();
        while let Some(needed) = (0..self.items.len()).find(|ix| {
            !rest.contains(ix)
                && !left_out.contains(ix)
                && self.items[*ix].needed_by.iter().any(|by| rest.contains(by))
        }) {
            rest.push(needed);
        }
        rest.sort_unstable();
        rest
    }
}

/// Plan the installation of these versions with everything they require. Dependencies that are
/// already installed are left alone, or switched on.
pub async fn plan_install(
    registry: &StoreRegistry,
    wanted: Vec<(ProjectSummary, Version)>,
    target: &Target,
    installed: &[ContentItem],
) -> StoreResult<InstallPlan> {
    let mut plan = InstallPlan::default();
    // Places of projects in the plan.
    let mut places: HashMap<(String, String), usize> = HashMap::new();
    for (project, version) in wanted {
        let kind = ContentKind::from_content_type(project.content_type)
            .ok_or(StoreError::Unsupported("installing this kind of content into an instance"))?;
        let key = (project.store_id.clone(), project.id.clone());
        if places.contains_key(&key) {
            continue;
        }
        let old = in_instance(installed, &key.0, &key.1).and_then(|item| item.tracked.as_ref());
        places.insert(key, plan.items.len());
        plan.items.push(PlannedItem {
            dependency: old.is_some_and(|file| file.dependency),
            replaces: old.map(|file| match file.version_name.as_str() {
                "" => file.file_name.clone(),
                name => name.to_string(),
            }),
            ..PlannedItem::new(project, version, kind)
        });
    }
    let asked_for = plan.items.len();
    let mut enemies = Vec::new();
    let mut ix = 0;
    while let Some(item) = plan.items.get(ix) {
        let (title, own_store) = (item.project.title.clone(), item.version.store_id.clone());
        // What is switched off stays so with a new version, and does not need others then.
        let is_off = in_instance(installed, &own_store, &item.version.project_id)
            .is_some_and(|old| !old.enabled);
        let unresolved = |name: String| Unresolved { name, needed_by: title.clone() };
        for dep in item.version.dependencies.clone() {
            let store = match registry.named(dep.store_id.as_ref().unwrap_or(&own_store)) {
                Ok(store) => store,
                Err(err) if dep.store_id.is_none() => return Err(err),
                // A dependency in a store the user does not have or switched off.
                Err(_) => {
                    if dep.kind == DependencyKind::Required {
                        plan.unresolved.push(unresolved(dep.project_id.unwrap_or_default()));
                    }
                    continue;
                }
            };
            let mut project_id = dep.project_id.clone();
            if project_id.is_none()
                && dep.kind == DependencyKind::Required
                && let Some(version_id) = &dep.version_id
            {
                let version = store.version("", ContentType::Mod, version_id).await;
                project_id = version.ok().map(|version| version.project_id);
            }
            let Some(project_id) = project_id else { continue };
            let key = (store.info().id.clone(), project_id);
            match dep.kind {
                DependencyKind::Incompatible => enemies.push((title.clone(), key)),
                DependencyKind::Required => {
                    if let Some(place) = places.get(&key) {
                        if *place >= asked_for {
                            plan.items[*place].needed_by.push(ix);
                        }
                        continue;
                    }
                    let version = dep.version_id.as_deref();
                    let needed = match find_needed(
                        registry,
                        store.as_ref(),
                        &key.1,
                        version,
                        target,
                        installed,
                    )
                    .await?
                    {
                        Needed::Installed(item) if item.enabled || is_off => continue,
                        Needed::Installed(item) => PlannedItem::switched_off(item),
                        Needed::New(item) => *item,
                        Needed::Missing(name) => {
                            plan.unresolved.push(unresolved(name));
                            continue;
                        }
                    };
                    // It may come from another store, where it is planned already.
                    let is_same = |item: &PlannedItem| {
                        item.project.is(&needed.project) && item.switch_on == needed.switch_on
                    };
                    let place = plan.items.iter().position(is_same).unwrap_or(plan.items.len());
                    places.insert(key, place);
                    if place == plan.items.len() {
                        plan.items.push(needed);
                    }
                    if place >= asked_for {
                        plan.items[place].needed_by.push(ix);
                    }
                }
                DependencyKind::Optional | DependencyKind::Embedded => {}
            }
        }
        ix += 1;
    }
    for (title, key) in enemies {
        let planned = places.get(&key).map(|place| plan.items[*place].project.title.clone());
        let there = in_instance(installed, &key.0, &key.1).filter(|item| item.enabled);
        let other = planned.or_else(|| there.map(|item| item.title().to_string()));
        plan.conflicts.extend(other.map(|other| (title, other)));
    }
    Ok(plan)
}

/// The installed file of a project.
fn in_instance<'a>(
    installed: &'a [ContentItem],
    store: &str,
    project: &str,
) -> Option<&'a ContentItem> {
    installed.iter().find(|item| {
        let tracked = item.tracked.as_ref();
        tracked.is_some_and(|file| file.store_id == store && file.project_id == project)
    })
}

/// The installed file of a project, also if it came from another store or the user added it.
fn find_installed<'a>(
    installed: &'a [ContentItem],
    project: &ProjectSummary,
) -> Option<&'a ContentItem> {
    let wanted = [simplify(&project.slug), simplify(&project.title)];
    let is_called_so = |item: &&ContentItem| {
        let store = item.tracked.as_ref().map(|tracked| &tracked.store_id);
        let ids = item.meta.iter().flat_map(|meta| meta.provides.iter().chain([&meta.id]));
        let names = ids.chain(item.tracked.as_ref().map(|tracked| &tracked.name));
        // Projects of the same store have ids to tell them apart.
        store != Some(&project.store_id)
            && item.kind.content_type() == project.content_type
            && names.map(String::as_str).chain([item.title()]).any(|name| {
                let name = simplify(name);
                !name.is_empty() && wanted.contains(&name)
            })
    };
    in_instance(installed, &project.store_id, &project.id)
        .or_else(|| installed.iter().filter(is_called_so).max_by_key(|item| item.enabled))
}

/// What there is of something another project needs.
enum Needed<'a> {
    Installed(&'a ContentItem),
    New(Box<PlannedItem>),
    /// No store has a version that fits.
    Missing(String),
}

async fn find_needed<'a>(
    registry: &StoreRegistry,
    store: &dyn StoreProvider,
    project_id: &str,
    version_id: Option<&str>,
    target: &Target,
    installed: &'a [ContentItem],
) -> StoreResult<Needed<'a>> {
    if let Some(item) = in_instance(installed, &store.info().id, project_id) {
        return Ok(Needed::Installed(item));
    }
    let summary = match store.project(project_id).await {
        Ok(details) => details.summary,
        Err(StoreError::NotFound(_)) => return Ok(Needed::Missing(project_id.to_string())),
        Err(err) => return Err(err),
    };
    if let Some(item) = find_installed(installed, &summary) {
        return Ok(Needed::Installed(item));
    }
    let found = find_version(registry, &summary, version_id, target).await?;
    let Some((project, version)) = found else {
        return Ok(Needed::Missing(summary.title));
    };
    if let Some(item) = in_instance(installed, &project.store_id, &project.id) {
        return Ok(Needed::Installed(item));
    }
    let kind = ContentKind::from_content_type(project.content_type).unwrap_or(ContentKind::Mod);
    let item = PlannedItem { dependency: true, ..PlannedItem::new(project, version, kind) };
    Ok(Needed::New(Box::new(item)))
}

/// The newest fitting version, first in the project's own store, then under the same name in the
/// other stores.
async fn find_version(
    registry: &StoreRegistry,
    project: &ProjectSummary,
    wanted_version: Option<&str>,
    target: &Target,
) -> StoreResult<Option<(ProjectSummary, Version)>> {
    let own = registry.get(&project.store_id)?;
    if let Some(id) = wanted_version
        && let Ok(version) = own.version(&project.id, project.content_type, id).await
        && target.accepts(&version, project.content_type)
    {
        return Ok(Some((project.clone(), version)));
    }
    let versions = own.versions(&project.id, project.content_type, target).await?;
    if let Some(version) = pick_for(versions, target) {
        return Ok(Some((project.clone(), version)));
    }
    for store in registry.all() {
        if store.info().id == project.store_id || !store.info().capabilities.lookup_by_slug {
            continue;
        }
        let Ok(other) = store.project(&project.slug).await else { continue };
        if !is_same_project(project, &other.summary) {
            continue;
        }
        let other = other.summary;
        let versions = store.versions(&other.id, other.content_type, target).await;
        if let Some(version) = versions.ok().and_then(|v| pick_for(v, target)) {
            debug!(project = project.title, store = store.info().id, "using another store");
            return Ok(Some((other, version)));
        }
    }
    Ok(None)
}

/// The newest release, or the newest version at all if there is no release.
pub fn pick(versions: Vec<Version>) -> Option<Version> {
    let release = versions.iter().position(|v| v.channel == crate::model::ReleaseChannel::Release);
    versions.into_iter().nth(release.unwrap_or(0))
}

/// The newest release preferring the target's primary Minecraft version over extra compatible
/// versions, or the newest pre-release if there is no release.
pub fn pick_for(versions: Vec<Version>, target: &Target) -> Option<Version> {
    pick_with_channel(versions, target, crate::model::ReleaseChannel::Release)
}

/// Like [`pick_for`], accepting builds down to `min_channel`.
pub fn pick_with_channel(
    versions: Vec<Version>,
    target: &Target,
    min_channel: crate::model::ReleaseChannel,
) -> Option<Version> {
    let primary = target.mc_version.as_deref();
    let is_primary = |v: &Version| {
        primary.is_none_or(|mc| v.mc_versions.is_empty() || v.mc_versions.iter().any(|m| m == mc))
    };
    let pos = versions
        .iter()
        .position(|v| v.channel >= min_channel && is_primary(v))
        .or_else(|| versions.iter().position(|v| v.channel >= min_channel))
        .or_else(|| versions.iter().position(is_primary))
        .unwrap_or(0);
    versions.into_iter().nth(pos)
}

/// Look for mods by the ids other mods ask for. Stores often use the mod id as slug. Whether the
/// file really contains the wanted mod is only known after the download.
pub async fn plan_missing_mods(
    registry: &StoreRegistry,
    ids: &[String],
    target: &Target,
    installed: &[ContentItem],
) -> InstallPlan {
    let mut plan = InstallPlan::default();
    'ids: for id in ids {
        let mut slugs = vec![id.clone()];
        if id.contains('_') {
            slugs.push(id.replace('_', "-"));
        }
        // `fabric` and single modules all come with Fabric API, but other mods begin like them.
        match id.as_str() {
            "fabric" => slugs = vec!["fabric-api".to_string()],
            "fabric-api" => {}
            id if id.starts_with("fabric-") => slugs.push("fabric-api".to_string()),
            _ => {}
        }
        let is_wanted = |item: &&ContentItem| {
            let meta = item.meta.as_ref().filter(|_| !item.enabled);
            meta.is_some_and(|meta| slugs.contains(&meta.id) || meta.provides.contains(id))
        };
        if let Some(item) = installed.iter().find(is_wanted) {
            let item = PlannedItem::switched_off(item);
            if !plan.items.contains(&item) {
                plan.items.push(item);
            }
            continue;
        }
        for slug in &slugs {
            if let Some(item) = plan.items.iter_mut().find(|item| item.project.slug == *slug) {
                item.mod_ids.push(id.clone());
                continue 'ids;
            }
            for store in registry.all() {
                if !store.info().capabilities.lookup_by_slug {
                    continue;
                }
                let Ok(details) = store.project(slug).await else { continue };
                let project = details.summary;
                if project.content_type != ContentType::Mod {
                    continue;
                }
                let versions = store.versions(&project.id, ContentType::Mod, target).await;
                if let Some(version) = versions.ok().and_then(|v| pick_for(v, target)) {
                    plan.items.push(PlannedItem {
                        dependency: true,
                        mod_ids: vec![id.clone()],
                        ..PlannedItem::new(project, version, ContentKind::Mod)
                    });
                    continue 'ids;
                }
            }
        }
        plan.unresolved.push(Unresolved { name: id.clone(), needed_by: String::new() });
    }
    plan
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;

    use xcvoxel_core::LoaderKind;
    use xcvoxel_instance::{ModMetadata, TrackedFile};

    use super::*;
    use crate::model::{ReleaseChannel, VersionDependency};
    use crate::registry::tests::FakeStore;

    pub fn version(store: &str, slug: &str, id: &str, mc: &str, deps: &[&str]) -> Version {
        Version {
            store_id: store.into(),
            project_id: format!("{store}-{slug}"),
            id: id.into(),
            name: id.into(),
            channel: ReleaseChannel::Release,
            mc_versions: vec![mc.into()],
            loaders: vec![LoaderKind::Fabric],
            published: Some(0),
            downloads: None,
            changelog: None,
            files: Vec::new(),
            dependencies: deps
                .iter()
                .map(|dep| VersionDependency {
                    store_id: None,
                    project_id: Some(format!("{store}-{dep}")),
                    version_id: None,
                    kind: DependencyKind::Required,
                })
                .collect(),
        }
    }

    /// An installed mod of a project.
    pub fn installed(store: &str, slug: &str, version: &str) -> ContentItem {
        ContentItem {
            kind: ContentKind::Mod,
            file_name: format!("{slug}.jar"),
            path: format!("{slug}.jar").into(),
            enabled: true,
            size: 1,
            modified: 0,
            meta: None,
            pack: None,
            icon: None,
            tracked: Some(TrackedFile {
                name: slug.into(),
                file_name: format!("{slug}.jar"),
                store_id: store.into(),
                project_id: format!("{store}-{slug}"),
                version_id: version.into(),
                version_name: version.into(),
                ..TrackedFile::default()
            }),
        }
    }

    fn switched_off(item: ContentItem) -> ContentItem {
        let file_name = format!("{}.disabled", item.file_name);
        ContentItem { enabled: false, file_name, ..item }
    }

    #[tokio::test]
    async fn dependencies_are_followed_across_stores() {
        let mut one = FakeStore::new("one")
            .with_project("main", "Main")
            .with_project("lib", "Lib")
            .with_project("core", "Core")
            .with_project("old", "Old");
        one.versions = vec![
            version("one", "main", "m1", "1.21", &["lib", "core", "old", "nowhere"]),
            version("one", "lib", "l1", "1.21", &["core", "main"]),
            // Only the other store has Core for this Minecraft version.
            version("one", "core", "c1", "1.20", &[]),
            version("one", "old", "o1", "1.20", &[]),
        ];
        let mut two = FakeStore::new("two").with_project("core", "Core (Fabric)");
        two.versions = vec![version("two", "core", "c2", "1.21", &[])];
        let (project, main) = (one.projects[0].clone(), one.versions[0].clone());
        let registry = StoreRegistry::new(vec![Arc::new(one), Arc::new(two)]);
        let target = Target::new("1.21", LoaderKind::Fabric);

        let wanted = vec![(project, main)];
        let plan = plan_install(&registry, wanted.clone(), &target, &[]).await.expect("plan");
        let ids: Vec<&str> = plan.items.iter().map(|item| item.version.id.as_str()).collect();
        assert_eq!(ids, ["m1", "l1", "c2"]);
        assert!(!plan.items[0].dependency && plan.items[1].dependency);
        assert_eq!(plan.items[2].needed_by, [0, 1]);
        let missing: Vec<&str> = plan.unresolved.iter().map(|u| u.name.as_str()).collect();
        assert_eq!(missing, ["Old", "one-nowhere"]);
        assert_eq!(plan.without(&HashSet::from([1])), [0, 2]);
        assert!(plan.without(&HashSet::from([0])).is_empty(), "nothing else is needed any more");

        let there = [installed("one", "lib", "l1")];
        let plan = plan_install(&registry, wanted, &target, &there).await.expect("plan");
        assert_eq!(plan.items.len(), 2, "installed projects are not installed again");
    }

    #[tokio::test]
    async fn what_is_there_already_is_used() {
        let mut store =
            FakeStore::new("one").with_project("main", "Main").with_project("lib", "Lib");
        let other_store = VersionDependency {
            store_id: Some("Two".into()),
            project_id: Some("ext.two-core".into()),
            version_id: None,
            kind: DependencyKind::Required,
        };
        store.versions = vec![
            version("one", "main", "m2", "1.21", &["lib"]),
            version("one", "lib", "l1", "1.21", &[]),
        ];
        store.versions[0].dependencies.push(other_store);
        let two = FakeStore::new("ext.two").with_project("core", "Core");
        let wanted = vec![(store.projects[0].clone(), store.versions[0].clone())];
        let registry = StoreRegistry::new(vec![Arc::new(store), Arc::new(two)]);
        let target = Target::new("1.21", LoaderKind::Fabric);
        let plan = async |there: &[ContentItem]| {
            plan_install(&registry, wanted.clone(), &target, there).await.expect("plan")
        };
        let core = installed("ext.two", "core", "c1");

        // Lib came from another store, or the user added its file.
        let by_name = installed("other", "lib", "l1");
        let meta = ModMetadata { id: "lib".into(), ..ModMetadata::default() };
        let by_hand = ContentItem { tracked: None, meta: Some(meta), ..by_name.clone() };
        for lib in [by_name, by_hand.clone()] {
            let plan = plan(&[core.clone(), lib]).await;
            assert_eq!((plan.items.len(), plan.unresolved.len()), (1, 0));
        }

        let lib = switched_off(by_hand);
        let found = plan(&[core.clone(), lib.clone()]).await;
        assert_eq!(found.items[1].switch_on.as_deref(), Some("lib.jar.disabled"));
        assert_eq!(found.items[1].needed_by, [0]);
        // An update of something that is switched off does not need it yet.
        let main = switched_off(installed("one", "main", "m1"));
        assert_eq!(plan(&[core, lib, main]).await.items.len(), 1);
    }

    #[tokio::test]
    async fn several_projects_share_what_they_need() {
        let mut store = FakeStore::new("one")
            .with_project("a", "A")
            .with_project("b", "B")
            .with_project("lib", "Lib");
        store.versions = vec![
            version("one", "a", "a2", "1.21", &["lib", "b"]),
            version("one", "b", "b1", "1.21", &["lib"]),
            version("one", "lib", "l1", "1.21", &[]),
        ];
        store.versions[1].dependencies.push(VersionDependency {
            store_id: None,
            project_id: Some("one-old".into()),
            version_id: None,
            kind: DependencyKind::Incompatible,
        });
        let wanted: Vec<_> = (0..2)
            .chain([0])
            .map(|ix| (store.projects[ix].clone(), store.versions[ix].clone()))
            .collect();
        let registry = StoreRegistry::new(vec![Arc::new(store)]);
        let there = [installed("one", "a", "a1"), installed("one", "old", "o1")];
        let target = Target::new("1.21", LoaderKind::Fabric);
        let plan = plan_install(&registry, wanted, &target, &there).await;
        let plan = plan.expect("plan");
        assert_eq!(plan.items.len(), 3);
        assert_eq!(plan.items[0].replaces.as_deref(), Some("a1"));
        assert!(plan.items[1].needed_by.is_empty(), "the user asked for it");
        assert_eq!(plan.items[2].needed_by, [0, 1]);
        assert_eq!(plan.without(&HashSet::from([0])), [1, 2]);
        assert_eq!(plan.conflicts, [("B".to_string(), "old".to_string())]);
    }

    #[tokio::test]
    async fn missing_mods_are_found_by_their_id() {
        let mut store = FakeStore::new("one")
            .with_project("cloth-config", "Cloth Config")
            .with_project("fabric-api", "Fabric API")
            .with_project("fabric-language-kotlin", "Fabric Language Kotlin");
        store.versions = vec![
            version("one", "cloth-config", "c1", "1.21", &[]),
            version("one", "fabric-api", "f1", "1.21", &[]),
            version("one", "fabric-language-kotlin", "k1", "1.21", &[]),
        ];
        let registry = StoreRegistry::new(vec![Arc::new(store)]);
        let target = Target::new("1.21", LoaderKind::Fabric);
        let look = async |ids: &[&str], there: &[ContentItem]| {
            let ids: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
            plan_missing_mods(&registry, &ids, &target, there).await
        };
        let plan = look(&["cloth_config", "unknown"], &[]).await;
        assert_eq!(plan.items[0].version.id, "c1");
        assert_eq!(plan.unresolved[0].name, "unknown");

        let ids = ["fabric-language-kotlin", "fabric-networking-api-v1", "fabric"];
        let plan = look(&ids, &[]).await;
        let found: Vec<_> = plan.items.iter().map(|item| item.version.id.as_str()).collect();
        assert_eq!(found, ["k1", "f1"]);
        assert_eq!(plan.items[1].mod_ids, ids[1..]);

        let meta = ModMetadata { id: "cloth-config".into(), ..ModMetadata::default() };
        let off = switched_off(ContentItem { meta: Some(meta), ..installed("one", "c", "c1") });
        let plan = look(&["cloth_config"], &[off]).await;
        assert_eq!(plan.items[0].switch_on.as_deref(), Some("c.jar.disabled"));
    }
}
