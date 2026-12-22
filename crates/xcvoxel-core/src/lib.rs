//! Headless core domain models, configuration, paths, themes, locales, and version logic.

pub mod config;
pub mod error;
pub mod locale;
pub mod model;
pub mod paths;
pub mod theme;
pub mod version;

pub use config::{LauncherConfig, UiDensity};
pub use error::{CoreError, CoreResult};
pub use locale::{LocaleCatalog, LocaleRegistry};
pub use model::{
    BUNDLED_INSTANCE_ICONS, ContentType, DEFAULT_GROUP_NAME, GraphicsBackend, InstanceGroupRecord,
    InstanceRecord, LoaderKind, StoreConfigRecord, StoreKind, StoreTrustTier,
};
pub use paths::{LauncherPaths, safe_join, write_file_atomic};
pub use theme::{RgbaColor, ThemeColors, ThemeManifest, ThemeRegistry, ThemeShape};
pub use version::McVersion;
