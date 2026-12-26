//! Clients for the stores XCVoxel ships with, and for the open protocols external stores use.

mod api;
mod atlauncher;
mod curseforge;
mod ftb;
mod github;
mod modrinth;
mod setup;
mod technic;
pub mod xcstore;

pub use curseforge::GAME_ID as CURSEFORGE_GAME_ID;
pub use setup::{
    AuthMethod, SecretNeed, StoreOptions, build_store, icon_url, probe_store, secret_need,
    store_options,
};
