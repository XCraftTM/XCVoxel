use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use xcvoxel_net::NetClient;

use crate::error::{MetaError, MetaResult};
use crate::maven::MavenCoord;
use crate::rules::{Rule, RuleContext, rules_match};

pub const MOJANG_VERSION_MANIFEST_V2: &str =
    "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
pub const MOJANG_LIBRARIES_BASE: &str = "https://libraries.minecraft.net";
pub const MOJANG_RESOURCES_BASE: &str = "https://resources.download.minecraft.net";

const MANIFEST_TTL_SECS: i64 = 10 * 60;
const IMMUTABLE_META_TTL_SECS: i64 = 30 * 24 * 60 * 60;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct VersionManifestV2 {
    pub latest: LatestVersions,
    pub versions: Vec<VersionSummary>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LatestVersions {
    pub release: String,
    pub snapshot: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionSummary {
    pub id: String,
    #[serde(rename = "type")]
    pub version_type: String,
    pub url: String,
    pub time: String,
    pub release_time: String,
    pub sha1: String,
    #[serde(default)]
    pub compliance_level: u32,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionDetails {
    pub id: String,
    #[serde(rename = "type")]
    pub version_type: String,
    pub main_class: String,
    pub arguments: Option<Arguments>,
    pub minecraft_arguments: Option<String>,
    pub asset_index: AssetIndexRef,
    pub assets: String,
    pub downloads: VersionDownloads,
    pub java_version: Option<JavaVersionRef>,
    #[serde(default)]
    pub libraries: Vec<Library>,
    pub logging: Option<LoggingConfig>,
}

impl VersionDetails {
    /// Required Java major version reported by Mojang, falling back to `McVersion` heuristics.
    pub fn required_java_major(&self) -> u32 {
        if let Some(jv) = &self.java_version {
            return jv.major_version;
        }
        self.id.parse::<xcvoxel_core::McVersion>().map(|v| v.recommended_java_major()).unwrap_or(21)
    }
}

/// Arguments for versions that do not name their own. Only LWJGL 3, which some loaders bring to
/// them, needs the first thread on macOS. LWJGL 2 shows no window there.
pub(crate) fn default_legacy_jvm_args(ctx: &RuleContext, has_lwjgl3: bool) -> Vec<String> {
    let mut args = Vec::new();
    if ctx.os == crate::rules::OsKind::Osx && has_lwjgl3 {
        args.push("-XstartOnFirstThread".to_string());
    }
    if ctx.os == crate::rules::OsKind::Windows {
        args.push("-XX:HeapDumpPath=MojangTricksIntelDriversForPerformance_javaw.exe_minecraft.exe.heapdump".to_string());
    }
    args.push("-Djava.library.path=${natives_directory}".to_string());
    args.push("-cp".to_string());
    args.push("${classpath}".to_string());
    args
}

pub(crate) fn resolve_argument_entries(
    entries: &[ArgumentEntry],
    ctx: &RuleContext,
) -> Vec<String> {
    let mut out = Vec::new();
    for entry in entries {
        match entry {
            ArgumentEntry::Simple(value) => out.push(value.clone()),
            ArgumentEntry::Conditional { rules, value } => {
                if rules_match(rules, ctx) {
                    value.extend_into(&mut out);
                }
            }
        }
    }
    out
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Arguments {
    #[serde(default)]
    pub game: Vec<ArgumentEntry>,
    #[serde(default)]
    pub jvm: Vec<ArgumentEntry>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum ArgumentEntry {
    Simple(String),
    Conditional {
        #[serde(default)]
        rules: Vec<Rule>,
        value: StringOrVec,
    },
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum StringOrVec {
    Single(String),
    Many(Vec<String>),
}

impl StringOrVec {
    pub fn extend_into(&self, target: &mut Vec<String>) {
        match self {
            Self::Single(s) => target.push(s.clone()),
            Self::Many(list) => target.extend(list.iter().cloned()),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetIndexRef {
    pub id: String,
    pub sha1: String,
    pub size: u64,
    #[serde(default)]
    pub total_size: u64,
    pub url: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct VersionDownloads {
    pub client: DownloadArtifact,
    pub client_mappings: Option<DownloadArtifact>,
    pub server: Option<DownloadArtifact>,
    pub server_mappings: Option<DownloadArtifact>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DownloadArtifact {
    pub sha1: String,
    pub size: u64,
    pub url: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JavaVersionRef {
    pub component: String,
    pub major_version: u32,
}

/// A Maven library. Mojang lists exact files in `downloads`; loaders usually only name a
/// repository in `url`, sometimes with checksums next to it.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Library {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downloads: Option<LibraryDownloads>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub natives: Option<HashMap<String, String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<Rule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extract: Option<ExtractRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha1: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, rename = "MMC-absoluteUrl", skip_serializing_if = "Option::is_none")]
    pub absolute_url: Option<String>,
    /// `local`: the file lies in the instance's own `libraries` folder.
    #[serde(default, rename = "MMC-hint", skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(default, rename = "MMC-filename", skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
}

/// One file a library needs, resolved for the current platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryFile {
    /// Path below the libraries folder.
    pub path: String,
    /// `None` when the file does not come from the network (made by an installer).
    pub url: Option<String>,
    pub sha1: Option<String>,
    pub sha256: Option<String>,
    pub size: Option<u64>,
}

impl Library {
    pub fn is_allowed(&self, ctx: &RuleContext) -> bool {
        rules_match(&self.rules, ctx)
    }

    /// The file lies next to the instance and is never downloaded.
    pub fn is_local(&self) -> bool {
        self.hint.as_deref() == Some("local")
    }

    /// The JAR for the class path. `None` for entries that only carry natives.
    pub fn class_path_file(&self) -> Option<LibraryFile> {
        let coord = MavenCoord::parse(&self.name)?;
        if let Some(downloads) = &self.downloads {
            if let Some(artifact) = &downloads.artifact {
                return Some(artifact.to_file(&coord));
            }
            if !downloads.classifiers.is_empty() {
                return None;
            }
        }
        if self.natives.is_some() {
            return None;
        }
        Some(self.repository_file(&coord))
    }

    /// The natives archive for the current platform in the format used before Minecraft 1.19.
    pub fn natives_file(&self, ctx: &RuleContext) -> Option<LibraryFile> {
        let natives = self.natives.as_ref()?;
        let template = natives
            .get(&format!("{}-{}", ctx.os.mojang_name(), ctx.arch.mojang_name()))
            .or_else(|| natives.get(ctx.os.mojang_name()))?;
        let classifier = template.replace("${arch}", ctx.arch.bits_str());
        let coord = MavenCoord::parse(&self.name)?.with_classifier(classifier.clone());
        match &self.downloads {
            Some(downloads) => {
                downloads.classifiers.get(&classifier).map(|artifact| artifact.to_file(&coord))
            }
            None => Some(LibraryFile {
                sha1: None,
                sha256: None,
                size: None,
                ..self.repository_file(&coord)
            }),
        }
    }

    fn repository_file(&self, coord: &MavenCoord) -> LibraryFile {
        let path = coord.path();
        let url = self.absolute_url.clone().unwrap_or_else(|| {
            let base = self.url.as_deref().filter(|url| !url.is_empty());
            // Some old profiles still name repositories that only answer over HTTPS now.
            let base = base.unwrap_or(MOJANG_LIBRARIES_BASE).trim_end_matches('/');
            format!("{base}/{path}")
        });
        LibraryFile {
            path,
            url: Some(url),
            sha1: self.sha1.clone(),
            sha256: self.sha256.clone(),
            size: self.size,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct LibraryDownloads {
    pub artifact: Option<LibraryArtifact>,
    #[serde(default)]
    pub classifiers: HashMap<String, LibraryArtifact>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LibraryArtifact {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default)]
    pub sha1: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub url: String,
}

impl LibraryArtifact {
    fn to_file(&self, coord: &MavenCoord) -> LibraryFile {
        let given = |text: &String| Some(text.clone()).filter(|text| !text.is_empty());
        LibraryFile {
            path: self.path.clone().unwrap_or_else(|| coord.path()),
            url: given(&self.url),
            sha1: given(&self.sha1),
            sha256: None,
            size: Some(self.size).filter(|size| *size > 0),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ExtractRule {
    #[serde(default)]
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LoggingConfig {
    pub client: Option<LoggingClient>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LoggingClient {
    pub argument: String,
    pub file: LoggingFile,
    #[serde(rename = "type")]
    pub kind: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LoggingFile {
    pub id: String,
    pub sha1: String,
    pub size: u64,
    pub url: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AssetIndex {
    pub objects: HashMap<String, AssetObject>,
    #[serde(default)]
    pub map_to_resources: bool,
    #[serde(default, rename = "virtual")]
    pub virtual_index: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AssetObject {
    pub hash: String,
    pub size: u64,
}

impl AssetObject {
    pub fn prefix(&self) -> &str {
        self.hash.get(..2).unwrap_or("00")
    }

    pub fn relative_object_path(&self) -> String {
        format!("objects/{}/{}", self.prefix(), self.hash)
    }

    pub fn download_url(&self) -> String {
        format!("{MOJANG_RESOURCES_BASE}/{}/{}", self.prefix(), self.hash)
    }
}

/// High-level client for Mojang Piston Meta v2 with offline-capable caching.
#[derive(Debug, Default, Clone)]
pub struct MojangMetaClient;

impl MojangMetaClient {
    pub fn new() -> Self {
        Self
    }

    pub async fn fetch_manifest(&self, net: &NetClient) -> MetaResult<VersionManifestV2> {
        net.get_json_cached(MOJANG_VERSION_MANIFEST_V2, MANIFEST_TTL_SECS, None)
            .await
            .map_err(MetaError::from)
    }

    pub async fn fetch_version_details(
        &self,
        net: &NetClient,
        version_id: &str,
    ) -> MetaResult<VersionDetails> {
        let manifest = self.fetch_manifest(net).await?;
        let summary = manifest
            .versions
            .iter()
            .find(|v| v.id == version_id)
            .ok_or_else(|| MetaError::VersionNotFound(version_id.to_string()))?;

        self.fetch_version_details_from_summary(net, summary).await
    }

    pub async fn fetch_version_details_from_summary(
        &self,
        net: &NetClient,
        summary: &VersionSummary,
    ) -> MetaResult<VersionDetails> {
        net.get_json_cached(&summary.url, IMMUTABLE_META_TTL_SECS, Some(&summary.sha1))
            .await
            .map_err(MetaError::from)
    }

    pub async fn fetch_asset_index(
        &self,
        net: &NetClient,
        index_ref: &AssetIndexRef,
    ) -> MetaResult<AssetIndex> {
        net.get_json_cached(&index_ref.url, IMMUTABLE_META_TTL_SECS, Some(&index_ref.sha1))
            .await
            .map_err(MetaError::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::LaunchProfile;
    use crate::rules::{ArchKind, OsKind};

    fn context(os: OsKind, arch: ArchKind) -> RuleContext {
        RuleContext { os, arch, os_version: "10.0".into(), features: HashMap::new() }
    }

    #[test]
    fn loader_style_libraries_resolve_to_repository_files() {
        let plain: Library = serde_json::from_str(
            r#"{"name": "net.fabricmc:fabric-loader:0.20.1", "url": "https://maven.fabricmc.net/",
                "sha1": "ab", "size": 5}"#,
        )
        .expect("library");
        let file = plain.class_path_file().expect("file");
        assert_eq!(
            file.url.as_deref(),
            Some(
                "https://maven.fabricmc.net/net/fabricmc/fabric-loader/0.20.1/fabric-loader-0.20.1.jar"
            )
        );
        assert_eq!((file.sha1.as_deref(), file.size), (Some("ab"), Some(5)));

        let natives: Library = serde_json::from_str(
            r#"{"name": "org.lwjgl.lwjgl:lwjgl-platform:2.9.4", "url": "https://maven.example.org/",
                "natives": {"windows": "natives-windows-${arch}"}}"#,
        )
        .expect("library");
        assert!(natives.class_path_file().is_none());
        let file = natives.natives_file(&context(OsKind::Windows, ArchKind::X64)).expect("natives");
        assert!(file.path.ends_with("lwjgl-platform-2.9.4-natives-windows-64.jar"));
        assert!(natives.natives_file(&context(OsKind::Linux, ArchKind::X64)).is_none());

        let made_by_installer: Library = serde_json::from_str(
            r#"{"name": "net.minecraftforge:forge:1:client",
                "downloads": {"artifact": {"path": "a/b.jar", "url": "", "sha1": "cd", "size": 1}}}"#,
        )
        .expect("library");
        assert_eq!(made_by_installer.class_path_file().expect("file").url, None);
    }

    #[test]
    fn parses_mc_26_4_1_jvm_arguments_and_java_25_requirement() {
        let sample = r#"{
            "id": "26.4.1",
            "type": "release",
            "mainClass": "net.minecraft.client.main.Main",
            "assets": "26",
            "assetIndex": {
                "id": "26",
                "sha1": "0123456789abcdef0123456789abcdef01234567",
                "size": 1024,
                "totalSize": 4096,
                "url": "https://piston-meta.mojang.com/v1/packages/0123/26.json"
            },
            "downloads": {
                "client": {
                    "sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "size": 25000000,
                    "url": "https://piston-data.mojang.com/v1/objects/aaaa/client.jar"
                }
            },
            "javaVersion": {
                "component": "java-runtime-epsilon",
                "majorVersion": 25
            },
            "arguments": {
                "game": [
                    "--username", "${auth_player_name}",
                    "--version", "${version_name}",
                    {
                        "rules": [{ "action": "allow", "features": { "has_quick_plays_support": true } }],
                        "value": ["--quickPlayPath", "${quickPlayPath}"]
                    }
                ],
                "jvm": [
                    {
                        "rules": [{ "action": "allow", "os": { "name": "osx" } }],
                        "value": "-XstartOnFirstThread"
                    },
                    "--enable-native-access=ALL-UNNAMED",
                    "-XX:StackShadowPages=32",
                    "-Djava.library.path=${natives_directory}",
                    "-cp",
                    "${classpath}"
                ]
            },
            "libraries": [
                {
                    "name": "org.lwjgl:lwjgl:3.3.3:natives-windows",
                    "rules": [{ "action": "allow", "os": { "name": "windows" } }],
                    "downloads": {
                        "artifact": {
                            "path": "org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-windows.jar",
                            "sha1": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                            "size": 12345,
                            "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-windows.jar"
                        }
                    }
                }
            ]
        }"#;

        let details: VersionDetails = serde_json::from_str(sample).expect("parse 26.4.1 JSON");
        assert_eq!(details.required_java_major(), 25);

        let win_ctx = RuleContext {
            os: OsKind::Windows,
            arch: ArchKind::X64,
            os_version: "10.0".into(),
            features: HashMap::new(),
        };
        let profile = LaunchProfile::from_vanilla(&details);
        let jvm_args = profile.resolve_jvm_args(&win_ctx);
        assert!(jvm_args.contains(&"--enable-native-access=ALL-UNNAMED".to_string()));
        assert!(jvm_args.contains(&"-XX:StackShadowPages=32".to_string()));
        assert!(!jvm_args.contains(&"-XstartOnFirstThread".to_string()));

        let game_args = profile.resolve_game_args(&win_ctx);
        assert_eq!(
            game_args,
            vec!["--username", "${auth_player_name}", "--version", "${version_name}"]
        );

        assert!(details.libraries[0].is_allowed(&win_ctx));
    }
}
