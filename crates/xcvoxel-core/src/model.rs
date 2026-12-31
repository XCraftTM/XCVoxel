use std::fmt;

use serde::{Deserialize, Serialize};

/// Supported Minecraft mod loader families.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LoaderKind {
    #[default]
    Vanilla,
    Fabric,
    Quilt,
    NeoForge,
    Forge,
    LiteLoader,
    Cleanroom,
    #[serde(rename = "legacy_fabric")]
    LegacyFabric,
    Babric,
    Ornithe,
}

/// Default category name for newly created or ungrouped instances.
pub const DEFAULT_GROUP_NAME: &str = "Instances";

impl LoaderKind {
    pub const ALL: [Self; 10] = [
        Self::Vanilla,
        Self::Fabric,
        Self::NeoForge,
        Self::Forge,
        Self::Quilt,
        Self::LegacyFabric,
        Self::Babric,
        Self::Ornithe,
        Self::LiteLoader,
        Self::Cleanroom,
    ];

    /// Loaders whose mods also run on this one, best match first.
    pub fn compatible_mod_loaders(self) -> &'static [Self] {
        match self {
            Self::Vanilla => &[],
            Self::Fabric => &[Self::Fabric],
            Self::Quilt => &[Self::Quilt, Self::Fabric],
            Self::NeoForge => &[Self::NeoForge],
            Self::Forge => &[Self::Forge],
            Self::LiteLoader => &[Self::LiteLoader],
            Self::Cleanroom => &[Self::Cleanroom, Self::Forge],
            Self::LegacyFabric => &[Self::LegacyFabric, Self::Fabric],
            Self::Babric => &[Self::Babric],
            Self::Ornithe => &[Self::Ornithe],
        }
    }

    /// Another loader whose description in a mod file may mean this one as well: NeoForge kept
    /// Forge's file name until Minecraft 1.20.4, and Fabric's relatives use Fabric's.
    pub fn shares_description_with(self) -> Option<Self> {
        match self {
            Self::NeoForge => Some(Self::Forge),
            Self::Babric | Self::Ornithe => Some(Self::Fabric),
            _ => None,
        }
    }

    /// Icon of an instance until the user picks another one: Minecraft's grass block or the logo
    /// of the mod loader.
    pub fn default_icon_key(self) -> &'static str {
        match self {
            Self::Vanilla => "minecraft:grass_block",
            Self::Fabric | Self::LegacyFabric | Self::Babric | Self::Ornithe => "fabricmc",
            Self::NeoForge => "neoforged",
            Self::Forge | Self::Cleanroom => "forge",
            Self::Quilt => "quiltmc",
            Self::LiteLoader => "liteloader",
        }
    }

    /// Name of the loader's component in the format of the Prism Launcher, if it knows it.
    pub fn component_uid(self) -> Option<&'static str> {
        match self {
            Self::Fabric => Some("net.fabricmc.fabric-loader"),
            Self::Quilt => Some("org.quiltmc.quilt-loader"),
            Self::NeoForge => Some("net.neoforged"),
            Self::Forge => Some("net.minecraftforge"),
            Self::LiteLoader => Some("com.mumfrey.liteloader"),
            Self::Cleanroom => Some("com.cleanroommc"),
            Self::Vanilla | Self::LegacyFabric | Self::Babric | Self::Ornithe => None,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Vanilla => "Vanilla",
            Self::Fabric => "Fabric",
            Self::Quilt => "Quilt",
            Self::NeoForge => "NeoForge",
            Self::Forge => "Forge",
            Self::LiteLoader => "LiteLoader",
            Self::Cleanroom => "Cleanroom",
            Self::LegacyFabric => "Legacy Fabric",
            Self::Babric => "Babric",
            Self::Ornithe => "Ornithe",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vanilla => "vanilla",
            Self::Fabric => "fabric",
            Self::Quilt => "quilt",
            Self::NeoForge => "neoforge",
            Self::Forge => "forge",
            Self::LiteLoader => "liteloader",
            Self::Cleanroom => "cleanroom",
            Self::LegacyFabric => "legacy_fabric",
            Self::Babric => "babric",
            Self::Ornithe => "ornithe",
        }
    }

    pub fn from_db_str(s: &str) -> Self {
        match s {
            "fabric" => Self::Fabric,
            "quilt" => Self::Quilt,
            "neoforge" => Self::NeoForge,
            "forge" => Self::Forge,
            "liteloader" => Self::LiteLoader,
            "cleanroom" => Self::Cleanroom,
            "legacy_fabric" => Self::LegacyFabric,
            "babric" => Self::Babric,
            "ornithe" => Self::Ornithe,
            _ => Self::Vanilla,
        }
    }
}

impl fmt::Display for LoaderKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

/// Graphics API preference for Minecraft 26.x+ instances.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphicsBackend {
    /// Let Minecraft choose its default graphics backend (Vulkan on 26.4+).
    #[default]
    Auto,
    /// Explicitly request Vulkan rendering.
    Vulkan,
    /// Force legacy OpenGL fallback (useful for troubleshooting driver issues).
    #[serde(rename = "opengl", alias = "open_gl")]
    OpenGl,
}

impl GraphicsBackend {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Vulkan => "vulkan",
            Self::OpenGl => "opengl",
        }
    }

    pub fn from_db_str(s: &str) -> Self {
        match s {
            "vulkan" => Self::Vulkan,
            "opengl" => Self::OpenGl,
            _ => Self::Auto,
        }
    }
}

/// Garbage collector presets for the game's JVM.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JvmPreset {
    /// Generational ZGC where the Java version has it, G1 otherwise.
    #[default]
    GenerationalZgc,
    G1GcBalanced,
    LowRam,
    /// No garbage collector flags at all; the user sets their own.
    Manual,
}

impl JvmPreset {
    pub const ALL: [Self; 4] =
        [Self::GenerationalZgc, Self::G1GcBalanced, Self::LowRam, Self::Manual];
}

/// Content categories shared across built-in and external stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentType {
    Modpack,
    Mod,
    ResourcePack,
    Shader,
    DataPack,
    World,
}

impl ContentType {
    pub const ALL: [Self; 6] =
        [Self::Modpack, Self::Mod, Self::ResourcePack, Self::Shader, Self::DataPack, Self::World];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Modpack => "modpack",
            Self::Mod => "mod",
            Self::ResourcePack => "resource_pack",
            Self::Shader => "shader",
            Self::DataPack => "data_pack",
            Self::World => "world",
        }
    }
}

/// Persisted instance category (group) with user-controlled display order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceGroupRecord {
    pub name: String,
    pub sort_order: i32,
    pub collapsed: bool,
}

/// Persisted launcher instance metadata record.
///
/// Pictures are named by keys: `fabricmc` and the like for the logo of a mod loader,
/// `minecraft:<item>` and `texture:<block>` for the game's own pictures, and `file:<name>` for
/// one the user added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceRecord {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub group_name: String,
    pub sort_order: i32,
    pub mc_version: String,
    pub loader: LoaderKind,
    pub loader_version: Option<String>,
    pub graphics_backend: GraphicsBackend,
    /// Never empty.
    pub icon_key: String,
    /// What is behind the icon: a picture, a color as `#rrggbb`, or empty to fit the icon.
    pub plate: String,
    /// The same for the top of the instance's page.
    pub banner: String,
    pub playtime_secs: i64,
    pub last_played_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
    pub pinned: bool,
}

impl InstanceRecord {
    /// Normalize an optional or blank icon key to this loader's default icon.
    pub fn resolved_icon_key(icon: Option<&str>, loader: LoaderKind) -> String {
        match icon.map(str::trim).filter(|s| !s.is_empty()) {
            Some(valid) => valid.to_string(),
            None => loader.default_icon_key().to_string(),
        }
    }
}

/// Implementation kind for a modular content store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoreKind {
    BuiltinModrinth,
    BuiltinCurseForge,
    BuiltinFtb,
    BuiltinAtLauncher,
    BuiltinTechnic,
    BuiltinGitHub,
    XcStoreV1,
    ModrinthCompat,
    /// A self-hosted Technic Solder server.
    Solder,
    PluginQuickJs,
}

impl StoreKind {
    /// Whether its answers are kept on the disk. CurseForge does not allow that, and plugins look
    /// after it themselves.
    pub fn is_cached(self) -> bool {
        !matches!(self, Self::BuiltinCurseForge | Self::PluginQuickJs)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::BuiltinModrinth => "builtin_modrinth",
            Self::BuiltinCurseForge => "builtin_curseforge",
            Self::BuiltinFtb => "builtin_ftb",
            Self::BuiltinAtLauncher => "builtin_atlauncher",
            Self::BuiltinTechnic => "builtin_technic",
            Self::BuiltinGitHub => "builtin_github",
            Self::XcStoreV1 => "xcstore_v1",
            Self::ModrinthCompat => "modrinth_compat",
            Self::Solder => "solder",
            Self::PluginQuickJs => "plugin_quickjs",
        }
    }

    pub fn from_db_str(s: &str) -> Self {
        match s {
            "builtin_modrinth" => Self::BuiltinModrinth,
            "builtin_curseforge" => Self::BuiltinCurseForge,
            "builtin_ftb" => Self::BuiltinFtb,
            "builtin_atlauncher" => Self::BuiltinAtLauncher,
            "builtin_technic" => Self::BuiltinTechnic,
            "builtin_github" => Self::BuiltinGitHub,
            "modrinth_compat" => Self::ModrinthCompat,
            "solder" => Self::Solder,
            "plugin_quickjs" => Self::PluginQuickJs,
            _ => Self::XcStoreV1,
        }
    }

    pub fn badge_label(self) -> &'static str {
        match self {
            Self::BuiltinModrinth
            | Self::BuiltinCurseForge
            | Self::BuiltinFtb
            | Self::BuiltinAtLauncher
            | Self::BuiltinTechnic
            | Self::BuiltinGitHub => "Built-in",
            Self::XcStoreV1 => "xcstore-v1",
            Self::ModrinthCompat => "Modrinth API",
            Self::Solder => "Solder",
            Self::PluginQuickJs => "QuickJS Plugin",
        }
    }
}

/// Trust level displayed to users for every store source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoreTrustTier {
    BuiltIn,
    UserAdded,
    Plugin,
}

impl StoreTrustTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BuiltIn => "built_in",
            Self::UserAdded => "user_added",
            Self::Plugin => "plugin",
        }
    }

    pub fn from_db_str(s: &str) -> Self {
        match s {
            "built_in" => Self::BuiltIn,
            "plugin" => Self::Plugin,
            _ => Self::UserAdded,
        }
    }
}

/// Persisted configuration row for a built-in or user-added external store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreConfigRecord {
    pub id: String,
    pub name: String,
    pub kind: StoreKind,
    pub base_url: Option<String>,
    pub enabled: bool,
    pub priority: i32,
    pub trust_tier: StoreTrustTier,
    pub accent_color: String,
    pub config_json: String,
    pub created_at: i64,
}

/// One game from its start to its end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaySession {
    pub instance_id: String,
    pub started_at: i64,
    pub ended_at: i64,
}

impl PlaySession {
    /// Seconds of it between two points in time.
    pub fn seconds_between(&self, start: i64, end: i64) -> i64 {
        (self.ended_at.min(end) - self.started_at.max(start)).max(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_over_midnight_belong_to_both_days() {
        let game = PlaySession { instance_id: "a".into(), started_at: 80, ended_at: 130 };
        assert_eq!((game.seconds_between(0, 100), game.seconds_between(100, 200)), (20, 30));
        assert_eq!((game.seconds_between(90, 95), game.seconds_between(200, 300)), (5, 0));
    }

    #[test]
    fn files_and_the_database_use_the_same_names() {
        #[derive(Serialize)]
        struct Names {
            loaders: [LoaderKind; 10],
            graphics: [GraphicsBackend; 3],
        }
        let graphics = [GraphicsBackend::Auto, GraphicsBackend::Vulkan, GraphicsBackend::OpenGl];
        let written = toml::to_string(&Names { loaders: LoaderKind::ALL, graphics }).unwrap();
        for name in LoaderKind::ALL.map(LoaderKind::as_str) {
            assert!(written.contains(&format!("\"{name}\"")), "{name}: {written}");
        }
        for name in graphics.map(GraphicsBackend::as_str) {
            assert!(written.contains(&format!("\"{name}\"")), "{name}: {written}");
        }
    }
}
