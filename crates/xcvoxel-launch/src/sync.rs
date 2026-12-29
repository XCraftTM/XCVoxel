//! Smart local cross-instance sync (options categories, NBT server-list merge, hotbars,
//! command history, hardlinked packs, allowlisted client mod configs) and dev build injection.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use xcvoxel_core::{
    OptionsSyncCategories, SyncProfile, known_client_config, normalize_config_path,
    normalize_game_path, safe_join, write_file_atomic,
};
use xcvoxel_instance::ServerList;
use xcvoxel_net::{HashAlgorithm, hash_bytes, hash_file};

use crate::error::{LaunchError, LaunchResult};

const OPTIONS: &str = "options.txt";
const SERVERS: &str = "servers.dat";
const SERVER_TOMBSTONES: &str = "servers_tombstones.json";
const HOTBAR: &str = "hotbar.nbt";
const COMMAND_HISTORY: &str = "command_history.txt";
const SYNC_STATE_FILE: &str = ".xcvoxel-sync-state.json";
const MAX_COMMAND_HISTORY: usize = 50;
const MAX_TOMBSTONES: usize = 200;

/// Options that belong strictly to one instance or machine hardware and are never shared.
const PRIVATE_OPTIONS: [&str; 11] = [
    "version",
    "lastServer",
    "preferredGraphicsBackend",
    "resourcePacks",
    "incompatibleResourcePacks",
    "startedCleanly",
    "fullscreenResolution",
    "soundDevice",
    "overrideWidth",
    "overrideHeight",
    "tutorialStep",
];

const CONTROL_OPTIONS: [&str; 11] = [
    "mouseSensitivity",
    "invertYMouse",
    "autoJump",
    "toggleCrouch",
    "toggleSprint",
    "discrete_mouse_scroll",
    "touchscreen",
    "rawMouseInput",
    "mouseWheelSensitivity",
    "operatorItemsTab",
    "mainHand",
];

const AUDIO_OPTIONS: [&str; 4] =
    ["showSubtitles", "directionalAudio", "musicFrequency", "showNowPlayingToast"];

const VIDEO_OPTIONS: [&str; 27] = [
    "fov",
    "gamma",
    "renderDistance",
    "simulationDistance",
    "entityDistanceScaling",
    "guiScale",
    "particles",
    "maxFps",
    "graphicsMode",
    "ao",
    "prioritizeChunkUpdates",
    "biomeBlendRadius",
    "renderClouds",
    "clouds",
    "fullscreen",
    "enableVsync",
    "useVbo",
    "entityShadows",
    "attackIndicator",
    "mipmapLevels",
    "bobView",
    "fboEnable",
    "anaglyph3d",
    "inactivityFpsLimit",
    "menuBackgroundBlurriness",
    "cloudRange",
    "chunkBuilderMode",
];

const INTERFACE_OPTIONS: [&str; 23] = [
    "lang",
    "forceUnicodeFont",
    "japaneseGlyphVariants",
    "narrator",
    "narratorHotkey",
    "highContrast",
    "highContrastBlockOutline",
    "darkMojangBackground",
    "textBackgroundOpacity",
    "backgroundForChatOnly",
    "hideSplashTexts",
    "reducedDebugInfo",
    "snooperEnabled",
    "realmsNotifications",
    "allowServerListing",
    "skipMultiplayerWarning",
    "joinedFirstServer",
    "hideMatchedNames",
    "damageTiltStrength",
    "glintSpeed",
    "glintStrength",
    "fovEffectScale",
    "distortionEffectScale",
];

const INTERFACE_EXTRA: [&str; 5] = [
    "darknessEffectScale",
    "notificationDisplayTime",
    "rotateWithMinecart",
    "pauseOnLostFocus",
    "autoSuggestions",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OptionCategory {
    Private,
    Controls,
    Audio,
    InterfaceAndChat,
    Video,
    Other,
}

fn classify_option(key: &str) -> OptionCategory {
    if PRIVATE_OPTIONS.contains(&key) {
        return OptionCategory::Private;
    }
    if key.starts_with("key_") || CONTROL_OPTIONS.contains(&key) {
        return OptionCategory::Controls;
    }
    if key.starts_with("soundCategory_") || AUDIO_OPTIONS.contains(&key) {
        return OptionCategory::Audio;
    }
    if key.starts_with("chat")
        || key.starts_with("modelPart_")
        || key == "onlyShowSecureChat"
        || INTERFACE_OPTIONS.contains(&key)
        || INTERFACE_EXTRA.contains(&key)
    {
        return OptionCategory::InterfaceAndChat;
    }
    if VIDEO_OPTIONS.contains(&key) || key.starts_with("of") {
        return OptionCategory::Video;
    }
    OptionCategory::Other
}

fn option_allowed(key: &str, categories: &OptionsSyncCategories) -> bool {
    match classify_option(key) {
        OptionCategory::Private | OptionCategory::Other => false,
        OptionCategory::Controls => categories.controls,
        OptionCategory::Audio => categories.audio,
        OptionCategory::InterfaceAndChat => categories.interface_and_chat,
        OptionCategory::Video => categories.video,
    }
}

/// Summary of what a pull, push, or seed operation actually changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncReport {
    pub options_updated: usize,
    pub servers_merged: bool,
    pub hotbar_synced: bool,
    pub commands_merged: bool,
    pub packs_linked: usize,
    pub configs_synced: usize,
    pub custom_files_synced: usize,
}

impl SyncReport {
    pub fn any_change(&self) -> bool {
        self.options_updated > 0
            || self.servers_merged
            || self.hotbar_synced
            || self.commands_merged
            || self.packs_linked > 0
            || self.configs_synced > 0
            || self.custom_files_synced > 0
    }
}

/// Per-instance tracking state stored beside `instance.toml` (outside `minecraft/`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct InstanceSyncState {
    /// Lowercase server addresses observed after the last pull/push.
    last_servers: Vec<String>,
    /// SHA-256 of `options.txt` after the last pull/push.
    options_hash: Option<String>,
    /// SHA-256 of `hotbar.nbt` after the last pull/push.
    hotbar_hash: Option<String>,
    /// SHA-256 of each synced client mod config relative path after the last pull/push.
    config_hashes: BTreeMap<String, String>,
    /// SHA-256 of each synced custom file relative to `minecraft/` after the last pull/push.
    custom_file_hashes: BTreeMap<String, String>,
    /// Entry names inside `resourcepacks/` that were linked by sync (so removals stay safe).
    linked_resource_packs: Vec<String>,
    /// Entry names inside `shaderpacks/` that were linked by sync.
    linked_shader_packs: Vec<String>,
}

impl InstanceSyncState {
    fn load(instance_dir: &Path) -> Self {
        let path = instance_dir.join(SYNC_STATE_FILE);
        fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    fn save(&self, instance_dir: &Path) -> LaunchResult<()> {
        let path = instance_dir.join(SYNC_STATE_FILE);
        let bytes = serde_json::to_vec_pretty(self)?;
        Ok(write_file_atomic(&path, &bytes)?)
    }
}

fn load_tombstones(profile_dir: &Path) -> Vec<String> {
    let path = profile_dir.join(SERVER_TOMBSTONES);
    fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_tombstones(profile_dir: &Path, tombstones: &[String]) -> LaunchResult<()> {
    let path = profile_dir.join(SERVER_TOMBSTONES);
    let trimmed = if tombstones.len() > MAX_TOMBSTONES {
        &tombstones[tombstones.len() - MAX_TOMBSTONES..]
    } else {
        tombstones
    };
    let bytes = serde_json::to_vec_pretty(trimmed)?;
    Ok(write_file_atomic(&path, &bytes)?)
}

/// Legacy helper kept for compatibility: pulls all option categories and `servers.dat`.
pub fn pull_shared_files(group_dir: &Path, game_dir: &Path) -> LaunchResult<()> {
    let all = OptionsSyncCategories {
        controls: true,
        audio: true,
        interface_and_chat: true,
        video: true,
    };
    merge_options(&group_dir.join(OPTIONS), &game_dir.join(OPTIONS), &all)?;
    copy_if_present(&group_dir.join(SERVERS), &game_dir.join(SERVERS))?;
    Ok(())
}

/// Legacy helper kept for compatibility: pushes all option categories and `servers.dat`.
pub fn push_shared_files(group_dir: &Path, game_dir: &Path) -> LaunchResult<()> {
    let all = OptionsSyncCategories {
        controls: true,
        audio: true,
        interface_and_chat: true,
        video: true,
    };
    merge_options(&game_dir.join(OPTIONS), &group_dir.join(OPTIONS), &all)?;
    copy_if_present(&game_dir.join(SERVERS), &group_dir.join(SERVERS))?;
    Ok(())
}

/// Pull shared settings, servers, packs, and client mod configs from `profile_dir` into an
/// instance before launch (or on manual sync).
pub fn pull_profile(
    profile_dir: &Path,
    instance_dir: &Path,
    game_dir: &Path,
    profile: &SyncProfile,
    is_modded: bool,
    use_hardlinks: bool,
) -> LaunchResult<SyncReport> {
    let mut report = SyncReport::default();
    let mut state = InstanceSyncState::load(instance_dir);

    if profile.options.any() {
        report.options_updated =
            merge_options(&profile_dir.join(OPTIONS), &game_dir.join(OPTIONS), &profile.options)?;
        state.options_hash = file_sha256(&game_dir.join(OPTIONS));
    }

    if profile.servers {
        let tombstones = load_tombstones(profile_dir);
        let incoming = ServerList::load(profile_dir)?;
        let mut target = ServerList::load(game_dir)?;
        if target.merge_from(&incoming, &tombstones) {
            target.save()?;
            report.servers_merged = true;
        }
        state.last_servers = target.visible_addresses();
    }

    if profile.hotbar_and_commands {
        if copy_if_different(&profile_dir.join(HOTBAR), &game_dir.join(HOTBAR))? {
            report.hotbar_synced = true;
        }
        state.hotbar_hash = file_sha256(&game_dir.join(HOTBAR));
        if merge_command_history(
            &profile_dir.join(COMMAND_HISTORY),
            &game_dir.join(COMMAND_HISTORY),
        )? {
            report.commands_merged = true;
        }
    }

    if profile.resource_packs {
        let (linked, count) = sync_shared_packs(
            &profile_dir.join("resourcepacks"),
            &game_dir.join("resourcepacks"),
            &state.linked_resource_packs,
            use_hardlinks,
        )?;
        state.linked_resource_packs = linked;
        report.packs_linked += count;
    }

    if profile.shader_packs {
        let (linked, count) = sync_shared_packs(
            &profile_dir.join("shaderpacks"),
            &game_dir.join("shaderpacks"),
            &state.linked_shader_packs,
            use_hardlinks,
        )?;
        state.linked_shader_packs = linked;
        report.packs_linked += count;
    }

    for rel in &profile.mod_configs {
        let Some(norm) = normalize_config_path(rel) else { continue };
        let src = safe_join(&profile_dir.join("config"), &norm)?;
        if !src.is_file() {
            continue;
        }
        let dst = safe_join(&game_dir.join("config"), &norm)?;
        if !should_receive_mod_config(game_dir, &norm, &dst, is_modded) {
            continue;
        }
        if copy_if_different(&src, &dst)? {
            report.configs_synced += 1;
        }
        if let Some(hash) = file_sha256(&dst) {
            state.config_hashes.insert(norm, hash);
        }
    }

    let files_pool = profile_dir.join("files");
    for rel in &profile.custom_paths {
        let Some(norm) = normalize_game_path(rel, false) else { continue };
        report.custom_files_synced +=
            pull_custom_entry(&files_pool, game_dir, &norm, &mut state.custom_file_hashes)?;
    }

    state.save(instance_dir)?;
    Ok(report)
}

/// Push changes made inside `game_dir` during a session back into `profile_dir`.
pub fn push_profile(
    profile_dir: &Path,
    instance_dir: &Path,
    game_dir: &Path,
    profile: &SyncProfile,
) -> LaunchResult<SyncReport> {
    fs::create_dir_all(profile_dir).map_err(LaunchError::io(profile_dir))?;
    let mut report = SyncReport::default();
    let mut state = InstanceSyncState::load(instance_dir);

    if profile.options.any() {
        let inst_options = game_dir.join(OPTIONS);
        let current_hash = file_sha256(&inst_options);
        let changed = current_hash.is_some() && current_hash != state.options_hash;
        if changed || !profile_dir.join(OPTIONS).is_file() {
            report.options_updated =
                merge_options(&inst_options, &profile_dir.join(OPTIONS), &profile.options)?;
            state.options_hash = current_hash;
        }
    }

    if profile.servers && game_dir.join(SERVERS).is_file() {
        let current = ServerList::load(game_dir)?;
        let current_addrs = current.visible_addresses();
        let current_set: BTreeSet<&str> = current_addrs.iter().map(String::as_str).collect();
        let prev_set: BTreeSet<&str> = state.last_servers.iter().map(String::as_str).collect();

        let deleted: Vec<String> =
            prev_set.difference(&current_set).map(|addr| (*addr).to_string()).collect();
        let added: BTreeSet<&str> = current_set.difference(&prev_set).copied().collect();

        let mut tombstones = load_tombstones(profile_dir);
        tombstones.retain(|addr| !added.contains(addr.as_str()));
        for addr in &deleted {
            if !tombstones.iter().any(|t| t.eq_ignore_ascii_case(addr)) {
                tombstones.push(addr.clone());
            }
        }
        save_tombstones(profile_dir, &tombstones)?;

        let mut shared = ServerList::load(profile_dir)?;
        if shared.merge_from(&current, &deleted) {
            shared.save()?;
            report.servers_merged = true;
        }
        state.last_servers = current_addrs;
    }

    if profile.hotbar_and_commands {
        let inst_hotbar = game_dir.join(HOTBAR);
        let current_hash = file_sha256(&inst_hotbar);
        if current_hash.is_some()
            && (current_hash != state.hotbar_hash || !profile_dir.join(HOTBAR).is_file())
            && copy_if_different(&inst_hotbar, &profile_dir.join(HOTBAR))?
        {
            report.hotbar_synced = true;
        }
        state.hotbar_hash = current_hash;

        if merge_command_history(
            &game_dir.join(COMMAND_HISTORY),
            &profile_dir.join(COMMAND_HISTORY),
        )? {
            report.commands_merged = true;
        }
    }

    for rel in &profile.mod_configs {
        let Some(norm) = normalize_config_path(rel) else { continue };
        let src = safe_join(&game_dir.join("config"), &norm)?;
        if !src.is_file() {
            continue;
        }
        let dst = safe_join(&profile_dir.join("config"), &norm)?;
        let current_hash = file_sha256(&src);
        let changed = current_hash.as_deref() != state.config_hashes.get(&norm).map(String::as_str);
        if (changed || !dst.is_file()) && copy_if_different(&src, &dst)? {
            report.configs_synced += 1;
        }
        if let Some(hash) = current_hash {
            state.config_hashes.insert(norm, hash);
        }
    }

    let files_pool = profile_dir.join("files");
    for rel in &profile.custom_paths {
        let Some(norm) = normalize_game_path(rel, false) else { continue };
        report.custom_files_synced +=
            push_custom_entry(game_dir, &files_pool, &norm, &mut state.custom_file_hashes)?;
    }

    state.save(instance_dir)?;
    Ok(report)
}

/// Populate `profile_dir` from a chosen baseline instance.
pub fn seed_profile_from_instance(
    profile_dir: &Path,
    game_dir: &Path,
    profile: &SyncProfile,
    include_packs: bool,
    use_hardlinks: bool,
) -> LaunchResult<SyncReport> {
    fs::create_dir_all(profile_dir).map_err(LaunchError::io(profile_dir))?;
    let mut report = SyncReport::default();

    if profile.options.any() {
        report.options_updated =
            merge_options(&game_dir.join(OPTIONS), &profile_dir.join(OPTIONS), &profile.options)?;
    }

    if profile.servers && game_dir.join(SERVERS).is_file() {
        let incoming = ServerList::load(game_dir)?;
        let mut shared = ServerList::load(profile_dir)?;
        if shared.merge_from(&incoming, &[]) {
            shared.save()?;
            report.servers_merged = true;
        }
    }

    if profile.hotbar_and_commands {
        if copy_if_different(&game_dir.join(HOTBAR), &profile_dir.join(HOTBAR))? {
            report.hotbar_synced = true;
        }
        if merge_command_history(
            &game_dir.join(COMMAND_HISTORY),
            &profile_dir.join(COMMAND_HISTORY),
        )? {
            report.commands_merged = true;
        }
    }

    if include_packs {
        if profile.resource_packs {
            report.packs_linked += copy_packs_into_pool(
                &game_dir.join("resourcepacks"),
                &profile_dir.join("resourcepacks"),
                use_hardlinks,
            )?;
        }
        if profile.shader_packs {
            report.packs_linked += copy_packs_into_pool(
                &game_dir.join("shaderpacks"),
                &profile_dir.join("shaderpacks"),
                use_hardlinks,
            )?;
        }
    }

    for rel in &profile.mod_configs {
        let Some(norm) = normalize_config_path(rel) else { continue };
        let src = safe_join(&game_dir.join("config"), &norm)?;
        if !src.is_file() {
            continue;
        }
        let dst = safe_join(&profile_dir.join("config"), &norm)?;
        if copy_if_different(&src, &dst)? {
            report.configs_synced += 1;
        }
    }

    let files_pool = profile_dir.join("files");
    let mut ignored = BTreeMap::new();
    for rel in &profile.custom_paths {
        let Some(norm) = normalize_game_path(rel, false) else { continue };
        report.custom_files_synced +=
            push_custom_entry(game_dir, &files_pool, &norm, &mut ignored)?;
    }

    Ok(report)
}

fn is_volatile_sync_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "session.lock"
        || lower == ".ds_store"
        || lower == "thumbs.db"
        || lower.ends_with(".tmp")
}

fn collect_relative_files(base: &Path, rel: &str, out: &mut Vec<String>) -> LaunchResult<()> {
    let path = safe_join(base, rel)?;
    if path.is_file() {
        if let Some(name) = path.file_name().and_then(|n| n.to_str())
            && !is_volatile_sync_file(name)
        {
            out.push(rel.to_string());
        }
        return Ok(());
    }
    if !path.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(&path).map_err(LaunchError::io(&path))?.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_string) else { continue };
        if is_volatile_sync_file(&name) {
            continue;
        }
        let child_rel = format!("{rel}/{name}");
        let child_path = entry.path();
        if child_path.is_dir() {
            collect_relative_files(base, &child_rel, out)?;
        } else if child_path.is_file() {
            out.push(child_rel);
        }
    }
    Ok(())
}

fn pull_custom_entry(
    pool_root: &Path,
    game_dir: &Path,
    rel: &str,
    hashes: &mut BTreeMap<String, String>,
) -> LaunchResult<usize> {
    let mut files = Vec::new();
    collect_relative_files(pool_root, rel, &mut files)?;
    let mut count = 0usize;
    for file_rel in files {
        let src = safe_join(pool_root, &file_rel)?;
        let dst = safe_join(game_dir, &file_rel)?;
        if copy_if_different(&src, &dst)? {
            count += 1;
        }
        if let Some(hash) = file_sha256(&dst) {
            hashes.insert(file_rel, hash);
        }
    }
    Ok(count)
}

fn push_custom_entry(
    game_dir: &Path,
    pool_root: &Path,
    rel: &str,
    hashes: &mut BTreeMap<String, String>,
) -> LaunchResult<usize> {
    let mut files = Vec::new();
    collect_relative_files(game_dir, rel, &mut files)?;
    let mut count = 0usize;
    for file_rel in files {
        let src = safe_join(game_dir, &file_rel)?;
        let dst = safe_join(pool_root, &file_rel)?;
        let current = file_sha256(&src);
        let changed = current.as_deref() != hashes.get(&file_rel).map(String::as_str);
        if (changed || !dst.is_file()) && copy_if_different(&src, &dst)? {
            count += 1;
        }
        if let Some(hash) = current {
            hashes.insert(file_rel, hash);
        }
    }
    Ok(count)
}

fn should_receive_mod_config(game_dir: &Path, norm_rel: &str, dst: &Path, is_modded: bool) -> bool {
    if dst.is_file() {
        return true;
    }
    if !is_modded {
        return false;
    }
    let mods_dir = game_dir.join("mods");
    if !mods_dir.is_dir() {
        return false;
    }
    let Some(known) = known_client_config(norm_rel) else {
        // Custom user-added config path applies to modded instances.
        return true;
    };
    fs::read_dir(&mods_dir).into_iter().flatten().flatten().any(|entry| {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        known.mod_hints.iter().any(|hint| name.contains(hint))
    })
}

fn file_sha256(path: &Path) -> Option<String> {
    path.is_file().then(|| hash_file(path, HashAlgorithm::Sha256).ok()).flatten()
}

fn copy_if_present(source: &Path, target: &Path) -> LaunchResult<bool> {
    if source.is_file() {
        let bytes = fs::read(source).map_err(LaunchError::io(source))?;
        write_file_atomic(target, &bytes)?;
        return Ok(true);
    }
    Ok(false)
}

fn copy_if_different(source: &Path, target: &Path) -> LaunchResult<bool> {
    if !source.is_file() {
        return Ok(false);
    }
    let bytes = fs::read(source).map_err(LaunchError::io(source))?;
    if target.is_file()
        && let Ok(existing) = fs::read(target)
        && existing == bytes
    {
        return Ok(false);
    }
    write_file_atomic(target, &bytes)?;
    Ok(true)
}

fn merge_command_history(source: &Path, target: &Path) -> LaunchResult<bool> {
    if !source.is_file() {
        return Ok(false);
    }
    let read = |path: &Path| -> Vec<String> {
        fs::read_to_string(path)
            .ok()
            .map(|raw| raw.lines().filter(|l| !l.trim().is_empty()).map(str::to_string).collect())
            .unwrap_or_default()
    };
    let incoming = read(source);
    let existing = read(target);
    let mut merged = existing.clone();
    for line in incoming {
        if let Some(pos) = merged.iter().position(|item| item == &line) {
            merged.remove(pos);
        }
        merged.push(line);
    }
    if merged.len() > MAX_COMMAND_HISTORY {
        merged.drain(..merged.len() - MAX_COMMAND_HISTORY);
    }
    if merged == existing {
        return Ok(false);
    }
    let encoded: String = merged.iter().map(|line| format!("{line}\n")).collect();
    write_file_atomic(target, encoded.as_bytes())?;
    Ok(true)
}

/// Hardlink (or copy) shared pack files/folders from `pool_dir` into `target_dir`, removing only
/// entries that were previously linked by XCVoxel and are no longer in `pool_dir`.
fn sync_shared_packs(
    pool_dir: &Path,
    target_dir: &Path,
    previously_linked: &[String],
    use_hardlinks: bool,
) -> LaunchResult<(Vec<String>, usize)> {
    let mut pool_entries = Vec::new();
    if pool_dir.is_dir() {
        for entry in fs::read_dir(pool_dir).map_err(LaunchError::io(pool_dir))?.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            pool_entries.push((name, entry.path()));
        }
    }
    pool_entries.sort_by(|a, b| a.0.cmp(&b.0));

    let current_names: BTreeSet<&str> = pool_entries.iter().map(|(n, _)| n.as_str()).collect();
    // Clean up entries that XCVoxel linked earlier and the user later removed from the shared pool.
    for old_name in previously_linked {
        if !current_names.contains(old_name.as_str())
            && let Ok(stale) = safe_join(target_dir, old_name)
        {
            if stale.is_dir() {
                let _ = fs::remove_dir_all(&stale);
            } else if stale.is_file() {
                let _ = fs::remove_file(&stale);
            }
        }
    }

    if pool_entries.is_empty() {
        return Ok((Vec::new(), 0));
    }
    fs::create_dir_all(target_dir).map_err(LaunchError::io(target_dir))?;

    let mut linked = Vec::new();
    let mut count = 0usize;
    for (name, src) in pool_entries {
        let dst = safe_join(target_dir, &name)?;
        if src.is_file() {
            if link_or_copy_file(&src, &dst, use_hardlinks)? {
                count += 1;
            }
            linked.push(name);
        } else if src.is_dir() {
            if link_or_copy_dir(&src, &dst, use_hardlinks)? {
                count += 1;
            }
            linked.push(name);
        }
    }
    Ok((linked, count))
}

fn copy_packs_into_pool(
    instance_dir: &Path,
    pool_dir: &Path,
    use_hardlinks: bool,
) -> LaunchResult<usize> {
    if !instance_dir.is_dir() {
        return Ok(0);
    }
    fs::create_dir_all(pool_dir).map_err(LaunchError::io(pool_dir))?;
    let mut count = 0usize;
    for entry in fs::read_dir(instance_dir).map_err(LaunchError::io(instance_dir))?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let src = entry.path();
        let dst = safe_join(pool_dir, &name)?;
        let changed = if src.is_file() {
            link_or_copy_file(&src, &dst, use_hardlinks)?
        } else if src.is_dir() {
            link_or_copy_dir(&src, &dst, use_hardlinks)?
        } else {
            false
        };
        if changed {
            count += 1;
        }
    }
    Ok(count)
}

fn link_or_copy_file(src: &Path, dst: &Path, use_hardlinks: bool) -> LaunchResult<bool> {
    let src_meta = fs::metadata(src).map_err(LaunchError::io(src))?;
    if dst.is_file()
        && let Ok(dst_meta) = fs::metadata(dst)
        && dst_meta.len() == src_meta.len()
        && file_sha256(src) == file_sha256(dst)
    {
        return Ok(false);
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(LaunchError::io(parent))?;
    }
    if dst.exists() {
        fs::remove_file(dst).map_err(LaunchError::io(dst))?;
    }
    if use_hardlinks && fs::hard_link(src, dst).is_ok() {
        return Ok(true);
    }
    let bytes = fs::read(src).map_err(LaunchError::io(src))?;
    write_file_atomic(dst, &bytes)?;
    Ok(true)
}

fn link_or_copy_dir(src: &Path, dst: &Path, use_hardlinks: bool) -> LaunchResult<bool> {
    fs::create_dir_all(dst).map_err(LaunchError::io(dst))?;
    let mut changed = false;
    for entry in fs::read_dir(src).map_err(LaunchError::io(src))?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let child_src = entry.path();
        let child_dst = safe_join(dst, &name)?;
        if child_src.is_dir() {
            changed |= link_or_copy_dir(&child_src, &child_dst, use_hardlinks)?;
        } else if child_src.is_file() {
            changed |= link_or_copy_file(&child_src, &child_dst, use_hardlinks)?;
        }
    }
    Ok(changed)
}

/// Take over allowed options from `source` into `target`. Options outside the chosen categories,
/// private instance options, and mod-only options on `target` stay untouched.
fn merge_options(
    source: &Path,
    target: &Path,
    categories: &OptionsSyncCategories,
) -> LaunchResult<usize> {
    if !source.is_file() || !categories.any() {
        return Ok(0);
    }
    let read = |path: &Path| -> LaunchResult<Vec<(String, String)>> {
        if !path.is_file() {
            return Ok(Vec::new());
        }
        let raw = fs::read_to_string(path).map_err(LaunchError::io(path))?;
        Ok(raw
            .lines()
            .filter_map(|line| line.split_once(':'))
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect())
    };
    let incoming = read(source)?;
    let mut merged = read(target)?;
    // Minecraft 1.13 renamed all keys, so key bindings only fit versions on the same side of it.
    let named_keys = |options: &[(String, String)]| {
        let binding = options.iter().find(|(key, _)| key.starts_with("key_"));
        binding.map(|(_, value)| value.starts_with("key."))
    };
    let target_keys = named_keys(&merged);
    let keys_fit = target_keys.is_none() || named_keys(&incoming) == target_keys;

    let mut updated = 0usize;
    for (key, value) in incoming {
        if !option_allowed(&key, categories) || (key.starts_with("key_") && !keys_fit) {
            continue;
        }
        match merged.iter_mut().find(|(existing, _)| *existing == key) {
            Some(entry) if entry.1 != value => {
                entry.1 = value;
                updated += 1;
            }
            Some(_) => {}
            None => {
                merged.push((key, value));
                updated += 1;
            }
        }
    }
    if updated == 0 && target.is_file() {
        return Ok(0);
    }
    let text: String = merged.iter().map(|(key, value)| format!("{key}:{value}\n")).collect();
    let old_hash = file_sha256(target);
    if old_hash.as_deref() == Some(hash_bytes(text.as_bytes(), HashAlgorithm::Sha256).as_str()) {
        return Ok(0);
    }
    write_file_atomic(target, text.as_bytes())?;
    Ok(updated)
}

/// Copy the newest JAR of a Gradle project into `mods`, replacing the previous one.
/// Returns the file name, or `None` when the project has not been built.
pub fn install_dev_build(project: &Path, game_dir: &Path) -> LaunchResult<Option<String>> {
    let mut newest: Option<(SystemTime, PathBuf)> = None;
    // Multi-loader projects keep one `build` folder per loader; the chosen folder is that one.
    for entry in fs::read_dir(project.join("build/libs")).into_iter().flatten().flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        let extra = ["-sources.jar", "-javadoc.jar", "-dev.jar", "-dev-shadow.jar", "-all-dev.jar"];
        if !name.ends_with(".jar") || extra.iter().any(|suffix| name.ends_with(suffix)) {
            continue;
        }
        let modified = entry.metadata().and_then(|meta| meta.modified());
        let modified = modified.map_err(LaunchError::io(&path))?;
        if newest.as_ref().is_none_or(|(time, _)| modified > *time) {
            newest = Some((modified, path));
        }
    }
    let Some((_, source)) = newest else { return Ok(None) };
    let name = source.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mods = game_dir.join("mods");
    fs::create_dir_all(&mods).map_err(LaunchError::io(&mods))?;

    let marker = mods.join(".xcvoxel-dev");
    if let Ok(previous) = fs::read_to_string(&marker)
        && previous != name
        && let Ok(old) = xcvoxel_core::safe_join(&mods, previous.trim())
        && old.is_file()
    {
        fs::remove_file(&old).map_err(LaunchError::io(&old))?;
    }
    let target = mods.join(&name);
    fs::copy(&source, &target).map_err(LaunchError::io(&source))?;
    write_file_atomic(&marker, name.as_bytes())?;
    Ok(Some(name))
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;
    use xcvoxel_instance::ServerEntry;

    use super::*;

    #[test]
    fn groups_share_options_but_not_private_ones() {
        let tmp = TempDir::new().expect("temp dir");
        let (group, a, b) = (tmp.path().join("g"), tmp.path().join("a"), tmp.path().join("b"));
        fs::create_dir_all(&a).expect("a");
        fs::create_dir_all(&b).expect("b");
        fs::write(a.join(OPTIONS), "version:5136\nfov:0.5\nkey_key.jump:key.keyboard.space\n")
            .expect("a options");
        fs::write(a.join(SERVERS), b"servers").expect("servers");
        fs::write(b.join(OPTIONS), "version:1\nfov:0.0\nkey_key.jump:57\nonlyB:1\n").expect("b");

        pull_shared_files(&group, &b).expect("empty group changes nothing");
        push_shared_files(&group, &a).expect("push");
        pull_shared_files(&group, &b).expect("pull");
        assert_eq!(
            fs::read_to_string(b.join(OPTIONS)).expect("read"),
            "version:1\nfov:0.5\nkey_key.jump:57\nonlyB:1\n",
            "old key codes stay, everything else follows the group"
        );
        assert_eq!(fs::read(b.join(SERVERS)).expect("read"), b"servers");
    }

    #[test]
    fn categories_filter_video_while_keeping_controls_and_audio() {
        let tmp = TempDir::new().expect("temp dir");
        let profile_dir = tmp.path().join("profile");
        let inst_dir = tmp.path().join("inst");
        let game_dir = inst_dir.join("minecraft");
        fs::create_dir_all(&profile_dir).unwrap();
        fs::create_dir_all(&game_dir).unwrap();

        fs::write(
            profile_dir.join(OPTIONS),
            "renderDistance:24\nmouseSensitivity:0.75\nsoundCategory_music:0.0\nlang:de_de\nsoundDevice:Speakers\n",
        )
        .unwrap();
        fs::write(
            game_dir.join(OPTIONS),
            "renderDistance:8\nmouseSensitivity:0.5\nsoundCategory_music:1.0\nsoundDevice:Headset\n",
        )
        .unwrap();

        // Default profile: controls + audio + interface ON, video OFF.
        let profile = SyncProfile::default();
        let report =
            pull_profile(&profile_dir, &inst_dir, &game_dir, &profile, false, true).unwrap();
        assert_eq!(report.options_updated, 3);
        let text = fs::read_to_string(game_dir.join(OPTIONS)).unwrap();
        assert!(text.contains("renderDistance:8\n"), "video stays per-instance: {text}");
        assert!(text.contains("mouseSensitivity:0.75\n"));
        assert!(text.contains("soundCategory_music:0.0\n"));
        assert!(text.contains("lang:de_de\n"));
        assert!(text.contains("soundDevice:Headset\n"), "hardware audio output stays local");
    }

    #[test]
    fn server_list_merges_additions_and_propagates_intentional_deletions() {
        let tmp = TempDir::new().expect("temp dir");
        let profile_dir = tmp.path().join("profile");
        let inst_a = tmp.path().join("inst_a");
        let inst_b = tmp.path().join("inst_b");
        let game_a = inst_a.join("minecraft");
        let game_b = inst_b.join("minecraft");
        fs::create_dir_all(&game_a).unwrap();
        fs::create_dir_all(&game_b).unwrap();

        let mut list_a = ServerList::load(&game_a).unwrap();
        list_a.entries.push(ServerEntry::new("Hypixel", "mc.hypixel.net"));
        list_a.entries.push(ServerEntry::new("MySMP", "smp.example.org"));
        list_a.save().unwrap();

        let mut list_b = ServerList::load(&game_b).unwrap();
        list_b.entries.push(ServerEntry::new("Friend", "friend.example.org"));
        list_b.save().unwrap();

        let profile = SyncProfile::default();
        push_profile(&profile_dir, &inst_a, &game_a, &profile).unwrap();
        pull_profile(&profile_dir, &inst_b, &game_b, &profile, false, true).unwrap();

        let merged_b = ServerList::load(&game_b).unwrap();
        assert_eq!(
            merged_b.visible_addresses(),
            vec!["friend.example.org", "mc.hypixel.net", "smp.example.org"]
        );

        // Instance A intentionally removes MySMP; Friend added by B must NOT be deleted.
        push_profile(&profile_dir, &inst_b, &game_b, &profile).unwrap();
        pull_profile(&profile_dir, &inst_a, &game_a, &profile, false, true).unwrap();
        let mut edited_a = ServerList::load(&game_a).unwrap();
        edited_a.entries.retain(|e| e.address != "smp.example.org");
        edited_a.save().unwrap();
        push_profile(&profile_dir, &inst_a, &game_a, &profile).unwrap();

        pull_profile(&profile_dir, &inst_b, &game_b, &profile, false, true).unwrap();
        let final_b = ServerList::load(&game_b).unwrap();
        assert_eq!(final_b.visible_addresses(), vec!["friend.example.org", "mc.hypixel.net"]);
    }

    #[test]
    fn client_mod_configs_only_apply_when_mod_matches_and_packs_clean_up_safely() {
        let tmp = TempDir::new().expect("temp dir");
        let profile_dir = tmp.path().join("profile");
        let vanilla_dir = tmp.path().join("vanilla");
        let modded_dir = tmp.path().join("modded");
        let vanilla_game = vanilla_dir.join("minecraft");
        let modded_game = modded_dir.join("minecraft");
        fs::create_dir_all(profile_dir.join("config")).unwrap();
        fs::create_dir_all(profile_dir.join("resourcepacks")).unwrap();
        fs::create_dir_all(&vanilla_game).unwrap();
        fs::create_dir_all(modded_game.join("mods")).unwrap();
        fs::create_dir_all(modded_game.join("resourcepacks")).unwrap();

        fs::write(profile_dir.join("config/sodium-options.json"), r#"{"v":1}"#).unwrap();
        fs::write(profile_dir.join("resourcepacks/shared.zip"), b"pack").unwrap();
        fs::write(modded_game.join("mods/sodium-fabric-0.6.jar"), b"jar").unwrap();
        fs::write(modded_game.join("resourcepacks/modpack-own.zip"), b"own").unwrap();

        let mut profile = SyncProfile { resource_packs: true, ..SyncProfile::default() };
        profile.set_mod_config("sodium-options.json", true);

        // Vanilla should NOT receive sodium-options.json.
        pull_profile(&profile_dir, &vanilla_dir, &vanilla_game, &profile, false, true).unwrap();
        assert!(!vanilla_game.join("config/sodium-options.json").exists());
        assert!(vanilla_game.join("resourcepacks/shared.zip").is_file());

        // Modded with Sodium DOES receive sodium-options.json and shared.zip while keeping own pack.
        let report =
            pull_profile(&profile_dir, &modded_dir, &modded_game, &profile, true, true).unwrap();
        assert_eq!(report.configs_synced, 1);
        assert_eq!(
            fs::read_to_string(modded_game.join("config/sodium-options.json")).unwrap(),
            r#"{"v":1}"#
        );
        assert!(modded_game.join("resourcepacks/shared.zip").is_file());
        assert!(modded_game.join("resourcepacks/modpack-own.zip").is_file());

        // Removing shared.zip from pool cleans it up from instance without touching modpack-own.zip.
        fs::remove_file(profile_dir.join("resourcepacks/shared.zip")).unwrap();
        pull_profile(&profile_dir, &modded_dir, &modded_game, &profile, true, true).unwrap();
        assert!(!modded_game.join("resourcepacks/shared.zip").exists());
        assert!(modded_game.join("resourcepacks/modpack-own.zip").is_file());
    }

    #[test]
    fn custom_files_and_folders_sync_across_instances() {
        let tmp = TempDir::new().expect("temp dir");
        let profile_dir = tmp.path().join("profile");
        let inst_a = tmp.path().join("a");
        let inst_b = tmp.path().join("b");
        let (game_a, game_b) = (inst_a.join("minecraft"), inst_b.join("minecraft"));
        fs::create_dir_all(game_a.join("schematics/builds")).unwrap();
        fs::create_dir_all(&game_b).unwrap();

        fs::write(game_a.join("schematics/builds/castle.litematic"), b"blocks").unwrap();
        fs::write(game_a.join("optionsof.txt"), "ofFogType:3\n").unwrap();

        let mut profile = SyncProfile::default();
        assert!(profile.set_custom_path("schematics", true));
        assert!(profile.set_custom_path("optionsof.txt", true));

        let pushed = push_profile(&profile_dir, &inst_a, &game_a, &profile).unwrap();
        assert_eq!(pushed.custom_files_synced, 2);

        let pulled = pull_profile(&profile_dir, &inst_b, &game_b, &profile, false, true).unwrap();
        assert_eq!(pulled.custom_files_synced, 2);
        assert_eq!(fs::read(game_b.join("schematics/builds/castle.litematic")).unwrap(), b"blocks");
        assert_eq!(fs::read_to_string(game_b.join("optionsof.txt")).unwrap(), "ofFogType:3\n");
    }

    #[test]
    fn dev_builds_replace_each_other() {
        let tmp = TempDir::new().expect("temp dir");
        let (project, game) = (tmp.path().join("mod"), tmp.path().join("game"));
        assert_eq!(install_dev_build(&project, &game).expect("not built"), None);
        let libs = project.join("build/libs");
        fs::create_dir_all(&libs).expect("libs");
        fs::write(libs.join("m-1.0.jar"), b"1").expect("jar");
        fs::write(libs.join("m-1.0-sources.jar"), b"s").expect("sources");
        assert_eq!(install_dev_build(&project, &game).expect("one").as_deref(), Some("m-1.0.jar"));

        fs::remove_file(libs.join("m-1.0.jar")).expect("clean");
        fs::write(libs.join("m-1.1.jar"), b"2").expect("jar");
        fs::write(game.join("mods/other.jar"), b"o").expect("other");
        install_dev_build(&project, &game).expect("two");
        assert!(!game.join("mods/m-1.0.jar").exists());
        assert!(game.join("mods/m-1.1.jar").is_file() && game.join("mods/other.jar").is_file());
    }
}
