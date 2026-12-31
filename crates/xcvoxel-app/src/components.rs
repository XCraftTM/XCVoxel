//! What an instance is put together from: Minecraft, LWJGL, a mod loader, and what users add.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;
use xcvoxel_core::{InstanceRecord, LoaderKind, McVersion, ZipReader};
use xcvoxel_instance::{Component, JarUse, set_agent_argument};
use xcvoxel_meta::{
    ComponentPatch, LWJGL2_UID, LWJGL3_UID, MINECRAFT_UID, MojangMetaClient, RuleContext,
    VersionDetails, fetch_component, fetch_loader, loader_versions, lwjgl_version,
    preferred_version, prism_versions,
};
use xcvoxel_net::{DownloadProgress, DownloadRequest, ExpectedHash};

use crate::deletion::{Deletion, delete};
use crate::error::{AppError, AppResult};
use crate::launcher::Launcher;
use crate::optifine::{OPTIFINE_UID, OptiFine};

/// A part every game has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Lwjgl,
    Minecraft,
    Loader,
}

/// Minecraft moved to LWJGL 3 with the first snapshot of 1.13. The two cannot replace each other.
fn lwjgl_uid(mc_version: &str) -> &'static str {
    let parse = |version: &str| version.parse::<McVersion>().ok();
    if parse(mc_version) < parse("17w43a") { LWJGL2_UID } else { LWJGL3_UID }
}

/// The component an instance uses instead of the published `part`, if it has one.
fn part_uid(inst: &InstanceRecord, part: Part) -> Option<&'static str> {
    match part {
        Part::Lwjgl => Some(lwjgl_uid(&inst.mc_version)),
        Part::Minecraft => Some(MINECRAFT_UID),
        Part::Loader => inst.loader.component_uid(),
    }
}

/// The part of the game a component takes the place of.
pub fn part_of(inst: &InstanceRecord, component: &Component) -> Option<Part> {
    let uid = component.patch.file.strip_suffix(".json")?;
    let parts = [Part::Lwjgl, Part::Minecraft, Part::Loader];
    parts.into_iter().find(|part| part_uid(inst, *part) == Some(uid))
}

/// Whether a component was made for a part of the game that `new` has another version of.
pub(crate) fn is_outdated(old: &InstanceRecord, new: &InstanceRecord, one: &Component) -> bool {
    let uid = one.patch.file.strip_suffix(".json");
    let is_in_game = matches!(one.jar, Some(JarUse::InsideGame | JarUse::InsteadOfGame));
    let is_game = is_in_game || [MINECRAFT_UID, LWJGL2_UID, LWJGL3_UID].map(Some).contains(&uid);
    let is_loader = uid == Some(OPTIFINE_UID)
        || uid.is_some() && LoaderKind::ALL.iter().any(|loader| loader.component_uid() == uid);
    if old.mc_version != new.mc_version {
        is_game || is_loader
    } else if old.loader != new.loader {
        is_loader
    } else {
        // LiteLoader next to Forge has nothing to do with the build of Forge.
        old.loader_version != new.loader_version
            && uid.is_some()
            && uid == old.loader.component_uid()
    }
}

impl Launcher {
    /// What was added to an instance, in the order it is applied.
    pub fn components(&self, inst: &InstanceRecord) -> AppResult<Vec<Component>> {
        Ok(self.settings(inst)?.components(&self.instance_dir(inst)))
    }

    pub fn component_file(&self, inst: &InstanceRecord, component: &Component) -> PathBuf {
        self.instance_dir(inst).join("patches").join(&component.patch.file)
    }

    /// LWJGL versions the user can choose from, newest first, and the one Minecraft brings along.
    pub async fn lwjgl_versions(
        &self,
        mc_version: &str,
    ) -> AppResult<(Vec<String>, Option<String>)> {
        let details = MojangMetaClient::new().fetch_version_details(self.net(), mc_version).await?;
        let versions = prism_versions(self.net(), lwjgl_uid(mc_version)).await?;
        Ok((
            versions.into_iter().map(|one| one.version).collect(),
            lwjgl_version(&details.libraries, &RuleContext::current()),
        ))
    }

    /// Add a file the way it is meant to be used: descriptions of components as they are, Java
    /// agents, OptiFine, and everything else inside the game's own JAR.
    pub async fn add_component(
        &self,
        inst: &InstanceRecord,
        file: PathBuf,
        on_progress: impl Fn(DownloadProgress) + Send + Sync + Clone + 'static,
    ) -> AppResult<()> {
        let _guard = self.hold(&inst.id)?;
        if file.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("json")) {
            return self.import_component(inst, &file);
        }
        let mut zip = ZipReader::open(&file)?;
        if let Some(optifine) = OptiFine::read(&file, &mut zip) {
            return self.add_optifine(inst, &file, optifine, on_progress).await;
        }
        let manifest = zip.read_text("META-INF/MANIFEST.MF").unwrap_or_default();
        let is_agent = manifest.lines().any(|line| line.starts_with("Premain-Class:"));
        self.put_jar(inst, &file, if is_agent { JarUse::Agent } else { JarUse::InsideGame })
    }

    fn import_component(&self, inst: &InstanceRecord, file: &Path) -> AppResult<()> {
        let raw = fs::read(file).map_err(AppError::io(file))?;
        let patch = ComponentPatch::parse(&raw)?;
        let stem = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let name = patch.name.or(patch.id).unwrap_or_else(|| stem.clone());
        self.put_component(inst, &stem, &name, &raw)?;
        Ok(())
    }

    /// Add a component that changes nothing yet. Returns the file the user can fill.
    pub fn new_component(&self, inst: &InstanceRecord, name: &str) -> AppResult<PathBuf> {
        let _guard = self.hold(&inst.id)?;
        let uid = format!("custom.{}", uuid::Uuid::new_v4());
        let content = json!({
            "formatVersion": 1,
            "uid": uid,
            "name": name,
            "version": "1",
            "libraries": [],
            "+jvmArgs": [],
            "+tweakers": [],
        });
        self.put_component(inst, &uid, name, format!("{content:#}").as_bytes())
    }

    pub fn add_jar(&self, inst: &InstanceRecord, file: &Path, usage: JarUse) -> AppResult<()> {
        let _guard = self.hold(&inst.id)?;
        self.put_jar(inst, file, usage)
    }

    /// Add a JAR to an instance that is held already.
    pub(crate) fn put_jar(
        &self,
        inst: &InstanceRecord,
        file: &Path,
        usage: JarUse,
    ) -> AppResult<()> {
        let name = file.file_stem().unwrap_or_default().to_string_lossy();
        let mut settings = self.settings(inst)?;
        settings.add_jar(&self.instance_dir(inst), file, &name, usage)?;
        self.save_settings(inst, &settings)
    }

    pub fn set_agent_argument(
        &self,
        inst: &InstanceRecord,
        file: &str,
        argument: &str,
    ) -> AppResult<()> {
        let _guard = self.hold(&inst.id)?;
        Ok(set_agent_argument(&self.instance_dir(inst), file, argument)?)
    }

    /// Stop using a component and delete its files.
    pub async fn remove_component(
        &self,
        inst: &InstanceRecord,
        file: &str,
        deletion: Deletion,
    ) -> AppResult<()> {
        let (inst, file) = (inst.clone(), file.to_string());
        let id = inst.id.clone();
        self.change(&id, move |launcher, _| {
            let mut settings = launcher.settings(&inst)?;
            let files = settings.remove_component(&launcher.instance_dir(&inst), &file);
            delete(&files, deletion)?;
            launcher.save_settings(&inst, &settings)
        })
        .await
    }

    /// Copy a published part into the instance, where the user can change it. Returns its file.
    pub async fn customize(&self, inst: &InstanceRecord, part: Part) -> AppResult<PathBuf> {
        let (net, mc_version) = (self.net(), &inst.mc_version);
        let nothing = || AppError::Other(format!("nothing to change in {mc_version}"));
        let uid = part_uid(inst, part).ok_or_else(nothing)?;
        let details = MojangMetaClient::new().fetch_version_details(net, mc_version).await?;
        let (name, version, mut patch) = match part {
            Part::Minecraft => {
                let raw = serde_json::to_vec(&details)?;
                ("Minecraft", mc_version.clone(), ComponentPatch::parse(&raw)?)
            }
            Part::Lwjgl => {
                let version = self
                    .settings(inst)?
                    .lwjgl_version
                    .or_else(|| lwjgl_version(&details.libraries, &RuleContext::current()));
                let version = version.ok_or_else(nothing)?;
                let patch = fetch_component(net, uid, &version).await?;
                ("LWJGL", version, patch)
            }
            Part::Loader => {
                let version = self.exact_loader_version(inst).await?.ok_or_else(nothing)?;
                let patch = self.loader_component(inst, inst.loader, &version).await?;
                (inst.loader.display_name(), version, patch)
            }
        };
        (patch.uid, patch.name, patch.version) =
            (uid.to_string(), Some(name.to_string()), Some(version));
        let _guard = self.hold(&inst.id)?;
        self.put_patch(inst, &patch)
    }

    /// LiteLoader also runs next to Forge, so it can be added to an instance that has a loader.
    pub async fn add_liteloader(&self, inst: &InstanceRecord) -> AppResult<()> {
        let loader = LoaderKind::LiteLoader;
        let versions = loader_versions(self.net(), loader, &inst.mc_version).await?;
        let version = preferred_version(&versions).ok_or_else(|| AppError::NoVersion {
            project: loader.display_name().to_string(),
            target: inst.mc_version.clone(),
        })?;
        let mut patch = self.loader_component(inst, loader, &version.version).await?;
        patch.name = Some(loader.display_name().to_string());
        patch.uid = loader.component_uid().unwrap_or_default().to_string();
        let _guard = self.hold(&inst.id)?;
        self.put_patch(inst, &patch)?;
        Ok(())
    }

    async fn loader_component(
        &self,
        inst: &InstanceRecord,
        loader: LoaderKind,
        version: &str,
    ) -> AppResult<ComponentPatch> {
        let cache = self.paths().cache_dir();
        let bundle =
            fetch_loader(self.net(), loader, &inst.mc_version, version, &cache, false).await?;
        bundle.map(|bundle| bundle.patch).ok_or_else(|| AppError::NoVersion {
            project: loader.display_name().to_string(),
            target: inst.mc_version.clone(),
        })
    }

    /// The game's own file of a Minecraft version, loaded if it is not there yet.
    pub(crate) async fn client_jar(
        &self,
        details: &VersionDetails,
        on_progress: impl Fn(DownloadProgress) + Send + Sync + Clone + 'static,
    ) -> AppResult<PathBuf> {
        let file = xcvoxel_launch::client_file(self.paths(), &details.id)?;
        let client = &details.downloads.client;
        let request = DownloadRequest::new(&client.url, &file, &details.id)
            .hash(Some(ExpectedHash::sha1(&client.sha1)))
            .size(Some(client.size));
        self.net().download_batch(vec![request], 1, on_progress).await?;
        Ok(file)
    }

    pub(crate) fn put_patch(
        &self,
        inst: &InstanceRecord,
        patch: &ComponentPatch,
    ) -> AppResult<PathBuf> {
        let raw = serde_json::to_vec_pretty(patch)?;
        let name = patch.name.as_deref().unwrap_or(&patch.uid);
        self.put_component(inst, &patch.uid, name, &raw)
    }

    fn put_component(
        &self,
        inst: &InstanceRecord,
        uid: &str,
        name: &str,
        content: &[u8],
    ) -> AppResult<PathBuf> {
        let mut settings = self.settings(inst)?;
        let path = settings.put_component(&self.instance_dir(inst), uid, name, content)?;
        self.save_settings(inst, &settings)?;
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use xcvoxel_core::ZipBuilder;

    use super::*;
    use crate::instances::tests::{fabric, launcher};

    #[test]
    fn snapshots_get_the_lwjgl_they_were_made_with() {
        for old in ["1.7.10", "13w43a", "17w31a", "1.12.2"] {
            assert_eq!(lwjgl_uid(old), LWJGL2_UID, "{old}");
        }
        for new in ["17w43a", "18w22c", "1.13-pre1", "1.13", "26.4"] {
            assert_eq!(lwjgl_uid(new), LWJGL3_UID, "{new}");
        }
    }

    #[test]
    fn components_for_other_versions_are_switched_off() {
        let (tmp, launcher) = launcher();
        let jar = tmp.path().join("a.jar");
        fs::write(&jar, "jar").expect("jar");
        // What is still on after changing from Fabric for 1.21.1 to other versions.
        let still_on = |mc_version: &str, loader, build: Option<&str>| {
            let inst = launcher.create_instance(fabric("A")).expect("create");
            for uid in ["net.minecraft", "org.lwjgl3", "net.fabricmc.fabric-loader", "mine"] {
                launcher.put_component(&inst, uid, uid, b"{}").expect("put");
            }
            launcher.add_jar(&inst, &jar, JarUse::InsideGame).expect("add");
            let build = build.map(str::to_string);
            let result = launcher.change_version(&inst.id, mc_version, loader, build);
            let (inst, off) = result.expect("change");
            let all = launcher.components(&inst).expect("components");
            let (on, now_off): (Vec<_>, Vec<_>) = all.iter().partition(|one| one.patch.enabled);
            let names = |list: Vec<&Component>| -> Vec<String> {
                list.into_iter().map(|one| one.patch.name.clone()).collect()
            };
            assert_eq!(names(now_off), off);
            names(on)
        };
        let all = ["net.minecraft", "org.lwjgl3", "net.fabricmc.fabric-loader", "mine", "a"];
        assert_eq!(still_on("1.21.1", LoaderKind::Fabric, None), all);
        let without_loader = ["net.minecraft", "org.lwjgl3", "mine", "a"];
        assert_eq!(still_on("1.21.1", LoaderKind::Fabric, Some("0.16.0")), without_loader);
        assert_eq!(still_on("1.21.1", LoaderKind::Forge, None), without_loader);
        assert_eq!(still_on("1.21.4", LoaderKind::Fabric, None), ["mine"]);
    }

    #[tokio::test]
    async fn components_are_added_and_know_what_they_replace() {
        let (tmp, launcher) = launcher();
        let inst = launcher.create_instance(fabric("")).expect("create");
        let file = tmp.path().join("org.lwjgl3.json");
        fs::write(&file, br#"{"name": "LWJGL 3", "version": "3.4.0"}"#).expect("file");
        launcher.add_component(&inst, file.clone(), |_| {}).await.expect("import");
        launcher.new_component(&inst, "Mine").expect("new");
        let components = launcher.components(&inst).expect("components");
        let parts: Vec<_> = components
            .iter()
            .map(|component| (component.patch.name.as_str(), part_of(&inst, component)))
            .collect();
        assert_eq!(parts, [("LWJGL 3", Some(Part::Lwjgl)), ("Mine", None)]);
        assert!(launcher.component_file(&inst, &components[1]).is_file());

        fs::write(&file, b"no component").expect("file");
        assert!(launcher.add_component(&inst, file, |_| {}).await.is_err());

        let jar = tmp.path().join("agent.jar");
        for manifest in ["Premain-Class: a.Agent\r\n", "Main-Class: a.Main\r\n"] {
            let mut zip = ZipBuilder::create(&jar).expect("zip");
            zip.add_bytes("META-INF/MANIFEST.MF", manifest.as_bytes()).expect("manifest");
            zip.finish().expect("finish");
            launcher.add_component(&inst, jar.clone(), |_| {}).await.expect("add");
        }
        let components = launcher.components(&inst).expect("components");
        let uses = [components[2].jar, components[3].jar];
        assert_eq!(uses, [Some(JarUse::Agent), Some(JarUse::InsideGame)]);
    }
}
