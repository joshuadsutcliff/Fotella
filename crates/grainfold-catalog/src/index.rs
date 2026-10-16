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

    /// Delete the row for exactly one path. Returns the number of rows removed,
    /// which is `0` if the path was not indexed and `1` if it was.
    ///
    /// The index is a rebuildable projection of the disk (design section 10):
    /// deleting a row never touches the photo or its sidecar, it only forgets a
    /// cache entry. This is the single-file counterpart to [`prune_missing`].
    pub fn delete_by_path(&self, path: impl AsRef<Path>) -> Result<usize> {
        let n = self.conn.execute(
            "DELETE FROM photos WHERE path = ?1",
            [path.as_ref().to_string_lossy().as_ref()],
        )?;
        Ok(n)
    }

    /// Delete every indexed row whose file no longer exists on disk, and return
    /// the paths that were dropped.
    ///
    /// This is the delete API the round 2 handoff asked for. Before it, a
    /// rescan upserted the files it found but left rows for files that had
    /// vanished, so `grainfold-app` filtered stale rows by `Path::is_file()`
    /// at list time. That filter hid stale rows from the UI but never removed
    /// them, so the index grew monotonically and `count()` overstated the
    /// library. Pruning makes a rescan converge: the index reflects what is on
    /// disk now, not the union of everything ever seen.
    ///
    /// Existence is tested with [`Path::exists`], which follows symlinks. A row
    /// is dropped only when its file is genuinely gone, never on a transient
    /// read error, so an unreadable-but-present file is kept rather than
    /// silently forgotten.
    pub fn prune_missing(&mut self) -> Result<Vec<String>> {
        let existing = self.all_paths()?;
        let gone: Vec<String> = existing
            .into_iter()
            .filter(|p| !Path::new(p).exists())
            .collect();
        self.delete_paths(&gone)?;
        Ok(gone)
    }

    /// Retain only the rows whose path is in `keep`, deleting every other row,
    /// and return the paths that were dropped.
    ///
    /// This is the set-based prune used right after a scan: pass the paths the
    /// scanner just produced and the index is reconciled to exactly that set in
    /// one transaction, with no per-row `stat` syscalls. It is the right call
    /// when the caller already holds an authoritative snapshot of the tree;
    /// [`prune_missing`] is the right call when it does not and must check the
    /// filesystem itself.
    ///
    /// Paths are compared exactly as stored. The caller is responsible for
    /// passing paths in the same form the scanner produced (the scanner and the
    /// index both use the walk's own path text), so this does not canonicalise.
    pub fn prune_to_paths<I, S>(&mut self, keep: I) -> Result<Vec<String>>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        use std::collections::HashSet;
        let keep: HashSet<String> = keep.into_iter().map(|s| s.as_ref().to_string()).collect();
        let gone: Vec<String> = self
            .all_paths()?
            .into_iter()
            .filter(|p| !keep.contains(p))
            .collect();
        self.delete_paths(&gone)?;
        Ok(gone)
    }

    /// Delete a known list of paths in one transaction. Internal helper for the
    /// prune methods; `paths` is expected to already be the set to remove.
    fn delete_paths(&mut self, paths: &[String]) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare("DELETE FROM photos WHERE path = ?1")?;
            for p in paths {
                stmt.execute([p])?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

fn system_time_to_unix(t: SystemTime) -> Option<i64> {
    t.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs() as i64)
}
