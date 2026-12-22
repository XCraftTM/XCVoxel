use std::fmt;

use serde::{Deserialize, Serialize};

/// Supported Minecraft mod loader families.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoaderKind {
    Vanilla,
    Fabric,
    Quilt,
    NeoForge,
    Forge,
    LiteLoader,
    Cleanroom,
    LegacyFabric,
    Babric,
    Ornithe,
}

impl LoaderKind {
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

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Auto => "Auto (Game Default)",
            Self::Vulkan => "Vulkan",
            Self::OpenGl => "OpenGL Fallback",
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
    Plugin,
}

impl ContentType {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Modpack => "Modpacks",
            Self::Mod => "Mods",
            Self::ResourcePack => "Resource Packs",
            Self::Shader => "Shaders",
            Self::DataPack => "Data Packs",
            Self::World => "Worlds",
            Self::Plugin => "Plugins",
        }
    }
}

/// Persisted launcher instance metadata record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceRecord {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub group_name: Option<String>,
    pub mc_version: String,
    pub loader: LoaderKind,
    pub loader_version: Option<String>,
    pub graphics_backend: GraphicsBackend,
    pub icon_path: Option<String>,
    pub playtime_secs: i64,
    pub last_played_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
    pub pinned: bool,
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
    BuiltinHangar,
    BuiltinGitHub,
    XcStoreV1,
    ModrinthCompat,
    PluginQuickJs,
}

impl StoreKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BuiltinModrinth => "builtin_modrinth",
            Self::BuiltinCurseForge => "builtin_curseforge",
            Self::BuiltinFtb => "builtin_ftb",
            Self::BuiltinAtLauncher => "builtin_atlauncher",
            Self::BuiltinTechnic => "builtin_technic",
            Self::BuiltinHangar => "builtin_hangar",
            Self::BuiltinGitHub => "builtin_github",
            Self::XcStoreV1 => "xcstore_v1",
            Self::ModrinthCompat => "modrinth_compat",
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
            "builtin_hangar" => Self::BuiltinHangar,
            "builtin_github" => Self::BuiltinGitHub,
            "modrinth_compat" => Self::ModrinthCompat,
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
            | Self::BuiltinHangar
            | Self::BuiltinGitHub => "Built-in",
            Self::XcStoreV1 => "xcstore-v1",
            Self::ModrinthCompat => "Modrinth API",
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
