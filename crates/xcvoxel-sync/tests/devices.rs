//! Several computers that share a vault.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::json;
use tempfile::TempDir;
use xcvoxel_net::{HashAlgorithm, hash_bytes};
use xcvoxel_sync::local::{is_world, list_synced};
use xcvoxel_sync::{
    ConflictChoice, Content, DeviceSyncConfig, FolderStore, HashCache, LocalItem, LocalSide,
    LocalSnapshot, Scope, SyncConflict, SyncError, SyncOutcome, SyncResult, SyncState, Vault,
    resolve_conflicts, run_sync,
};

const PASS: Option<&str> = Some("voxel-aqua-bridge-comet-pine");
const HOUSE: &str = "instances/main/custom/schematics/house.litematic";
const RECIPE: &str = "instances/main/recipe.json";
const WORLD: &str = "instances/main/worlds/World";
const CONFIG: &str = "launcher/portable_config.json";
const PLAYTIME: &str = "launcher/playtime.json";

/// The files of a computer: one below its root for each key.
struct Files {
    root: PathBuf,
    staging: TempDir,
    out: Vec<String>,
    declined: Vec<String>,
    /// Refuses to write these, as if a game was started.
    busy: Vec<String>,
    /// Fields of the settings this version knows.
    knows: Vec<&'static str>,
    /// Instances whose games are written down here.
    plays: Vec<&'static str>,
}

impl Files {
    /// How this version writes what it keeps in another form.
    fn form(&self, key: &str, raw: &[u8]) -> Vec<u8> {
        if key == PLAYTIME {
            let mut games: Vec<serde_json::Value> = serde_json::from_slice(raw).unwrap();
            games.retain(|game| self.plays.iter().any(|slug| game["instance_slug"] == *slug));
            return serde_json::to_vec_pretty(&games).unwrap();
        }
        let mut all: BTreeMap<String, serde_json::Value> = serde_json::from_slice(raw).unwrap();
        all.retain(|name, _| self.knows.contains(&name.as_str()));
        serde_json::to_vec_pretty(&all).unwrap()
    }

    fn hash(&self, key: &str) -> Option<String> {
        let path = self.root.join(key);
        if !path.exists() {
            return None;
        }
        Some(self.item(key).file.sha256)
    }

    fn item(&self, key: &str) -> LocalItem {
        let path = self.root.join(key);
        let mut cache = HashCache::default();
        if is_world(key) {
            cache.world(&path).unwrap()
        } else if [CONFIG, PLAYTIME].contains(&key) {
            LocalItem::bytes(self.form(key, &fs::read(path).unwrap()), 100)
        } else {
            cache.item(&path).unwrap()
        }
    }
}

impl LocalSide for Files {
    fn scope(&self, key: &str) -> Scope {
        let is_in = |list: &[String]| list.iter().any(|start| key.starts_with(start.as_str()));
        match () {
            () if is_in(&self.out) => Scope::Out,
            () if is_in(&self.declined) => Scope::Declined,
            () => Scope::In,
        }
    }

    fn staging(&self) -> &Path {
        self.staging.path()
    }

    fn write(
        &self,
        key: &str,
        staged: &Path,
        expected: Option<&str>,
    ) -> SyncResult<Option<Vec<u8>>> {
        if self.busy.iter().any(|busy| key.starts_with(busy.as_str())) {
            return Err(SyncError::NotNow(key.into()));
        }
        assert_eq!(self.hash(key).as_deref(), expected, "{key} changed meanwhile");
        let path = self.root.join(key);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        if path.is_dir() {
            fs::remove_dir_all(&path).unwrap();
        }
        fs::rename(staged, &path).unwrap();
        Ok([CONFIG, PLAYTIME].contains(&key).then(|| self.form(key, &fs::read(path).unwrap())))
    }

    fn delete(&self, key: &str, expected: &str) -> SyncResult<()> {
        assert_eq!(self.hash(key).as_deref(), Some(expected));
        let path = self.root.join(key);
        if path.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) }.unwrap();
        Ok(())
    }
}

struct Computer {
    folder: TempDir,
    config: DeviceSyncConfig,
    vault: PathBuf,
    state: SyncState,
    out: Vec<String>,
    declined: Vec<String>,
    later: Vec<String>,
    busy: Vec<String>,
    knows: Vec<&'static str>,
    plays: Vec<&'static str>,
}

impl Computer {
    fn new(name: &str, vault: &Path) -> Self {
        Self {
            folder: TempDir::new().unwrap(),
            config: DeviceSyncConfig {
                device_id: format!("id-{name}"),
                device_name: name.into(),
                ..DeviceSyncConfig::default()
            },
            vault: vault.to_path_buf(),
            state: SyncState::default(),
            out: Vec::new(),
            declined: Vec::new(),
            later: Vec::new(),
            busy: Vec::new(),
            knows: vec!["theme", "locale"],
            plays: Vec::new(),
        }
    }

    fn path(&self, key: &str) -> PathBuf {
        self.folder.path().join(key)
    }

    fn write(&self, key: &str, content: &str) {
        fs::create_dir_all(self.path(key).parent().unwrap()).unwrap();
        fs::write(self.path(key), content).unwrap();
    }

    fn delete(&self, key: &str) {
        let path = self.path(key);
        if path.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) }.unwrap();
    }

    fn read(&self, key: &str) -> Option<String> {
        fs::read_to_string(self.path(key)).ok()
    }

    fn side(&self) -> Arc<Files> {
        Arc::new(Files {
            root: self.folder.path().to_path_buf(),
            staging: TempDir::new().unwrap(),
            out: self.out.clone(),
            declined: self.declined.clone(),
            busy: self.busy.clone(),
            knows: self.knows.clone(),
            plays: self.plays.clone(),
        })
    }

    fn snapshot(&self, side: &Files) -> LocalSnapshot {
        let mut local = LocalSnapshot::default();
        for (key, _) in list_synced(self.folder.path()).unwrap() {
            let parts: Vec<&str> = key.split('/').collect();
            let is_in_world = parts.len() > 4 && parts[2] == "worlds";
            let key = if is_in_world { parts[..4].join("/") } else { key.clone() };
            if side.scope(&key) == Scope::In && !local.items.contains_key(&key) {
                local.items.insert(key.clone(), side.item(&key));
            }
        }
        local.later.extend(self.later.iter().cloned());
        local
    }

    async fn vault(&self) -> Vault {
        Vault::connect(Box::new(FolderStore::new(&self.vault)), PASS).await.unwrap()
    }

    /// Everything up to the moment the others hear of it.
    async fn compare(&mut self) -> SyncOutcome {
        let (vault, side) = (self.vault().await, self.side());
        let local = self.snapshot(&side);
        // The state survives being written down.
        let raw = serde_json::to_vec(&self.state).unwrap();
        let mut state: SyncState = serde_json::from_slice(&raw).unwrap();
        state.synced_hashes = std::mem::take(&mut self.state.synced_hashes);
        let outcome = run_sync(&vault, &self.config, &mut state, local, side).await.unwrap();
        self.state = state;
        outcome
    }

    async fn sync(&mut self) -> SyncOutcome {
        let outcome = self.compare().await;
        let vault = self.vault().await;
        outcome.publish(&vault, &self.config, &mut self.state).await.unwrap();
        outcome
    }

    /// Sync something that is expected to end without questions or problems.
    async fn sync_calmly(&mut self) -> SyncOutcome {
        let outcome = self.sync().await;
        assert_eq!((&outcome.conflicts, &outcome.problems), (&vec![], &vec![]));
        outcome
    }

    async fn decide(&mut self, conflicts: &[SyncConflict], choice: ConflictChoice) {
        let (vault, side) = (self.vault().await, self.side());
        let (local, state) = (self.snapshot(&side), &mut self.state);
        let done =
            resolve_conflicts(&vault, &self.config, state, local, side, conflicts, choice).await;
        let done = done.unwrap();
        assert_eq!(done.problems, []);
        done.publish(&vault, &self.config, &mut self.state).await.unwrap();
    }
}

struct Home {
    folder: TempDir,
    a: Computer,
    b: Computer,
}

impl Home {
    fn new() -> Self {
        let folder = TempDir::new().unwrap();
        let [a, b] = ["A", "B"].map(|name| Computer::new(name, &folder.path().join("vault")));
        Self { folder, a, b }
    }

    fn vault(&self) -> PathBuf {
        self.folder.path().join("vault")
    }

    /// Both computers with the same files, and nothing left to do.
    async fn with(files: &[(&str, &str)]) -> Self {
        let mut home = Self::new();
        files.iter().for_each(|(key, content)| home.a.write(key, content));
        home.settle().await;
        for (key, content) in files {
            assert_eq!(home.b.read(key).as_deref(), Some(*content));
        }
        home
    }

    async fn settle(&mut self) {
        for _ in 0..2 {
            self.a.sync_calmly().await;
            self.b.sync_calmly().await;
        }
        for computer in [&mut self.a, &mut self.b] {
            assert!(!computer.sync_calmly().await.summary.any_change(), "it never ends");
        }
    }

    /// All blobs that are in the vault now.
    fn blobs(&self) -> Vec<PathBuf> {
        let files = list_synced(&self.vault().join("v2/blobs")).unwrap();
        files.into_iter().map(|(_, path)| path).collect()
    }
}

#[tokio::test]
async fn one_computer_keeps_its_files() {
    let mut home = Home::new();
    home.a.write(HOUSE, "v1");
    for _ in 0..3 {
        home.a.sync_calmly().await;
        assert_eq!(home.a.read(HOUSE).as_deref(), Some("v1"));
    }
    home.a.write(HOUSE, "v2");
    home.a.sync_calmly().await;
    home.a.sync_calmly().await;
    assert_eq!(home.a.read(HOUSE).as_deref(), Some("v2"));
}

#[tokio::test]
async fn a_restart_before_the_other_computer_synced_changes_nothing() {
    let mut home = Home::with(&[(HOUSE, "v1")]).await;
    home.a.write(HOUSE, "v2");
    for _ in 0..3 {
        home.a.sync_calmly().await;
        assert_eq!(home.a.read(HOUSE).as_deref(), Some("v2"));
    }
    home.b.sync_calmly().await;
    assert_eq!(home.b.read(HOUSE).as_deref(), Some("v2"));
    home.b.write(HOUSE, "v3");
    home.b.sync_calmly().await;
    home.a.sync_calmly().await;
    assert_eq!(home.a.read(HOUSE).as_deref(), Some("v3"));
    home.settle().await;
}

#[tokio::test]
async fn deletions_arrive_but_changes_survive_them() {
    let other = "instances/main/config/a.json";
    let mut home = Home::with(&[(HOUSE, "v1"), (other, "v1")]).await;
    home.a.delete(HOUSE);
    home.a.delete(other);
    home.b.write(other, "changed");
    home.a.sync_calmly().await;
    let outcome = home.b.sync_calmly().await;
    assert_eq!(outcome.summary.deleted_local, 1);
    home.settle().await;
    for computer in [&home.a, &home.b] {
        assert_eq!(computer.read(HOUSE), None);
        assert_eq!(computer.read(other).as_deref(), Some("changed"));
    }
    // Made again, it is a new file.
    home.b.write(HOUSE, "again");
    home.settle().await;
    assert_eq!(home.a.read(HOUSE).as_deref(), Some("again"));
}

#[tokio::test]
async fn what_is_not_chosen_here_is_not_deleted_elsewhere() {
    let mut home = Home::new();
    home.a.write(HOUSE, "v1");
    home.b.out.push("instances/main/custom/".into());
    for _ in 0..3 {
        home.a.sync_calmly().await;
        home.b.sync_calmly().await;
    }
    assert_eq!((home.b.read(HOUSE), home.a.read(HOUSE).as_deref()), (None, Some("v1")));

    // Chosen for a while, then no longer.
    home.b.out.clear();
    home.settle().await;
    assert_eq!(home.b.read(HOUSE).as_deref(), Some("v1"));
    home.b.out.push("instances/main/custom/".into());
    home.b.sync_calmly().await;
    home.b.delete(HOUSE);
    home.settle().await;
    assert_eq!((home.b.read(HOUSE), home.a.read(HOUSE).as_deref()), (None, Some("v1")));
    home.b.out.clear();
    home.settle().await;
    assert_eq!(home.b.read(HOUSE).as_deref(), Some("v1"), "it was not deleted, only not chosen");
}

#[tokio::test]
async fn instances_in_use_are_left_alone() {
    let mut home = Home::with(&[(HOUSE, "v1")]).await;
    home.a.write(HOUSE, "v2");
    home.a.later.push("instances/main/".into());
    home.a.sync_calmly().await;
    home.b.sync_calmly().await;
    assert_eq!(home.b.read(HOUSE).as_deref(), Some("v1"), "not while the game runs");
    // Files that cannot be seen are not deleted.
    home.a.delete(HOUSE);
    home.a.sync_calmly().await;
    home.b.sync_calmly().await;
    assert_eq!(home.b.read(HOUSE).as_deref(), Some("v1"));

    home.a.write(HOUSE, "v2");
    home.a.later.clear();
    // The game of B starts while the files are loading.
    home.b.busy.push("instances/main/".into());
    home.a.sync_calmly().await;
    home.b.sync_calmly().await;
    assert_eq!(home.b.read(HOUSE).as_deref(), Some("v1"));
    home.b.busy.clear();
    home.settle().await;
    assert_eq!(home.b.read(HOUSE).as_deref(), Some("v2"));
}

#[tokio::test]
async fn an_open_conflict_changes_nothing_anywhere() {
    let mut home = Home::with(&[(HOUSE, "v1")]).await;
    home.a.write(HOUSE, "of a");
    home.b.write(HOUSE, "of b");
    home.a.sync_calmly().await;
    for _ in 0..2 {
        let conflicts = home.b.sync().await.conflicts;
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].remote_device, "A");
        assert_eq!(conflicts[0].remote_preview.as_deref(), Some("of a"));
        home.a.sync_calmly().await;
        assert_eq!(home.a.read(HOUSE).as_deref(), Some("of a"));
        assert_eq!(home.b.read(HOUSE).as_deref(), Some("of b"));
    }
    // A third computer gets what was published.
    let mut c = Computer::new("C", &home.vault());
    c.sync_calmly().await;
    assert_eq!(c.read(HOUSE).as_deref(), Some("of a"));

    let conflicts = home.b.sync().await.conflicts;
    home.b.decide(&conflicts, ConflictChoice::KeepLocal).await;
    home.settle().await;
    c.sync_calmly().await;
    for computer in [&home.a, &home.b, &c] {
        assert_eq!(computer.read(HOUSE).as_deref(), Some("of b"));
    }
}

#[tokio::test]
async fn the_other_version_can_be_chosen_too() {
    let mut home = Home::new();
    home.a.write(HOUSE, "of a");
    home.b.write(HOUSE, "of b");
    home.a.sync_calmly().await;
    let conflicts = home.b.sync().await.conflicts;
    // Meanwhile, A goes on. The answer was not about that version.
    home.a.write(HOUSE, "newer of a");
    home.a.sync_calmly().await;
    home.b.decide(&conflicts, ConflictChoice::KeepRemote).await;
    assert_eq!(home.b.read(HOUSE).as_deref(), Some("of a"));
    let conflicts = home.a.sync().await.conflicts;
    assert_eq!(conflicts.len(), 1);
    home.a.decide(&conflicts, ConflictChoice::KeepLocal).await;
    home.settle().await;
    assert_eq!(home.b.read(HOUSE).as_deref(), Some("newer of a"));
}

#[tokio::test]
async fn two_that_publish_at_the_same_time_do_not_swap_their_files() {
    let mut home = Home::with(&[(HOUSE, "v1")]).await;
    let mut c = Computer::new("C", &home.vault());
    c.sync_calmly().await;
    home.a.write(HOUSE, "of a");
    home.b.write(HOUSE, "of b");
    let [one, two] = [home.a.compare().await, home.b.compare().await];
    let vault = home.a.vault().await;
    one.publish(&vault, &home.a.config, &mut home.a.state).await.unwrap();
    two.publish(&vault, &home.b.config, &mut home.b.state).await.unwrap();

    c.sync_calmly().await;
    assert_eq!(c.read(HOUSE).as_deref(), Some("v1"), "it waits for a decision");
    assert_eq!(home.a.sync().await.conflicts.len(), 1);
    let conflicts = home.b.sync().await.conflicts;
    assert_eq!(home.a.read(HOUSE).as_deref(), Some("of a"));
    assert_eq!(home.b.read(HOUSE).as_deref(), Some("of b"));
    home.b.decide(&conflicts, ConflictChoice::KeepLocal).await;
    home.settle().await;
    c.sync_calmly().await;
    assert_eq!((home.a.read(HOUSE), c.read(HOUSE)), (Some("of b".into()), Some("of b".into())));
}

#[tokio::test]
async fn an_interrupted_sync_goes_on() {
    let mut home = Home::with(&[(HOUSE, "v1")]).await;
    // Everything was uploaded, but nobody heard of it.
    home.a.write(HOUSE, "v2");
    home.a.compare().await;
    home.b.sync_calmly().await;
    assert_eq!(home.b.read(HOUSE).as_deref(), Some("v1"));
    home.settle().await;
    assert_eq!(home.b.read(HOUSE).as_deref(), Some("v2"));

    // The files were replaced, but the state was not saved.
    home.a.write(HOUSE, "v3");
    home.a.sync_calmly().await;
    let before = home.b.state.clone();
    home.b.compare().await;
    home.b.state = before;
    home.settle().await;
    assert_eq!(home.a.read(HOUSE).as_deref(), Some("v3"));

    // The state is lost.
    home.b.state = SyncState::default();
    home.settle().await;
    assert_eq!(home.b.read(HOUSE).as_deref(), Some("v3"));
}

#[tokio::test]
async fn a_file_that_has_not_arrived_yet_is_not_deleted() {
    let mut home = Home::with(&[(HOUSE, "v1")]).await;
    let before = home.blobs();
    home.a.write(HOUSE, "v2");
    home.a.sync_calmly().await;
    let blob = home.blobs().into_iter().find(|blob| !before.contains(blob)).unwrap();
    let content = fs::read(&blob).unwrap();
    fs::remove_file(&blob).unwrap();

    home.b.sync_calmly().await;
    assert_eq!(home.b.read(HOUSE).as_deref(), Some("v1"));
    home.b.write(HOUSE, "of b");
    home.b.sync_calmly().await;
    assert_eq!(home.b.read(HOUSE).as_deref(), Some("of b"), "nothing is lost in between");
    fs::write(&blob, content).unwrap();
    assert_eq!(home.b.sync().await.conflicts.len(), 1);
}

#[tokio::test]
async fn damaged_blobs_only_stop_themselves_and_are_uploaded_again() {
    let mut home = Home::with(&[(HOUSE, "v1")]).await;
    let before = home.blobs();
    home.a.write(HOUSE, "v2");
    home.a.sync_calmly().await;
    let blob = home.blobs().into_iter().find(|blob| !before.contains(blob)).unwrap();
    let content = fs::read(&blob).unwrap();
    fs::write(&blob, &content[..content.len() / 2]).unwrap();
    home.a.write("instances/main/config/z.json", "z");
    home.a.sync_calmly().await;

    let outcome = home.b.sync().await;
    assert_eq!(outcome.problems.len(), 1);
    assert_eq!(home.b.read(HOUSE).as_deref(), Some("v1"));
    assert_eq!(home.b.read("instances/main/config/z.json").as_deref(), Some("z"));
    home.settle().await;
    assert_eq!(home.b.read(HOUSE).as_deref(), Some("v2"));
}

#[tokio::test]
async fn worlds_are_never_mixed() {
    let file = |name: &str| format!("{WORLD}/{name}");
    let [level, one, two] = ["level.dat", "region/r.0.0.mca", "region/r.1.0.mca"].map(file);
    let mut home = Home::with(&[(&level, "1"), (&one, "one"), (&two, "two")]).await;
    // Played on one computer.
    home.a.write(&level, "2");
    home.a.write(&one, "one of a");
    home.a.delete(&two);
    home.settle().await;
    assert_eq!(home.b.read(&one).as_deref(), Some("one of a"));
    assert_eq!(home.b.read(&two), None);

    // Played on both, in different places.
    home.a.write(&one, "a again");
    home.b.write(&two, "new of b");
    home.a.sync_calmly().await;
    let conflicts = home.b.sync().await.conflicts;
    assert_eq!(conflicts.iter().map(|c| c.key.as_str()).collect::<Vec<_>>(), [WORLD]);
    assert_eq!(home.b.read(&one).as_deref(), Some("one of a"));
    home.b.decide(&conflicts, ConflictChoice::KeepRemote).await;
    home.settle().await;
    for computer in [&home.a, &home.b] {
        assert_eq!(computer.read(&one).as_deref(), Some("a again"));
        assert_eq!(computer.read(&two), None);
    }
}

#[tokio::test]
async fn deleting_an_instance_is_a_question_for_the_others() {
    let config = "instances/main/config/a.json";
    let mut home = Home::with(&[(RECIPE, "{}"), (config, "a")]).await;
    // Without the instance, its files do not belong to this computer.
    home.a.delete("instances/main");
    home.a.out.push(config.into());
    home.b.write(RECIPE, r#"{"name":"used here"}"#);
    for _ in 0..2 {
        home.a.sync_calmly().await;
        let conflicts = home.b.sync().await.conflicts;
        assert!(conflicts.len() == 1 && conflicts[0].is_deletion);
        assert_eq!(home.b.read(config).as_deref(), Some("a"));
        assert_eq!(home.a.read(RECIPE), None, "it does not come back");
    }
    // Kept on B, without syncing it.
    home.b.declined.push("instances/main/".into());
    home.settle().await;
    assert!(home.b.read(RECIPE).is_some() && home.a.read(RECIPE).is_none());

    // Taken out of the sync and deleted, it does not come back either.
    let mut home = Home::with(&[(RECIPE, "{}")]).await;
    home.a.declined.push("instances/main/".into());
    home.a.sync_calmly().await;
    home.a.delete("instances/main");
    home.a.declined.clear();
    home.settle().await;
    assert!(home.b.read(RECIPE).is_some() && home.a.read(RECIPE).is_none());
}

#[tokio::test]
async fn settings_merge_and_keep_what_an_older_version_does_not_know() {
    let mut home = Home::new();
    home.a.knows.push("shape");
    home.a.write(CONFIG, r#"{"theme":"aqua","locale":"en","shape":"round"}"#);
    home.settle().await;
    let of_b = home.b.read(CONFIG).unwrap();
    assert!(of_b.contains("aqua"));

    home.b.write(CONFIG, r#"{"theme":"aqua","locale":"de"}"#);
    home.a.write(CONFIG, r#"{"theme":"red","locale":"en","shape":"round"}"#);
    home.settle().await;
    let read = |computer: &Computer| -> serde_json::Value {
        serde_json::from_str(&computer.read(CONFIG).unwrap()).unwrap()
    };
    assert_eq!(read(&home.a), json!({"theme": "red", "locale": "de", "shape": "round"}));
    assert_eq!(read(&home.b)["theme"], "red");

    home.a.write(CONFIG, r#"{"theme":"blue","locale":"de","shape":"round"}"#);
    home.b.write(CONFIG, r#"{"theme":"green","locale":"de"}"#);
    home.a.sync_calmly().await;
    let conflicts = home.b.sync().await.conflicts;
    assert_eq!(conflicts.len(), 1, "only one of them can be right");
    home.b.decide(&conflicts, ConflictChoice::KeepLocal).await;
    home.settle().await;
    assert_eq!(read(&home.a), json!({"theme": "green", "locale": "de", "shape": "round"}));
}

#[tokio::test]
async fn play_time_of_instances_that_are_not_here_stays() {
    let games = |slugs: &[&str]| {
        let game = |slug: &&str| json!({"instance_slug": slug, "started_at": 1, "ended_at": 2, "exit_code": null});
        serde_json::to_string(&slugs.iter().map(game).collect::<Vec<_>>()).unwrap()
    };
    let mut home = Home::new();
    (home.a.plays, home.b.plays) = (vec!["a"], vec!["b"]);
    home.a.write(PLAYTIME, &games(&["a"]));
    home.b.write(PLAYTIME, &games(&["b"]));
    home.settle().await;
    // Another game of B must not take the one of A away.
    let two = games(&["b", "b"]).replacen("1", "3", 1).replacen("2", "4", 1);
    home.b.write(PLAYTIME, &two);
    home.settle().await;
    let mut c = Computer::new("C", &home.vault());
    c.plays = vec!["a", "b"];
    c.sync_calmly().await;
    let all: Vec<serde_json::Value> = serde_json::from_str(&c.read(PLAYTIME).unwrap()).unwrap();
    assert_eq!(all.len(), 3);
}

#[tokio::test]
async fn names_that_are_the_same_file_do_not_replace_each_other() {
    let [small, large] = ["instances/main/config/a.json", "instances/main/config/A.json"];
    let mut home = Home::with(&[(small, "small")]).await;
    // As a Linux computer would have it.
    let mut c = Computer::new("C", &home.vault());
    c.out.push(small.into());
    c.write(large, "large");
    c.sync_calmly().await;
    let outcome = home.a.sync().await;
    if cfg!(any(windows, target_os = "macos")) {
        assert_eq!(outcome.problems.len(), 1);
    }
    assert_eq!(home.a.read(small).as_deref(), Some("small"));
}

#[tokio::test]
async fn blobs_nobody_needs_go_after_a_while() {
    let mut home = Home::with(&[(HOUSE, "v1")]).await;
    let mut c = Computer::new("C", &home.vault());
    c.sync_calmly().await;
    for version in ["v2", "v3"] {
        home.a.write(HOUSE, version);
        home.settle().await;
    }
    assert_eq!(home.blobs().len(), 3);
    for since in home.a.state.retired.values_mut() {
        *since -= 31 * 24 * 60 * 60;
    }
    home.a.sync_calmly().await;
    assert_eq!(home.blobs().len(), 2, "C still has the first one and may have changed it");
    assert!(home.a.state.retired.is_empty());
    home.settle().await;
}

#[tokio::test]
async fn whoever_has_the_storage_cannot_change_an_encrypted_vault() {
    let mut home = Home::with(&[(HOUSE, "v1")]).await;
    let open = |is_encrypted| {
        let store = Box::new(FolderStore::new(home.vault()));
        Vault::open(store, PASS, is_encrypted)
    };
    let id = open(true).await.unwrap().id().to_string();

    // A manifest of a made up device, not encrypted.
    let evil = TempDir::new().unwrap();
    let mut planted = Computer::new("Evil", evil.path());
    planted.write("instances/main/config/evil.json", "planted");
    let vault = Vault::connect(Box::new(FolderStore::new(evil.path())), None).await.unwrap();
    let side = planted.side();
    let local = planted.snapshot(&side);
    let outcome = run_sync(&vault, &planted.config, &mut planted.state, local, side).await.unwrap();
    outcome.publish(&vault, &planted.config, &mut planted.state).await.unwrap();
    for (rel, path) in list_synced(&evil.path().join("v2")).unwrap() {
        let target = home.vault().join("v2").join(rel);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::copy(path, target).unwrap();
    }
    home.settle().await;
    assert_eq!(home.a.read("instances/main/config/evil.json"), None);

    // One manifest in the place of another.
    let [of_a, of_b] = ["id-A", "id-B"].map(|id| home.vault().join(format!("v2/devices/{id}.bin")));
    fs::copy(&of_b, &of_a).unwrap();
    home.settle().await;

    // A header that switches the encryption off.
    let header = json!({"format_version": 2, "vault_id": id, "encrypted": false});
    fs::write(home.vault().join("vault.json"), header.to_string()).unwrap();
    let open = |is_encrypted| {
        let store = Box::new(FolderStore::new(home.vault()));
        Vault::open(store, PASS, is_encrypted)
    };
    assert!(matches!(open(true).await, Err(SyncError::EncryptionGone)));
}

#[tokio::test]
async fn vaults_are_only_made_when_somebody_connects() {
    let folder = TempDir::new().unwrap();
    let store = |name: &str| Box::new(FolderStore::new(folder.path().join(name)));
    let missing = Vault::open(store("nas"), None, false).await;
    assert!(matches!(missing, Err(SyncError::VaultMissing)));
    assert!(!folder.path().join("nas").exists());

    let vault = Vault::connect(store("one"), PASS).await.unwrap();
    assert!(vault.is_encrypted());
    let wrong = Vault::connect(store("one"), Some("wrong")).await;
    assert!(matches!(wrong, Err(SyncError::WrongPassphrase)));
    assert!(matches!(Vault::connect(store("one"), None).await, Err(SyncError::EncryptionRequired)));
    // The rest of the folder is there, the header is still on its way.
    fs::create_dir_all(folder.path().join("one/v2/devices")).unwrap();
    fs::write(folder.path().join("one/v2/devices/a.bin"), "x").unwrap();
    fs::remove_file(folder.path().join("one/vault.json")).unwrap();
    assert!(matches!(Vault::connect(store("one"), PASS).await, Err(SyncError::VaultMissing)));

    let plain = Vault::connect(store("two"), None).await.unwrap();
    assert!(matches!(Vault::connect(store("two"), PASS).await, Err(SyncError::NotEncrypted)));
    let mut a = Computer::new("A", folder.path());
    a.state.vault_id = Some(vault.id().to_string());
    let side = a.side();
    let other = run_sync(&plain, &a.config, &mut a.state, LocalSnapshot::default(), side).await;
    assert!(matches!(other, Err(SyncError::OtherVault)));
}

/// A vault as XCVoxel 0.1.1 left it, with one device.
fn old_vault(folder: &Path, name: &str, files: &[(&str, &str, i64)]) {
    use flate2::write::DeflateEncoder;
    use std::io::Write as _;
    let put = |path: String, content: &[u8]| {
        let path = folder.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut encoder = DeflateEncoder::new(vec![1u8], flate2::Compression::fast());
        encoder.write_all(content).unwrap();
        fs::write(path, encoder.finish().unwrap()).unwrap();
    };
    let mut entries = serde_json::Map::new();
    for (key, content, modified_at) in files {
        let sha256 = hash_bytes(content.as_bytes(), HashAlgorithm::Sha256);
        put(format!("blobs/{}/{sha256}.bin", &sha256[..2]), content.as_bytes());
        let size = content.len();
        entries.insert(
            (*key).into(),
            json!({"sha256": sha256, "size": size, "modified_at": modified_at}),
        );
    }
    entries.insert(
        "instances/main/config/gone.json".into(),
        json!({"sha256": "", "size": 0, "modified_at": 999, "deleted": true}),
    );
    let manifest = json!({"device_id": format!("id-{name}"), "device_name": name, "updated_at": 5, "entries": entries});
    put(format!("devices/id-{name}.json"), manifest.to_string().as_bytes());
    let header = json!({"format_version": 1, "vault_id": "old", "encrypted": false});
    fs::write(folder.join("vault.json"), header.to_string()).unwrap();
}

#[tokio::test]
async fn vaults_and_states_of_0_1_1_lose_nothing() {
    let folder = TempDir::new().unwrap();
    let old = "instances/main/custom/saves/World/";
    let (level, region) = (format!("{old}level.dat"), format!("{old}region/r.0.0.mca"));
    let [same, newer, gone] =
        ["same", "newer", "gone"].map(|name| format!("instances/main/config/{name}.json"));
    old_vault(
        folder.path(),
        "A",
        &[
            (&same, "same", 10),
            (&newer, "of a", 20),
            (&level, "level", 10),
            (&region, "region", 10),
            (HOUSE, "house", 10),
        ],
    );
    old_vault(folder.path(), "B", &[(&same, "same", 10), (&newer, "of b", 10)]);

    let sync = async |computer: &mut Computer| {
        let store = Box::new(FolderStore::new(folder.path()));
        let vault = Vault::connect(store, None).await.unwrap();
        assert_eq!(vault.id(), "old");
        let side = computer.side();
        let local = computer.snapshot(&side);
        let (config, state) = (&computer.config, &mut computer.state);
        let outcome = run_sync(&vault, config, state, local, side).await.unwrap();
        outcome.publish(&vault, config, state).await.unwrap();
        outcome
    };
    let hash = |content: &str| Some(hash_bytes(content.as_bytes(), HashAlgorithm::Sha256));

    // B changed `same` since the last sync. 0.1.1 noted that `gone` was deleted elsewhere.
    let mut b = Computer::new("B", folder.path());
    b.write(&same, "changed by b");
    b.write(&newer, "of b");
    b.write(&gone, "still here");
    b.write(&format!("{WORLD}/level.dat"), "level");
    b.write(&format!("{WORLD}/region/r.0.0.mca"), "region");
    b.state = serde_json::from_value(json!({
        "vault_id": "old",
        "synced_hashes": {&same: hash("same"), &newer: hash("of b"), HOUSE: hash("house"), &gone: null},
        "text_bases": {},
    }))
    .unwrap();
    let outcome = sync(&mut b).await;
    assert_eq!(outcome.problems, []);
    let conflicts: Vec<&str> = outcome.conflicts.iter().map(|c| c.key.as_str()).collect();
    assert_eq!(conflicts, [newer.as_str()], "nobody knows which one is newer");
    assert_eq!(outcome.known_devices, []);
    assert_eq!(b.read(&same).as_deref(), Some("changed by b"));
    assert_eq!(b.read(&newer).as_deref(), Some("of b"));
    assert_eq!(b.read(&gone).as_deref(), Some("still here"));
    assert_eq!(b.read(HOUSE).as_deref(), Some("house"), "in doubt, it was not deleted");

    // A new computer gets everything, worlds included.
    let mut c = Computer::new("C", folder.path());
    assert_eq!(sync(&mut c).await.conflicts, []);
    assert_eq!(c.read(&same).as_deref(), Some("changed by b"));
    assert_eq!(c.read(&newer).as_deref(), Some("of a"));
    assert_eq!(c.read(&format!("{WORLD}/region/r.0.0.mca")).as_deref(), Some("region"));

    // 0.1.1 no longer touches this vault.
    let header: serde_json::Value =
        serde_json::from_slice(&fs::read(folder.path().join("vault.json")).unwrap()).unwrap();
    assert_eq!(header["format_version"], 2);
}

#[tokio::test]
async fn large_files_travel_in_parts() {
    let mut home = Home::new();
    let content = "0123456789abcdef".repeat(1024 * 1024 + 1);
    home.a.write(HOUSE, &content);
    home.settle().await;
    assert!(home.b.read(HOUSE).unwrap() == content);
    let Content::File(_) = home.b.side().item(HOUSE).content else { panic!("a file") };
}
