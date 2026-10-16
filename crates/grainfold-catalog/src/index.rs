//! SQLite index.
//!
//! The ratified design (section 10) is explicit: "SQLite is a rebuildable
//! index only, and sidecars remain authoritative." Nothing here is a source of
//! truth. The index exists so the UI can list and query tens of thousands of
//! photos without re-walking the disk, and it can be dropped and rebuilt from
//! an in-place scan at any time.
//!
//! The schema keys a photo on its path and carries the cheap stat fields the
//! scanner already collected, so a later pass can detect changed files by
//! comparing size and mtime without re-hashing. `rusqlite` is compiled with the
//! bundled SQLite so there is no system dependency.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;

use crate::error::Result;
use crate::scan::ScannedPhoto;

/// A SQLite-backed, rebuildable photo index.
pub struct CatalogIndex {
    conn: Connection,
}

impl CatalogIndex {
    /// Open or create an index at `path`, creating the schema if needed.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    /// Open an in-memory index, used by tests and by rebuild-from-scratch flows.
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self> {
        // WAL keeps reads non-blocking while a scan writes; sensible for a UI
        // that lists while a background scan updates.
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS photos (
                 id         INTEGER PRIMARY KEY,
                 path       TEXT NOT NULL UNIQUE,
                 size       INTEGER NOT NULL,
                 mtime_unix INTEGER,
                 extension  TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_photos_ext ON photos(extension);",
        )?;
        Ok(CatalogIndex { conn })
    }

    /// Insert or update one scanned photo, keyed on its path. Re-running a scan
    /// over the same tree updates stat fields in place rather than duplicating.
    pub fn upsert(&self, photo: &ScannedPhoto) -> Result<()> {
        let mtime = photo.modified.and_then(system_time_to_unix);
        self.conn.execute(
            "INSERT INTO photos (path, size, mtime_unix, extension)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(path) DO UPDATE SET
                 size = excluded.size,
                 mtime_unix = excluded.mtime_unix,
                 extension = excluded.extension",
            (
                photo.path.to_string_lossy().as_ref(),
                // SQLite integers are i64; a photo's size always fits.
                photo.size as i64,
                mtime,
                &photo.extension,
            ),
        )?;
        Ok(())
    }

    /// Insert or update a batch in one transaction. Returns the number written.
    pub fn upsert_all(&mut self, photos: &[ScannedPhoto]) -> Result<usize> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO photos (path, size, mtime_unix, extension)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(path) DO UPDATE SET
                     size = excluded.size,
                     mtime_unix = excluded.mtime_unix,
                     extension = excluded.extension",
            )?;
            for p in photos {
                let mtime = p.modified.and_then(system_time_to_unix);
                stmt.execute((
                    p.path.to_string_lossy().as_ref(),
                    p.size as i64,
                    mtime,
                    &p.extension,
                ))?;
            }
        }
        tx.commit()?;
        Ok(photos.len())
    }

    /// Number of photos currently indexed.
    pub fn count(&self) -> Result<u64> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM photos", [], |r| r.get(0))?;
        Ok(n as u64)
    }

    /// All indexed paths, sorted, for verification and listing.
    pub fn all_paths(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare("SELECT path FROM photos ORDER BY path")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }
}

fn system_time_to_unix(t: SystemTime) -> Option<i64> {
    t.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs() as i64)
}
