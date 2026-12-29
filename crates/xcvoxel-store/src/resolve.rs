//! Works out what has to be installed together with projects.

use std::collections::{HashMap, HashSet};

use tracing::debug;
use xcvoxel_core::ContentType;
use xcvoxel_instance::{ContentKind, TrackedFile};

use crate::error::{StoreError, StoreResult};
use crate::model::{DependencyKind, ProjectSummary, Target, Version};
use crate::registry::{StoreRegistry, is_same_project};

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
/// already installed are left alone.
pub async fn plan_install(
    registry: &StoreRegistry,
    wanted: Vec<(ProjectSummary, Version)>,
    target: &Target,
    installed: &[TrackedFile],
) -> StoreResult<InstallPlan> {
    let mut plan = InstallPlan::default();
    // Places of projects in the plan.
    let mut places: HashMap<(String, String), usize> = HashMap::new();
    let in_instance = |(store, project): &(String, String)| {
        installed.iter().find(|file| file.store_id == *store && file.project_id == *project)
    };
    for (project, version) in wanted {
        let kind = ContentKind::from_content_type(project.content_type)
            .ok_or(StoreError::Unsupported("installing this kind of content into an instance"))?;
        let key = (project.store_id.clone(), project.id.clone());
        if places.contains_key(&key) {
            continue;
        }
        let old = in_instance(&key);
        places.insert(key, plan.items.len());
        plan.items.push(PlannedItem {
            project,
            version,
            kind,
            dependency: old.is_some_and(|file| file.dependency),
            needed_by: Vec::new(),
            replaces: old.map(|file| match file.version_name.as_str() {
                "" => file.file_name.clone(),
                name => name.to_string(),
            }),
        });
    }
    let asked_for = plan.items.len();
    let mut enemies = Vec::new();
    let mut ix = 0;
    while let Some(item) = plan.items.get(ix) {
        let (title, own_store) = (item.project.title.clone(), item.version.store_id.clone());
        let unresolved = |name: String| Unresolved { name, needed_by: title.clone() };
        for dep in item.version.dependencies.clone() {
            let store_id = dep.store_id.clone().unwrap_or_else(|| own_store.clone());
            let store = match registry.get(&store_id) {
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
                project_id = store.version("", version_id).await.ok().map(|v| v.project_id);
            }
            let Some(project_id) = project_id else { continue };
            let key = (store_id, project_id);
            match dep.kind {
                DependencyKind::Incompatible => enemies.push((title.clone(), key)),
                DependencyKind::Required => {
                    if let Some(place) = places.get(&key) {
                        if *place >= asked_for {
                            plan.items[*place].needed_by.push(ix);
                        }
                        continue;
                    }
                    if in_instance(&key).is_some() {
                        continue;
                    }
                    let summary = match store.project(&key.1).await {
                        Ok(details) => details.summary,
                        Err(StoreError::NotFound(_)) => {
                            plan.unresolved.push(unresolved(key.1));
                            continue;
                        }
                        Err(err) => return Err(err),
                    };
                    let found =
                        find_version(registry, &summary, dep.version_id.as_deref(), target).await?;
                    let Some((project, version)) = found else {
                        plan.unresolved.push(unresolved(summary.title));
                        continue;
                    };
                    // It may come from another store, where it is installed or planned already.
                    let same = (project.store_id.clone(), project.id.clone());
                    if in_instance(&same).is_some() {
                        continue;
                    }
                    let place = *places.entry(same).or_insert(plan.items.len());
                    places.insert(key, place);
                    if place == plan.items.len() {
                        let kind = ContentKind::from_content_type(project.content_type);
                        plan.items.push(PlannedItem {
                            project,
                            version,
                            kind: kind.unwrap_or(ContentKind::Mod),
                            dependency: true,
                            needed_by: Vec::new(),
                            replaces: None,
                        });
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
        let other = planned.or_else(|| in_instance(&key).map(|file| file.name.clone()));
        plan.conflicts.extend(other.map(|other| (title, other)));
    }
    Ok(plan)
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
        && let Ok(version) = own.version(&project.id, id).await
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

/// Look for mods by the ids other mods ask for. Stores often use the mod id as slug. The caller
/// has to check after the download that the file really contains the wanted mod.
pub async fn plan_missing_mods(
    registry: &StoreRegistry,
    ids: &[String],
    target: &Target,
) -> InstallPlan {
    let mut plan = InstallPlan::default();
    'ids: for id in ids {
        // `fabric` and single API modules all come with Fabric API.
        let slug = if id == "fabric" || id.starts_with("fabric-") { "fabric-api" } else { id };
        if plan.items.iter().any(|item| item.project.slug == slug) {
            continue;
        }
        for store in registry.all() {
            if !store.info().capabilities.lookup_by_slug {
                continue;
            }
            for slug in [slug.to_string(), slug.replace('_', "-")] {
                let Ok(details) = store.project(&slug).await else { continue };
                if details.summary.content_type != ContentType::Mod {
                    continue;
                }
                let project = details.summary;
                let versions = store.versions(&project.id, ContentType::Mod, target).await;
                if let Some(version) = versions.ok().and_then(|v| pick_for(v, target)) {
                    plan.items.push(PlannedItem {
                        project,
                        version,
                        kind: ContentKind::Mod,
                        dependency: true,
                        needed_by: Vec::new(),
                        replaces: None,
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

        let installed = TrackedFile {
            store_id: "one".into(),
            project_id: "one-lib".into(),
            ..TrackedFile::default()
        };
        let plan = plan_install(&registry, wanted, &target, &[installed]).await.expect("plan");
        assert_eq!(plan.items.len(), 2, "installed projects are not installed again");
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
        let file = |project: &str| TrackedFile {
            name: project.into(),
            store_id: "one".into(),
            project_id: format!("one-{project}"),
            version_name: "a1".into(),
            ..TrackedFile::default()
        };
        let target = Target::new("1.21", LoaderKind::Fabric);
        let plan = plan_install(&registry, wanted, &target, &[file("a"), file("old")]).await;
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
        let mut store = FakeStore::new("one").with_project("cloth-config", "Cloth Config");
        store.versions = vec![version("one", "cloth-config", "c1", "1.21", &[])];
        let registry = StoreRegistry::new(vec![Arc::new(store)]);
        let target = Target::new("1.21", LoaderKind::Fabric);
        let ids = ["cloth_config".to_string(), "unknown".to_string()];
        let plan = plan_missing_mods(&registry, &ids, &target).await;
        assert_eq!(plan.items[0].version.id, "c1");
        assert_eq!(plan.unresolved[0].name, "unknown");
    }
}
