//! Compares this computer with the manifests of the other devices.
//!
//! Every entry carries a [`Version`] that says which changes it contains. From it follows for each
//! key what happened since this device last agreed with the vault: nothing, a change here, a
//! change elsewhere, or both. A key that is missing somewhere says nothing, only an entry that is
//! marked as deleted does. Whatever cannot be decided stays as it is, here and in the manifest.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use xcvoxel_core::unix_now;
use xcvoxel_net::{HashAlgorithm, hash_file};

use crate::config::{DeviceSyncConfig, KnownDevice};
use crate::error::{SyncError, SyncResult};
use crate::legacy;
use crate::local::{
    Content, FileRef, LocalItem, LocalSnapshot, Scope, Side, WorldFiles, changed, is_recipe,
    is_synced_path, is_world, read_chunk,
};
use crate::merge::{merge, only_grows, text_preview};
use crate::vault::{DeviceManifest, ManifestEntry, SyncState, Vault, Version};

/// Blobs nobody needs any more are kept this long, for devices that were just about to load them.
const KEEP_RETIRED: i64 = 30 * 24 * 60 * 60;
/// Below this size, uploading something is as fast as asking whether it is there.
const SMALL: usize = 64 * 1024;
const MAX_PREVIEW: u64 = 64 * 1024;

/// How the user chooses to resolve an unmergeable sync conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictChoice {
    KeepLocal,
    KeepRemote,
}

/// Two versions of something, of which only the user knows the right one. Nothing happens to
/// either until they said it, on none of the devices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncConflict {
    pub key: String,
    pub local_device: String,
    pub local_time: i64,
    pub local_size: u64,
    pub remote_device: String,
    pub remote_time: i64,
    pub remote_size: u64,
    /// The other device deleted this instance.
    pub is_deletion: bool,
    /// Optional short UTF-8 excerpt for human inspection when the file is text.
    pub local_preview: Option<String>,
    pub remote_preview: Option<String>,
    remote: ManifestEntry,
    /// All changes the user has seen by answering.
    seen: Version,
}

/// Compact summary returned after a sync cycle finishes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncSummary {
    pub uploaded: usize,
    pub downloaded: usize,
    pub deleted_local: usize,
    pub merged: usize,
    pub conflicts: usize,
}

impl SyncSummary {
    pub fn any_change(&self) -> bool {
        self.uploaded > 0 || self.changed_local()
    }

    /// Whether something is different on this computer now.
    pub fn changed_local(&self) -> bool {
        self.downloaded > 0 || self.deleted_local > 0 || self.merged > 0
    }
}

/// Something that could not be synced. Everything else was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncProblem {
    pub key: String,
    pub message: String,
}

/// What a sync did. The new state has to be saved before [`Self::publish`].
#[derive(Debug, Default)]
pub struct SyncOutcome {
    pub summary: SyncSummary,
    pub conflicts: Vec<SyncConflict>,
    pub problems: Vec<SyncProblem>,
    pub known_devices: Vec<KnownDevice>,
    wanted: BTreeSet<String>,
    manifests: Vec<DeviceManifest>,
}

/// Compare everything and bring both sides together. `state` contains all that was done, even if
/// it ends with an error. Save it in any case.
pub async fn run_sync(
    vault: &Vault,
    device: &DeviceSyncConfig,
    state: &mut SyncState,
    local: LocalSnapshot,
    side: Side,
) -> SyncResult<SyncOutcome> {
    let mut run = Run::start(vault, device, state, local, side).await?;
    let mut keys: BTreeSet<(u8, String)> = BTreeSet::new();
    let known = run.outcome.manifests.iter().flat_map(|manifest| manifest.entries.keys());
    for key in known.chain(run.local.items.keys()).chain(run.state.entries.keys()) {
        keys.insert((order(key), key.clone()));
    }
    for (_, key) in keys {
        let settled = run.settle(&key).await;
        run.note(&key, settled)?;
    }
    Ok(run.outcome)
}

/// Do what the user decided about conflicts.
pub async fn resolve_conflicts(
    vault: &Vault,
    device: &DeviceSyncConfig,
    state: &mut SyncState,
    local: LocalSnapshot,
    side: Side,
    conflicts: &[SyncConflict],
    choice: ConflictChoice,
) -> SyncResult<SyncOutcome> {
    let mut run = Run::start(vault, device, state, local, side).await?;
    for conflict in conflicts {
        let resolved = run.resolve(conflict, choice).await;
        if let Err(SyncError::NotNow(message) | SyncError::BlobMissing(message)) = &resolved {
            // The user waits for this one.
            run.outcome
                .problems
                .push(SyncProblem { key: conflict.key.clone(), message: message.clone() });
        }
        run.note(&conflict.key, resolved)?;
    }
    Ok(run.outcome)
}

/// Profiles and instances first, because they decide what belongs to this computer, and the games
/// played in them later. The settings at the very end: a window that is still open could write
/// its old ones over them until it hears of the new ones.
fn order(key: &str) -> u8 {
    match key {
        "profiles/profiles.toml" => 0,
        "launcher/playtime.json" => 2,
        "launcher/portable_config.json" => 3,
        _ => u8::from(!is_recipe(key)),
    }
}

impl SyncOutcome {
    /// Tell the other devices what this one agreed on, and clean up behind it.
    pub async fn publish(
        &self,
        vault: &Vault,
        device: &DeviceSyncConfig,
        state: &mut SyncState,
    ) -> SyncResult<()> {
        let manifest = DeviceManifest {
            device_id: device.device_id.clone(),
            device_name: device.device_name.clone(),
            updated_at: unix_now(),
            entries: state.entries.clone(),
            wanted: self.wanted.clone(),
        };
        vault.put_manifest(&manifest).await?;

        let is_due = |since: i64| since < unix_now() - KEEP_RETIRED;
        if !state.retired.values().any(|since| is_due(*since)) {
            return Ok(());
        }
        let mut used = HashSet::new();
        let others = self.manifests.iter().filter(|other| other.device_id != device.device_id);
        for manifest in others.chain([&manifest]) {
            for (key, entry) in &manifest.entries {
                // Without knowing all of them, nothing is deleted.
                let Ok(blobs) = blobs_of(vault, key, entry).await else { return Ok(()) };
                used.extend(blobs);
            }
        }
        let due: Vec<_> = state.retired.extract_if(.., |_, since| is_due(*since)).collect();
        for (id, _) in due.iter().filter(|(id, _)| !used.contains(id)) {
            vault.delete_blob(id).await?;
        }
        Ok(())
    }
}

/// Everything in the vault an entry needs.
async fn blobs_of(vault: &Vault, key: &str, entry: &ManifestEntry) -> SyncResult<Vec<String>> {
    if entry.deleted {
        return Ok(Vec::new());
    }
    let mut blobs = entry.file.blobs().to_vec();
    if is_world(key) {
        let files = vault.world(&entry.file.sha256).await?;
        blobs.extend(files.values().flat_map(|file| file.blobs().to_vec()));
    }
    Ok(blobs)
}

struct Run<'a> {
    vault: &'a Vault,
    device: &'a DeviceSyncConfig,
    state: &'a mut SyncState,
    local: LocalSnapshot,
    side: Side,
    outcome: SyncOutcome,
    now: i64,
    /// Blobs that are in the vault for sure.
    uploaded: HashSet<String>,
    /// Blobs other devices could not read.
    wanted_elsewhere: HashSet<String>,
    /// Local keys as systems see them that do not tell capital letters apart.
    names: HashMap<String, String>,
    downloads: usize,
}

/// What another device has, and its name.
type News = (String, ManifestEntry);

/// Something on this computer.
struct Own {
    /// With everything the vault knows about it.
    item: LocalItem,
    /// Hash of what is really there.
    form: String,
    /// What the launcher writes, for things it keeps in another form.
    text: Option<Vec<u8>>,
}

impl<'a> Run<'a> {
    async fn start(
        vault: &'a Vault,
        device: &'a DeviceSyncConfig,
        state: &'a mut SyncState,
        local: LocalSnapshot,
        side: Side,
    ) -> SyncResult<Self> {
        match &state.vault_id {
            Some(id) if id != vault.id() => return Err(SyncError::OtherVault),
            _ => state.vault_id = Some(vault.id().to_string()),
        }
        let manifests = vault.manifests().await?;
        adopt_old_state(state, &manifests, &local);

        let is_other = |m: &&DeviceManifest| m.device_id != device.device_id;
        let mut known_devices: Vec<KnownDevice> = manifests
            .iter()
            .filter(is_other)
            .filter(|manifest| !manifest.device_id.starts_with(legacy::ID_PREFIX))
            .map(|manifest| KnownDevice {
                id: manifest.device_id.clone(),
                name: manifest.device_name.clone(),
                last_seen_at: manifest.updated_at,
            })
            .collect();
        known_devices.sort_by_key(|known| std::cmp::Reverse(known.last_seen_at));

        let wanted_elsewhere: HashSet<String> =
            manifests.iter().filter(is_other).flat_map(|m| m.wanted.iter().cloned()).collect();
        // Manifests are only written after the uploads.
        let uploaded = manifests.iter().flat_map(|manifest| manifest.entries.values());
        let uploaded = uploaded.flat_map(|entry| entry.file.blobs().iter().cloned()).collect();
        let names = local.items.keys().map(|key| (key.to_lowercase(), key.clone())).collect();
        let outcome = SyncOutcome { known_devices, manifests, ..SyncOutcome::default() };
        Ok(Self {
            vault,
            device,
            state,
            local,
            side,
            outcome,
            now: unix_now(),
            uploaded,
            wanted_elsewhere,
            names,
            downloads: 0,
        })
    }

    /// One thing that does not work must not stop the others.
    fn note(&mut self, key: &str, result: SyncResult<()>) -> SyncResult<()> {
        match result {
            Ok(()) | Err(SyncError::NotNow(_)) => {}
            Err(err) if err.stops_everything() => return Err(err),
            Err(SyncError::BlobMissing(id)) => drop(self.outcome.wanted.insert(id)),
            Err(err) => {
                if let SyncError::BlobBroken(id) = &err {
                    self.outcome.wanted.insert(id.clone());
                }
                let problem = SyncProblem { key: key.to_string(), message: err.to_string() };
                self.outcome.problems.push(problem);
            }
        }
        Ok(())
    }

    fn next(&self, seen: Version) -> Version {
        seen.changed_by(&self.device.device_id, self.now)
    }

    async fn settle(&mut self, key: &str) -> SyncResult<()> {
        if self.local.is_later(key) {
            return Ok(());
        }
        let item = self.local.items.remove(key);
        match self.side.scope(key) {
            Scope::In => {}
            Scope::Later => return Ok(()),
            is_out => {
                self.state.forget(key);
                if is_out == Scope::Declined && is_recipe(key) {
                    self.state.left_out.insert(key.to_string());
                }
                return Ok(());
            }
        }
        if item.is_some() {
            self.state.left_out.remove(key);
        } else if self.state.left_out.contains(key) {
            return Ok(());
        }

        let mine = self.state.entries.get(key).cloned();
        let known = mine.as_ref().map(|mine| mine.version.clone()).unwrap_or_default();
        let agreed = mine.as_ref().and_then(ManifestEntry::sha256).map(str::to_string);
        let rendered = self.state.rendered.get(key).map(|text| FileRef::of(text.as_bytes()).sha256);
        let is_changed =
            item.as_ref().map(|item| &item.file.sha256) != rendered.as_ref().or(agreed.as_ref());
        let own = match item {
            Some(item) => Some(self.own(key, item).await),
            None => None,
        };

        let news = self.news(key, mine.as_ref());
        let mut seen = known.clone();
        news.iter().for_each(|(_, entry)| seen.add(&entry.version));
        let Some((_, newest)) = news.first() else {
            return match (own, mine) {
                // Defaults would only be in the way of what others chose.
                (Some(own), None) if own.item.untouched => Ok(()),
                (Some(own), _) if is_changed => self.publish(key, own, self.next(seen)).await,
                (Some(own), _) => self.help_out(key, &own.item).await,
                (None, Some(mine)) if !mine.deleted => {
                    self.outcome.summary.uploaded += 1;
                    self.record_deletion(key, self.next(seen)).await;
                    Ok(())
                }
                _ => Ok(()),
            };
        };
        let content = own
            .as_ref()
            .map(|own| agreed.as_ref().filter(|_| !is_changed).unwrap_or(&own.item.file.sha256));
        if news.iter().all(|(_, entry)| entry.sha256() == content.map(String::as_str)) {
            if own.is_some() || mine.is_some() {
                let entry = ManifestEntry { version: seen, ..newest.clone() };
                self.record(key, entry, own.and_then(|own| own.text)).await;
            }
            return Ok(());
        }

        let follows = news.iter().all(|(_, entry)| entry.version.contains(&known));
        let is_free = !is_changed && follows;
        // Two other devices may not agree. One of them asks, this one waits.
        let Some((device, theirs)) = self.one_of(key, news, is_free, &mut seen, &known) else {
            return Ok(());
        };
        let Some(own) = own else {
            if is_recipe(key) && !is_free {
                // Somebody still used the instance that was deleted here. They are asked.
                self.record_deletion(key, self.next(seen)).await;
                return Ok(());
            }
            return self.adopt(key, theirs, seen, None).await;
        };
        if theirs.deleted {
            return if is_recipe(key) && mine.is_some() {
                self.ask(key, &own.item, device, theirs, seen, None);
                Ok(())
            } else if is_free {
                self.delete(key, seen, own.form).await
            } else {
                // Better one file too many than work that is lost.
                self.publish(key, own, self.next(seen)).await
            };
        }
        if is_free || (own.item.untouched && mine.is_none()) {
            return self.adopt(key, theirs, seen, Some(own)).await;
        }
        let is_whole = !is_world(key) && theirs.file.chunks.is_empty();
        let remote =
            if is_whole { Some(self.vault.blob(&theirs.file.sha256).await?) } else { None };
        // Of versions that do not follow each other, nobody has the one before.
        let base = match mine.filter(|_| follows) {
            Some(mine) => self.bytes_of(key, &mine).await,
            None => None,
        };
        if let Some(remote) = &remote
            && own.item.file.chunks.is_empty()
            && let Some(merged) = merge(key, base.as_deref(), &own.item.read()?, remote)
        {
            return self.put_merged(key, own, merged, self.next(seen)).await;
        }
        self.ask(key, &own.item, device, theirs, seen, remote.as_deref());
        Ok(())
    }

    /// Entries of other devices with changes this one does not know. Older ones that are part of
    /// a newer one do not count.
    fn news(&self, key: &str, mine: Option<&ManifestEntry>) -> Vec<News> {
        let known = |entry: &ManifestEntry| {
            let nothing = ManifestEntry::default();
            let mine = mine.unwrap_or(&nothing);
            mine.version.contains(&entry.version)
                // Two devices with the same id, because somebody copied the folder.
                && (mine.version != entry.version || mine.sha256() == entry.sha256())
        };
        let mut news: Vec<News> = Vec::new();
        for manifest in &self.outcome.manifests {
            let Some(entry) = manifest.entries.get(key) else { continue };
            if entry.version.is_empty() || known(entry) {
                continue;
            }
            let is_part_of = |one: &ManifestEntry, other: &ManifestEntry| {
                other.version.contains(&one.version)
                    && (one.version != other.version || one.sha256() == other.sha256())
            };
            if news.iter().any(|(_, other)| is_part_of(entry, other)) {
                continue;
            }
            news.retain(|(_, other)| !is_part_of(other, entry));
            news.push((manifest.device_name.clone(), entry.clone()));
        }
        news.sort_by_key(|(_, entry)| std::cmp::Reverse(entry.modified_at));
        news
    }

    /// The one version of the others to compare with. `None` if they do not agree and nothing was
    /// changed here.
    fn one_of(
        &self,
        key: &str,
        mut news: Vec<News>,
        is_free: bool,
        seen: &mut Version,
        known: &Version,
    ) -> Option<News> {
        let first = news[0].1.sha256().map(str::to_string);
        if news.iter().all(|(_, entry)| entry.sha256() == first.as_deref()) {
            return Some(news.swap_remove(0));
        }
        if is_recipe(key) && news.iter().any(|(_, entry)| entry.deleted) {
            return None;
        }
        news.retain(|(_, entry)| !entry.deleted);
        let first = news[0].1.sha256().map(str::to_string);
        if news.iter().all(|(_, entry)| entry.sha256() == first.as_deref()) {
            return Some(news.swap_remove(0));
        }
        if only_grows(key) {
            // One after the other. The next sync takes the rest.
            seen.clone_from(known);
            seen.add(&news[0].1.version);
        } else if is_free {
            return None;
        }
        Some(news.swap_remove(0))
    }

    async fn resolve(&mut self, conflict: &SyncConflict, choice: ConflictChoice) -> SyncResult<()> {
        let key = &conflict.key;
        if self.local.is_later(key) || self.side.scope(key) != Scope::In {
            return Err(SyncError::NotNow("it is in use".into()));
        }
        let mut seen = conflict.seen.clone();
        if let Some(mine) = self.state.entries.get(key) {
            seen.add(&mine.version);
        }
        let own = match self.local.items.remove(key) {
            Some(item) => Some(self.own(key, item).await),
            None => None,
        };
        match (choice, own) {
            (ConflictChoice::KeepRemote, own) => {
                self.adopt(key, conflict.remote.clone(), self.next(seen), own).await
            }
            (ConflictChoice::KeepLocal, Some(own)) => self.publish(key, own, self.next(seen)).await,
            (ConflictChoice::KeepLocal, None) => {
                Err(SyncError::NotNow("this version is gone".into()))
            }
        }
    }

    fn ask(
        &mut self,
        key: &str,
        item: &LocalItem,
        device: String,
        theirs: ManifestEntry,
        seen: Version,
        remote: Option<&[u8]>,
    ) {
        let local = (item.file.size <= MAX_PREVIEW).then(|| item.read().ok()).flatten();
        self.outcome.summary.conflicts += 1;
        self.outcome.conflicts.push(SyncConflict {
            key: key.to_string(),
            local_device: self.device.device_name.clone(),
            local_time: item.modified_at,
            local_size: item.file.size,
            remote_device: device,
            remote_time: theirs.modified_at,
            remote_size: theirs.file.size,
            is_deletion: theirs.deleted,
            local_preview: local.and_then(|local| text_preview(&local)),
            remote_preview: remote.and_then(text_preview),
            remote: theirs,
            seen,
        });
    }

    /// The local form of an entry lacks what this version of the launcher does not know. Changing
    /// something here must not take that away from the others.
    async fn own(&self, key: &str, item: LocalItem) -> Own {
        let form = item.file.sha256.clone();
        let Content::Bytes(text) = &item.content else { return Own { item, form, text: None } };
        let text = text.clone();
        let mut own = Own { item, form, text: Some(text.clone()) };
        if let Some(rendered) = self.state.rendered.get(key)
            && let Some(mine) = self.state.entries.get(key)
            && let Some(agreed) = self.bytes_of(key, mine).await
            && let Some(whole) = merge(key, Some(rendered.as_bytes()), &text, &agreed)
        {
            own.item = LocalItem::bytes(whole, own.item.modified_at);
        }
        own
    }

    async fn bytes_of(&self, key: &str, entry: &ManifestEntry) -> Option<Vec<u8>> {
        if entry.deleted || is_world(key) || !entry.file.chunks.is_empty() {
            return None;
        }
        self.vault.blob(&entry.file.sha256).await.ok()
    }

    /// Remember what this device agrees on now, and how the launcher writes it.
    async fn record(&mut self, key: &str, entry: ManifestEntry, text: Option<Vec<u8>>) {
        let old = self.state.entries.get(key).filter(|old| old.sha256() != entry.sha256());
        if let Some(old) = old
            && let Ok(old) = blobs_of(self.vault, key, old).await
            && let Ok(new) = blobs_of(self.vault, key, &entry).await
        {
            let unused = old.into_iter().filter(|id| !new.contains(id));
            self.state.retired.extend(unused.map(|id| (id, self.now)));
        }
        let text = text.filter(|text| Some(&*FileRef::of(text).sha256) != entry.sha256());
        match text.and_then(|text| String::from_utf8(text).ok()) {
            Some(text) => self.state.rendered.insert(key.to_string(), text),
            None => self.state.rendered.remove(key),
        };
        self.state.entries.insert(key.to_string(), entry);
    }

    async fn record_deletion(&mut self, key: &str, version: Version) {
        let entry = ManifestEntry {
            modified_at: self.now,
            deleted: true,
            version,
            ..ManifestEntry::default()
        };
        self.record(key, entry, None).await;
    }

    // ---- From this computer to the vault ----------------------------------------------------

    async fn publish(&mut self, key: &str, own: Own, version: Version) -> SyncResult<()> {
        self.upload(key, &own.item).await?;
        let (file, modified_at) = (own.item.file, own.item.modified_at);
        let entry = ManifestEntry { file, modified_at, deleted: false, version };
        self.record(key, entry, own.text).await;
        self.outcome.summary.uploaded += 1;
        Ok(())
    }

    async fn put_merged(
        &mut self,
        key: &str,
        own: Own,
        merged: Vec<u8>,
        version: Version,
    ) -> SyncResult<()> {
        let item = LocalItem::bytes(merged, self.now);
        if item.file == own.item.file {
            return self.publish(key, own, version).await;
        }
        self.upload(key, &item).await?;
        let staged = self.next_download();
        fs::write(&staged, item.read()?).map_err(SyncError::io(&staged))?;
        let text = self.write(key, staged, Some(own.form)).await?;
        let entry =
            ManifestEntry { file: item.file, modified_at: self.now, deleted: false, version };
        self.record(key, entry, text).await;
        self.outcome.summary.merged += 1;
        Ok(())
    }

    /// Upload something again that another device could not read.
    async fn help_out(&mut self, key: &str, item: &LocalItem) -> SyncResult<()> {
        let is_wanted = |file: &FileRef| {
            [&file.sha256]
                .into_iter()
                .chain(&file.chunks)
                .any(|id| self.wanted_elsewhere.contains(id))
        };
        let has_wanted = match &item.content {
            Content::World(_, files) => is_wanted(&item.file) || files.values().any(is_wanted),
            _ => is_wanted(&item.file),
        };
        if has_wanted { self.upload(key, item).await } else { Ok(()) }
    }

    async fn upload(&mut self, key: &str, item: &LocalItem) -> SyncResult<()> {
        match &item.content {
            Content::Bytes(bytes) => self.put(&item.file.sha256, bytes.clone()).await,
            Content::File(path) => self.upload_file(path, &item.file).await,
            Content::World(folder, files) => {
                // Most of it did not change since the last time.
                if let Some(mine) = self.state.entries.get(key)
                    && let Ok(blobs) = blobs_of(self.vault, key, mine).await
                {
                    self.uploaded.extend(blobs);
                }
                for (rel, file) in files {
                    self.upload_file(&folder.join(rel), file).await?;
                }
                self.put(&item.file.sha256, serde_json::to_vec(files)?).await
            }
        }
    }

    async fn upload_file(&mut self, path: &Path, file: &FileRef) -> SyncResult<()> {
        for (number, id) in file.blobs().iter().enumerate() {
            if self.is_uploaded(id) {
                continue;
            }
            let (from, wanted) = (path.to_path_buf(), id.clone());
            let read = move || {
                let bytes = read_chunk(&from, number)?;
                // A game may have been started since the files were compared.
                if FileRef::of(&bytes).sha256 == wanted { Ok(bytes) } else { Err(changed(&from)) }
            };
            let bytes = blocking(read).await?;
            self.put(id, bytes).await?;
        }
        Ok(())
    }

    fn is_uploaded(&self, id: &str) -> bool {
        self.uploaded.contains(id) && !self.wanted_elsewhere.contains(id)
    }

    async fn put(&mut self, id: &str, content: Vec<u8>) -> SyncResult<()> {
        let is_there = self.is_uploaded(id)
            || (content.len() > SMALL
                && !self.wanted_elsewhere.contains(id)
                && self.vault.has_blob(id).await?);
        if !is_there {
            self.vault.put_blob(id, content).await?;
        }
        self.wanted_elsewhere.remove(id);
        self.uploaded.insert(id.to_string());
        Ok(())
    }

    // ---- From the vault to this computer ----------------------------------------------------

    async fn adopt(
        &mut self,
        key: &str,
        theirs: ManifestEntry,
        version: Version,
        own: Option<Own>,
    ) -> SyncResult<()> {
        // Both names would be the same file here.
        if cfg!(any(windows, target_os = "macos"))
            && let Some(other) = self.names.get(&key.to_lowercase())
            && other != key
        {
            return Err(SyncError::InvalidPath(format!("{key} and {other}")));
        }
        let staged = self.next_download();
        if is_world(key) {
            let own = own.as_ref().map(|own| &own.item.content);
            self.download_world(&theirs.file.sha256, &staged, own).await?;
        } else {
            self.download(&theirs.file, &staged).await?;
        }
        let text = self.write(key, staged, own.map(|own| own.form)).await?;
        self.names.insert(key.to_lowercase(), key.to_string());
        self.record(key, ManifestEntry { version, ..theirs }, text).await;
        self.outcome.summary.downloaded += 1;
        Ok(())
    }

    async fn delete(&mut self, key: &str, version: Version, form: String) -> SyncResult<()> {
        let (side, name) = (self.side.clone(), key.to_string());
        blocking(move || side.delete(&name, &form)).await?;
        self.names.remove(&key.to_lowercase());
        self.record_deletion(key, version).await;
        self.outcome.summary.deleted_local += 1;
        Ok(())
    }

    async fn write(
        &self,
        key: &str,
        staged: PathBuf,
        expected: Option<String>,
    ) -> SyncResult<Option<Vec<u8>>> {
        let (side, key) = (self.side.clone(), key.to_string());
        blocking(move || side.write(&key, &staged, expected.as_deref())).await
    }

    fn next_download(&mut self) -> PathBuf {
        self.downloads += 1;
        self.side.staging().join(self.downloads.to_string())
    }

    async fn download(&self, file: &FileRef, target: &Path) -> SyncResult<()> {
        let mut out = fs::File::create(target).map_err(SyncError::io(target))?;
        for id in file.blobs() {
            out.write_all(&self.vault.blob(id).await?).map_err(SyncError::io(target))?;
        }
        drop(out);
        verify(target, file).await
    }

    async fn download_world(
        &self,
        sha256: &str,
        target: &Path,
        own: Option<&Content>,
    ) -> SyncResult<()> {
        let files = self.vault.world(sha256).await?;
        let nothing = WorldFiles::new();
        let (own_folder, own_files) = match own {
            Some(Content::World(folder, files)) => (folder.as_path(), files),
            _ => (target, &nothing),
        };
        let names: HashSet<String> = files.keys().map(|rel| rel.to_lowercase()).collect();
        let is_clear = names.len() == files.len() || !cfg!(any(windows, target_os = "macos"));
        for (rel, file) in &files {
            if !is_clear || !is_synced_path(rel) {
                return Err(SyncError::InvalidPath(rel.clone()));
            }
            let path = target.join(rel);
            let folder = path.parent().unwrap_or(target);
            fs::create_dir_all(folder).map_err(SyncError::io(folder))?;
            if own_files.get(rel).is_some_and(|own| own.sha256 == file.sha256) {
                let (from, to) = (own_folder.join(rel), path.clone());
                blocking(move || fs::copy(&from, &to).map(drop).map_err(SyncError::io(&from)))
                    .await?;
                // It would only be another one if the game was started meanwhile.
                verify(&path, file).await.map_err(|_| changed(&path))?;
            } else {
                self.download(file, &path).await?;
            }
        }
        Ok(())
    }
}

async fn verify(path: &Path, file: &FileRef) -> SyncResult<()> {
    let (from, sha256) = (path.to_path_buf(), file.sha256.clone());
    let hash = blocking(move || {
        hash_file(&from, HashAlgorithm::Sha256).map_err(|err| SyncError::Local(err.to_string()))
    });
    if hash.await? == sha256 { Ok(()) } else { Err(SyncError::BlobBroken(sha256)) }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> SyncResult<T> + Send + 'static,
) -> SyncResult<T> {
    let done = tokio::task::spawn_blocking(work).await;
    done.unwrap_or_else(|err| Err(SyncError::Backend(err.to_string())))
}

/// After an update from XCVoxel 0.1.1: what it agreed on, and what is still the newest of its
/// time, counts as agreed on. For everything else, nobody knows who changed it after whom.
fn adopt_old_state(state: &mut SyncState, manifests: &[DeviceManifest], local: &LocalSnapshot) {
    let hashes = std::mem::take(&mut state.synced_hashes);
    if hashes.is_empty() {
        return;
    }
    let mut newest: BTreeMap<&String, &ManifestEntry> = BTreeMap::new();
    let old = manifests.iter().filter(|m| m.device_id.starts_with(legacy::ID_PREFIX));
    for (key, entry) in old.flat_map(|manifest| &manifest.entries) {
        let known = newest.entry(key).or_insert(entry);
        if entry.modified_at > known.modified_at {
            *known = entry;
        }
    }
    for (key, entry) in newest {
        let was_agreed = hashes.get(key).is_some_and(|hash| hash.as_deref() == entry.sha256());
        if was_agreed && local.items.contains_key(key) {
            state.entries.entry(key.clone()).or_insert_with(|| entry.clone());
        }
    }
}
