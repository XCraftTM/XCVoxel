use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use toml::{Table, Value};
use tracing::warn;

use crate::error::{CoreError, CoreResult};
use crate::model::GraphicsBackend;
use crate::options::{GameOptions, MemoryOptions};
use crate::paths::write_file_atomic;

/// How much of the interface moves.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Motion {
    #[default]
    Full,
    /// Things fade in and out, but stay in their place.
    Less,
    None,
}

/// Global UI spacing and hit-target density preset.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiDensity {
    Compact,
    #[default]
    Default,
    Touch,
}

impl UiDensity {
    pub fn scale_factor(self) -> f32 {
        match self {
            Self::Compact => 0.90,
            Self::Default => 1.00,
            Self::Touch => 1.15,
        }
    }
}

/// How the library arranges instances inside a category.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LibraryLayout {
    #[default]
    Grid,
    List,
}

/// How instances inside each library category are ordered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LibrarySort {
    #[default]
    Manual,
    LastPlayed,
    Playtime,
    Name,
    McVersion,
}

/// How items in an instance's content tab (mods, packs, shaders) are ordered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentSort {
    #[default]
    Name,
    Enabled,
    Size,
    Modified,
    Source,
}

/// Minimum release stability accepted when checking for mod and pack updates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModUpdateChannel {
    #[default]
    Release,
    Beta,
    Alpha,
}

/// How the search in the stores looks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscoverConfig {
    pub per_page: usize,
    /// Rows or cards by type of content, where the user changed it.
    pub layouts: BTreeMap<String, LibraryLayout>,
    /// Filters for what the user never wants to see, such as telemetry.
    pub without: Vec<String>,
    /// Hide projects that are already installed in the target instance.
    pub hide_installed: bool,
    /// Continuously load more search results while scrolling instead of using pages.
    pub infinite_scroll: bool,
}

impl Default for DiscoverConfig {
    fn default() -> Self {
        Self {
            per_page: 20,
            layouts: BTreeMap::new(),
            without: Vec::new(),
            hide_installed: false,
            infinite_scroll: false,
        }
    }
}

/// What screenshots are put together by.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenshotGroups {
    Day,
    #[default]
    Month,
    Year,
    None,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenshotOrder {
    /// Newest first.
    #[default]
    Taken,
    Name,
    /// Largest first.
    Size,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScreenshotsConfig {
    pub groups: ScreenshotGroups,
    pub order: ScreenshotOrder,
    pub reversed: bool,
}

/// Optional screenshot upload service configured by the user.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenshotUploadKind {
    #[default]
    None,
    /// User-supplied ShareX / generic HTTP multipart POST endpoint.
    CustomHttp,
    /// ImgBB API using the user's own API key (stored in the OS keyring).
    ImgBb,
    /// Imgur API using the user's own Client-ID or token (stored in the OS keyring).
    Imgur,
}

/// Settings for direct screenshot uploads.
///
/// API keys and authorization tokens are NEVER written here — they live in the OS keyring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScreenshotUploadConfig {
    pub kind: ScreenshotUploadKind,
    /// Target URL when `kind == CustomHttp` (HTTPS required, except localhost).
    pub endpoint_url: String,
    /// Multipart form field name for the uploaded image (default `"file"`).
    pub field_name: String,
    /// Optional dot-separated JSON path to extract the uploaded URL (for example `"url"` or `"data.url"`).
    pub response_json_path: String,
    /// Optional HTTP header name for the keyring secret (default `"Authorization"`).
    pub auth_header_name: String,
}

impl Default for ScreenshotUploadConfig {
    fn default() -> Self {
        Self {
            kind: ScreenshotUploadKind::None,
            endpoint_url: String::new(),
            field_name: "file".to_string(),
            response_json_path: String::new(),
            auth_header_name: "Authorization".to_string(),
        }
    }
}

/// Cards next to a project, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CardsConfig {
    pub order: Vec<String>,
    pub hidden: Vec<String>,
}

/// What happens with the time spent in games.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaytimeConfig {
    pub record: bool,
    pub show: bool,
    /// Also show the time of all instances together.
    pub show_total: bool,
    pub in_hours: bool,
}

impl Default for PlaytimeConfig {
    fn default() -> Self {
        Self { record: true, show: true, show_total: true, in_hours: false }
    }
}

/// How background surfaces and borders relate to the chosen theme and accent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceStyle {
    /// Keep the selected theme's own surfaces.
    #[default]
    Theme,
    /// Tint the selected theme's surfaces and borders toward the active accent color.
    Tint,
    /// Build surfaces, borders and text around a user-chosen base color.
    Custom,
}

/// Optional color overrides applied on top of the selected theme.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeOverrides {
    /// Custom primary accent color (`#RRGGBB`). `None` uses the theme's own accent.
    pub accent: Option<String>,
    /// How background surfaces and borders are colored.
    pub surface_style: SurfaceStyle,
    /// Custom base background color (`#RRGGBB`) used when `surface_style == SurfaceStyle::Custom`.
    pub surface: Option<String>,
}

impl ThemeOverrides {
    /// Whether any color differs from the selected theme's defaults.
    pub fn is_customized(&self) -> bool {
        self.accent.is_some() || self.surface_style != SurfaceStyle::Theme
    }
}

/// Which kind of launcher releases to follow.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateChannel {
    #[default]
    Stable,
    Nightly,
}

/// Network proxy mode for launcher requests (and optionally launched Minecraft processes).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyKind {
    /// Follow OS / environment proxy configuration.
    #[default]
    System,
    /// Connect directly without any proxy.
    None,
    /// Route traffic through an HTTP/HTTPS proxy.
    Http,
    /// Route traffic (including DNS) through a SOCKS5 proxy.
    Socks5,
}

/// Network proxy configuration persisted in `config.toml`.
///
/// The optional proxy password is NEVER stored here — it lives exclusively in the OS keyring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProxyConfig {
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    pub username: String,
    /// Also pass matching JVM proxy flags to launched Minecraft processes.
    pub apply_to_minecraft: bool,
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            kind: ProxyKind::System,
            host: String::new(),
            port: 8080,
            username: String::new(),
            apply_to_minecraft: false,
        }
    }
}

impl ProxyConfig {
    /// Clean host name without scheme prefixes or surrounding whitespace.
    pub fn clean_host(&self) -> &str {
        let trimmed = self.host.trim();
        for prefix in ["http://", "https://", "socks5h://", "socks5://", "socks://"] {
            if let Some(rest) = trimmed.strip_prefix(prefix) {
                return rest.trim_end_matches('/');
            }
        }
        trimmed.trim_end_matches('/')
    }

    /// Whether a manual proxy (`Http` or `Socks5`) is selected.
    pub fn is_manual(&self) -> bool {
        matches!(self.kind, ProxyKind::Http | ProxyKind::Socks5)
    }

    /// Build the proxy URL for manual proxy kinds, or `None` if not manual or incomplete.
    pub fn endpoint_url(&self) -> Option<String> {
        let scheme = match self.kind {
            ProxyKind::Http => "http",
            ProxyKind::Socks5 => "socks5h",
            ProxyKind::System | ProxyKind::None => return None,
        };
        let host = self.clean_host();
        if host.is_empty() || self.port == 0 {
            return None;
        }
        if host.contains(':') && !host.starts_with('[') {
            Some(format!("{scheme}://[{host}]:{}", self.port))
        } else {
            Some(format!("{scheme}://{host}:{}", self.port))
        }
    }
}

/// System tray icon visibility and window-close behavior.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrayMode {
    /// Tray icon active; closing the window exits when idle and stays in the tray while games run.
    #[default]
    Default,
    /// Tray icon active; closing the window hides it to the tray instead of exiting.
    AlwaysMinimize,
    /// Tray icon shown only while a game is running.
    OnlyWhilePlaying,
    /// System tray icon disabled.
    Disabled,
}

/// Remembered main window state (`config.toml`).
///
/// The windowed `width` and `height` are only recorded and restored while the window is not
/// maximized, so maximizing never overwrites the normal window size or interferes with restore.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowConfig {
    /// Whether the main window was maximized when last shown.
    pub maximized: bool,
    /// Last non-maximized width in logical pixels.
    pub width: Option<u32>,
    /// Last non-maximized height in logical pixels.
    pub height: Option<u32>,
}

impl WindowConfig {
    pub const DEFAULT_WIDTH: u32 = 1280;
    pub const DEFAULT_HEIGHT: u32 = 820;
    pub const MIN_WIDTH: u32 = 960;
    pub const MIN_HEIGHT: u32 = 620;

    /// Update the remembered state from the live window, returning `true` if anything changed.
    ///
    /// When `maximized` is `true`, the previously saved `width` and `height` are left untouched.
    pub fn record(&mut self, maximized: bool, width: u32, height: u32) -> bool {
        let before = *self;
        if maximized {
            self.maximized = true;
            return *self != before;
        }
        self.maximized = false;
        if width >= Self::MIN_WIDTH && height >= Self::MIN_HEIGHT {
            let untouched_default = self.width.is_none()
                && self.height.is_none()
                && width == Self::DEFAULT_WIDTH
                && height == Self::DEFAULT_HEIGHT;
            if !untouched_default {
                self.width = Some(width);
                self.height = Some(height);
            }
        }
        *self != before
    }

    /// Logical window dimensions to open with, clamped to the minimum size and optional display
    /// visible bounds.
    ///
    /// When `maximized` is `true`, custom saved dimensions are ignored and the clean default size
    /// is used as the base bounds for the maximized window.
    pub fn restore_size(&self, max_bounds: Option<(u32, u32)>) -> (u32, u32) {
        let (raw_w, raw_h) = if self.maximized {
            (Self::DEFAULT_WIDTH, Self::DEFAULT_HEIGHT)
        } else {
            (self.width.unwrap_or(Self::DEFAULT_WIDTH), self.height.unwrap_or(Self::DEFAULT_HEIGHT))
        };
        let (max_w, max_h) = match max_bounds {
            Some((w, h)) => (Some(w), Some(h)),
            None => (None, None),
        };
        (
            clamp_dimension(raw_w, Self::MIN_WIDTH, max_w),
            clamp_dimension(raw_h, Self::MIN_HEIGHT, max_h),
        )
    }
}

fn clamp_dimension(value: u32, min: u32, max: Option<u32>) -> u32 {
    match max {
        Some(max) if max >= min => value.clamp(min, max),
        Some(max) => max.max(1),
        None => value.max(min),
    }
}

/// Global persisted launcher preferences (`config.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LauncherConfig {
    pub theme_id: String,
    pub theme_colors: ThemeOverrides,
    pub locale: String,
    pub density: UiDensity,
    pub motion: Motion,
    pub tray_mode: TrayMode,
    pub window: WindowConfig,
    pub library_layout: LibraryLayout,
    pub library_sort: LibrarySort,
    pub library_sort_reversed: bool,
    pub content_sort: ContentSort,
    pub content_sort_reversed: bool,
    pub mod_update_channel: ModUpdateChannel,
    pub discover: DiscoverConfig,
    pub project_cards: CardsConfig,
    pub screenshots: ScreenshotsConfig,
    pub screenshot_upload: ScreenshotUploadConfig,
    /// Break long lines of logs instead of scrolling sideways.
    pub wrap_logs: bool,
    pub default_graphics_backend: GraphicsBackend,
    pub game: GameOptions,
    pub playtime: PlaytimeConfig,
    /// Java chosen by the user, by major version ("21" -> path). Others are found automatically.
    pub java_paths: BTreeMap<String, PathBuf>,
    pub use_hardlinks: bool,
    pub max_concurrent_downloads: u8,
    pub proxy: ProxyConfig,
    /// Folder that is watched for files the user downloads in the browser. `None` for the
    /// system's download folder.
    pub download_folder: Option<PathBuf>,
    /// Look for a new version of the launcher when it starts.
    pub look_for_updates: bool,
    /// Download available updates in the background and offer a one-click restart.
    pub auto_download_updates: bool,
    /// Release channel chosen by the user. `None` follows the channel this build came from.
    pub update_channel: Option<UpdateChannel>,
    /// Launcher version that ran last, to notice an update.
    pub last_version: String,
    /// Keyboard shortcuts the user changed, by action. Empty for none.
    pub keys: BTreeMap<String, String>,
}

impl Default for LauncherConfig {
    fn default() -> Self {
        Self {
            theme_id: "midnight-aqua".to_string(),
            theme_colors: ThemeOverrides::default(),
            locale: "en".to_string(),
            density: UiDensity::Default,
            motion: Motion::Full,
            tray_mode: TrayMode::Default,
            window: WindowConfig::default(),
            library_layout: LibraryLayout::Grid,
            library_sort: LibrarySort::Manual,
            library_sort_reversed: false,
            content_sort: ContentSort::Name,
            content_sort_reversed: false,
            mod_update_channel: ModUpdateChannel::Release,
            discover: DiscoverConfig::default(),
            project_cards: CardsConfig::default(),
            screenshots: ScreenshotsConfig::default(),
            screenshot_upload: ScreenshotUploadConfig::default(),
            wrap_logs: false,
            default_graphics_backend: GraphicsBackend::Auto,
            game: GameOptions::default(),
            playtime: PlaytimeConfig::default(),
            java_paths: BTreeMap::new(),
            use_hardlinks: true,
            max_concurrent_downloads: 32,
            proxy: ProxyConfig::default(),
            download_folder: None,
            look_for_updates: true,
            auto_download_updates: true,
            update_channel: None,
            last_version: String::new(),
            keys: BTreeMap::new(),
        }
    }
}

#[derive(Deserialize)]
struct OldMemory {
    default_max_memory_mb: u32,
}

impl LauncherConfig {
    /// Load configuration from `path`, returning defaults if the file does not yet exist.
    pub fn load_or_default(path: &Path) -> CoreResult<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw =
            fs::read(path).map_err(|source| CoreError::Io { path: path.to_path_buf(), source })?;
        let table: Table = String::from_utf8_lossy(&raw).parse().map_err(CoreError::toml(path))?;
        let mut config: Self = read_leniently(table.clone()).map_err(CoreError::toml(path))?;
        // The first versions kept this outside of `game`.
        if !table.contains_key("game")
            && let Ok(old) = table.try_into::<OldMemory>()
        {
            config.game.memory = MemoryOptions::up_to(old.default_max_memory_mb);
        }
        Ok(config)
    }

    /// Persist configuration atomically as human-readable TOML.
    pub fn save(&self, path: &Path) -> CoreResult<()> {
        save_toml(path, self)
    }
}

/// Read settings without the values this version does not understand. All fields need a default.
fn read_leniently<T: DeserializeOwned>(mut table: Table) -> Result<T, toml::de::Error> {
    table.clone().try_into().or_else(|_| {
        drop_unreadable(&mut table, &|part| part.try_into::<T>().is_ok());
        table.try_into()
    })
}

fn drop_unreadable(table: &mut Table, is_readable: &dyn Fn(Table) -> bool) {
    table.retain(|key, value| {
        let is_readable = |value| is_readable(Table::from_iter([(key.to_string(), value)]));
        if let Value::Table(inner) = value {
            drop_unreadable(inner, &|inner| is_readable(Value::Table(inner)));
        }
        let keep = is_readable(value.clone());
        if !keep {
            warn!(key, %value, "left out a setting this version does not understand");
        }
        keep
    });
}

/// Write settings atomically. What the file has beyond them comes from a newer version and stays.
pub fn save_toml<T: Serialize + DeserializeOwned>(path: &Path, settings: &T) -> CoreResult<()> {
    let mut table = Table::try_from(settings)?;
    let old = fs::read_to_string(path).ok().and_then(|raw| raw.parse::<Table>().ok());
    if let Some(old) = old
        && let Ok(understood) = read_leniently::<T>(old.clone())
    {
        keep_unknown(&mut table, old, &Table::try_from(understood)?);
    }
    write_file_atomic(path, toml::to_string_pretty(&table)?.as_bytes())
}

/// Add the keys of `old` that are missing in `understood`, which is what this version read of it.
fn keep_unknown(table: &mut Table, old: Table, understood: &Table) {
    for (key, value) in old {
        match (value, understood.get(&key)) {
            (value, None) => {
                table.entry(key).or_insert(value);
            }
            (Value::Table(old), Some(Value::Table(understood))) => {
                if let Some(Value::Table(table)) = table.get_mut(&key) {
                    keep_unknown(table, old, understood);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn config_roundtrip_persists_cleanly() {
        let tmp = TempDir::new().expect("temp dir");
        let path = tmp.path().join("config.toml");

        let default_cfg = LauncherConfig::load_or_default(&path).expect("default load");
        assert_eq!(default_cfg.theme_id, "midnight-aqua");
        assert_eq!(default_cfg.game.memory.max_mb, 4096);

        let updated = LauncherConfig {
            theme_id: "abyss-oled".to_string(),
            theme_colors: ThemeOverrides {
                accent: Some("#A78BFA".to_string()),
                surface_style: SurfaceStyle::Tint,
                surface: None,
            },
            locale: "de".to_string(),
            density: UiDensity::Compact,
            library_layout: LibraryLayout::List,
            default_graphics_backend: GraphicsBackend::OpenGl,
            java_paths: BTreeMap::from([("21".to_string(), PathBuf::from("/opt/jdk21/bin/java"))]),
            ..default_cfg
        };
        updated.save(&path).expect("save");

        let reloaded = LauncherConfig::load_or_default(&path).expect("reload");
        assert_eq!(reloaded, updated);

        fs::write(&path, "default_max_memory_mb = 8192\ndefault_jvm_args = \"\"").expect("old");
        let old = LauncherConfig::load_or_default(&path).expect("old");
        assert_eq!(old.game.memory.max_mb, 8192);

        // The old value stays in the file, but must not come back.
        let changed = LauncherConfig {
            game: GameOptions { memory: MemoryOptions::up_to(2048), ..old.game.clone() },
            ..old
        };
        changed.save(&path).expect("save");
        assert_eq!(LauncherConfig::load_or_default(&path).expect("changed"), changed);
    }

    #[test]
    fn values_of_a_newer_version_fall_back_to_the_default() {
        let tmp = TempDir::new().expect("temp dir");
        let path = tmp.path().join("config.toml");
        let raw = "theme_id = \"abyss-oled\"\nmotion = \"wobbly\"\nmax_concurrent_downloads = 999\n\
                   [proxy]\nkind = \"telepathy\"\nport = 3128\n\
                   [discover.layouts]\nmod = \"list\"\nshader = \"spiral\"\n";
        fs::write(&path, raw).expect("write");
        let config = LauncherConfig::load_or_default(&path).expect("load");
        assert_eq!((config.theme_id.as_str(), config.motion), ("abyss-oled", Motion::Full));
        assert_eq!(config.max_concurrent_downloads, 32);
        assert_eq!((config.proxy.kind, config.proxy.port), (ProxyKind::System, 3128));
        let layouts = BTreeMap::from([("mod".to_string(), LibraryLayout::List)]);
        assert_eq!(config.discover.layouts, layouts);

        fs::write(&path, "theme_id = ").expect("write");
        let broken = LauncherConfig::load_or_default(&path);
        assert!(matches!(broken, Err(CoreError::TomlParse { .. })));
    }

    #[test]
    fn saving_keeps_what_a_newer_version_wrote() {
        let tmp = TempDir::new().expect("temp dir");
        let path = tmp.path().join("config.toml");
        let mut config = LauncherConfig {
            java_paths: BTreeMap::from([("21".into(), "java".into())]),
            ..Default::default()
        };
        config.save(&path).expect("save");
        let raw = fs::read_to_string(&path).expect("read");
        let raw = raw.replace("[window]", "[window]\nshade = 3").replace("\"full\"", "\"wobbly\"");
        fs::write(&path, format!("hologram = true\n{raw}\n[teleport]\nspeed = 9\n"))
            .expect("write");

        config.java_paths.clear();
        config.window.maximized = true;
        config.save(&path).expect("save");
        assert_eq!(LauncherConfig::load_or_default(&path).expect("load"), config);
        let raw: Table = fs::read_to_string(&path).expect("read").parse().expect("toml");
        assert_eq!(raw["hologram"].as_bool(), Some(true));
        assert_eq!(raw["window"]["shade"].as_integer(), Some(3));
        assert_eq!(raw["teleport"]["speed"].as_integer(), Some(9));
    }

    #[test]
    fn proxy_config_builds_clean_endpoints() {
        let http = ProxyConfig {
            kind: ProxyKind::Http,
            host: "http://proxy.example.org/".into(),
            port: 3128,
            ..ProxyConfig::default()
        };
        assert_eq!(http.endpoint_url().as_deref(), Some("http://proxy.example.org:3128"));

        let socks = ProxyConfig {
            kind: ProxyKind::Socks5,
            host: "socks5://::1".into(),
            port: 1080,
            ..ProxyConfig::default()
        };
        assert_eq!(socks.endpoint_url().as_deref(), Some("socks5h://[::1]:1080"));

        let empty = ProxyConfig { kind: ProxyKind::Http, host: " ".into(), port: 8080, ..http };
        assert_eq!(empty.endpoint_url(), None);
    }

    #[test]
    fn window_config_records_and_restores_size_only_when_not_maximized() {
        let mut cfg = WindowConfig::default();

        // Untouched default windowed size does not mark config dirty.
        assert!(!cfg.record(false, WindowConfig::DEFAULT_WIDTH, WindowConfig::DEFAULT_HEIGHT));
        assert_eq!(cfg.restore_size(Some((1920, 1040))), (1280, 820));

        // Resizing while not maximized saves and restores the new dimensions.
        assert!(cfg.record(false, 1440, 900));
        assert_eq!(cfg, WindowConfig { maximized: false, width: Some(1440), height: Some(900) });
        assert_eq!(cfg.restore_size(Some((1920, 1040))), (1440, 900));

        // Clamps oversized saved dimensions to a smaller monitor while keeping minimum floor.
        assert_eq!(cfg.restore_size(Some((1366, 728))), (1366, 728));

        // Maximizing records `maximized = true` WITHOUT overwriting the saved windowed size.
        assert!(cfg.record(true, 1920, 1040));
        assert_eq!(cfg, WindowConfig { maximized: true, width: Some(1440), height: Some(900) });
        assert!(!cfg.record(true, 2560, 1400));
        assert_eq!(cfg.width, Some(1440));
        assert_eq!(cfg.height, Some(900));

        // When maximized, restore_size uses clean defaults instead of custom windowed dimensions.
        assert_eq!(cfg.restore_size(Some((1920, 1040))), (1280, 820));

        // Unmaximizing restores tracking of windowed sizes and ignores bogus tiny rects.
        assert!(cfg.record(false, 160, 28));
        assert_eq!(cfg, WindowConfig { maximized: false, width: Some(1440), height: Some(900) });
        assert!(cfg.record(false, 1180, 740));
        assert_eq!(cfg, WindowConfig { maximized: false, width: Some(1180), height: Some(740) });
        assert_eq!(cfg.restore_size(Some((1920, 1040))), (1180, 740));
    }
}
