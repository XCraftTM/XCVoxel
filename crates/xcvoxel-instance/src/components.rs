//! What an instance adds to the game, or uses instead of a published part of it: JSON files in
//! its `patches` folder, in the format of the Prism Launcher.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use xcvoxel_core::{safe_join, write_file_atomic};
use xcvoxel_net::{HashAlgorithm, hash_file};

use crate::error::{InstanceError, InstanceResult};
use crate::settings::{CustomPatch, InstanceSettings};

const LIBRARIES_DIR: &str = "libraries";
const JAR_MODS_DIR: &str = "jarmods";

/// What the JAR of a component is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JarUse {
    /// Merged into the game's own JAR, like mods for very old versions.
    InsideGame,
    InsteadOfGame,
    /// Loaded by Java before the game.
    Agent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Component {
    pub patch: CustomPatch,
    pub version: Option<String>,
    pub jar: Option<JarUse>,
    /// What an agent is told.
    pub argument: String,
    /// The file is missing or no component.
    pub broken: bool,
}

impl InstanceSettings {
    /// The components as their files describe them.
    pub fn components(&self, instance_dir: &Path) -> Vec<Component> {
        let describe = |patch: &CustomPatch| {
            let content = read(instance_dir, &patch.file);
            let broken = content.is_err();
            let content = content.unwrap_or_default();
            let has = |key: &str| content[key].as_array().is_some_and(|list| !list.is_empty());
            let jar = if has("jarMods") {
                Some(JarUse::InsideGame)
            } else if is_local(&content["mainJar"]) {
                Some(JarUse::InsteadOfGame)
            } else {
                has("+agents").then_some(JarUse::Agent)
            };
            let text = |value: &Value| value.as_str().map(str::to_string);
            Component {
                patch: patch.clone(),
                version: text(&content["version"]).filter(|version| !version.is_empty()),
                argument: text(&content["+agents"][0]["argument"]).unwrap_or_default(),
                jar,
                broken,
            }
        };
        self.patches.iter().map(describe).collect()
    }

    /// Write a component and use it. One with the same `uid` is replaced.
    pub fn put_component(
        &mut self,
        instance_dir: &Path,
        uid: &str,
        name: &str,
        content: &[u8],
    ) -> InstanceResult<PathBuf> {
        let file = format!("{uid}.json");
        let path = Self::patch_path(instance_dir, &file)?;
        write_file_atomic(&path, content)?;
        let patch = CustomPatch { file, name: name.to_string(), enabled: true };
        match self.patches.iter_mut().find(|known| known.file == patch.file) {
            Some(known) => *known = patch,
            None => self.patches.push(patch),
        }
        Ok(path)
    }

    /// Copy a JAR into the instance and add it as a component.
    pub fn add_jar(
        &mut self,
        instance_dir: &Path,
        source: &Path,
        name: &str,
        usage: JarUse,
    ) -> InstanceResult<()> {
        // The content decides the id, so adding the same file twice changes nothing.
        let hash = &hash_file(source, HashAlgorithm::Sha1)?[..16];
        let (kind, field, folder) = match usage {
            JarUse::InsideGame => ("jarmod", "jarMods", JAR_MODS_DIR),
            JarUse::InsteadOfGame => ("jar", "mainJar", LIBRARIES_DIR),
            JarUse::Agent => ("agent", "+agents", LIBRARIES_DIR),
        };
        let file_name = format!("{hash}.jar");
        let folder = instance_dir.join(folder);
        fs::create_dir_all(&folder).map_err(InstanceError::io(&folder))?;
        let target = folder.join(&file_name);
        fs::copy(source, &target).map_err(InstanceError::io(&target))?;

        let jar = json!({
            "name": format!("custom.{kind}s:{hash}:1"),
            "MMC-hint": "local",
            "MMC-filename": file_name,
            "MMC-displayname": name,
        });
        let jar = if usage == JarUse::InsteadOfGame { jar } else { json!([jar]) };
        let uid = format!("custom.{kind}.{hash}");
        let content = json!({ "formatVersion": 1, "uid": uid, "name": name, field: jar });
        self.put_component(instance_dir, &uid, name, &pretty(&content))?;
        Ok(())
    }

    /// Stop using a component. Returns its files that no other one needs.
    pub fn remove_component(&mut self, instance_dir: &Path, file: &str) -> Vec<PathBuf> {
        self.patches.retain(|patch| patch.file != file);
        let jars =
            |file: &str| read(instance_dir, file).map(|content| local_jars(instance_dir, &content));
        let kept: Vec<PathBuf> =
            self.patches.iter().filter_map(|patch| jars(&patch.file).ok()).flatten().collect();
        let own = jars(file).unwrap_or_default().into_iter().filter(|jar| !kept.contains(jar));
        own.chain(Self::patch_path(instance_dir, file)).filter(|path| path.is_file()).collect()
    }
}

pub fn set_agent_argument(instance_dir: &Path, file: &str, argument: &str) -> InstanceResult<()> {
    let mut content = read(instance_dir, file)?;
    if let Some(agent) = content["+agents"].get_mut(0) {
        agent["argument"] = argument.into();
    }
    Ok(write_file_atomic(&InstanceSettings::patch_path(instance_dir, file)?, &pretty(&content))?)
}

fn read(instance_dir: &Path, file: &str) -> InstanceResult<Value> {
    let path = InstanceSettings::patch_path(instance_dir, file)?;
    let raw = fs::read(&path).map_err(InstanceError::io(&path))?;
    serde_json::from_slice(&raw)
        .map_err(|err| InstanceError::Nbt { path, message: err.to_string() })
}

fn pretty(content: &Value) -> Vec<u8> {
    format!("{content:#}").into_bytes()
}

fn is_local(jar: &Value) -> bool {
    jar["MMC-hint"] == "local"
}

/// JARs of a component that lie in the instance itself.
fn local_jars(instance_dir: &Path, content: &Value) -> Vec<PathBuf> {
    let lists = [
        (JAR_MODS_DIR, "jarMods"),
        (LIBRARIES_DIR, "+agents"),
        (LIBRARIES_DIR, "libraries"),
        (LIBRARIES_DIR, "+libraries"),
    ];
    let listed = lists.iter().flat_map(|(folder, key)| {
        content[key].as_array().into_iter().flatten().map(move |jar| (*folder, jar))
    });
    listed
        .chain([(LIBRARIES_DIR, &content["mainJar"])])
        .filter(|(_, jar)| is_local(jar))
        .filter_map(|(folder, jar)| {
            safe_join(&instance_dir.join(folder), jar["MMC-filename"].as_str()?).ok()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn jars_become_components_and_leave_with_them() {
        let tmp = TempDir::new().expect("temp dir");
        let (dir, jar) = (tmp.path(), tmp.path().join("OptiFine.jar"));
        fs::write(&jar, b"optifine").expect("jar");
        let mut settings = InstanceSettings::default();
        for usage in [JarUse::InsideGame, JarUse::Agent, JarUse::InsteadOfGame, JarUse::Agent] {
            settings.add_jar(dir, &jar, "OptiFine", usage).expect("add");
        }
        let components = settings.components(dir);
        let uses: Vec<_> = components.iter().map(|component| component.jar).collect();
        let expected = [JarUse::InsideGame, JarUse::Agent, JarUse::InsteadOfGame].map(Some);
        assert_eq!(uses, expected);

        let file = |ix: usize| components[ix].patch.file.clone();
        set_agent_argument(dir, &file(1), "https://example.org").expect("argument");
        assert_eq!(settings.components(dir)[1].argument, "https://example.org");
        // The agent's JAR is the same file as the one that replaces the game's.
        assert_eq!(settings.remove_component(dir, &file(1)).len(), 1);
        assert_eq!(settings.remove_component(dir, &file(2)).len(), 2);
        assert_eq!(settings.patches.len(), 1);
    }

    #[test]
    fn broken_files_are_marked() {
        let tmp = TempDir::new().expect("temp dir");
        let mut settings = InstanceSettings::default();
        settings.put_component(tmp.path(), "a", "A", br#"{"version": "2"}"#).expect("put");
        settings.put_component(tmp.path(), "b", "B", b"{").expect("put");
        settings.put_component(tmp.path(), "a", "A2", br#"{"version": "3"}"#).expect("put");
        let components = settings.components(tmp.path());
        assert_eq!(components.len(), 2);
        assert_eq!((components[0].patch.name.as_str(), components[0].broken), ("A2", false));
        assert_eq!(components[0].version.as_deref(), Some("3"));
        assert!(components[1].broken);
        assert!(settings.put_component(tmp.path(), "../x", "X", b"{}").is_err());
    }
}
