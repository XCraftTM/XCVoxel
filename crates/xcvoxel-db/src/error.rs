use std::path::PathBuf;
use thiserror::Error;

/// How the error says that this version is too old for the data.
pub const NEWER_DATA: &str = "a newer version of XCVoxel was used with this data";

pub type DbResult<T> = Result<T, DbError>;

#[derive(Debug, Error)]
pub enum DbError {
    #[error("failed to create database parent directory at {path}: {source}")]
    CreateDir {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("{NEWER_DATA}")]
    Newer,

    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}
