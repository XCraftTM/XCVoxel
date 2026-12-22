use xcvoxel_core::{
    ContentType, GraphicsBackend, InstanceRecord, LauncherConfig, LauncherPaths, LoaderKind,
    LocaleRegistry, StoreConfigRecord, StoreKind, StoreTrustTier, ThemeRegistry, UiDensity,
};
use xcvoxel_db::{Database, repo::unix_now};

use crate::theme_bridge::XcPalette;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavTab {
    Play,
    Discover,
    Skins,
    Stores,
    Downloads,
    Settings,
}

/// Curated starter profile offered on an empty library screen.
#[derive(Debug, Clone, Copy)]
pub struct StarterPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub summary: &'static str,
    pub mc_version: &'static str,
    pub loader: LoaderKind,
    pub loader_version: Option<&'static str>,
    pub graphics_backend: GraphicsBackend,
    pub group: &'static str,
    pub accent_hex: &'static str,
}

pub const STARTER_PRESETS: &[StarterPreset] = &[
    StarterPreset {
        id: "fabric-26-4",
        name: "Fabric 26.4",
        summary: "Lightweight modern modding on Java 25 with Vulkan default",
        mc_version: "26.4",
        loader: LoaderKind::Fabric,
        loader_version: Some("0.20.2"),
        graphics_backend: GraphicsBackend::Auto,
        group: "Minecraft 26.x",
        accent_hex: "#D8C89E",
    },
    StarterPreset {
        id: "neoforge-1-21-11",
        name: "NeoForge 1.21.11",
        summary: "Full content modpacks with NeoForge on Java 21",
        mc_version: "1.21.11",
        loader: LoaderKind::NeoForge,
        loader_version: Some("21.11.14"),
        graphics_backend: GraphicsBackend::Auto,
        group: "Modpacks",
        accent_hex: "#E08A54",
    },
    StarterPreset {
        id: "vanilla-26-4-gl",
        name: "Vanilla 26.4",
        summary: "Clean unmodded profile with OpenGL fallback preset",
        mc_version: "26.4",
        loader: LoaderKind::Vanilla,
        loader_version: None,
        graphics_backend: GraphicsBackend::OpenGl,
        group: "Minecraft 26.x",
        accent_hex: "#3DD68C",
    },
    StarterPreset {
        id: "forge-1-20-1",
        name: "Forge 1.20.1",
        summary: "Long-term classic modpack ecosystem on Java 17",
        mc_version: "1.20.1",
        loader: LoaderKind::Forge,
        loader_version: Some("47.3.12"),
        graphics_backend: GraphicsBackend::Auto,
        group: "Classic",
        accent_hex: "#7BA4D9",
    },
];

/// Centralized launcher state shared across all views.
pub struct LauncherState {
    pub paths: LauncherPaths,
    pub config: LauncherConfig,
    pub themes: ThemeRegistry,
    pub locales: LocaleRegistry,
    pub palette: XcPalette,
    pub db: Database,
    pub instances: Vec<InstanceRecord>,
    pub stores: Vec<StoreConfigRecord>,
    pub active_tab: NavTab,
    pub loader_filter: Option<LoaderKind>,
    pub grid_view: bool,
    pub active_store_id: Option<String>,
    pub active_content_type: ContentType,
    pub status_banner: Option<String>,
    pub sample_counter: usize,
}

impl LauncherState {
    pub fn load() -> anyhow::Result<Self> {
        let paths = LauncherPaths::detect()?;
        paths.ensure_dirs()?;

        let config = LauncherConfig::load_or_default(&paths.config_file())?;
        let themes = ThemeRegistry::load(Some(&paths.themes_dir()));
        let locales = LocaleRegistry::load(Some(&paths.locales_dir()));
        let palette = XcPalette::from_manifest(themes.get(&config.theme_id));

        let db = Database::open(&paths.database_file())?;
        let instances = db.list_instances()?;
        let stores = db.list_stores()?;

        Ok(Self {
            paths,
            config,
            themes,
            locales,
            palette,
            db,
            instances,
            stores,
            active_tab: NavTab::Play,
            loader_filter: None,
            grid_view: true,
            active_store_id: None,
            active_content_type: ContentType::Mod,
            status_banner: None,
            sample_counter: 0,
        })
    }

    pub fn t<'a>(&'a self, key: &'a str) -> &'a str {
        self.locales.text(&self.config.locale, key)
    }

    pub fn page_padding_px(&self) -> f32 {
        match self.config.density {
            UiDensity::Compact => 20.0,
            UiDensity::Default => 24.0,
            UiDensity::Touch => 28.0,
        }
    }

    pub fn control_height_px(&self) -> f32 {
        match self.config.density {
            UiDensity::Compact => 32.0,
            UiDensity::Default => 36.0,
            UiDensity::Touch => 40.0,
        }
    }

    pub fn save_config(&mut self) {
        if let Err(err) = self.config.save(&self.paths.config_file()) {
            self.status_banner = Some(format!("Failed to save config: {err}"));
        }
    }

    pub fn refresh_instances(&mut self) {
        match self.db.list_instances() {
            Ok(list) => self.instances = list,
            Err(err) => self.status_banner = Some(format!("Database error: {err}")),
        }
    }

    pub fn refresh_stores(&mut self) {
        match self.db.list_stores() {
            Ok(list) => self.stores = list,
            Err(err) => self.status_banner = Some(format!("Database error: {err}")),
        }
    }

    pub fn create_instance_from_preset(&mut self, preset: StarterPreset) {
        let now = unix_now();
        let id = uuid::Uuid::new_v4().to_string();
        let suffix = &id[..4];
        let name = if self.instances.iter().any(|i| i.name == preset.name) {
            format!("{} {suffix}", preset.name)
        } else {
            preset.name.to_string()
        };
        let slug = format!("{}-{suffix}", preset.id);

        let record = InstanceRecord {
            id,
            slug,
            name: name.clone(),
            group_name: Some(preset.group.to_string()),
            mc_version: preset.mc_version.to_string(),
            loader: preset.loader,
            loader_version: preset.loader_version.map(str::to_string),
            graphics_backend: preset.graphics_backend,
            icon_path: None,
            playtime_secs: 0,
            last_played_at: Some(now),
            created_at: now,
            updated_at: now,
            pinned: self.instances.len() < 3,
        };

        if let Err(err) = self.db.upsert_instance(&record) {
            self.status_banner = Some(format!("Could not create instance: {err}"));
            return;
        }
        self.refresh_instances();
        self.status_banner = Some(format!("Created instance {name}"));
    }

    pub fn create_quick_instance(&mut self) {
        let preset = STARTER_PRESETS[self.sample_counter % STARTER_PRESETS.len()];
        self.sample_counter += 1;
        self.create_instance_from_preset(preset);
    }

    pub fn toggle_instance_pin(&mut self, id: &str, pinned: bool) {
        if let Err(err) = self.db.set_instance_pinned(id, pinned) {
            self.status_banner = Some(format!("Could not update pin: {err}"));
            return;
        }
        self.refresh_instances();
    }

    pub fn delete_instance(&mut self, id: &str) {
        if let Err(err) = self.db.delete_instance(id) {
            self.status_banner = Some(format!("Could not delete instance: {err}"));
            return;
        }
        self.refresh_instances();
        self.status_banner = Some("Removed instance".to_string());
    }

    pub fn toggle_store(&mut self, id: &str, enabled: bool) {
        if let Err(err) = self.db.set_store_enabled(id, enabled) {
            self.status_banner = Some(format!("Could not update store: {err}"));
            return;
        }
        self.refresh_stores();
    }

    pub fn add_example_external_store(&mut self, kind: StoreKind) {
        let now = unix_now();
        let short_id = &uuid::Uuid::new_v4().to_string()[..4];
        let (id, name, url, accent) = match kind {
            StoreKind::ModrinthCompat => (
                format!("custom:labrinth-{short_id}"),
                format!("Custom Labrinth {short_id}"),
                "https://mods.example.org/v2".to_string(),
                "#4EA8DE".to_string(),
            ),
            _ => (
                format!("custom:xcstore-{short_id}"),
                format!("Custom Registry {short_id}"),
                "https://registry.example.org/xcstore.json".to_string(),
                "#00D8F0".to_string(),
            ),
        };

        let store = StoreConfigRecord {
            id,
            name: name.clone(),
            kind,
            base_url: Some(url),
            enabled: true,
            priority: 25,
            trust_tier: StoreTrustTier::UserAdded,
            accent_color: accent,
            config_json: "{}".to_string(),
            created_at: now,
        };

        if let Err(err) = self.db.upsert_store(&store) {
            self.status_banner = Some(format!("Could not add store: {err}"));
            return;
        }
        self.refresh_stores();
        self.status_banner = Some(format!("Added store {name}"));
    }

    pub fn delete_store(&mut self, id: &str) {
        if let Err(err) = self.db.delete_store(id) {
            self.status_banner = Some(format!("Could not remove store: {err}"));
            return;
        }
        if self.active_store_id.as_deref() == Some(id) {
            self.active_store_id = None;
        }
        self.refresh_stores();
        self.status_banner = Some("Removed external store".to_string());
    }

    pub fn set_density(&mut self, density: UiDensity) {
        self.config.density = density;
        self.save_config();
    }

    pub fn set_locale(&mut self, code: &str) {
        self.config.locale = code.to_string();
        self.save_config();
    }

    pub fn set_graphics_backend(&mut self, backend: GraphicsBackend) {
        self.config.default_graphics_backend = backend;
        self.save_config();
    }

    pub fn toggle_hardlinks(&mut self) {
        self.config.use_hardlinks = !self.config.use_hardlinks;
        self.save_config();
    }
}
