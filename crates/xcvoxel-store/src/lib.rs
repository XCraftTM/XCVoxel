//! The common contract of all content stores, and everything built on top of it: search across
//! stores, dependency resolution, installation, updates and modpack plans.

pub mod error;
pub mod install;
pub mod manual;
pub mod model;
pub mod provider;
pub mod registry;
pub mod resolve;
pub mod update;

pub use async_trait::async_trait;
pub use error::{StoreError, StoreResult, TOO_MANY_REQUESTS};
pub use install::{
    InstallReport, InstanceDirs, LeftOut, Misfit, download_main_file, go_back, install_items,
    tracked_file,
};
pub use manual::{ManualDownload, find_downloaded, import_downloaded};
pub use model::{
    Category, Creator, DependencyFilter, DependencyFilterKind, DependencyKind, FileSource,
    FilterGroup, FilterKind, FormattedText, GalleryImage, LinkKind, LocalFile, ManualReason,
    PackArchive, PackFile, PackPlan, PackSource, ProjectDetails, ProjectSummary, ReleaseChannel,
    SearchPage, SearchQuery, Side, SortBy, Target, Version, VersionDependency, VersionFile,
};
pub use provider::{StoreCapabilities, StoreInfo, StoreProvider};
pub use registry::{EXTERNAL, SearchHit, StoreRegistry, StoreSearchResult, UnifiedSearch};
pub use resolve::{InstallPlan, PlannedItem, Unresolved, plan_install, plan_missing_mods};
pub use update::{
    ContentUpdates, UpdateCandidate, complete_origins, find_updates, find_updates_with_channel,
};
