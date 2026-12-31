//! Local cross-instance sync profiles: managing profiles, seeding from an instance,
//! detecting installed client mod configs, and applying profiles cleanly.

use std::fs;
use std::path::PathBuf;

use tracing::warn;
use xcvoxel_core::{
    DEFAULT_SYNC_PROFILE_ID, InstanceSyncMode, KNOWN_CLIENT_CONFIGS, LoaderKind, LocalSyncConfig,
    SyncProfile, profile_slug, safe_join,
};
use xcvoxel_instance::{InstanceSettings, ServerList};
use xcvoxel_launch::{SyncReport, pull_profile, seed_profile_from_instance};

use crate::error::{AppError, AppResult};
use crate::launcher::Launcher;

/// Read-only summary of what a sync profile currently stores and how many instances follow it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncProfileStats {
    pub has_options: bool,
    pub server_count: usize,
    pub has_hotbar: bool,
    pub resource_packs: usize,
    pub shader_packs: usize,
    pub saved_configs: usize,
    pub instance_count: usize,
}

impl SyncProfileStats {
    pub fn has_any_data(&self) -> bool {
        self.has_options
            || self.server_count > 0
            || self.has_hotbar
            || self.resource_packs > 0
            || self.shader_packs > 0
            || self.saved_configs > 0
    }
}

/// A known client mod config with how many of the user's instances actually use it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedClientConfig {
    pub id: String,
    pub name: String,
    pub paths: Vec<String>,
    pub found_in_instances: usize,
}

impl Launcher {
    /// Load local cross-instance sync settings (`sync/profiles.toml`), auto-registering any
    /// legacy `sync_group` names used by existing instances.
    pub fn local_sync_config(&self) -> LocalSyncConfig {
        let mut config =
            LocalSyncConfig::load_or_default(&self.paths().sync_config_file()).unwrap_or_default();
        if let Ok(instances) = self.instances() {
            for inst in instances {
                if let Ok(settings) = self.settings(&inst)
                    && let Some(group) =
                        settings.sync_group.as_deref().map(str::trim).filter(|g| !g.is_empty())
                    && settings.sync.mode == InstanceSyncMode::Default
                    && settings.sync.profile.is_none()
                {
                    config.ensure_profile(group);
                }
            }
        }
        config
    }

    pub fn save_local_sync_config(&self, config: &LocalSyncConfig) -> AppResult<()> {
        Ok(config.save(&self.paths().sync_config_file())?)
    }

    /// Folder holding the shared files of a sync profile.
    pub fn sync_profile_dir(&self, profile_id: &str) -> AppResult<PathBuf> {
        let slug = profile_slug(profile_id);
        Ok(safe_join(&self.paths().sync_dir(), &slug)?)
    }

    /// Resolve whether `inst` participates in local sync, returning its profile directory and
    /// effective per-instance profile (with exclusions applied).
    pub fn resolve_instance_sync(
        &self,
        settings: &InstanceSettings,
    ) -> AppResult<Option<(PathBuf, SyncProfile)>> {
        let config = self.local_sync_config();
        let eff = settings.effective_sync();
        let profile = match eff.mode {
            InstanceSyncMode::Off => return Ok(None),
            InstanceSyncMode::Default => {
                if !config.enabled {
                    return Ok(None);
                }
                config
                    .profile(&config.default_profile)
                    .or_else(|| config.profile(DEFAULT_SYNC_PROFILE_ID))
                    .cloned()
            }
            InstanceSyncMode::Profile => {
                let Some(id) = eff.profile.as_deref().filter(|id| !id.is_empty()) else {
                    return Ok(None);
                };
                Some(
                    config
                        .profile(id)
                        .cloned()
                        .unwrap_or_else(|| SyncProfile::new(profile_slug(id), id)),
                )
            }
        };
        let Some(profile) = profile else {
            return Ok(None);
        };
        let dir =
            self.resolve_profile_dir_with_legacy(&profile.id, settings.sync_group.as_deref())?;
        Ok(Some((dir, eff.apply_exclusions(&profile))))
    }

    fn resolve_profile_dir_with_legacy(
        &self,
        profile_id: &str,
        legacy_group: Option<&str>,
    ) -> AppResult<PathBuf> {
        let dir = self.sync_profile_dir(profile_id)?;
        if !dir.exists()
            && let Some(group) = legacy_group.map(str::trim).filter(|g| !g.is_empty())
        {
            let hash = xcvoxel_net::hash_bytes(
                group.to_lowercase().as_bytes(),
                xcvoxel_net::HashAlgorithm::Sha1,
            );
            let legacy = safe_join(&self.paths().sync_dir(), &hash[..16])?;
            if legacy.is_dir() {
                return Ok(legacy);
            }
        }
        Ok(dir)
    }

    /// Count stored items and participating instances for `profile_id`.
    pub fn sync_profile_stats(&self, profile_id: &str) -> SyncProfileStats {
        let config = self.local_sync_config();
        let Ok(dir) = self.sync_profile_dir(profile_id) else {
            return SyncProfileStats::default();
        };
        let count_entries = |sub: &str| -> usize {
            fs::read_dir(dir.join(sub))
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
                .count()
        };
        let saved_configs = count_files_recursive(&dir.join("config"));
        let server_count = ServerList::load(&dir).map(|list| list.visible().count()).unwrap_or(0);
        let instance_count = self
            .instances()
            .unwrap_or_default()
            .into_iter()
            .filter(|inst| {
                let Ok(settings) = self.settings(inst) else { return false };
                let eff = settings.effective_sync();
                match eff.mode {
                    InstanceSyncMode::Off => false,
                    InstanceSyncMode::Default => {
                        config.enabled && config.default_profile == profile_id
                    }
                    InstanceSyncMode::Profile => eff.profile.as_deref() == Some(profile_id),
                }
            })
            .count();

        SyncProfileStats {
            has_options: dir.join("options.txt").is_file(),
            server_count,
            has_hotbar: dir.join("hotbar.nbt").is_file(),
            resource_packs: count_entries("resourcepacks"),
            shader_packs: count_entries("shaderpacks"),
            saved_configs,
            instance_count,
        }
    }

    /// Scan all instances to see which curated client-side mods are actually installed, sorting
    /// detected mods first so the user only sees relevant suggestions at the top.
    pub fn detect_client_configs(&self) -> Vec<DetectedClientConfig> {
        let instances = self.instances().unwrap_or_default();
        let mut results = Vec::with_capacity(KNOWN_CLIENT_CONFIGS.len());

        for known in KNOWN_CLIENT_CONFIGS {
            let mut found = 0usize;
            for inst in &instances {
                let game_dir = self.game_dir(inst);
                let has_file = known
                    .paths
                    .iter()
                    .any(|rel| safe_join(&game_dir.join("config"), rel).is_ok_and(|p| p.is_file()));
                let has_mod = has_file
                    || fs::read_dir(game_dir.join("mods")).into_iter().flatten().flatten().any(
                        |entry| {
                            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                            known.mod_hints.iter().any(|hint| name.contains(hint))
                        },
                    );
                if has_mod {
                    found += 1;
                }
            }
            results.push(DetectedClientConfig {
                id: known.id.to_string(),
                name: known.name.to_string(),
                paths: known.paths.iter().map(|p| (*p).to_string()).collect(),
                found_in_instances: found,
            });
        }

        // Detected mods come first (most instances first), then alphabetical.
        results.sort_by(|a, b| {
            b.found_in_instances.cmp(&a.found_in_instances).then_with(|| a.name.cmp(&b.name))
        });
        results
    }

    /// Seed a sync profile from an existing baseline instance.
    pub fn seed_sync_profile(
        &self,
        profile_id: &str,
        instance_id: &str,
        include_packs: bool,
    ) -> AppResult<SyncReport> {
        let inst = self.instance(instance_id)?;
        let config = self.local_sync_config();
        let profile = config
            .profile(profile_id)
            .cloned()
            .unwrap_or_else(|| SyncProfile::new(profile_slug(profile_id), profile_id));
        let profile_dir = self.sync_profile_dir(&profile.id)?;
        let game_dir = self.game_dir(&inst);
        let use_hardlinks = self.config().use_hardlinks;
        Ok(seed_profile_from_instance(
            &profile_dir,
            &game_dir,
            &profile,
            include_packs,
            use_hardlinks,
        )?)
    }

    /// Immediately apply an instance's resolved sync profile (pulls shared files into the instance).
    pub fn sync_instance_now(&self, instance_id: &str) -> AppResult<SyncReport> {
        let inst = self.instance(instance_id)?;
        let _guard = self.hold(instance_id)?;
        let settings = self.settings(&inst)?;
        let Some((profile_dir, profile)) = self.resolve_instance_sync(&settings)? else {
            return Ok(SyncReport::default());
        };
        let instance_dir = self.instance_dir(&inst);
        let game_dir = self.game_dir(&inst);
        let is_modded = inst.loader != LoaderKind::Vanilla;
        let use_hardlinks = self.config().use_hardlinks;
        let report = pull_profile(
            &profile_dir,
            &instance_dir,
            &game_dir,
            &profile,
            is_modded,
            use_hardlinks,
        )?;
        if !report.problems.is_empty() {
            return Err(AppError::Other(report.problems.join("\n")));
        }
        Ok(report)
    }

    /// Apply `profile_id` right now to every non-running instance following it.
    /// Returns the number of instances updated.
    pub fn sync_profile_to_instances(&self, profile_id: &str) -> AppResult<usize> {
        let config = self.local_sync_config();
        let use_hardlinks = self.config().use_hardlinks;
        let mut synced = 0usize;
        for inst in self.instances()? {
            let Ok(_guard) = self.hold(&inst.id) else { continue };
            let Ok(settings) = self.settings(&inst) else { continue };
            let eff = settings.effective_sync();
            let matches = match eff.mode {
                InstanceSyncMode::Off => false,
                InstanceSyncMode::Default => config.enabled && config.default_profile == profile_id,
                InstanceSyncMode::Profile => eff.profile.as_deref() == Some(profile_id),
            };
            if !matches {
                continue;
            }
            if let Ok(Some((profile_dir, profile))) = self.resolve_instance_sync(&settings) {
                let instance_dir = self.instance_dir(&inst);
                let game_dir = self.game_dir(&inst);
                let is_modded = inst.loader != LoaderKind::Vanilla;
                match pull_profile(
                    &profile_dir,
                    &instance_dir,
                    &game_dir,
                    &profile,
                    is_modded,
                    use_hardlinks,
                ) {
                    Ok(report) => {
                        synced += 1;
                        for problem in report.problems {
                            warn!(instance = %inst.name, problem, "could not share everything");
                        }
                    }
                    Err(err) => warn!(instance = %inst.name, %err, "could not sync instance"),
                }
            }
        }
        Ok(synced)
    }

    /// Ensure the shared resource packs or shader packs folder exists for `profile_id` and return
    /// its path so the UI can open it in the file manager.
    pub fn shared_packs_dir(&self, profile_id: &str, shaders: bool) -> AppResult<PathBuf> {
        let sub = if shaders { "shaderpacks" } else { "resourcepacks" };
        let dir = self.sync_profile_dir(profile_id)?.join(sub);
        fs::create_dir_all(&dir).map_err(AppError::io(&dir))?;
        Ok(dir)
    }

    /// Delete a custom sync profile and reset any instance pinned to it back to `Default`.
    pub fn delete_sync_profile(&self, profile_id: &str) -> AppResult<()> {
        let mut config = self.local_sync_config();
        if !config.remove_profile(profile_id) {
            return Ok(());
        }
        self.save_local_sync_config(&config)?;
        for inst in self.instances()? {
            if let Ok(mut settings) = self.settings(&inst) {
                let eff = settings.effective_sync();
                if eff.mode == InstanceSyncMode::Profile
                    && eff.profile.as_deref() == Some(profile_id)
                {
                    settings.sync.mode = InstanceSyncMode::Default;
                    settings.sync.profile = None;
                    settings.sync_group = None;
                    let _ = self.save_settings(&inst, &settings);
                }
            }
        }
        if let Ok(dir) = self.sync_profile_dir(profile_id)
            && dir.is_dir()
        {
            let _ = fs::remove_dir_all(&dir);
        }
        Ok(())
    }
}

fn count_files_recursive(dir: &PathBuf) -> usize {
    if !dir.is_dir() {
        return 0;
    }
    let mut count = 0usize;
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            count += count_files_recursive(&path);
        } else if path.is_file() {
            count += 1;
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use xcvoxel_instance::ServerEntry;

    use super::*;
    use crate::instances;

    #[test]
    fn seed_profile_and_sync_to_new_and_existing_instances() {
        let (_tmp, launcher) = instances::tests::launcher();
        let a = launcher.create_instance(instances::tests::fabric("Main")).expect("create a");
        let game_a = launcher.game_dir(&a);
        fs::write(
            game_a.join("options.txt"),
            "version:4440\nmouseSensitivity:0.8\nrenderDistance:20\n",
        )
        .unwrap();
        let mut servers = ServerList::load(&game_a).unwrap();
        servers.entries.push(ServerEntry::new("Lobby", "play.example.org"));
        servers.save().unwrap();
        fs::create_dir_all(game_a.join("mods")).unwrap();
        fs::create_dir_all(game_a.join("config")).unwrap();
        fs::write(game_a.join("mods/sodium-fabric.jar"), b"jar").unwrap();
        fs::write(game_a.join("config/sodium-options.json"), r#"{"fps":true}"#).unwrap();

        let detected = launcher.detect_client_configs();
        assert_eq!(detected[0].id, "sodium");
        assert_eq!(detected[0].found_in_instances, 1);

        let mut cfg = launcher.local_sync_config();
        cfg.enabled = true;
        cfg.profile_mut(DEFAULT_SYNC_PROFILE_ID)
            .unwrap()
            .set_mod_config("sodium-options.json", true);
        launcher.save_local_sync_config(&cfg).unwrap();

        launcher.seed_sync_profile(DEFAULT_SYNC_PROFILE_ID, &a.id, false).unwrap();
        let stats = launcher.sync_profile_stats(DEFAULT_SYNC_PROFILE_ID);
        assert!(stats.has_options);
        assert_eq!(stats.server_count, 1);
        assert_eq!(stats.saved_configs, 1);

        // New instance automatically inherits synced options and servers upon creation.
        let b = launcher.create_instance(instances::tests::fabric("Fresh")).expect("create b");
        let game_b = launcher.game_dir(&b);
        let opts_b = fs::read_to_string(game_b.join("options.txt")).unwrap();
        assert!(opts_b.contains("mouseSensitivity:0.8"));
        assert!(!opts_b.contains("renderDistance:20"), "video stays off by default");
        let servers_b = ServerList::load(&game_b).unwrap();
        assert_eq!(servers_b.visible_addresses(), vec!["play.example.org"]);
    }
}
