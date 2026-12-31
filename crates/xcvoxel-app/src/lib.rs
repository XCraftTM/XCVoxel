//! Everything the launcher can do, without a user interface. The desktop app and the command
//! line both use [`Launcher`].

mod assistants;
mod busy;
mod command_line;
mod components;
pub mod content;
mod culprit;
pub mod default_skins;
mod deletion;
pub mod device_sync;
mod diagnosis;
pub mod error;
mod game_pictures;
pub mod games;
pub mod images;
pub mod instances;
pub mod launcher;
pub mod links;
mod optifine;
pub mod packs;
pub mod plugins;
mod project_facts;
mod reload;
mod render;
pub mod request;
pub mod screenshots;
pub mod self_update;
mod shortcuts;
pub mod single;
pub mod skins;
pub mod storage;
pub mod stores;
pub mod sync;
mod sync_files;
pub mod system;
mod unfinished;
mod worlds;

pub use assistants::{Assistant, mcp_entry};
pub use busy::{InstanceGuard, UsedElsewhere};
pub use command_line::{command_line, in_terminals, set_in_terminals};
pub use components::{Part, part_of};
pub use content::{DropImportReport, DroppedItem, classify_drop};
pub use culprit::{CulpritSearch, CulpritStep};
pub use deletion::Deletion;
pub use device_sync::DeviceSyncRun;
pub use diagnosis::{Change, Diagnosis, Fact, LogToRead, ModChange, Reason, Suspect};
pub use error::{AppError, AppResult, BUSY, IN_USE, RUNNING, SEARCHING};
pub use game_pictures::GamePicture;
pub use games::LaunchRequest;
pub use instances::{DuplicateGroup, DuplicateOptions, NewInstance, duplicate_entries};
pub use launcher::{Launcher, system_language};
pub use links::StoreLinks;
pub use packs::PackOptions;
pub use project_facts::{Repository, SecurityCheck, SecurityResult};
pub use reload::StoreSources;
pub use render::{render_player, render_player_posed, scaled};
pub use request::{OpenTarget, StartRequest, project_of_page};
pub use screenshots::GlobalScreenshot;
pub use self_update::{NewVersion, VERSION, current_build, display_version};
pub use shortcuts::ShortcutPlace;
pub use skins::SavedSkin;
pub use storage::{InstanceStorage, Removable};
pub use sync::{DetectedClientConfig, SyncProfileStats};
pub use xcvoxel_launch::SyncReport;
pub use xcvoxel_sync::{
    ConflictChoice, DetectedCloudFolder, DeviceSyncCategories, DeviceSyncConfig, KnownDevice,
    SyncBackendConfig, SyncBackupInfo, SyncConflict, SyncError, SyncProblem, SyncSummary,
    generate_passphrase,
};
pub use xcvoxel_update::{CurrentBuild, Restart, StagedUpdate};
