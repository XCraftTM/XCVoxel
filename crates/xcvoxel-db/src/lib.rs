//! SQLite persistence layer for instances, modular store configs, playtime, and HTTP metadata cache.

pub mod error;
pub mod migrations;
pub mod repo;

pub use error::{DbError, DbResult};
pub use repo::{Database, HttpCacheEntry};
