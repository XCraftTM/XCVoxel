use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use xcvoxel_net::NetClient;

use crate::error::{MetaError, MetaResult};
use crate::rules::{Rule, RuleContext, rules_match};

pub const MOJANG_VERSION_MANIFEST_V2: &str =
    "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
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

    /// Resolve all enabled JVM arguments for the given rule context.
    pub fn resolve_jvm_args(&self, ctx: &RuleContext) -> Vec<String> {
        let Some(args) = &self.arguments else {
            return default_legacy_jvm_args(ctx);
        };
        if args.jvm.is_empty() {
            return default_legacy_jvm_args(ctx);
        }
        resolve_argument_entries(&args.jvm, ctx)
    }

    /// Resolve all enabled game arguments (supporting both modern `arguments.game` and legacy
    /// `minecraftArguments` strings).
    pub fn resolve_game_args(&self, ctx: &RuleContext) -> Vec<String> {
        if let Some(args) = &self.arguments
            && !args.game.is_empty()
        {
            return resolve_argument_entries(&args.game, ctx);
        }
        if let Some(legacy) = &self.minecraft_arguments {
            return legacy.split_whitespace().map(str::to_string).collect();
        }
        Vec::new()
    }
}

fn default_legacy_jvm_args(ctx: &RuleContext) -> Vec<String> {
    let mut args = Vec::new();
    if ctx.os == crate::rules::OsKind::Osx {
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

fn resolve_argument_entries(entries: &[ArgumentEntry], ctx: &RuleContext) -> Vec<String> {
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

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Library {
    pub name: String,
    pub downloads: Option<LibraryDownloads>,
    pub natives: Option<HashMap<String, String>>,
    #[serde(default)]
    pub rules: Vec<Rule>,
    pub extract: Option<ExtractRule>,
    pub url: Option<String>,
}

impl Library {
    pub fn is_allowed(&self, ctx: &RuleContext) -> bool {
        rules_match(&self.rules, ctx)
    }

    pub fn primary_artifact(&self) -> Option<&LibraryArtifact> {
        self.downloads.as_ref()?.artifact.as_ref()
    }

    /// Return the legacy `classifiers` native artifact when `natives` specifies one for `ctx.os`.
    pub fn legacy_native_artifact(&self, ctx: &RuleContext) -> Option<&LibraryArtifact> {
        let natives = self.natives.as_ref()?;
        let template = natives.get(ctx.os.mojang_name())?;
        let classifier = template.replace("${arch}", ctx.arch.bits_str());
        self.downloads.as_ref()?.classifiers.get(&classifier)
    }

    /// True when this Maven coordinate represents a modern (1.19+/26.x) separate natives JAR
    /// such as `org.lwjgl:lwjgl:3.3.3:natives-windows`.
    pub fn is_modern_natives_jar(&self) -> bool {
        self.name.split(':').nth(3).is_some_and(|classifier| classifier.starts_with("natives-"))
    }

    /// Derive a Maven repository relative path from `group:artifact:version[:classifier]`.
    pub fn maven_relative_path(&self) -> Option<String> {
        let parts: Vec<&str> = self.name.split(':').collect();
        if parts.len() < 3 {
            return None;
        }
        let group_path = parts[0].replace('.', "/");
        let artifact = parts[1];
        let version = parts[2];
        let filename = if let Some(classifier) = parts.get(3) {
            format!("{artifact}-{version}-{classifier}.jar")
        } else {
            format!("{artifact}-{version}.jar")
        };
        Some(format!("{group_path}/{artifact}/{version}/{filename}"))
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
    pub path: Option<String>,
    pub sha1: String,
    pub size: u64,
    pub url: String,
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
    use crate::rules::{ArchKind, OsKind};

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
        let jvm_args = details.resolve_jvm_args(&win_ctx);
        assert!(jvm_args.contains(&"--enable-native-access=ALL-UNNAMED".to_string()));
        assert!(jvm_args.contains(&"-XX:StackShadowPages=32".to_string()));
        assert!(!jvm_args.contains(&"-XstartOnFirstThread".to_string()));

        let game_args = details.resolve_game_args(&win_ctx);
        assert_eq!(
            game_args,
            vec!["--username", "${auth_player_name}", "--version", "${version_name}"]
        );

        assert!(details.libraries[0].is_allowed(&win_ctx));
        assert!(details.libraries[0].is_modern_natives_jar());
    }
}
