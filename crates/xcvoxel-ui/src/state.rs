use std::fs;
use std::process::Command;

use xcvoxel_core::{
    ContentType, GraphicsBackend, InstanceGroupRecord, InstanceRecord, LauncherConfig,
    LauncherPaths, LoaderKind, LocaleRegistry, StoreConfigRecord, StoreKind, StoreTrustTier,
    ThemeRegistry, UiDensity,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    Appearance,
    Minecraft,
    Storage,
    Accounts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarMode {
    Actions,
    IconPicker,
    GroupPicker,
}

/// Curated starter profile for creating a new Minecraft instance quickly.
#[derive(Debug, Clone, Copy)]
pub struct StarterPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub mc_version: &'static str,
    pub loader: LoaderKind,
    pub loader_version: Option<&'static str>,
    pub graphics_backend: GraphicsBackend,
    pub group: &'static str,
}

pub const STARTER_PRESETS: &[StarterPreset] = &[
    StarterPreset {
        id: "fabric-26-4",
        name: "Fabric 26.4",
        mc_version: "26.4",
        loader: LoaderKind::Fabric,
        loader_version: Some("0.20.2"),
        graphics_backend: GraphicsBackend::Auto,
        group: "Normal Versions",
    },
    StarterPreset {
        id: "neoforge-1-21-11",
        name: "NeoForge 1.21.11",
        mc_version: "1.21.11",
        loader: LoaderKind::NeoForge,
        loader_version: Some("21.11.14"),
        graphics_backend: GraphicsBackend::Auto,
        group: "Modpacks",
    },
    StarterPreset {
        id: "vanilla-26-4",
        name: "Vanilla 26.4",
        mc_version: "26.4",
        loader: LoaderKind::Vanilla,
        loader_version: None,
        graphics_backend: GraphicsBackend::OpenGl,
        group: "Normal Versions",
    },
    StarterPreset {
        id: "forge-1-20-1",
        name: "Forge 1.20.1",
        mc_version: "1.20.1",
        loader: LoaderKind::Forge,
        loader_version: Some("47.3.12"),
        graphics_backend: GraphicsBackend::Auto,
        group: "Modpacks",
    },
];

/// Centralized desktop launcher state shared across all views and panes.
pub struct LauncherState {
    pub paths: LauncherPaths,
    pub config: LauncherConfig,
    pub themes: ThemeRegistry,
    pub locales: LocaleRegistry,
    pub palette: XcPalette,
    pub db: Database,
    pub groups: Vec<InstanceGroupRecord>,
    pub instances: Vec<InstanceRecord>,
    pub stores: Vec<StoreConfigRecord>,
    pub active_tab: NavTab,
    pub nav_back: Vec<NavTab>,
    pub nav_forward: Vec<NavTab>,
    pub selected_instance_id: Option<String>,
    pub selected_store_id: Option<String>,
    pub sidebar_mode: SidebarMode,
    pub settings_section: SettingsSection,
    pub grid_view: bool,
    pub active_store_id: Option<String>,
    pub active_content_type: ContentType,
    pub status_text: String,
    pub sample_counter: usize,
    pub group_counter: usize,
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
        let groups = db.list_groups()?;
        let instances = db.list_instances()?;
        let stores = db.list_stores()?;
        let selected_instance_id = instances.first().map(|i| i.id.clone());
        let selected_store_id = stores.first().map(|s| s.id.clone());

        Ok(Self {
            paths,
            config,
            themes,
            locales,
            palette,
            db,
            groups,
            instances,
            stores,
            active_tab: NavTab::Play,
            nav_back: Vec::new(),
            nav_forward: Vec::new(),
            selected_instance_id,
            selected_store_id,
            sidebar_mode: SidebarMode::Actions,
            settings_section: SettingsSection::Appearance,
            grid_view: true,
            active_store_id: None,
            active_content_type: ContentType::Mod,
            status_text: "Ready".to_string(),
            sample_counter: 0,
            group_counter: 0,
        })
    }

    pub fn t<'a>(&'a self, key: &'a str) -> &'a str {
        self.locales.text(&self.config.locale, key)
    }

    pub fn navigate(&mut self, next: NavTab) {
        if self.active_tab != next {
            self.nav_back.push(self.active_tab);
            self.nav_forward.clear();
            self.active_tab = next;
        }
    }

    pub fn go_back(&mut self) {
        if let Some(prev) = self.nav_back.pop() {
            self.nav_forward.push(self.active_tab);
            self.active_tab = prev;
        }
    }

    pub fn go_forward(&mut self) {
        if let Some(next) = self.nav_forward.pop() {
            self.nav_back.push(self.active_tab);
            self.active_tab = next;
        }
    }

    pub fn select_instance(&mut self, id: String) {
        if self.selected_instance_id.as_deref() != Some(id.as_str()) {
            self.selected_instance_id = Some(id);
            self.sidebar_mode = SidebarMode::Actions;
        }
    }

    pub fn selected_instance(&self) -> Option<&InstanceRecord> {
        let id = self.selected_instance_id.as_deref()?;
        self.instances.iter().find(|i| i.id == id)
    }

    pub fn selected_store(&self) -> Option<&StoreConfigRecord> {
        let id = self.selected_store_id.as_deref()?;
        self.stores.iter().find(|s| s.id == id)
    }

    pub fn row_height_px(&self) -> f32 {
        match self.config.density {
            UiDensity::Compact => 32.0,
            UiDensity::Default => 36.0,
            UiDensity::Touch => 42.0,
        }
    }

    pub fn save_config(&mut self) {
        if let Err(err) = self.config.save(&self.paths.config_file()) {
            self.status_text = format!("Config save failed: {err}");
        }
    }

    pub fn refresh_instances(&mut self) {
        match (self.db.list_groups(), self.db.list_instances()) {
            (Ok(groups), Ok(instances)) => {
                self.groups = groups;
                self.instances = instances;
                if let Some(sel) = &self.selected_instance_id {
                    if !self.instances.iter().any(|i| &i.id == sel) {
                        self.selected_instance_id = self.instances.first().map(|i| i.id.clone());
                        self.sidebar_mode = SidebarMode::Actions;
                    }
                } else {
                    self.selected_instance_id = self.instances.first().map(|i| i.id.clone());
                }
            }
            (Err(err), _) | (_, Err(err)) => self.status_text = format!("Database error: {err}"),
        }
    }

    pub fn refresh_stores(&mut self) {
        match self.db.list_stores() {
            Ok(list) => {
                self.stores = list;
                if let Some(sel) = &self.selected_store_id {
                    if !self.stores.iter().any(|s| &s.id == sel) {
                        self.selected_store_id = self.stores.first().map(|s| s.id.clone());
                    }
                } else {
                    self.selected_store_id = self.stores.first().map(|s| s.id.clone());
                }
            }
            Err(err) => self.status_text = format!("Database error: {err}"),
        }
    }

    // -------------------------------------------------------------------------
    // Category (Group) Ordering & Drag-and-Drop
    // -------------------------------------------------------------------------

    pub fn create_new_group(&mut self) {
        let presets = ["Games", "Modpacks", "Snapshots", "Servers", "Testing"];
        let chosen = presets
            .iter()
            .find(|name| !self.groups.iter().any(|g| g.name.eq_ignore_ascii_case(name)))
            .map(|s| (*s).to_string())
            .unwrap_or_else(|| {
                self.group_counter += 1;
                format!("Group {}", self.group_counter)
            });

        if let Err(err) = self.db.ensure_group(&chosen) {
            self.status_text = format!("Could not create group: {err}");
            return;
        }
        self.refresh_instances();
        self.status_text = format!("Created category {chosen}");
    }

    pub fn toggle_group_collapsed(&mut self, name: &str) {
        let currently_collapsed =
            self.groups.iter().find(|g| g.name == name).is_some_and(|g| g.collapsed);
        if let Err(err) = self.db.set_group_collapsed(name, !currently_collapsed) {
            self.status_text = format!("Could not update group: {err}");
            return;
        }
        self.refresh_instances();
    }

    pub fn move_group_before(&mut self, dragged_name: &str, target_name: &str) {
        if dragged_name == target_name {
            return;
        }
        let mut names: Vec<String> = self.groups.iter().map(|g| g.name.clone()).collect();
        let Some(from_idx) = names.iter().position(|n| n == dragged_name) else {
            return;
        };
        let dragged = names.remove(from_idx);
        let insert_idx = names.iter().position(|n| n == target_name).unwrap_or(names.len());
        names.insert(insert_idx, dragged);

        if let Err(err) = self.db.reorder_groups(&names) {
            self.status_text = format!("Could not reorder categories: {err}");
            return;
        }
        self.refresh_instances();
        self.status_text = format!("Moved category {dragged_name}");
    }

    pub fn move_group_to_end(&mut self, dragged_name: &str) {
        let mut names: Vec<String> = self.groups.iter().map(|g| g.name.clone()).collect();
        let Some(from_idx) = names.iter().position(|n| n == dragged_name) else {
            return;
        };
        let dragged = names.remove(from_idx);
        names.push(dragged);
        if let Err(err) = self.db.reorder_groups(&names) {
            self.status_text = format!("Could not reorder categories: {err}");
            return;
        }
        self.refresh_instances();
        self.status_text = format!("Moved category {dragged_name} to end");
    }

    pub fn move_instance(
        &mut self,
        instance_id: &str,
        target_group: &str,
        before_instance_id: Option<&str>,
    ) {
        if let Err(err) = self.db.move_instance(instance_id, target_group, before_instance_id) {
            self.status_text = format!("Could not move instance: {err}");
            return;
        }
        self.selected_instance_id = Some(instance_id.to_string());
        self.refresh_instances();
        self.status_text = format!("Moved profile to {target_group}");
    }

    pub fn set_instance_icon(&mut self, instance_id: &str, icon_key: &str) {
        if let Err(err) = self.db.set_instance_icon(instance_id, icon_key) {
            self.status_text = format!("Could not update icon: {err}");
            return;
        }
        self.refresh_instances();
        self.status_text = format!("Updated icon to {icon_key}");
    }

    // -------------------------------------------------------------------------
    // Instances
    // -------------------------------------------------------------------------

    pub fn create_instance_from_preset(&mut self, preset: StarterPreset) {
        let now = unix_now();
        let id = uuid::Uuid::new_v4().to_string();
        let suffix = &id[..4];
        let name = if self.instances.iter().any(|i| i.name == preset.name) {
            format!("{} ({suffix})", preset.name)
        } else {
            preset.name.to_string()
        };
        let slug = format!("{}-{suffix}", preset.id);
        let next_order = self
            .instances
            .iter()
            .filter(|i| i.group_name == preset.group)
            .map(|i| i.sort_order + 1)
            .max()
            .unwrap_or(0);

        let record = InstanceRecord {
            id: id.clone(),
            slug: slug.clone(),
            name: name.clone(),
            group_name: preset.group.to_string(),
            sort_order: next_order,
            mc_version: preset.mc_version.to_string(),
            loader: preset.loader,
            loader_version: preset.loader_version.map(str::to_string),
            graphics_backend: preset.graphics_backend,
            icon_key: preset.loader.default_icon_key().to_string(),
            playtime_secs: 0,
            last_played_at: Some(now),
            created_at: now,
            updated_at: now,
            pinned: false,
        };

        let inst_dir = self.paths.instances_dir().join(&slug).join("minecraft");
        let _ = fs::create_dir_all(&inst_dir);

        if let Err(err) = self.db.upsert_instance(&record) {
            self.status_text = format!("Could not create instance: {err}");
            return;
        }
        self.selected_instance_id = Some(id);
        self.sidebar_mode = SidebarMode::Actions;
        self.refresh_instances();
        self.status_text = format!("Created {name}");
    }

    pub fn create_quick_instance(&mut self) {
        let preset = STARTER_PRESETS[self.sample_counter % STARTER_PRESETS.len()];
        self.sample_counter += 1;
        self.create_instance_from_preset(preset);
    }

    pub fn duplicate_instance(&mut self, id: &str) {
        let Some(orig) = self.instances.iter().find(|i| i.id == id).cloned() else {
            return;
        };
        let now = unix_now();
        let new_id = uuid::Uuid::new_v4().to_string();
        let suffix = &new_id[..4];
        let next_order = self
            .instances
            .iter()
            .filter(|i| i.group_name == orig.group_name)
            .map(|i| i.sort_order + 1)
            .max()
            .unwrap_or(0);
        let copy = InstanceRecord {
            id: new_id.clone(),
            slug: format!("{}-{suffix}", orig.slug),
            name: format!("{} Copy", orig.name),
            sort_order: next_order,
            last_played_at: Some(now),
            created_at: now,
            updated_at: now,
            pinned: false,
            ..orig
        };
        let inst_dir = self.paths.instances_dir().join(&copy.slug).join("minecraft");
        let _ = fs::create_dir_all(&inst_dir);
        if let Err(err) = self.db.upsert_instance(&copy) {
            self.status_text = format!("Duplicate failed: {err}");
            return;
        }
        self.selected_instance_id = Some(new_id);
        self.refresh_instances();
        self.status_text = format!("Duplicated {}", copy.name);
    }

    pub fn cycle_instance_graphics(&mut self, id: &str) {
        let Some(mut inst) = self.instances.iter().find(|i| i.id == id).cloned() else {
            return;
        };
        inst.graphics_backend = match inst.graphics_backend {
            GraphicsBackend::Auto => GraphicsBackend::Vulkan,
            GraphicsBackend::Vulkan => GraphicsBackend::OpenGl,
            GraphicsBackend::OpenGl => GraphicsBackend::Auto,
        };
        inst.updated_at = unix_now();
        let label = inst.graphics_backend.display_name();
        if let Err(err) = self.db.upsert_instance(&inst) {
            self.status_text = format!("Update failed: {err}");
            return;
        }
        self.refresh_instances();
        self.status_text = format!("Graphics set to {label}");
    }

    pub fn open_instance_folder(&mut self, id: &str) {
        let Some(inst) = self.instances.iter().find(|i| i.id == id) else {
            return;
        };
        let folder = self.paths.instances_dir().join(&inst.slug);
        let _ = fs::create_dir_all(folder.join("minecraft"));
        #[cfg(target_os = "windows")]
        let res = Command::new("explorer").arg(&folder).spawn();
        #[cfg(target_os = "macos")]
        let res = Command::new("open").arg(&folder).spawn();
        #[cfg(all(unix, not(target_os = "macos")))]
        let res = Command::new("xdg-open").arg(&folder).spawn();

        match res {
            Ok(_) => self.status_text = format!("Opened {}", folder.display()),
            Err(err) => self.status_text = format!("Could not open folder: {err}"),
        }
    }

    pub fn delete_instance(&mut self, id: &str) {
        if let Err(err) = self.db.delete_instance(id) {
            self.status_text = format!("Could not delete instance: {err}");
            return;
        }
        self.refresh_instances();
        self.status_text = "Instance removed".to_string();
    }

    // -------------------------------------------------------------------------
    // Stores & Settings
    // -------------------------------------------------------------------------

    pub fn toggle_store(&mut self, id: &str, enabled: bool) {
        if let Err(err) = self.db.set_store_enabled(id, enabled) {
            self.status_text = format!("Could not update store: {err}");
            return;
        }
        self.refresh_stores();
        self.status_text =
            if enabled { format!("Enabled store {id}") } else { format!("Disabled store {id}") };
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
            id: id.clone(),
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
            self.status_text = format!("Could not add store: {err}");
            return;
        }
        self.selected_store_id = Some(id);
        self.refresh_stores();
        self.status_text = format!("Added {name}");
    }

    pub fn delete_store(&mut self, id: &str) {
        if let Err(err) = self.db.delete_store(id) {
            self.status_text = format!("Could not remove store: {err}");
            return;
        }
        if self.active_store_id.as_deref() == Some(id) {
            self.active_store_id = None;
        }
        self.refresh_stores();
        self.status_text = "Removed external store".to_string();
    }

    pub fn set_density(&mut self, density: UiDensity) {
        self.config.density = density;
        self.save_config();
        self.status_text = format!("Density: {}", density.display_name());
    }

    pub fn set_locale(&mut self, code: &str) {
        self.config.locale = code.to_string();
        self.save_config();
        self.status_text = format!("Language: {code}");
    }

    pub fn set_graphics_backend(&mut self, backend: GraphicsBackend) {
        self.config.default_graphics_backend = backend;
        self.save_config();
        self.status_text = format!("Default GPU: {}", backend.display_name());
    }

    pub fn toggle_hardlinks(&mut self) {
        self.config.use_hardlinks = !self.config.use_hardlinks;
        self.save_config();
        self.status_text = if self.config.use_hardlinks {
            "CAS hardlinks enabled".to_string()
        } else {
            "CAS hardlinks disabled".to_string()
        };
    }
}
