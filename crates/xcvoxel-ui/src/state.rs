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

/// Centralized Phase 0 launcher state shared across all views.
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

    pub fn density_scale(&self) -> f32 {
        self.config.density.scale_factor()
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

    pub fn create_quick_instance(&mut self) {
        let presets = [
            (
                "Fabric 26.4",
                "26.4",
                LoaderKind::Fabric,
                Some("0.20.2"),
                GraphicsBackend::Auto,
                "Modern 26.x",
            ),
            (
                "NeoForge 1.21.11",
                "1.21.11",
                LoaderKind::NeoForge,
                Some("21.11.14"),
                GraphicsBackend::Auto,
                "Modpacks",
            ),
            (
                "Vanilla 26.4 OpenGL",
                "26.4",
                LoaderKind::Vanilla,
                None,
                GraphicsBackend::OpenGl,
                "Modern 26.x",
            ),
            (
                "Forge 1.20.1",
                "1.20.1",
                LoaderKind::Forge,
                Some("47.3.12"),
                GraphicsBackend::Auto,
                "Classic Packs",
            ),
        ];
        let (base_name, mc_ver, loader, loader_ver, backend, group) =
            presets[self.sample_counter % presets.len()];
        self.sample_counter += 1;

        let now = unix_now();
        let id = uuid::Uuid::new_v4().to_string();
        let suffix = &id[..6];
        let name = if self.instances.iter().any(|i| i.name == base_name) {
            format!("{base_name} #{suffix}")
        } else {
            base_name.to_string()
        };
        let slug =
            format!("{}-{}", base_name.to_ascii_lowercase().replace([' ', '.'], "-"), suffix);

        let record = InstanceRecord {
            id,
            slug,
            name: name.clone(),
            group_name: Some(group.to_string()),
            mc_version: mc_ver.to_string(),
            loader,
            loader_version: loader_ver.map(str::to_string),
            graphics_backend: backend,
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
        self.status_banner = Some(format!("Created instance \"{name}\" (SQLite persisted)"));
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
        self.status_banner = Some("Removed instance from library".to_string());
    }

    pub fn toggle_store(&mut self, id: &str, enabled: bool) {
        if let Err(err) = self.db.set_store_enabled(id, enabled) {
            self.status_banner = Some(format!("Could not toggle store: {err}"));
            return;
        }
        self.refresh_stores();
    }

    pub fn add_example_external_store(&mut self, kind: StoreKind) {
        let now = unix_now();
        let short_id = &uuid::Uuid::new_v4().to_string()[..6];
        let (id, name, url, accent) = match kind {
            StoreKind::ModrinthCompat => (
                format!("custom:labrinth-{short_id}"),
                format!("Self-Hosted Labrinth #{short_id}"),
                "https://mods.example.org/v2".to_string(),
                "#38BDF8".to_string(),
            ),
            _ => (
                format!("custom:xcstore-{short_id}"),
                format!("External xcstore-v1 #{short_id}"),
                "https://registry.example.org/xcstore.json".to_string(),
                "#00E5FF".to_string(),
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
            self.status_banner = Some(format!("Could not add external store: {err}"));
            return;
        }
        self.refresh_stores();
        self.status_banner = Some(format!("Added external store \"{name}\""));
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
