//! Everything the launcher can do, without a user interface. The desktop app and the command
//! line both use [`Launcher`].

mod components;
pub mod content;
mod culprit;
pub mod default_skins;
mod deletion;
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
mod render;
pub mod request;
pub mod self_update;
mod shortcuts;
pub mod single;
pub mod skins;
pub mod storage;
pub mod stores;
pub mod system;
mod unfinished;

pub use components::{Part, part_of};
pub use culprit::{CulpritSearch, CulpritStep};
pub use deletion::Deletion;
pub use diagnosis::{Change, Diagnosis, Fact, LogToRead, ModChange, Reason, Suspect};
pub use error::{AppError, AppResult, IN_USE};
pub use game_pictures::GamePicture;
pub use games::LaunchRequest;
pub use instances::NewInstance;
pub use launcher::Launcher;
pub use links::StoreLinks;
pub use packs::PackOptions;
pub use project_facts::{Repository, SecurityCheck, SecurityResult};
pub use render::{render_player, scaled};
pub use request::{OpenTarget, StartRequest, project_of_page};
pub use self_update::{NewVersion, VERSION};
pub use shortcuts::{HAS_SHORTCUTS, ShortcutPlace};
pub use skins::SavedSkin;
pub use xcvoxel_update::Restart;
