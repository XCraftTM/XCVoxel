//! Headless core domain models, configuration, paths, themes, locales, and version logic.

pub mod archive;
pub mod config;
pub mod error;
pub mod instance_dir;
pub mod locale;
pub mod model;
pub mod options;
pub mod parallel;
pub mod paths;
pub mod sync;
pub mod theme;
pub mod time;
pub mod version;

pub use archive::{ZipBuilder, ZipReader, list_files};
pub use config::{
    CardsConfig, ContentSort, DiscoverConfig, LauncherConfig, LibraryLayout, LibrarySort,
    ModUpdateChannel, Motion, PlaytimeConfig, ProxyConfig, ProxyKind, ScreenshotGroups,
    ScreenshotOrder, ScreenshotUploadConfig, ScreenshotUploadKind, ScreenshotsConfig, SurfaceStyle,
    ThemeOverrides, TrayMode, UiDensity, UpdateChannel, WindowConfig, save_toml,
};
pub use error::{CoreError, CoreResult};
pub use instance_dir::{
    ContentFolder, InstanceOverview, Screenshot, copy_game_dir, copy_game_dir_filtered,
    copy_game_dir_selected,
};
pub use locale::{LocaleCatalog, LocaleRegistry};
pub use model::{
    ContentType, DEFAULT_GROUP_NAME, GraphicsBackend, InstanceGroupRecord, InstanceRecord,
    JvmPreset, LoaderKind, PlaySession, StoreConfigRecord, StoreKind, StoreTrustTier,
};
pub use options::{
    ArgumentOptions, GameOptions, JavaOptions, LaunchCommands, LinuxOptions, LogOptions,
    MemoryOptions, OptionGroup, OwnOptions, TweakOptions, WindowMode, WindowOptions,
};
pub use parallel::in_parallel;
pub use paths::{
    LauncherPaths, clean_file_name, is_flatpak, safe_join, user_data_dir, write_file_atomic,
};
pub use sync::{
    DEFAULT_SYNC_PROFILE_ID, InstanceSyncConfig, InstanceSyncMode, KNOWN_CLIENT_CONFIGS,
    KnownClientConfig, LocalSyncConfig, OptionsSyncCategories, POPULAR_CUSTOM_PATHS, SyncProfile,
    is_portable_name, known_client_config, normalize_config_path, normalize_game_path,
    profile_slug,
};
pub use theme::{
    ACCENT_PRESETS, RgbaColor, SURFACE_PRESETS, ThemeColors, ThemeManifest, ThemeRegistry,
    ThemeShape,
};
pub use time::{
    day_starts, local_time, month_starts, parse_local_time, parse_rfc3339, unix_now, utc_time,
};
pub use version::McVersion;
