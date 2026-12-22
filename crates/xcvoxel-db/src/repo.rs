use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};
use xcvoxel_core::{
    GraphicsBackend, InstanceRecord, LoaderKind, StoreConfigRecord, StoreKind, StoreTrustTier,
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

    /// Seed built-in modular content stores on first run without overwriting user edits.
    pub fn seed_default_stores(&self) -> DbResult<()> {
        struct DefaultStoreSpec {
            id: &'static str,
            name: &'static str,
            kind: StoreKind,
            base_url: Option<&'static str>,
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
                base_url: Some("https://api.modrinth.com"),
                enabled: true,
                priority: 10,
                accent: "#1BD96A",
            },
            DefaultStoreSpec {
                id: "curseforge",
                name: "CurseForge",
                kind: StoreKind::BuiltinCurseForge,
                base_url: Some("https://api.curseforge.com"),
                enabled: true,
                priority: 20,
                accent: "#F16436",
            },
            DefaultStoreSpec {
                id: "ftb",
                name: "Feed The Beast",
                kind: StoreKind::BuiltinFtb,
                base_url: Some("https://api.feed-the-beast.com"),
                enabled: false,
                priority: 30,
                accent: "#00AEEF",
            },
            DefaultStoreSpec {
                id: "atlauncher",
                name: "ATLauncher",
                kind: StoreKind::BuiltinAtLauncher,
                base_url: Some("https://api.atlauncher.com"),
                enabled: false,
                priority: 40,
                accent: "#8CC63F",
            },
            DefaultStoreSpec {
                id: "technic",
                name: "Technic / Solder",
                kind: StoreKind::BuiltinTechnic,
                base_url: Some("https://api.technicpack.net"),
                enabled: false,
                priority: 50,
                accent: "#3B82F6",
            },
            DefaultStoreSpec {
                id: "hangar",
                name: "Hangar (PaperMC)",
                kind: StoreKind::BuiltinHangar,
                base_url: Some("https://hangar.papermc.io/api/v1"),
                enabled: false,
                priority: 60,
                accent: "#38BDF8",
            },
            DefaultStoreSpec {
                id: "github-releases",
                name: "GitHub Releases",
                kind: StoreKind::BuiltinGitHub,
                base_url: Some("https://api.github.com"),
                enabled: false,
                priority: 70,
                accent: "#9AB0BC",
            },
        ];

        for spec in defaults {
            self.conn.execute(
                "INSERT OR IGNORE INTO stores
                    (id, name, kind, base_url, enabled, priority, trust_tier, accent_color, config_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, '{}', ?9)",
                params![
                    spec.id,
                    spec.name,
                    spec.kind.as_str(),
                    spec.base_url,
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
    // Instances
    // -------------------------------------------------------------------------

    pub fn upsert_instance(&self, inst: &InstanceRecord) -> DbResult<()> {
        self.conn.execute(
            "INSERT INTO instances (
                id, slug, name, group_name, mc_version, loader, loader_version,
                graphics_backend, icon_path, playtime_secs, last_played_at,
                created_at, updated_at, pinned
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
             ON CONFLICT(id) DO UPDATE SET
                slug = excluded.slug,
                name = excluded.name,
                group_name = excluded.group_name,
                mc_version = excluded.mc_version,
                loader = excluded.loader,
                loader_version = excluded.loader_version,
                graphics_backend = excluded.graphics_backend,
                icon_path = excluded.icon_path,
                playtime_secs = excluded.playtime_secs,
                last_played_at = excluded.last_played_at,
                updated_at = excluded.updated_at,
                pinned = excluded.pinned",
            params![
                inst.id,
                inst.slug,
                inst.name,
                inst.group_name,
                inst.mc_version,
                inst.loader.as_str(),
                inst.loader_version,
                inst.graphics_backend.as_str(),
                inst.icon_path,
                inst.playtime_secs,
                inst.last_played_at,
                inst.created_at,
                inst.updated_at,
                i32::from(inst.pinned),
            ],
        )?;
        Ok(())
    }

    pub fn list_instances(&self) -> DbResult<Vec<InstanceRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, slug, name, group_name, mc_version, loader, loader_version,
                    graphics_backend, icon_path, playtime_secs, last_played_at,
                    created_at, updated_at, pinned
             FROM instances
             ORDER BY COALESCE(last_played_at, 0) DESC, name COLLATE NOCASE ASC",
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
                "SELECT id, slug, name, group_name, mc_version, loader, loader_version,
                        graphics_backend, icon_path, playtime_secs, last_played_at,
                        created_at, updated_at, pinned
                 FROM instances WHERE id = ?1",
                params![id],
                map_instance_row,
            )
            .optional()
            .map_err(DbError::from)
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
                "SELECT url, etag, last_modified, body, fetched_at, expires_at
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
                    })
                },
            )
            .optional()
            .map_err(DbError::from)
    }

    pub fn put_cache(&self, entry: &HttpCacheEntry) -> DbResult<()> {
        self.conn.execute(
            "INSERT INTO http_cache (url, etag, last_modified, body, fetched_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(url) DO UPDATE SET
                etag = excluded.etag,
                last_modified = excluded.last_modified,
                body = excluded.body,
                fetched_at = excluded.fetched_at,
                expires_at = excluded.expires_at",
            params![
                entry.url,
                entry.etag,
                entry.last_modified,
                entry.body,
                entry.fetched_at,
                entry.expires_at,
            ],
        )?;
        Ok(())
    }

    pub fn prune_expired_cache(&self, now_unix: i64) -> DbResult<usize> {
        let removed =
            self.conn.execute("DELETE FROM http_cache WHERE expires_at < ?1", params![now_unix])?;
        Ok(removed)
    }
}

fn map_instance_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<InstanceRecord> {
    let loader_str: String = row.get(5)?;
    let graphics_str: String = row.get(7)?;
    let pinned_int: i32 = row.get(13)?;

    Ok(InstanceRecord {
        id: row.get(0)?,
        slug: row.get(1)?,
        name: row.get(2)?,
        group_name: row.get(3)?,
        mc_version: row.get(4)?,
        loader: LoaderKind::from_db_str(&loader_str),
        loader_version: row.get(6)?,
        graphics_backend: GraphicsBackend::from_db_str(&graphics_str),
        icon_path: row.get(8)?,
        playtime_secs: row.get(9)?,
        last_played_at: row.get(10)?,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
        pinned: pinned_int != 0,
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

pub fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn seeds_builtin_stores_and_supports_external_store_crud() {
        let db = Database::open_in_memory().expect("in-memory db");
        let stores = db.list_stores().expect("list stores");
        assert_eq!(stores.len(), 7);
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
        assert_eq!(after.len(), 8);
        assert_eq!(after[1].id, "custom:community-mods");

        db.set_store_enabled("curseforge", false).expect("toggle store");
        let cf = db.list_stores().unwrap().into_iter().find(|s| s.id == "curseforge").unwrap();
        assert!(!cf.enabled);
    }

    #[test]
    fn instance_crud_and_play_sessions_update_playtime() {
        let tmp = TempDir::new().expect("temp dir");
        let db_path = tmp.path().join("xcvoxel.db");
        let db = Database::open(&db_path).expect("open db");

        let inst = InstanceRecord {
            id: "inst-1".into(),
            slug: "fabric-26-4".into(),
            name: "Fabric 26.4".into(),
            group_name: Some("Survival".into()),
            mc_version: "26.4".into(),
            loader: LoaderKind::Fabric,
            loader_version: Some("0.20.2".into()),
            graphics_backend: GraphicsBackend::OpenGl,
            icon_path: None,
            playtime_secs: 0,
            last_played_at: None,
            created_at: 1_700_000_000,
            updated_at: 1_700_000_000,
            pinned: true,
        };
        db.upsert_instance(&inst).expect("insert instance");
        db.record_play_session("inst-1", 1_700_001_000, 1_700_004_600, Some(0))
            .expect("record session");

        let fetched = db.get_instance("inst-1").expect("get").expect("exists");
        assert_eq!(fetched.playtime_secs, 3600);
        assert_eq!(fetched.last_played_at, Some(1_700_004_600));
        assert_eq!(fetched.graphics_backend, GraphicsBackend::OpenGl);
    }

    #[test]
    fn http_cache_stores_and_prunes_entries() {
        let db = Database::open_in_memory().expect("in-memory db");
        db.put_cache(&HttpCacheEntry {
            url: "https://api.modrinth.com/v2/search".into(),
            etag: Some("\"abc\"".into()),
            last_modified: None,
            body: b"{}".to_vec(),
            fetched_at: 100,
            expires_at: 200,
        })
        .expect("put cache");

        assert!(db.get_cache("https://api.modrinth.com/v2/search").unwrap().is_some());
        assert_eq!(db.prune_expired_cache(250).unwrap(), 1);
        assert!(db.get_cache("https://api.modrinth.com/v2/search").unwrap().is_none());
    }
}
