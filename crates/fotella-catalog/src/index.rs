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

use crate::error::{CatalogError, Result};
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
        // Increment 10's media facts. An index created before them gains the
        // columns here; `CREATE TABLE IF NOT EXISTS` would leave it without.
        // Every column is a rebuildable projection: `media_kind` and
        // `decode_capability` from the extension at upsert, `declared_colour`
        // from a header read (`probe_media`), `duration_ms` from a demuxer
        // when `fotella-video` has one.
        let existing: Vec<String> = {
            let mut stmt = conn.prepare("SELECT name FROM pragma_table_info('photos')")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        for (column, ty) in MEDIA_COLUMNS {
            if !existing.iter().any(|c| c == column) {
                conn.execute_batch(&format!("ALTER TABLE photos ADD COLUMN {column} {ty};"))?;
            }
        }
        let index = CatalogIndex { conn };
        index.backfill_media_kinds()?;
        Ok(index)
    }

    /// Fill `media_kind` and `decode_capability` on rows written before
    /// those columns existed.
    fn backfill_media_kinds(&self) -> Result<()> {
        let stale: Vec<(i64, String)> = {
            let mut stmt = self
                .conn
                .prepare("SELECT id, extension FROM photos WHERE media_kind IS NULL")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        for (id, ext) in stale {
            let (kind, capability) = media_projection(&ext);
            self.conn.execute(
                "UPDATE photos SET media_kind = ?1, decode_capability = ?2 WHERE id = ?3",
                (kind, capability, id),
            )?;
        }
        Ok(())
    }

    /// Insert or update one scanned photo, keyed on its path. Re-running a scan
    /// over the same tree updates stat fields in place rather than duplicating.
    /// A file whose size or modification time changed loses its probed
    /// `declared_colour`, which the next probe re-reads.
    pub fn upsert(&self, photo: &ScannedPhoto) -> Result<()> {
        let mtime = photo.modified.and_then(system_time_to_unix);
        let (kind, capability) = media_projection(&photo.extension);
        self.conn.execute(
            UPSERT_SQL,
            (
                photo.path.to_string_lossy().as_ref(),
                // SQLite integers are i64; a photo's size always fits.
                photo.size as i64,
                mtime,
                &photo.extension,
                kind,
                capability,
            ),
        )?;
        Ok(())
    }

    /// Read `path`'s header and record what it declares about its colour.
    /// Pixels are not decoded. A header the contract cannot read records
    /// why, so the fact is never silently empty for a probed file. Returns
    /// the recorded text, or `None` when `path` is not indexed.
    pub fn probe_media(&self, path: impl AsRef<Path>) -> Result<Option<String>> {
        let path = path.as_ref();
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default();
        let declared = match fotella_image::decode_capability_for_extension(ext) {
            // A RAW file's colour is its camera matrices, which only the
            // isolated worker reads; a header probe here would not see them.
            Some(fotella_image::DecodeCapability::RawWorker) => {
                "camera RGB; the RAW worker reads the colour matrices at decode".to_owned()
            }
            _ => match fotella_image::probe_source_file(path) {
                Ok(facts) => facts.colour.label(),
                // The path is the row's key; keep only the reason.
                Err(e) => format!(
                    "not probed: {}",
                    e.to_string()
                        .replacen(&format!("{}: ", path.display()), "", 1)
                ),
            },
        };
        let n = self.conn.execute(
            "UPDATE photos SET declared_colour = ?1 WHERE path = ?2",
            (&declared, path.to_string_lossy().as_ref()),
        )?;
        Ok((n == 1).then_some(declared))
    }

    /// The media facts recorded for `path`, or `None` when it is not indexed.
    pub fn media_facts(&self, path: impl AsRef<Path>) -> Result<Option<MediaFacts>> {
        let mut stmt = self.conn.prepare(
            "SELECT media_kind, decode_capability, declared_colour, duration_ms
             FROM photos WHERE path = ?1",
        )?;
        let mut rows = stmt.query([path.as_ref().to_string_lossy().as_ref()])?;
        Ok(match rows.next()? {
            Some(r) => Some(MediaFacts {
                media_kind: r.get(0)?,
                decode_capability: r.get(1)?,
                declared_colour: r.get(2)?,
                duration_ms: r.get(3)?,
            }),
            None => None,
        })
    }

    /// Insert or update a batch in one transaction. Returns the number written.
    pub fn upsert_all(&mut self, photos: &[ScannedPhoto]) -> Result<usize> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(UPSERT_SQL)?;
            for p in photos {
                let mtime = p.modified.and_then(system_time_to_unix);
                let (kind, capability) = media_projection(&p.extension);
                stmt.execute((
                    p.path.to_string_lossy().as_ref(),
                    p.size as i64,
                    mtime,
                    &p.extension,
                    kind,
                    capability,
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
    /// vanished, so `fotella-app` filtered stale rows by `Path::is_file()`
    /// at list time. That filter hid stale rows from the UI but never removed
    /// them, so the index grew monotonically and `count()` overstated the
    /// library. Pruning makes a rescan converge: the index reflects what is on
    /// disk now, not the union of everything ever seen.
    ///
    /// # Fail-safe on an unavailable root
    ///
    /// Existence is tested with [`Path::exists`], which follows symlinks. That
    /// test cannot tell "the file was deleted" from "the volume holding it is
    /// not mounted": both read as absent. An unmounted external drive, or a
    /// catalog root that was renamed or removed, would therefore make every
    /// photo beneath it look gone and be pruned, destroying the index for files
    /// that are merely offline.
    ///
    /// To prevent that, the caller passes the catalog roots, and this method
    /// refuses to prune anything if any root is *unavailable*. A root is
    /// unavailable when its path does not exist or is not a directory
    /// (tested with [`Path::is_dir`], which follows symlinks, so a mount point
    /// whose volume is absent fails the test). On an unavailable root this
    /// returns [`CatalogError::RootUnavailable`] and deletes nothing, so the
    /// index survives intact until the volume is back. An individual file that
    /// is unreadable but present is still kept: only genuine absence under an
    /// available root drops a row.
    ///
    /// `roots` is normally the configured library roots. Passing an empty slice
    /// prunes against the live filesystem with no root guard, which is only safe
    /// when the caller knows every indexed path lives on always-present storage.
    pub fn prune_missing(&mut self, roots: &[impl AsRef<Path>]) -> Result<Vec<String>> {
        for root in roots {
            let root = root.as_ref();
            if !root.is_dir() {
                return Err(CatalogError::RootUnavailable {
                    root: root.to_path_buf(),
                });
            }
        }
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
    ///
    /// # Fail-safe on an empty keep set
    ///
    /// An empty keep set is rejected with [`CatalogError::EmptyKeepSet`] and
    /// nothing is deleted. This is an error, not a no-op, because the two cases
    /// an empty set could represent are not equally likely: a scan that
    /// genuinely found every file deleted is rare, while a scan that produced
    /// nothing because it failed, was cancelled, or ran against an unmounted
    /// root is common. Treating the empty set as authoritative would wipe the
    /// whole index on the strength of a failed scan. Returning an error forces
    /// the caller to decide; a caller that truly wants an empty index should
    /// drop and rebuild it explicitly rather than reach that state through a
    /// prune.
    pub fn prune_to_paths<I, S>(&mut self, keep: I) -> Result<Vec<String>>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        use std::collections::HashSet;
        let keep: HashSet<String> = keep.into_iter().map(|s| s.as_ref().to_string()).collect();
        if keep.is_empty() {
            return Err(CatalogError::EmptyKeepSet);
        }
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

/// The media columns increment 10 added, and their SQLite types.
const MEDIA_COLUMNS: [(&str, &str); 4] = [
    ("media_kind", "TEXT"),
    ("decode_capability", "TEXT"),
    ("declared_colour", "TEXT"),
    ("duration_ms", "INTEGER"),
];

/// One photo's upsert. The extension projections are rewritten on every
/// upsert; the probed colour survives only while size and mtime are
/// unchanged.
const UPSERT_SQL: &str = "INSERT INTO photos
         (path, size, mtime_unix, extension, media_kind, decode_capability)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
     ON CONFLICT(path) DO UPDATE SET
         declared_colour = CASE
             WHEN photos.size = excluded.size AND photos.mtime_unix IS excluded.mtime_unix
             THEN photos.declared_colour
         END,
         size = excluded.size,
         mtime_unix = excluded.mtime_unix,
         extension = excluded.extension,
         media_kind = excluded.media_kind,
         decode_capability = excluded.decode_capability";

/// `media_kind` and `decode_capability` for an extension, from the
/// tiers `fotella-image` owns.
fn media_projection(ext: &str) -> (Option<&'static str>, Option<&'static str>) {
    (
        fotella_image::media_kind_for_extension(ext).map(|k| k.as_str()),
        fotella_image::decode_capability_for_extension(ext).map(|c| c.as_str()),
    )
}

/// What the index records about a file's media, every field a rebuildable
/// projection of the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaFacts {
    /// `still`, `raw` or `video`.
    pub media_kind: Option<String>,
    /// `contract`, `raw-worker`, `recognised-unsupported` or
    /// `video-undecoded`.
    pub decode_capability: Option<String>,
    /// The header's declared colour, once probed.
    pub declared_colour: Option<String>,
    /// Duration in milliseconds, for timed media once a demuxer reads it.
    pub duration_ms: Option<i64>,
}

fn system_time_to_unix(t: SystemTime) -> Option<i64> {
    t.duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs() as i64)
}
