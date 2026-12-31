//! SQLite persistence layer for instances, modular store configs, playtime, and HTTP metadata cache.

pub mod error;
pub mod http_cache;
pub mod migrations;
pub mod repo;

pub use error::{DbError, DbResult};
pub use http_cache::{HttpCache, HttpCacheEntry};
pub use repo::Database;
