//! Mojang Piston Meta v2 models, rule evaluator, and offline-resilient version resolver.

pub mod error;
pub mod mojang;
pub mod rules;

pub use error::{MetaError, MetaResult};
pub use mojang::{
    ArgumentEntry, Arguments, AssetIndex, AssetIndexRef, AssetObject, DownloadArtifact,
    ExtractRule, JavaVersionRef, LatestVersions, Library, LibraryArtifact, LibraryDownloads,
    LoggingClient, LoggingConfig, LoggingFile, MOJANG_VERSION_MANIFEST_V2, MojangMetaClient,
    StringOrVec, VersionDetails, VersionDownloads, VersionManifestV2, VersionSummary,
};
pub use rules::{ArchKind, OsKind, OsRule, Rule, RuleAction, RuleContext, rules_match};
