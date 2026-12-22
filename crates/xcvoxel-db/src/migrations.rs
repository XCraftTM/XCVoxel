use rusqlite::Connection;
use tracing::info;

use crate::error::DbResult;

struct Migration {
    version: i64,
    name: &'static str,
    sql: &'static str,
}

const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "v1_initial_schema",
        sql: r#"
CREATE TABLE IF NOT EXISTS instances (
    id               TEXT PRIMARY KEY,
    slug             TEXT NOT NULL UNIQUE,
    name             TEXT NOT NULL,
    group_name       TEXT,
    mc_version       TEXT NOT NULL,
    loader           TEXT NOT NULL,
    loader_version   TEXT,
    graphics_backend TEXT NOT NULL DEFAULT 'auto',
    icon_path        TEXT,
    playtime_secs    INTEGER NOT NULL DEFAULT 0,
    last_played_at   INTEGER,
    created_at       INTEGER NOT NULL,
    updated_at       INTEGER NOT NULL,
    pinned           INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_instances_last_played
    ON instances (last_played_at DESC);

CREATE TABLE IF NOT EXISTS stores (
    id           TEXT PRIMARY KEY,
    name         TEXT NOT NULL,
    kind         TEXT NOT NULL,
    base_url     TEXT,
    enabled      INTEGER NOT NULL DEFAULT 1,
    priority     INTEGER NOT NULL DEFAULT 100,
    trust_tier   TEXT NOT NULL DEFAULT 'user_added',
    accent_color TEXT NOT NULL DEFAULT '#00E5FF',
    config_json  TEXT NOT NULL DEFAULT '{}',
    created_at   INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_stores_priority
    ON stores (enabled DESC, priority ASC);

CREATE TABLE IF NOT EXISTS http_cache (
    url           TEXT PRIMARY KEY,
    etag          TEXT,
    last_modified TEXT,
    body          BLOB NOT NULL,
    fetched_at    INTEGER NOT NULL,
    expires_at    INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_http_cache_expires
    ON http_cache (expires_at);

CREATE TABLE IF NOT EXISTS play_sessions (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    instance_id TEXT NOT NULL REFERENCES instances(id) ON DELETE CASCADE,
    started_at  INTEGER NOT NULL,
    ended_at    INTEGER,
    exit_code   INTEGER
);

CREATE INDEX IF NOT EXISTS idx_play_sessions_instance
    ON play_sessions (instance_id, started_at DESC);
"#,
    },
    Migration {
        version: 2,
        name: "v2_groups_ordering_and_mandatory_icons",
        sql: r#"
ALTER TABLE instances ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0;

UPDATE instances
SET group_name = 'Instances'
WHERE group_name IS NULL OR TRIM(group_name) = '';

UPDATE instances
SET icon_path = CASE loader
    WHEN 'fabric' THEN 'fabricmc'
    WHEN 'legacy_fabric' THEN 'fabricmc'
    WHEN 'babric' THEN 'fabricmc'
    WHEN 'ornithe' THEN 'fabricmc'
    WHEN 'neoforge' THEN 'neoforged'
    WHEN 'forge' THEN 'forge'
    WHEN 'cleanroom' THEN 'forge'
    WHEN 'quilt' THEN 'quiltmc'
    WHEN 'liteloader' THEN 'liteloader'
    ELSE 'grass'
END
WHERE icon_path IS NULL OR TRIM(icon_path) = '';

CREATE TABLE IF NOT EXISTS instance_groups (
    name       TEXT PRIMARY KEY,
    sort_order INTEGER NOT NULL DEFAULT 0,
    collapsed  INTEGER NOT NULL DEFAULT 0
);

INSERT OR IGNORE INTO instance_groups (name, sort_order, collapsed)
SELECT DISTINCT group_name, 0, 0 FROM instances;

CREATE INDEX IF NOT EXISTS idx_instances_group_order
    ON instances (group_name, sort_order ASC);
"#,
    },
];

/// Configure SQLite pragmas and apply all pending schema migrations atomically.
pub fn run_migrations(conn: &mut Connection) -> DbResult<()> {
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "busy_timeout", 5000_i64)?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;

    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version    INTEGER PRIMARY KEY,
            name       TEXT NOT NULL,
            applied_at INTEGER NOT NULL DEFAULT (unixepoch())
        );",
    )?;

    let current_version: i64 =
        conn.query_row("SELECT COALESCE(MAX(version), 0) FROM schema_migrations", [], |row| {
            row.get(0)
        })?;

    for migration in MIGRATIONS {
        if migration.version <= current_version {
            continue;
        }
        let tx = conn.transaction()?;
        tx.execute_batch(migration.sql)?;
        tx.execute(
            "INSERT INTO schema_migrations (version, name) VALUES (?1, ?2)",
            rusqlite::params![migration.version, migration.name],
        )?;
        tx.commit()?;
        info!(version = migration.version, name = migration.name, "applied database migration");
    }

    Ok(())
}
