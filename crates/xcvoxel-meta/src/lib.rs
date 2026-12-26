//! Minecraft version metadata, mod loader profiles, and the launch profile built from both.

pub mod error;
pub mod installer;
pub mod libraries;
pub mod loaders;
pub mod maven;
pub mod mojang;
pub mod profile;
pub mod rules;

pub use error::{MetaError, MetaResult};
pub use installer::{InstallProfile, InstallerRun, LoaderInstaller, run_java};
pub use libraries::library_downloads;
pub use loaders::{
    LWJGL2_UID, LWJGL3_UID, LoaderBundle, LoaderVersion, MINECRAFT_UID, PrismVersion,
    fetch_component, fetch_loader, loader_versions, lwjgl_uid, lwjgl_version, preferred_version,
    prism_versions, supported_versions,
};
pub use maven::MavenCoord;
pub use mojang::{
    ArgumentEntry, Arguments, AssetIndex, AssetIndexRef, AssetObject, DownloadArtifact,
    ExtractRule, JavaVersionRef, LatestVersions, Library, LibraryArtifact, LibraryDownloads,
    LibraryFile, LoggingClient, LoggingConfig, LoggingFile, MOJANG_VERSION_MANIFEST_V2,
    MojangMetaClient, StringOrVec, VersionDetails, VersionDownloads, VersionManifestV2,
    VersionSummary,
};
pub use profile::{AgentLibrary, ComponentPatch, LaunchProfile, TRAIT_LEGACY_FML};
pub use rules::{ArchKind, OsKind, OsRule, Rule, RuleAction, RuleContext, rules_match};
