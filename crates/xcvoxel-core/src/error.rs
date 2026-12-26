use std::path::PathBuf;
use thiserror::Error;

pub type CoreResult<T> = Result<T, CoreError>;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to parse TOML at {path}: {source}")]
    TomlParse {
        path: PathBuf,
        #[source]
        source: Box<toml::de::Error>,
    },

    #[error("failed to serialize TOML: {0}")]
    TomlSerialize(#[from] toml::ser::Error),

    #[error("invalid hex color '{value}': expected #RRGGBB or #RRGGBBAA")]
    InvalidHexColor { value: String },

    #[error("invalid Minecraft version string: '{0}'")]
    InvalidVersion(String),

    #[error("could not determine standard OS data directory")]
    MissingDataDir,

    #[error("problem with archive {path}: {message}")]
    Archive { path: PathBuf, message: String },

    #[error("unsafe path rejected: {0}")]
    UnsafePath(String),
}

impl CoreError {
    /// Say which file could not be read as TOML.
    pub fn toml(path: impl Into<PathBuf>) -> impl FnOnce(toml::de::Error) -> Self {
        let path = path.into();
        move |source| Self::TomlParse { path, source: Box::new(source) }
    }
}
