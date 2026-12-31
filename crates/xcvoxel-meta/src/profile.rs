//! Component patches and the launch profile they build up.
//!
//! A [`LaunchProfile`] starts as the plain Minecraft version and every component (LWJGL
//! override, mod loader, custom patch) is applied on top, in order. The JSON format of a
//! [`ComponentPatch`] accepts Mojang-style loader profiles as well as Prism-style components.

use std::collections::{BTreeSet, HashSet};

use serde::{Deserialize, Serialize};

use crate::error::{MetaError, MetaResult};
use crate::loaders::{LWJGL3_UID, lwjgl_uid};
use crate::maven::MavenCoord;
use crate::mojang::{
    ArgumentEntry, Arguments, AssetIndexRef, DownloadArtifact, JavaVersionRef, Library,
    VersionDetails, VersionDownloads, default_legacy_jvm_args, resolve_argument_entries,
};
use crate::rules::{ArchKind, OsKind, RuleContext};

const PLAYER_NAME: &str = "${auth_player_name}";

/// Trait of components whose Forge version needs extra files in the game's `lib` folder.
pub const TRAIT_LEGACY_FML: &str = "legacyFML";

/// A Java agent shipped by a component.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AgentLibrary {
    #[serde(flatten)]
    pub library: Library,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub argument: Option<String>,
}

/// Changes one component makes to the launch profile.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ComponentPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format_version: Option<u32>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub uid: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Identifier in Mojang-style profiles.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inherits_from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub main_class: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arguments: Option<Arguments>,
    /// Replaces the complete game argument string of older versions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minecraft_arguments: Option<String>,
    #[serde(rename = "+tweakers", skip_serializing_if = "Vec::is_empty")]
    pub add_tweakers: Vec<String>,
    #[serde(rename = "+jvmArgs", skip_serializing_if = "Vec::is_empty")]
    pub add_jvm_args: Vec<String>,
    #[serde(rename = "+traits", skip_serializing_if = "Vec::is_empty")]
    pub add_traits: Vec<String>,
    #[serde(rename = "+agents", skip_serializing_if = "Vec::is_empty")]
    pub add_agents: Vec<AgentLibrary>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub libraries: Vec<Library>,
    /// Older name for `libraries` in Prism-style patches.
    #[serde(rename = "+libraries", skip_serializing_if = "Vec::is_empty")]
    pub add_libraries: Vec<Library>,
    /// Takes the place of the game's own JAR if it is a local file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub main_jar: Option<Library>,
    /// Archives merged into the client JAR, used by Forge before Minecraft 1.6.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub jar_mods: Vec<Library>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub java_version: Option<JavaVersionRef>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub compatible_java_majors: Vec<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset_index: Option<AssetIndexRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub downloads: Option<VersionDownloads>,
}

impl ComponentPatch {
    pub fn parse(json: &[u8]) -> MetaResult<Self> {
        serde_json::from_slice(json).map_err(|err| MetaError::Parse(err.to_string()))
    }

    /// Complete profiles bring their own client JAR and libraries instead of extending Minecraft.
    fn is_standalone(&self) -> bool {
        self.inherits_from.is_none() && self.downloads.is_some()
    }
}

/// Everything needed to start the game, after all components have been applied.
#[derive(Debug, Clone)]
pub struct LaunchProfile {
    pub mc_version: String,
    pub version_type: String,
    pub main_class: String,
    pub jvm_args: Vec<ArgumentEntry>,
    pub game_args: Vec<ArgumentEntry>,
    pub legacy_game_args: Option<String>,
    pub tweakers: Vec<String>,
    pub extra_jvm_args: Vec<String>,
    pub libraries: Vec<Library>,
    pub main_jar: Option<Library>,
    pub jar_mods: Vec<Library>,
    pub agents: Vec<AgentLibrary>,
    pub traits: BTreeSet<String>,
    pub java_major: u32,
    pub java_component: Option<String>,
    pub client: DownloadArtifact,
    pub asset_index: AssetIndexRef,
}

impl LaunchProfile {
    pub fn from_vanilla(details: &VersionDetails) -> Self {
        let args = details.arguments.clone().unwrap_or_default();
        Self {
            mc_version: details.id.clone(),
            version_type: details.version_type.clone(),
            main_class: details.main_class.clone(),
            jvm_args: args.jvm,
            game_args: args.game,
            legacy_game_args: details.minecraft_arguments.clone(),
            tweakers: Vec::new(),
            extra_jvm_args: Vec::new(),
            libraries: details.libraries.clone(),
            main_jar: None,
            jar_mods: Vec::new(),
            agents: Vec::new(),
            traits: BTreeSet::new(),
            java_major: details.required_java_major(),
            java_component: details.java_version.as_ref().map(|jv| jv.component.clone()),
            client: details.downloads.client.clone(),
            asset_index: details.asset_index.clone(),
        }
    }

    /// Apply a component. Its libraries go first on the class path and replace other versions of
    /// the same library, exactly like the official launcher treats inherited profiles.
    pub fn apply(&mut self, patch: &ComponentPatch) {
        if patch.is_standalone() {
            self.libraries.clear();
            self.jvm_args.clear();
            self.game_args.clear();
        }
        if let Some(main_class) = &patch.main_class {
            self.main_class.clone_from(main_class);
        }
        if let Some(legacy) = &patch.minecraft_arguments {
            if legacy.contains(PLAYER_NAME) {
                self.game_args.clear();
            }
            self.legacy_game_args = Some(legacy.clone());
        }
        if let Some(arguments) = &patch.arguments {
            // Versions without structured arguments keep their built-in class path arguments.
            if self.jvm_args.is_empty() && !arguments_set_class_path(&arguments.jvm) {
                self.extra_jvm_args
                    .extend(resolve_argument_entries(&arguments.jvm, &RuleContext::current()));
            } else {
                self.jvm_args.extend(arguments.jvm.iter().cloned());
            }
            // A list that already logs the player in replaces the old argument string.
            if arguments_name_the_player(&arguments.game) {
                self.legacy_game_args = None;
                self.game_args.clear();
            }
            self.game_args.extend(arguments.game.iter().cloned());
        }
        self.tweakers.extend(patch.add_tweakers.iter().cloned());
        self.extra_jvm_args.extend(patch.add_jvm_args.iter().cloned());
        self.traits.extend(patch.add_traits.iter().cloned());
        self.agents.extend(patch.add_agents.iter().cloned());
        if let Some(jar) = patch.main_jar.as_ref().filter(|jar| jar.is_local()) {
            self.main_jar = Some(jar.clone());
        }
        self.jar_mods.extend(patch.jar_mods.iter().cloned());
        self.prepend_libraries(patch.libraries.iter().chain(&patch.add_libraries));

        if let Some(java) = &patch.java_version {
            self.java_major = java.major_version;
            self.java_component = Some(java.component.clone());
        } else if !patch.compatible_java_majors.is_empty()
            && !patch.compatible_java_majors.contains(&self.java_major)
            && let Some(best) = patch.compatible_java_majors.iter().max()
        {
            self.java_major = *best;
            self.java_component = None;
        }
        if let Some(index) = &patch.asset_index {
            self.asset_index = index.clone();
        }
        if let Some(downloads) = &patch.downloads {
            self.client = downloads.client.clone();
        }
    }

    /// Apply an LWJGL component: the whole LWJGL family is swapped, not merged.
    pub fn replace_lwjgl(&mut self, patch: &ComponentPatch) {
        self.libraries.retain(|lib| {
            MavenCoord::parse(&lib.name)
                .is_none_or(|c| c.group != "org.lwjgl" && c.group != "org.lwjgl.lwjgl")
        });
        self.apply(patch);
    }

    /// The processor the game has files for. Older versions know nothing of ARM, but Windows and
    /// macOS also run programs for Intel.
    pub fn arch(&self, system: &RuleContext) -> ArchKind {
        let names = match system.os {
            OsKind::Windows => ["windows-arm64"; 2],
            OsKind::Osx => ["macos-arm64", "osx-arm64"],
            OsKind::Linux => return system.arch,
        };
        let is_for_arm = |library: &Library| {
            let keys = library.natives.iter().flat_map(|natives| natives.keys());
            let mut texts = keys.chain([&library.name]);
            texts.any(|text| names.iter().any(|name| text.contains(name)))
        };
        let translated = system.arch == ArchKind::Arm64 && !self.libraries.iter().any(is_for_arm);
        if translated { ArchKind::X64 } else { system.arch }
    }

    fn prepend_libraries<'a>(&mut self, incoming: impl Iterator<Item = &'a Library>) {
        let incoming: Vec<Library> = incoming.cloned().collect();
        let mut keys = HashSet::new();
        for coord in incoming.iter().filter_map(|lib| MavenCoord::parse(&lib.name)) {
            // `asm-all` is the same library in one piece; Fabric refuses to start with both.
            if coord.group == "org.ow2.asm" && coord.artifact == "asm" {
                keys.insert("org.ow2.asm:asm-all".to_string());
            }
            keys.insert(coord.key());
        }
        self.libraries.retain(|lib| {
            MavenCoord::parse(&lib.name).is_none_or(|coord| {
                let plain = format!("{}:{}", coord.group, coord.artifact);
                !keys.contains(&coord.key()) && !keys.contains(&plain)
            })
        });
        self.libraries.splice(0..0, incoming);
    }

    pub fn resolve_jvm_args(&self, ctx: &RuleContext) -> Vec<String> {
        let mut args = self.extra_jvm_args.clone();
        if self.jvm_args.is_empty() {
            let has_lwjgl3 = lwjgl_uid(&self.libraries) == LWJGL3_UID;
            args.extend(default_legacy_jvm_args(ctx, has_lwjgl3));
        } else {
            args.extend(resolve_argument_entries(&self.jvm_args, ctx));
        }
        args
    }

    pub fn resolve_game_args(&self, ctx: &RuleContext) -> Vec<String> {
        let mut args: Vec<String> = self
            .legacy_game_args
            .as_ref()
            .map(|legacy| legacy.split_whitespace().map(str::to_string).collect())
            .unwrap_or_default();
        args.extend(resolve_argument_entries(&self.game_args, ctx));
        for tweaker in &self.tweakers {
            args.extend(["--tweakClass".to_string(), tweaker.clone()]);
        }
        args
    }
}

fn arguments_set_class_path(entries: &[ArgumentEntry]) -> bool {
    contains_argument(entries, "${classpath}")
}

fn arguments_name_the_player(entries: &[ArgumentEntry]) -> bool {
    contains_argument(entries, PLAYER_NAME)
}

fn contains_argument(entries: &[ArgumentEntry], wanted: &str) -> bool {
    entries.iter().any(|entry| matches!(entry, ArgumentEntry::Simple(value) if value == wanted))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loaders::lwjgl_version;

    fn vanilla(arguments: &str) -> VersionDetails {
        let json = format!(
            r#"{{
                "id": "1.20.1", "type": "release", "mainClass": "vanilla.Main", "assets": "5",
                "assetIndex": {{"id": "5", "sha1": "00", "size": 1, "url": "https://x/5.json"}},
                "downloads": {{"client": {{"sha1": "00", "size": 1, "url": "https://x/c.jar"}}}},
                "javaVersion": {{"component": "java-runtime-gamma", "majorVersion": 17}},
                "libraries": [
                    {{"name": "org.ow2.asm:asm:9.6"}},
                    {{"name": "org.lwjgl:lwjgl:3.3.1"}},
                    {{"name": "org.lwjgl:lwjgl:3.3.1:natives-windows"}}
                ],
                {arguments}
            }}"#
        );
        serde_json::from_str(&json).expect("vanilla json")
    }

    fn names(profile: &LaunchProfile) -> Vec<&str> {
        profile.libraries.iter().map(|lib| lib.name.as_str()).collect()
    }

    #[test]
    fn loader_libraries_come_first_and_replace_older_ones() {
        let mut profile = LaunchProfile::from_vanilla(&vanilla(
            r#""arguments": {"game": ["--demo"], "jvm": ["-cp", "${classpath}"]}"#,
        ));
        let fabric = ComponentPatch::parse(
            br#"{"id": "fabric", "inheritsFrom": "1.20.1", "mainClass": "Knot",
                 "arguments": {"game": [], "jvm": ["-Dfabric=1"]},
                 "libraries": [{"name": "org.ow2.asm:asm:9.8"}, {"name": "net.fabricmc:l:1"}]}"#,
        )
        .expect("patch");
        profile.apply(&fabric);
        assert_eq!(profile.main_class, "Knot");
        assert_eq!(
            names(&profile),
            [
                "org.ow2.asm:asm:9.8",
                "net.fabricmc:l:1",
                "org.lwjgl:lwjgl:3.3.1",
                "org.lwjgl:lwjgl:3.3.1:natives-windows"
            ]
        );
        let ctx = RuleContext::current();
        assert_eq!(profile.resolve_jvm_args(&ctx), ["-cp", "${classpath}", "-Dfabric=1"]);
        assert_eq!(profile.resolve_game_args(&ctx), ["--demo"]);
    }

    #[test]
    fn versions_without_files_for_arm_run_translated() {
        let system = |os, arch| RuleContext { os, arch, ..RuleContext::current() };
        let mut profile = LaunchProfile::from_vanilla(&vanilla(r#""arguments": {}"#));
        let mac = system(OsKind::Osx, ArchKind::Arm64);
        assert_eq!(profile.arch(&mac), ArchKind::X64);
        assert_eq!(profile.arch(&system(OsKind::Windows, ArchKind::Arm64)), ArchKind::X64);
        assert_eq!(profile.arch(&system(OsKind::Windows, ArchKind::X86)), ArchKind::X86);
        // Linux gets files from somewhere else.
        assert_eq!(profile.arch(&system(OsKind::Linux, ArchKind::Arm64)), ArchKind::Arm64);

        let patch = br#"{"libraries": [
            {"name": "org.lwjgl:lwjgl:3.2.1", "rules": [{"action": "allow", "os": {"name": "osx"}}]},
            {"name": "org.lwjgl:lwjgl:3.2.2", "natives": {"osx-arm64": "natives-osx-arm64"}}]}"#;
        profile.replace_lwjgl(&ComponentPatch::parse(patch).expect("patch"));
        assert_eq!(profile.arch(&mac), ArchKind::Arm64);
        let version = |os| lwjgl_version(&profile.libraries, &system(os, ArchKind::X64));
        assert_eq!(version(OsKind::Osx).as_deref(), Some("3.2.1"));
        assert_eq!(version(OsKind::Linux).as_deref(), Some("3.2.2"));
    }

    #[test]
    fn old_versions_keep_their_class_path_when_a_loader_adds_jvm_arguments() {
        let mut profile = LaunchProfile::from_vanilla(&vanilla(
            r#""minecraftArguments": "--username ${auth_player_name}""#,
        ));
        let patch = ComponentPatch::parse(
            br#"{"inheritsFrom": "1.7.10", "arguments": {"jvm": ["-Dfabric.gameVersion=1.7.10"]},
                 "+tweakers": ["LiteLoaderTweaker"]}"#,
        )
        .expect("patch");
        profile.apply(&patch);
        let ctx = RuleContext::current();
        let jvm = profile.resolve_jvm_args(&ctx);
        assert!(jvm.contains(&"-Dfabric.gameVersion=1.7.10".to_string()));
        assert!(jvm.contains(&"${classpath}".to_string()));
        assert_eq!(
            profile.resolve_game_args(&ctx),
            ["--username", "${auth_player_name}", "--tweakClass", "LiteLoaderTweaker"]
        );
    }

    #[test]
    fn only_lwjgl_3_runs_on_the_first_thread_of_a_mac() {
        let mac = RuleContext { os: OsKind::Osx, ..RuleContext::current() };
        let flag = "-XstartOnFirstThread".to_string();
        let mut profile = LaunchProfile::from_vanilla(&vanilla(r#""minecraftArguments": """#));
        assert!(profile.resolve_jvm_args(&mac).contains(&flag));
        let old = br#"{"libraries": [{"name": "org.lwjgl.lwjgl:lwjgl:2.9.4-nightly-20150209"}]}"#;
        profile.replace_lwjgl(&ComponentPatch::parse(old).expect("patch"));
        assert!(!profile.resolve_jvm_args(&mac).contains(&flag));
    }

    #[test]
    fn an_lwjgl_override_swaps_the_whole_family_even_for_older_versions() {
        let mut profile = LaunchProfile::from_vanilla(&vanilla(r#""minecraftArguments": """#));
        let patch = ComponentPatch::parse(
            br#"{"uid": "org.lwjgl3", "libraries": [{"name": "org.lwjgl:lwjgl:3.2.2"}]}"#,
        )
        .expect("patch");
        profile.replace_lwjgl(&patch);
        assert_eq!(names(&profile), ["org.lwjgl:lwjgl:3.2.2", "org.ow2.asm:asm:9.6"]);
    }

    #[test]
    fn standalone_profiles_replace_minecraft_libraries_and_java() {
        let mut profile = LaunchProfile::from_vanilla(&vanilla(r#""minecraftArguments": "a""#));
        let cleanroom = ComponentPatch::parse(
            br#"{"mainClass": "Foundation", "minecraftArguments": "--b",
                 "downloads": {"client": {"sha1": "11", "size": 2, "url": "https://x/d.jar"}},
                 "javaVersion": {"component": "java-runtime-epsilon", "majorVersion": 25},
                 "libraries": [{"name": "com.cleanroommc:cleanroom:1"}]}"#,
        )
        .expect("patch");
        profile.apply(&cleanroom);
        assert_eq!(names(&profile), ["com.cleanroommc:cleanroom:1"]);
        assert_eq!(profile.java_major, 25);
        assert_eq!(profile.client.sha1, "11");
    }
}
