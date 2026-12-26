use std::fs;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};
use xcvoxel_core::{
    DEFAULT_GROUP_NAME, GraphicsBackend, InstanceGroupRecord, InstanceRecord, LoaderKind,
    PlaySession, StoreConfigRecord, StoreKind, StoreTrustTier, unix_now,
};

use crate::error::{DbError, DbResult};
use crate::migrations::run_migrations;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpCacheEntry {
    pub url: String,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub body: Vec<u8>,
    pub fetched_at: i64,
    pub expires_at: i64,
    /// When the answer may be deleted. `None` keeps it, because it is needed to play offline.
    pub delete_after: Option<i64>,
}

/// Embedded SQLite database wrapper for XCVoxel launcher state.
pub struct Database {
    conn: Connection,
}

impl Database {
    /// Open or create the launcher SQLite database at `path` and run pending migrations.
    pub fn open(path: &Path) -> DbResult<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|source| DbError::CreateDir { path: parent.to_path_buf(), source })?;
        }
        let mut conn = Connection::open(path)?;
        run_migrations(&mut conn)?;
        let db = Self { conn };
        db.seed_default_stores()?;
        Ok(db)
    }

    /// Open an isolated in-memory database (ideal for unit & integration tests).
    pub fn open_in_memory() -> DbResult<Self> {
        let mut conn = Connection::open_in_memory()?;
        run_migrations(&mut conn)?;
        let db = Self { conn };
        db.seed_default_stores()?;
        Ok(db)
    }

    /// A number that changes when another program, or another connection, writes to the database.
    pub fn changes_elsewhere(&self) -> DbResult<i64> {
        Ok(self.conn.query_row("PRAGMA data_version", [], |row| row.get(0))?)
    }

    /// Seed built-in modular content stores on first run without overwriting user edits.
    pub fn seed_default_stores(&self) -> DbResult<()> {
        struct DefaultStoreSpec {
            id: &'static str,
            name: &'static str,
            kind: StoreKind,
            enabled: bool,
            priority: i32,
            accent: &'static str,
        }

        let now = unix_now();
        let defaults: &[DefaultStoreSpec] = &[
            DefaultStoreSpec {
                id: "modrinth",
                name: "Modrinth",
                kind: StoreKind::BuiltinModrinth,
                enabled: true,
                priority: 10,
                accent: "#1BD96A",
            },
            DefaultStoreSpec {
                id: "curseforge",
                name: "CurseForge",
                kind: StoreKind::BuiltinCurseForge,
                enabled: true,
                priority: 20,
                accent: "#F16436",
            },
            DefaultStoreSpec {
                id: "ftb",
                name: "Feed The Beast",
                kind: StoreKind::BuiltinFtb,
                enabled: false,
                priority: 30,
                accent: "#00AEEF",
            },
            DefaultStoreSpec {
                id: "atlauncher",
                name: "ATLauncher",
                kind: StoreKind::BuiltinAtLauncher,
                enabled: false,
                priority: 40,
                accent: "#8CC63F",
            },
            DefaultStoreSpec {
                id: "technic",
                name: "Technic / Solder",
                kind: StoreKind::BuiltinTechnic,
                enabled: false,
                priority: 50,
                accent: "#3B82F6",
            },
            DefaultStoreSpec {
                id: "github-releases",
                name: "GitHub Releases",
                kind: StoreKind::BuiltinGitHub,
                enabled: false,
                priority: 70,
                accent: "#9AB0BC",
            },
        ];

        for spec in defaults {
            self.conn.execute(
                "INSERT OR IGNORE INTO stores
                    (id, name, kind, enabled, priority, trust_tier, accent_color, config_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, '{}', ?8)",
                params![
                    spec.id,
                    spec.name,
                    spec.kind.as_str(),
                    i32::from(spec.enabled),
                    spec.priority,
                    StoreTrustTier::BuiltIn.as_str(),
                    spec.accent,
                    now
                ],
            )?;
        }
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Instance Groups (Categories)
    // -------------------------------------------------------------------------

    pub fn list_groups(&self) -> DbResult<Vec<InstanceGroupRecord>> {
        // Ensure any group referenced by an instance exists in instance_groups.
        self.conn.execute(
            "INSERT OR IGNORE INTO instance_groups (name, sort_order, collapsed)
             SELECT DISTINCT COALESCE(NULLIF(TRIM(group_name), ''), ?1),
                    (SELECT COALESCE(MAX(sort_order), -1) + 1 FROM instance_groups),
                    0
             FROM instances",
            params![DEFAULT_GROUP_NAME],
        )?;

        let mut stmt = self.conn.prepare(
            "SELECT name, sort_order, collapsed
             FROM instance_groups
             ORDER BY sort_order ASC, name COLLATE NOCASE ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            let collapsed: i32 = row.get(2)?;
            Ok(InstanceGroupRecord {
                name: row.get(0)?,
                sort_order: row.get(1)?,
                collapsed: collapsed != 0,
            })
        })?;
        let mut groups = Vec::new();
        for row in rows {
            groups.push(row?);
        }
        Ok(groups)
    }

    pub fn ensure_group(&self, name: &str) -> DbResult<()> {
        let clean = normalize_group_name(name);
        let next_order: i32 = self.conn.query_row(
            "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM instance_groups",
            [],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "INSERT OR IGNORE INTO instance_groups (name, sort_order, collapsed)
             VALUES (?1, ?2, 0)",
            params![clean, next_order],
        )?;
        Ok(())
    }

    pub fn set_group_collapsed(&self, name: &str, collapsed: bool) -> DbResult<()> {
        self.conn.execute(
            "UPDATE instance_groups SET collapsed = ?2 WHERE name = ?1",
            params![name, i32::from(collapsed)],
        )?;
        Ok(())
    }

    pub fn reorder_groups(&mut self, ordered_names: &[String]) -> DbResult<()> {
        let tx = self.conn.transaction()?;
        for (idx, name) in ordered_names.iter().enumerate() {
            tx.execute(
                "INSERT INTO instance_groups (name, sort_order, collapsed)
                 VALUES (?1, ?2, 0)
                 ON CONFLICT(name) DO UPDATE SET sort_order = excluded.sort_order",
                params![name, idx as i32],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn rename_group(&mut self, old_name: &str, new_name: &str) -> DbResult<()> {
        let clean_new = normalize_group_name(new_name);
        if old_name == clean_new {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        let old_meta: Option<(i32, i32)> = tx
            .query_row(
                "SELECT sort_order, collapsed FROM instance_groups WHERE name = ?1",
                params![old_name],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (order, collapsed) = old_meta.unwrap_or((0, 0));
        tx.execute(
            "INSERT OR IGNORE INTO instance_groups (name, sort_order, collapsed)
             VALUES (?1, ?2, ?3)",
            params![clean_new, order, collapsed],
        )?;
        tx.execute(
            "UPDATE instances SET group_name = ?2 WHERE group_name = ?1",
            params![old_name, clean_new],
        )?;
        tx.execute("DELETE FROM instance_groups WHERE name = ?1", params![old_name])?;
        tx.commit()?;
        Ok(())
    }

    /// Remove a category and safely move any member instances to `DEFAULT_GROUP_NAME`.
    pub fn delete_group(&mut self, name: &str) -> DbResult<()> {
        if name == DEFAULT_GROUP_NAME {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        let has_members: i64 = tx.query_row(
            "SELECT COUNT(*) FROM instances WHERE group_name = ?1",
            params![name],
            |r| r.get(0),
        )?;
        if has_members > 0 {
            let next_group_order: i32 = tx.query_row(
                "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM instance_groups",
                [],
                |r| r.get(0),
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO instance_groups (name, sort_order, collapsed)
                 VALUES (?1, ?2, 0)",
                params![DEFAULT_GROUP_NAME, next_group_order],
            )?;
            tx.execute(
                "UPDATE instances SET group_name = ?2 WHERE group_name = ?1",
                params![name, DEFAULT_GROUP_NAME],
            )?;
        }
        tx.execute("DELETE FROM instance_groups WHERE name = ?1", params![name])?;
        tx.commit()?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Instances
    // -------------------------------------------------------------------------

    pub fn upsert_instance(&self, inst: &InstanceRecord) -> DbResult<()> {
        let group_name = normalize_group_name(&inst.group_name);
        self.ensure_group(&group_name)?;
        let icon_key = InstanceRecord::resolved_icon_key(Some(&inst.icon_key), inst.loader);

        self.conn.execute(
            "INSERT INTO instances (
                id, slug, name, group_name, sort_order, mc_version, loader, loader_version,
                graphics_backend, icon_path, playtime_secs, last_played_at,
                created_at, updated_at, pinned, plate, banner
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
             ON CONFLICT(id) DO UPDATE SET
                slug = excluded.slug,
                name = excluded.name,
                group_name = excluded.group_name,
                sort_order = excluded.sort_order,
                mc_version = excluded.mc_version,
                loader = excluded.loader,
                loader_version = excluded.loader_version,
                graphics_backend = excluded.graphics_backend,
                icon_path = excluded.icon_path,
                playtime_secs = excluded.playtime_secs,
                last_played_at = excluded.last_played_at,
                updated_at = excluded.updated_at,
                pinned = excluded.pinned,
                plate = excluded.plate,
                banner = excluded.banner",
            params![
                inst.id,
                inst.slug,
                inst.name,
                group_name,
                inst.sort_order,
                inst.mc_version,
                inst.loader.as_str(),
                inst.loader_version,
                inst.graphics_backend.as_str(),
                icon_key,
                inst.playtime_secs,
                inst.last_played_at,
                inst.created_at,
                inst.updated_at,
                i32::from(inst.pinned),
                inst.plate,
                inst.banner,
            ],
        )?;
        Ok(())
    }

    pub fn list_instances(&self) -> DbResult<Vec<InstanceRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, slug, name, group_name, sort_order, mc_version, loader, loader_version,
                    graphics_backend, icon_path, playtime_secs, last_played_at,
                    created_at, updated_at, pinned, plate, banner
             FROM instances
             ORDER BY group_name ASC, sort_order ASC, name COLLATE NOCASE ASC",
        )?;

        let rows = stmt.query_map([], map_instance_row)?;
        let mut items = Vec::new();
        for row in rows {
            items.push(row?);
        }
        Ok(items)
    }

    pub fn get_instance(&self, id: &str) -> DbResult<Option<InstanceRecord>> {
        self.conn
            .query_row(
                "SELECT id, slug, name, group_name, sort_order, mc_version, loader, loader_version,
                        graphics_backend, icon_path, playtime_secs, last_played_at,
                        created_at, updated_at, pinned, plate, banner
                 FROM instances WHERE id = ?1",
                params![id],
                map_instance_row,
            )
            .optional()
            .map_err(DbError::from)
    }

    /// Move an instance into `target_group` and optionally place it before `before_instance_id`
    /// (or at the end when `None`), atomically reindexing `sort_order`.
    pub fn move_instance(
        &mut self,
        instance_id: &str,
        target_group: &str,
        before_instance_id: Option<&str>,
    ) -> DbResult<()> {
        if before_instance_id == Some(instance_id) {
            return Ok(());
        }
        let clean_group = normalize_group_name(target_group);
        self.ensure_group(&clean_group)?;

        let tx = self.conn.transaction()?;
        let mut target_ids: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT id FROM instances
                 WHERE group_name = ?1 AND id != ?2
                 ORDER BY sort_order ASC, name COLLATE NOCASE ASC",
            )?;
            let rows = stmt.query_map(params![clean_group, instance_id], |r| r.get(0))?;
            let mut list = Vec::new();
            for row in rows {
                list.push(row?);
            }
            list
        };

        let insert_idx = before_instance_id
            .and_then(|target| target_ids.iter().position(|id| id == target))
            .unwrap_or(target_ids.len());
        target_ids.insert(insert_idx, instance_id.to_string());

        let now = unix_now();
        for (idx, id) in target_ids.iter().enumerate() {
            tx.execute(
                "UPDATE instances
                 SET group_name = ?2, sort_order = ?3, updated_at = ?4
                 WHERE id = ?1",
                params![id, clean_group, idx as i32, now],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn set_instance_pinned(&self, id: &str, pinned: bool) -> DbResult<bool> {
        let changed = self.conn.execute(
            "UPDATE instances SET pinned = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, i32::from(pinned), unix_now()],
        )?;
        Ok(changed > 0)
    }

    pub fn delete_instance(&self, id: &str) -> DbResult<bool> {
        let changed = self.conn.execute("DELETE FROM instances WHERE id = ?1", params![id])?;
        Ok(changed > 0)
    }

    pub fn record_play_session(
        &self,
        instance_id: &str,
        started_at: i64,
        ended_at: i64,
        exit_code: Option<i32>,
    ) -> DbResult<()> {
        let duration = (ended_at - started_at).max(0);
        self.conn.execute(
            "INSERT INTO play_sessions (instance_id, started_at, ended_at, exit_code)
             VALUES (?1, ?2, ?3, ?4)",
            params![instance_id, started_at, ended_at, exit_code],
        )?;
        self.conn.execute(
            "UPDATE instances
             SET playtime_secs = playtime_secs + ?2,
                 last_played_at = ?3,
                 updated_at = ?3
             WHERE id = ?1",
            params![instance_id, duration, ended_at],
        )?;
        Ok(())
    }

    /// Games that ended after a point in time, in the order they were started.
    pub fn play_sessions(&self, since: i64) -> DbResult<Vec<PlaySession>> {
        let mut stmt = self.conn.prepare(
            "SELECT instance_id, started_at, ended_at FROM play_sessions
             WHERE ended_at > ?1 AND ended_at > started_at ORDER BY started_at",
        )?;
        let session = |row: &rusqlite::Row<'_>| {
            Ok(PlaySession {
                instance_id: row.get(0)?,
                started_at: row.get(1)?,
                ended_at: row.get(2)?,
            })
        };
        Ok(stmt.query_map(params![since], session)?.collect::<Result<_, _>>()?)
    }

    // -------------------------------------------------------------------------
    // Stores
    // -------------------------------------------------------------------------

    pub fn list_stores(&self) -> DbResult<Vec<StoreConfigRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, kind, base_url, enabled, priority, trust_tier,
                    accent_color, config_json, created_at
             FROM stores
             ORDER BY priority ASC, name COLLATE NOCASE ASC",
        )?;
        let rows = stmt.query_map([], map_store_row)?;
        let mut items = Vec::new();
        for row in rows {
            items.push(row?);
        }
        Ok(items)
    }

    pub fn upsert_store(&self, store: &StoreConfigRecord) -> DbResult<()> {
        self.conn.execute(
            "INSERT INTO stores (
                id, name, kind, base_url, enabled, priority, trust_tier,
                accent_color, config_json, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                kind = excluded.kind,
                base_url = excluded.base_url,
                enabled = excluded.enabled,
                priority = excluded.priority,
                trust_tier = excluded.trust_tier,
                accent_color = excluded.accent_color,
                config_json = excluded.config_json",
            params![
                store.id,
                store.name,
                store.kind.as_str(),
                store.base_url,
                i32::from(store.enabled),
                store.priority,
                store.trust_tier.as_str(),
                store.accent_color,
                store.config_json,
                store.created_at,
            ],
        )?;
        Ok(())
    }

    pub fn set_store_enabled(&self, id: &str, enabled: bool) -> DbResult<bool> {
        let changed = self.conn.execute(
            "UPDATE stores SET enabled = ?2 WHERE id = ?1",
            params![id, i32::from(enabled)],
        )?;
        Ok(changed > 0)
    }

    pub fn delete_store(&self, id: &str) -> DbResult<bool> {
        let changed = self.conn.execute("DELETE FROM stores WHERE id = ?1", params![id])?;
        Ok(changed > 0)
    }

    // -------------------------------------------------------------------------
    // HTTP Cache
    // -------------------------------------------------------------------------

    pub fn get_cache(&self, url: &str) -> DbResult<Option<HttpCacheEntry>> {
        self.conn
            .query_row(
                "SELECT url, etag, last_modified, body, fetched_at, expires_at, delete_after
                 FROM http_cache WHERE url = ?1",
                params![url],
                |row| {
                    Ok(HttpCacheEntry {
                        url: row.get(0)?,
                        etag: row.get(1)?,
                        last_modified: row.get(2)?,
                        body: row.get(3)?,
                        fetched_at: row.get(4)?,
                        expires_at: row.get(5)?,
                        delete_after: row.get(6)?,
                    })
                },
            )
            .optional()
            .map_err(DbError::from)
    }

    pub fn put_cache(&self, entry: &HttpCacheEntry) -> DbResult<()> {
        self.conn.execute(
            "INSERT INTO http_cache
                (url, etag, last_modified, body, fetched_at, expires_at, delete_after)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(url) DO UPDATE SET
                etag = excluded.etag,
                last_modified = excluded.last_modified,
                body = excluded.body,
                fetched_at = excluded.fetched_at,
                expires_at = excluded.expires_at,
                delete_after = excluded.delete_after",
            params![
                entry.url,
                entry.etag,
                entry.last_modified,
                entry.body,
                entry.fetched_at,
                entry.expires_at,
                entry.delete_after,
            ],
        )?;
        Ok(())
    }

    /// Delete answers nobody needs any more. Returns how many.
    pub fn prune_cache(&self, now_unix: i64) -> DbResult<usize> {
        let delete = "DELETE FROM http_cache WHERE delete_after < ?1";
        Ok(self.conn.execute(delete, params![now_unix])?)
    }

    /// Size of the answers that [`Self::clear_cache`] deletes.
    pub fn cache_size(&self) -> DbResult<u64> {
        let size = "SELECT COALESCE(SUM(LENGTH(body)), 0) FROM http_cache
             WHERE delete_after IS NOT NULL";
        let bytes: i64 = self.conn.query_row(size, [], |row| row.get(0))?;
        Ok(bytes.unsigned_abs())
    }

    /// Delete everything but what is needed to play, and give its space back.
    pub fn clear_cache(&self) -> DbResult<()> {
        self.prune_cache(i64::MAX)?;
        Ok(self.conn.execute_batch("VACUUM")?)
    }
}

fn normalize_group_name(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty() { DEFAULT_GROUP_NAME.to_string() } else { trimmed.to_string() }
}

fn map_instance_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<InstanceRecord> {
    let group_opt: Option<String> = row.get(3)?;
    let loader_str: String = row.get(6)?;
    let loader = LoaderKind::from_db_str(&loader_str);
    let graphics_str: String = row.get(8)?;
    let icon_opt: Option<String> = row.get(9)?;
    let pinned_int: i32 = row.get(14)?;

    Ok(InstanceRecord {
        id: row.get(0)?,
        slug: row.get(1)?,
        name: row.get(2)?,
        group_name: normalize_group_name(group_opt.as_deref().unwrap_or(DEFAULT_GROUP_NAME)),
        sort_order: row.get(4)?,
        mc_version: row.get(5)?,
        loader,
        loader_version: row.get(7)?,
        graphics_backend: GraphicsBackend::from_db_str(&graphics_str),
        icon_key: InstanceRecord::resolved_icon_key(icon_opt.as_deref(), loader),
        playtime_secs: row.get(10)?,
        last_played_at: row.get(11)?,
        created_at: row.get(12)?,
        updated_at: row.get(13)?,
        pinned: pinned_int != 0,
        plate: row.get(15)?,
        banner: row.get(16)?,
    })
}

fn map_store_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoreConfigRecord> {
    let kind_str: String = row.get(2)?;
    let enabled_int: i32 = row.get(4)?;
    let trust_str: String = row.get(6)?;

    Ok(StoreConfigRecord {
        id: row.get(0)?,
        name: row.get(1)?,
        kind: StoreKind::from_db_str(&kind_str),
        base_url: row.get(3)?,
        enabled: enabled_int != 0,
        priority: row.get(5)?,
        trust_tier: StoreTrustTier::from_db_str(&trust_str),
        accent_color: row.get(7)?,
        config_json: row.get(8)?,
        created_at: row.get(9)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn sample_instance(id: &str, name: &str, group: &str, loader: LoaderKind) -> InstanceRecord {
        InstanceRecord {
            id: id.into(),
            slug: id.into(),
            name: name.into(),
            group_name: group.into(),
            sort_order: 0,
            mc_version: "26.4".into(),
            loader,
            loader_version: None,
            graphics_backend: GraphicsBackend::Auto,
            icon_key: String::new(), // deliberately blank to test default loader icon enforcement
            plate: String::new(),
            banner: "#102030".into(),
            playtime_secs: 0,
            last_played_at: None,
            created_at: 1_700_000_000,
            updated_at: 1_700_000_000,
            pinned: false,
        }
    }

    #[test]
    fn several_connections_can_open_a_new_database_at_once() {
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let path = tmp.path().join("launcher.db");
        std::thread::scope(|scope| {
            let threads: Vec<_> =
                (0..8).map(|_| scope.spawn(|| Database::open(&path).map(|_| ()))).collect();
            for thread in threads {
                thread.join().expect("thread").expect("open");
            }
        });
    }

    #[test]
    fn seeds_builtin_stores_and_supports_external_store_crud() {
        let db = Database::open_in_memory().expect("in-memory db");
        let stores = db.list_stores().expect("list stores");
        assert_eq!(stores.len(), 6);
        assert_eq!(stores[0].id, "modrinth");
        assert!(stores[0].enabled);
        assert_eq!(stores[1].id, "curseforge");
        assert!(stores[1].enabled);

        let custom = StoreConfigRecord {
            id: "custom:community-mods".into(),
            name: "Community Mods".into(),
            kind: StoreKind::XcStoreV1,
            base_url: Some("https://mods.example.org/xcstore.json".into()),
            enabled: true,
            priority: 15,
            trust_tier: StoreTrustTier::UserAdded,
            accent_color: "#00E5FF".into(),
            config_json: "{}".into(),
            created_at: unix_now(),
        };
        db.upsert_store(&custom).expect("upsert external store");
        let after = db.list_stores().expect("list after upsert");
        assert_eq!(after.len(), 7);
        assert_eq!(after[1].id, "custom:community-mods");

        db.set_store_enabled("curseforge", false).expect("toggle store");
        let cf = db.list_stores().unwrap().into_iter().find(|s| s.id == "curseforge").unwrap();
        assert!(!cf.enabled);
    }

    #[test]
    fn instance_crud_enforces_loader_default_icon_and_playtime() {
        let tmp = TempDir::new().expect("temp dir");
        let db_path = tmp.path().join("xcvoxel.db");
        let db = Database::open(&db_path).expect("open db");

        let mut inst = sample_instance("inst-1", "Fabric 26.4", "Survival", LoaderKind::Fabric);
        inst.graphics_backend = GraphicsBackend::OpenGl;
        db.upsert_instance(&inst).expect("insert instance");
        db.record_play_session("inst-1", 1_700_001_000, 1_700_004_600, Some(0))
            .expect("record session");

        let fetched = db.get_instance("inst-1").expect("get").expect("exists");
        assert_eq!(fetched.playtime_secs, 3600);
        // Games that are not recorded only leave the time of their end.
        db.record_play_session("inst-1", 1_700_009_000, 1_700_009_000, Some(0)).expect("no time");
        let sessions = |since| db.play_sessions(since).expect("sessions").len();
        assert_eq!((sessions(1_700_004_000), sessions(1_700_004_600)), (1, 0));
        assert_eq!((fetched.icon_key.as_str(), fetched.banner.as_str()), ("fabricmc", "#102030"));
        assert_eq!(fetched.graphics_backend, GraphicsBackend::OpenGl);

        // Blank icon falls back to loader default rather than becoming empty.
        for (icon, saved) in [("minecraft:furnace", "minecraft:furnace"), ("   ", "fabricmc")] {
            db.upsert_instance(&InstanceRecord { icon_key: icon.into(), ..fetched.clone() })
                .expect("change icon");
            assert_eq!(db.get_instance("inst-1").unwrap().unwrap().icon_key, saved);
        }
    }

    #[test]
    fn groups_and_instances_support_free_reordering_and_moving() {
        let mut db = Database::open_in_memory().expect("in-memory db");
        db.upsert_instance(&sample_instance("a", "Alpha", "Games", LoaderKind::NeoForge)).unwrap();
        db.upsert_instance(&sample_instance("b", "Beta", "Normal Versions", LoaderKind::Fabric))
            .unwrap();
        db.upsert_instance(&sample_instance("c", "Gamma", "Normal Versions", LoaderKind::Vanilla))
            .unwrap();

        // Reorder categories: Normal Versions before Games.
        db.reorder_groups(&["Normal Versions".into(), "Games".into()]).unwrap();
        let groups: Vec<String> = db.list_groups().unwrap().into_iter().map(|g| g.name).collect();
        assert_eq!(groups, vec!["Normal Versions", "Games"]);

        // Move Alpha into Normal Versions before Beta.
        db.move_instance("a", "Normal Versions", Some("b")).unwrap();
        let ordered: Vec<String> = db
            .list_instances()
            .unwrap()
            .into_iter()
            .filter(|i| i.group_name == "Normal Versions")
            .map(|i| i.id)
            .collect();
        assert_eq!(ordered, vec!["a", "b", "c"]);

        // Move Gamma to first slot in Normal Versions.
        db.move_instance("c", "Normal Versions", Some("a")).unwrap();
        let reordered: Vec<String> = db
            .list_instances()
            .unwrap()
            .into_iter()
            .filter(|i| i.group_name == "Normal Versions")
            .map(|i| i.id)
            .collect();
        assert_eq!(reordered, vec!["c", "a", "b"]);
    }

    #[test]
    fn http_cache_stores_and_prunes_entries() {
        let db = Database::open_in_memory().expect("in-memory db");
        for (url, delete_after) in [("search", Some(200)), ("version", None)] {
            db.put_cache(&HttpCacheEntry {
                url: url.into(),
                etag: Some("\"abc\"".into()),
                last_modified: None,
                body: b"{}".to_vec(),
                fetched_at: 50,
                expires_at: 100,
                delete_after,
            })
            .expect("put cache");
        }

        assert_eq!(db.prune_cache(150).unwrap(), 0);
        assert!(db.get_cache("search").unwrap().is_some());
        assert_eq!(db.prune_cache(250).unwrap(), 1);
        assert!(db.get_cache("search").unwrap().is_none());
        assert!(db.get_cache("version").unwrap().is_some());
    }

    #[test]
    fn clearing_the_cache_leaves_what_is_needed_to_play() {
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let path = tmp.path().join("test.db");
        // The launcher and its downloads have a connection each.
        let (db, _other) = (Database::open(&path).expect("db"), Database::open(&path).expect("db"));
        for (url, delete_after) in [("search", Some(200)), ("version", None)] {
            let body = vec![b' '; 1_000_000];
            let url = url.to_string();
            let (etag, last_modified) = (None, None);
            db.put_cache(&HttpCacheEntry {
                url,
                etag,
                last_modified,
                body,
                fetched_at: 50,
                expires_at: 100,
                delete_after,
            })
            .expect("put cache");
        }
        assert_eq!(db.cache_size().unwrap(), 1_000_000);
        db.clear_cache().expect("clear");
        assert_eq!(db.cache_size().unwrap(), 0);
        assert!(db.get_cache("version").unwrap().is_some());
        drop((db, _other));
        assert!(std::fs::metadata(&path).unwrap().len() < 1_500_000);
    }
}
