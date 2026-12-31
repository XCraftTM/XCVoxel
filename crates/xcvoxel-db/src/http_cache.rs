//! Answers of servers. They have a file of their own, because whoever watches the launcher's
//! database for changes of other programs should not notice them.

use std::fs;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use crate::error::{DbError, DbResult};
use crate::migrations::configure;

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

pub struct HttpCache {
    conn: Connection,
}

impl HttpCache {
    pub fn open(path: &Path) -> DbResult<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|source| DbError::CreateDir { path: parent.to_path_buf(), source })?;
        }
        let conn = Connection::open(path)?;
        configure(&conn)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS http_cache (
                url           TEXT PRIMARY KEY,
                etag          TEXT,
                last_modified TEXT,
                body          BLOB NOT NULL,
                fetched_at    INTEGER NOT NULL,
                expires_at    INTEGER NOT NULL,
                delete_after  INTEGER
            );",
        )?;
        Ok(Self { conn })
    }

    pub fn get(&self, url: &str) -> DbResult<Option<HttpCacheEntry>> {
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

    pub fn put(&self, entry: &HttpCacheEntry) -> DbResult<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO http_cache
                (url, etag, last_modified, body, fetched_at, expires_at, delete_after)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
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
    pub fn prune(&self, now_unix: i64) -> DbResult<usize> {
        let delete = "DELETE FROM http_cache WHERE delete_after < ?1";
        Ok(self.conn.execute(delete, params![now_unix])?)
    }

    /// Size of the answers that [`Self::clear`] deletes.
    pub fn size(&self) -> DbResult<u64> {
        let size = "SELECT COALESCE(SUM(LENGTH(body)), 0) FROM http_cache
             WHERE delete_after IS NOT NULL";
        let bytes: i64 = self.conn.query_row(size, [], |row| row.get(0))?;
        Ok(bytes.unsigned_abs())
    }

    /// Delete everything but what is needed to play, and give its space back.
    pub fn clear(&self) -> DbResult<()> {
        self.prune(i64::MAX)?;
        Ok(self.conn.execute_batch("VACUUM")?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(url: &str, body: Vec<u8>, delete_after: Option<i64>) -> HttpCacheEntry {
        let (url, etag) = (url.to_string(), Some("\"abc\"".to_string()));
        let (last_modified, fetched_at, expires_at) = (None, 50, 100);
        HttpCacheEntry { url, etag, last_modified, body, fetched_at, expires_at, delete_after }
    }

    #[test]
    fn answers_are_kept_until_nobody_needs_them() {
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let cache = HttpCache::open(&tmp.path().join("http.db")).expect("open");
        cache.put(&entry("search", b"old".to_vec(), Some(100))).expect("put");
        cache.put(&entry("search", b"new".to_vec(), Some(200))).expect("put");
        cache.put(&entry("version", b"{}".to_vec(), None)).expect("put");

        assert_eq!(cache.prune(150).unwrap(), 0);
        assert_eq!(cache.get("search").unwrap().expect("entry").body, b"new");
        assert_eq!(cache.prune(250).unwrap(), 1);
        assert!(cache.get("search").unwrap().is_none());
        assert!(cache.get("version").unwrap().is_some());
    }

    #[test]
    fn clearing_the_cache_leaves_what_is_needed_to_play() {
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let path = tmp.path().join("http.db");
        // The launcher and its downloads have a connection each.
        let (cache, other) =
            (HttpCache::open(&path).expect("a"), HttpCache::open(&path).expect("b"));
        for (url, delete_after) in [("search", Some(200)), ("version", None)] {
            cache.put(&entry(url, vec![b' '; 1_000_000], delete_after)).expect("put");
        }
        assert_eq!(cache.size().unwrap(), 1_000_000);
        cache.clear().expect("clear");
        assert_eq!(cache.size().unwrap(), 0);
        assert!(cache.get("version").unwrap().is_some());
        drop((cache, other));
        assert!(std::fs::metadata(&path).unwrap().len() < 1_500_000);
    }
}
