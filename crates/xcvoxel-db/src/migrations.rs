use std::time::{Duration, Instant};

use rusqlite::{Connection, ErrorCode, TransactionBehavior};
use tracing::info;

use crate::error::{DbError, DbResult};

struct Migration {
    version: i64,
    name: &'static str,
    sql: &'static str,
}

/// Older versions refuse a database with migrations they do not know. So a new mod loader or kind
/// of store, which they would misread, needs one as well, even if its SQL is empty.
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
    Migration {
        version: 3,
        name: "v3_built_in_stores_know_their_address",
        sql: "UPDATE stores SET base_url = NULL WHERE trust_tier = 'built_in';",
    },
    Migration {
        version: 4,
        name: "cache_cleanup",
        // Answers without a date are needed to play offline and stay.
        sql: "ALTER TABLE http_cache ADD COLUMN delete_after INTEGER;",
    },
    Migration {
        version: 5,
        name: "pictures_of_the_game",
        // The launcher's own drawings gave way to the pictures of the game.
        sql: r#"
ALTER TABLE instances ADD COLUMN plate TEXT NOT NULL DEFAULT '';
ALTER TABLE instances ADD COLUMN banner TEXT NOT NULL DEFAULT '';

UPDATE instances SET icon_path = CASE icon_path
    WHEN 'grass' THEN 'minecraft:grass_block'
    WHEN 'furnace' THEN 'minecraft:furnace'
    WHEN 'crafting' THEN 'minecraft:crafting_table'
    WHEN 'clock' THEN 'minecraft:clock'
    WHEN 'diamond' THEN 'minecraft:diamond'
    WHEN 'enderpearl' THEN 'minecraft:ender_pearl'
    WHEN 'netherstar' THEN 'minecraft:nether_star'
    WHEN 'flame' THEN 'minecraft:blaze_powder'
    WHEN 'tnt' THEN 'minecraft:tnt'
    WHEN 'fox' THEN 'minecraft:fox_spawn_egg'
    WHEN 'creeper' THEN 'minecraft:creeper_head'
    WHEN 'enderman' THEN 'minecraft:enderman_spawn_egg'
    WHEN 'bee' THEN 'minecraft:bee_spawn_egg'
    WHEN 'steve' THEN 'minecraft:player_head'
    WHEN 'skeleton' THEN 'minecraft:skeleton_skull'
    WHEN 'iron' THEN 'minecraft:iron_block'
    WHEN 'gold' THEN 'minecraft:gold_block'
    WHEN 'planks' THEN 'minecraft:oak_planks'
    WHEN 'stone' THEN 'minecraft:stone'
    WHEN 'dirt' THEN 'minecraft:dirt'
    WHEN 'brick' THEN 'minecraft:bricks'
    WHEN 'gear' THEN 'minecraft:comparator'
    ELSE icon_path
END;
"#,
    },
    Migration {
        version: 6,
        name: "no_server_plugins",
        // Hangar only has plugins for servers, which instances cannot use.
        sql: "DELETE FROM stores WHERE kind = 'builtin_hangar';",
    },
];

/// Switch the database to WAL mode.
///
/// The switch needs the database for itself. SQLite does not wait with the busy timeout in
/// that case but fails right away, so this waits for the other connection on its own.
fn use_wal(conn: &Connection) -> DbResult<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let switched = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get::<_, String>(0))
            .and_then(|mode| {
                if mode.eq_ignore_ascii_case("wal") {
                    return Ok(());
                }
                conn.pragma_update(None, "journal_mode", "WAL")
            });
        match switched {
            Err(error)
                if error.sqlite_error_code() == Some(ErrorCode::DatabaseBusy)
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            other => return Ok(other?),
        }
    }
}

/// What every connection needs, so that several programs can use a database at once.
pub(crate) fn configure(conn: &Connection) -> DbResult<()> {
    conn.pragma_update(None, "busy_timeout", 5000_i64)?;
    use_wal(conn)?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    Ok(conn.pragma_update(None, "synchronous", "NORMAL")?)
}

/// Configure SQLite pragmas and apply all pending schema migrations atomically.
pub fn run_migrations(conn: &mut Connection) -> DbResult<()> {
    configure(conn)?;

    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version    INTEGER PRIMARY KEY,
            name       TEXT NOT NULL,
            applied_at INTEGER NOT NULL DEFAULT (unixepoch())
        );",
    )?;

    let version_query = "SELECT COALESCE(MAX(version), 0) FROM schema_migrations";
    let current: i64 = conn.query_row(version_query, [], |row| row.get(0))?;
    if MIGRATIONS.last().is_some_and(|newest| newest.version < current) {
        return Err(DbError::Newer);
    }
    for migration in MIGRATIONS {
        let current: i64 = conn.query_row(version_query, [], |row| row.get(0))?;
        if migration.version <= current {
            continue;
        }
        // Take the write lock first and look again: another process may have been faster.
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: i64 = tx.query_row(version_query, [], |row| row.get(0))?;
        if migration.version <= current {
            continue;
        }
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
