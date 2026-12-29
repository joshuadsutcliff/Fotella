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
//!
//! # Schema versions
//!
//! The schema is versioned with `PRAGMA user_version` and upgraded by an
//! ordered list of steps, all pending steps and the version bump in one
//! transaction (package
//! `Areas/Work/Projects/Fotella/Prep/2026-10-31-Phase-2-Work-Package.md:44`).
//! Inventory rows A4 (Source-Readings note :75) and B4 (:85) are behaviour
//! reference only: Fotella keeps the version in the SQLite header, not in a
//! JSON manifest or a journal. A file from a newer build, or one that is not a
//! Fotella index, is inspected through a read-only connection and refused with
//! no write at all.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior};

use crate::authority::DurableMetadata;
use crate::error::{CatalogError, Result};
use crate::hash::{hash_file, ContentHash};
use crate::scan::{CancelToken, ScannedPhoto};

/// The schema version this build creates and understands.
pub const SCHEMA_VERSION: i32 = 2;

/// One migration step: `STEPS[n]` takes a version-`n` schema to `n + 1`.
pub type Step = fn(&Transaction) -> Result<()>;

/// The ordered migration steps. Their count equals [`SCHEMA_VERSION`].
static STEPS: [Step; 2] = [step_to_v1, step_to_v2];

/// A SQLite-backed, rebuildable photo index.
pub struct CatalogIndex {
    conn: Connection,
}

impl CatalogIndex {
    /// Open or create an index at `path`, upgrading an older schema in place.
    /// A newer or unrecognised file is refused untouched.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_with_steps(path, &STEPS)
    }

    /// Open an in-memory index, used by tests and by rebuild-from-scratch flows.
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::finish(conn, &STEPS)
    }

    /// [`Self::open`] with an injected step list. Test seam only.
    #[doc(hidden)]
    pub fn open_with_steps(path: impl AsRef<Path>, steps: &[Step]) -> Result<Self> {
        let path = path.as_ref();
        let fresh = match std::fs::metadata(path) {
            Ok(m) => m.len() == 0,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
            Err(e) => return Err(CatalogError::io(path, e)),
        };
        if !fresh {
            probe_existing(path)?;
        }
        let conn = Connection::open(path)?;
        // Wait for a concurrent opener's lock instead of failing at once.
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        Self::finish(conn, steps)
    }

    /// The real migration steps, for tests that build a failing list.
    #[doc(hidden)]
    pub fn schema_steps() -> &'static [Step] {
        &STEPS
    }

    fn finish(mut conn: Connection, steps: &[Step]) -> Result<Self> {
        migrate_with(&mut conn, steps)?;
        // WAL keeps reads non-blocking while a scan writes; sensible for a UI
        // that lists while a background scan updates. Set only after the
        // migration committed.
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let index = CatalogIndex { conn };
        let version = index.schema_version()?;
        if version != SCHEMA_VERSION {
            return Err(CatalogError::SchemaUnusable {
                reason: format!("schema version {version} after open, expected {SCHEMA_VERSION}"),
            });
        }
        index.backfill_media_kinds()?;
        Ok(index)
    }

    /// The `PRAGMA user_version` of the open index.
    pub fn schema_version(&self) -> Result<i32> {
        Ok(self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))?)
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
    ///
    /// The cached content hash is dropped the same way.
    pub fn upsert(&self, photo: &ScannedPhoto) -> Result<()> {
        let mut stmt = self.conn.prepare_cached(UPSERT_SQL)?;
        execute_upsert(&mut stmt, photo)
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
            "SELECT media_kind, decode_capability, declared_colour, duration_ms, extension
             FROM photos WHERE path = ?1",
        )?;
        let mut rows = stmt.query([path.as_ref().to_string_lossy().as_ref()])?;
        Ok(match rows.next()? {
            Some(r) => {
                let proved: String = r.get(4)?;
                Some(MediaFacts {
                    media_kind: r.get(0)?,
                    decode_capability: r.get(1)?,
                    declared_colour: r.get(2)?,
                    duration_ms: r.get(3)?,
                    undecodable_reason: crate::scan::undecodable_reason(
                        &crate::scan::disk_extension(path.as_ref()),
                        &proved,
                    ),
                })
            }
            None => None,
        })
    }

    /// Insert or update a batch in one transaction. Returns the number written.
    pub fn upsert_all(&mut self, photos: &[ScannedPhoto]) -> Result<usize> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            let mut stmt = tx.prepare(UPSERT_SQL)?;
            for p in photos {
                execute_upsert(&mut stmt, p)?;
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

    /// All indexed `(path, mtime_unix)` pairs, sorted by path, for startup
    /// projection without per-file filesystem stat calls.
    pub fn all_paths_with_mtime(&self) -> Result<Vec<(String, Option<i64>)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT path, mtime_unix FROM photos ORDER BY path")?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?))
        })?;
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
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            let mut stmt = tx.prepare("DELETE FROM photos WHERE path = ?1")?;
            for p in paths {
                stmt.execute([p])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The row id for `path`, or `None` when it is not indexed.
    pub fn id_for(&self, path: impl AsRef<Path>) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM photos WHERE path = ?1",
                [path.as_ref().to_string_lossy().as_ref()],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// The projected metadata for `path`, or `None` when it is not indexed.
    pub fn photo(&self, path: impl AsRef<Path>) -> Result<Option<PhotoRow>> {
        let sql = format!("SELECT {ROW_COLUMNS} FROM photos WHERE path = ?1");
        let row = self
            .conn
            .query_row(&sql, [path.as_ref().to_string_lossy().as_ref()], read_row)
            .optional()?;
        match row {
            Some(mut r) => {
                load_lists(&self.conn, &mut r)?;
                Ok(Some(r))
            }
            None => Ok(None),
        }
    }

    /// Project the sidecar's authoritative values onto the row (sidecar wins).
    /// Derived capture date and GPS are passed separately; an override in
    /// `meta` wins over them. A `None` field in `meta` projects as NULL or
    /// empty, so the projection mirrors the sidecar exactly. The row is
    /// rewritten whole in one transaction. Returns `false` when `path` is not
    /// indexed.
    pub fn project_metadata(
        &mut self,
        path: impl AsRef<Path>,
        meta: &DurableMetadata,
        derived_capture: Option<(&str, &str)>,
        derived_gps: Option<(f64, f64)>,
        has_edits: bool,
    ) -> Result<bool> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id: Option<i64> = tx
            .query_row(
                "SELECT id FROM photos WHERE path = ?1",
                [path.as_ref().to_string_lossy().as_ref()],
                |r| r.get(0),
            )
            .optional()?;
        let Some(id) = id else {
            return Ok(false);
        };
        let (capture, capture_source) = match (&meta.capture_date, derived_capture) {
            (Some(d), _) => (
                Some(d.as_str()),
                Some(crate::timestamp::CAPTURE_SOURCE_FOTELLA),
            ),
            (None, Some((v, s))) => (Some(v), Some(s)),
            (None, None) => (None, None),
        };
        let gps = meta.gps.or(derived_gps);
        tx.execute(
            "UPDATE photos SET star = ?1, caption = ?2, hidden = ?3, capture_date = ?4,
                 capture_date_source = ?5, gps_lat = ?6, gps_lon = ?7, has_edits = ?8
             WHERE id = ?9",
            rusqlite::params![
                meta.star,
                meta.caption,
                meta.hidden,
                capture,
                capture_source,
                gps.map(|g| g.0),
                gps.map(|g| g.1),
                has_edits,
                id
            ],
        )?;
        tx.execute("DELETE FROM photo_keywords WHERE photo_id = ?1", [id])?;
        tx.execute("DELETE FROM album_members WHERE photo_id = ?1", [id])?;
        {
            let mut kw = tx.prepare(
                "INSERT OR IGNORE INTO photo_keywords (photo_id, keyword) VALUES (?1, ?2)",
            )?;
            for k in meta.keywords.iter().flatten() {
                kw.execute((id, k))?;
            }
            let mut al = tx
                .prepare("INSERT OR IGNORE INTO album_members (photo_id, album) VALUES (?1, ?2)")?;
            for a in meta.albums.iter().flatten() {
                al.execute((id, a))?;
            }
        }
        tx.commit()?;
        Ok(true)
    }

    /// Project a batch of photos' sidecar values in a single transaction,
    /// returning the count of rows that were updated.
    #[allow(clippy::type_complexity)]
    pub fn project_metadata_batch(
        &mut self,
        items: &[(
            &Path,
            DurableMetadata,
            Option<(String, &'static str)>,
            Option<(f64, f64)>,
            bool,
        )],
    ) -> Result<usize> {
        if items.is_empty() {
            return Ok(0);
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut projected = 0usize;
        {
            let mut find_id = tx.prepare("SELECT id FROM photos WHERE path = ?1")?;
            let mut update_photo = tx.prepare(
                "UPDATE photos SET star = ?1, caption = ?2, hidden = ?3, capture_date = ?4,
                     capture_date_source = ?5, gps_lat = ?6, gps_lon = ?7, has_edits = ?8
                 WHERE id = ?9",
            )?;
            let mut del_kw = tx.prepare("DELETE FROM photo_keywords WHERE photo_id = ?1")?;
            let mut del_al = tx.prepare("DELETE FROM album_members WHERE photo_id = ?1")?;
            let mut ins_kw = tx.prepare(
                "INSERT OR IGNORE INTO photo_keywords (photo_id, keyword) VALUES (?1, ?2)",
            )?;
            let mut ins_al = tx
                .prepare("INSERT OR IGNORE INTO album_members (photo_id, album) VALUES (?1, ?2)")?;
            for (path, meta, derived_capture, derived_gps, has_edits) in items {
                let id: Option<i64> = find_id
                    .query_row([path.to_string_lossy().as_ref()], |r| r.get(0))
                    .optional()?;
                let Some(id) = id else {
                    continue;
                };
                let (capture, capture_source) = match (&meta.capture_date, derived_capture.as_ref())
                {
                    (Some(d), _) => (
                        Some(d.as_str()),
                        Some(crate::timestamp::CAPTURE_SOURCE_FOTELLA),
                    ),
                    (None, Some((v, s))) => (Some(v.as_str()), Some(*s)),
                    (None, None) => (None, None),
                };
                let gps = meta.gps.or(*derived_gps);
                update_photo.execute(rusqlite::params![
                    meta.star,
                    meta.caption,
                    meta.hidden,
                    capture,
                    capture_source,
                    gps.map(|g| g.0),
                    gps.map(|g| g.1),
                    *has_edits,
                    id
                ])?;
                del_kw.execute([id])?;
                del_al.execute([id])?;
                for k in meta.keywords.iter().flatten() {
                    ins_kw.execute((id, k))?;
                }
                for a in meta.albums.iter().flatten() {
                    ins_al.execute((id, a))?;
                }
                projected += 1;
            }
        }
        tx.commit()?;
        Ok(projected)
    }

    /// Rows matching `q`. Text matches the file name, caption or any keyword
    /// as a case-insensitive substring. Hidden rows are excluded by default.
    pub fn query(&self, q: &Query) -> Result<Vec<PhotoRow>> {
        let mut sql = format!("SELECT {ROW_COLUMNS} FROM photos p WHERE 1 = 1");
        let mut params: Vec<String> = Vec::new();
        if q.starred_only {
            sql.push_str(" AND p.star = 1");
        }
        match q.hidden {
            HiddenFilter::Exclude => sql.push_str(" AND COALESCE(p.hidden, 0) = 0"),
            HiddenFilter::Include => {}
            HiddenFilter::Only => sql.push_str(" AND p.hidden = 1"),
        }
        if let Some(album) = &q.album {
            params.push(album.clone());
            sql.push_str(&format!(
                " AND EXISTS (SELECT 1 FROM album_members a WHERE a.photo_id = p.id AND a.album = ?{})",
                params.len()
            ));
        }
        if let Some(keyword) = &q.keyword {
            params.push(keyword.clone());
            sql.push_str(&format!(
                " AND EXISTS (SELECT 1 FROM photo_keywords k WHERE k.photo_id = p.id \
                 AND k.keyword = ?{} COLLATE NOCASE)",
                params.len()
            ));
        }
        sql.push_str(match q.sort {
            SortKey::Path => " ORDER BY p.path",
            SortKey::FileName => " ORDER BY p.file_name, p.path",
            SortKey::CaptureDate => " ORDER BY p.capture_date IS NULL, p.capture_date, p.path",
        });
        let mut rows: Vec<PhotoRow> = {
            let mut stmt = self.conn.prepare(&sql)?;
            let it = stmt.query_map(rusqlite::params_from_iter(params.iter()), read_row)?;
            it.collect::<std::result::Result<_, _>>()?
        };
        for r in &mut rows {
            load_lists(&self.conn, r)?;
        }
        if let Some(text) = q.text.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            let needle = text.to_lowercase();
            rows.retain(|r| {
                let name = Path::new(&r.path)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                name.contains(&needle)
                    || r.albums.iter().any(|a| q.text_albums.contains(a))
                    || r.caption
                        .as_deref()
                        .is_some_and(|c| c.to_lowercase().contains(&needle))
                    || r.keywords
                        .iter()
                        .any(|k| k.to_lowercase().contains(&needle))
            });
        }
        Ok(rows)
    }

    /// Rename an indexed path in place, keeping its id and every projection
    /// and updating `file_name` and `folder`. Returns `false` when `old` is
    /// not indexed; errors when `new` is already indexed.
    pub fn move_path(&mut self, old: impl AsRef<Path>, new: impl AsRef<Path>) -> Result<bool> {
        let old = old.as_ref().to_string_lossy().into_owned();
        let new = new.as_ref().to_string_lossy().into_owned();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let old_id: Option<i64> = tx
            .query_row("SELECT id FROM photos WHERE path = ?1", [&old], |r| {
                r.get(0)
            })
            .optional()?;
        let Some(id) = old_id else {
            return Ok(false);
        };
        let taken: Option<i64> = tx
            .query_row("SELECT id FROM photos WHERE path = ?1", [&new], |r| {
                r.get(0)
            })
            .optional()?;
        if taken.is_some() {
            return Err(CatalogError::PathAlreadyIndexed { path: new });
        }
        let (file_name, folder) = split_path(&new);
        tx.execute(
            "UPDATE photos SET path = ?1, file_name = ?2, folder = ?3 WHERE id = ?4",
            (&new, file_name, folder, id),
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Pair vanished rows with newly scanned paths (contract section 2, row
    /// B5 behaviour only). A row is vanished when its path is not in
    /// `scanned` and does not exist on disk. A new path pairs with a vanished
    /// row only when file name and size match and its blake3 equals the
    /// row's cached hash, with exactly one candidate on both sides. The
    /// relinked row keeps its id. Call before the normal upsert and prune.
    pub fn relink_scanned(&mut self, scanned: &[ScannedPhoto]) -> Result<RelinkReport> {
        let mut report = RelinkReport::default();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let scanned_paths: HashSet<String> = scanned
            .iter()
            .map(|p| p.path.to_string_lossy().into_owned())
            .collect();
        let mut indexed = HashSet::new();
        let mut vanished = Vec::new();
        {
            let mut stmt =
                tx.prepare("SELECT id, path, file_name, size, content_hash FROM photos")?;
            let rows = stmt.query_map([], read_candidate)?;
            for row in rows {
                let row = row?;
                indexed.insert(row.path.clone());
                if !scanned_paths.contains(&row.path) && !Path::new(&row.path).exists() {
                    vanished.push(row);
                }
            }
        }
        let plans = plan_relink(scanned, &indexed, &vanished, None, &mut report)
            .expect("no cancel token was passed");
        for plan in plans {
            let old = vanished
                .iter()
                .find(|v| v.id == plan.id)
                .map(|v| v.path.clone())
                .unwrap_or_default();
            apply_relink(&tx, &plan)?;
            report.relinked.push((old, plan.new_path));
        }
        tx.commit()?;
        Ok(report)
    }

    /// Rewrite every row under `old` to the same place under `new`, in one
    /// transaction, keeping ids, hashes and projections and updating `file_name`
    /// and `folder` (contract section 17.7). Returns the number of rows moved. A
    /// destination already indexed is [`CatalogError::PathAlreadyIndexed`] and
    /// rolls the whole rebase back. "Under" is [`Path::starts_with`] on
    /// components (contract section 17.4).
    pub fn rebase_root(&mut self, old: &Path, new: &Path) -> Result<usize> {
        if old == new {
            return Ok(0);
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let rows = rows_under(&tx, old)?;
        let mut moves = Vec::with_capacity(rows.len());
        {
            let mut taken = tx.prepare("SELECT 1 FROM photos WHERE path = ?1")?;
            for (id, path) in &rows {
                let dest = rebased(path, old, new);
                // A destination under `old` is itself moving, so it frees up.
                if !is_under(&dest, old) && taken.exists([&dest])? {
                    return Err(CatalogError::PathAlreadyIndexed { path: dest });
                }
                moves.push((*id, dest));
            }
        }
        place_moves(&tx, &moves)?;
        tx.commit()?;
        Ok(moves.len())
    }

    /// Move the rows under `old` to the same place under `new`, one row at a
    /// time, in one transaction (contract section 17.7). A row whose destination
    /// is already indexed is deleted and the row at that destination stands; every
    /// other row moves as in [`CatalogIndex::rebase_root`], keeping its id, hash
    /// and child rows. A deleted row's keywords and albums go with it by cascade.
    /// Returns the number of rows moved and the paths deleted.
    pub fn rebase_or_delete_root(
        &mut self,
        old: &Path,
        new: &Path,
    ) -> Result<(usize, Vec<String>)> {
        if old == new {
            return Ok((0, Vec::new()));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let rows = rows_under(&tx, old)?;
        let mut moves = Vec::with_capacity(rows.len());
        let mut deleted = Vec::new();
        {
            let mut taken = tx.prepare("SELECT 1 FROM photos WHERE path = ?1")?;
            let mut delete = tx.prepare("DELETE FROM photos WHERE id = ?1")?;
            for (id, path) in rows {
                let dest = rebased(&path, old, new);
                // A destination under `old` is itself moving, so it frees up.
                if !is_under(&dest, old) && taken.exists([&dest])? {
                    delete.execute([id])?;
                    deleted.push(path);
                } else {
                    moves.push((id, dest));
                }
            }
        }
        place_moves(&tx, &moves)?;
        tx.commit()?;
        Ok((moves.len(), deleted))
    }

    /// Delete every row under `root` in one transaction and return their paths
    /// (contract section 17.7). Keywords and albums go with them by cascade. No
    /// file is touched. Matching is as in [`CatalogIndex::rebase_root`].
    pub fn delete_under_root(&mut self, root: &Path) -> Result<Vec<String>> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let rows = rows_under(&tx, root)?;
        {
            let mut delete = tx.prepare("DELETE FROM photos WHERE id = ?1")?;
            for (id, _) in &rows {
                delete.execute([id])?;
            }
        }
        tx.commit()?;
        Ok(rows.into_iter().map(|(_, path)| path).collect())
    }

    /// Start a library pass: an empty table of the paths it walks, on this
    /// connection only, with no schema change (contract section 17.4).
    pub(crate) fn begin_scan_pass(&self) -> Result<()> {
        self.conn.execute_batch(
            "CREATE TEMP TABLE IF NOT EXISTS scan_walked(path TEXT PRIMARY KEY);
             DELETE FROM temp.scan_walked;",
        )?;
        Ok(())
    }

    /// Commit one batch of a pass in one transaction and return the photos
    /// deferred from it (contract section 17.3 and 17.4 step 1): a path new to
    /// the index whose `(file_name, size)` equals a row under `root`. Every path
    /// is recorded as walked, deferred or not.
    pub(crate) fn commit_scan_batch(
        &mut self,
        root: &Path,
        batch: &[ScannedPhoto],
    ) -> Result<Vec<ScannedPhoto>> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut deferred = Vec::new();
        {
            let mut walked =
                tx.prepare("INSERT OR IGNORE INTO temp.scan_walked(path) VALUES (?1)")?;
            let mut known = tx.prepare("SELECT 1 FROM photos WHERE path = ?1")?;
            let mut twins = tx.prepare(
                "SELECT path FROM photos WHERE file_name = ?1 AND size = ?2 AND path <> ?3",
            )?;
            let mut upsert = tx.prepare(UPSERT_SQL)?;
            for photo in batch {
                let path = photo.path.to_string_lossy();
                walked.execute([path.as_ref()])?;
                if !known.exists([path.as_ref()])? {
                    let (name, _) = split_path(&path);
                    let rows = twins.query_map(
                        rusqlite::params![name, photo.size as i64, path.as_ref()],
                        |r| r.get::<_, String>(0),
                    )?;
                    let mut collides = false;
                    for row in rows {
                        if is_under(&row?, root) {
                            collides = true;
                            break;
                        }
                    }
                    if collides {
                        deferred.push(photo.clone());
                        continue;
                    }
                }
                execute_upsert(&mut upsert, photo)?;
            }
        }
        tx.commit()?;
        Ok(deferred)
    }

    /// The rows under `root` this pass did not walk, read outside any write
    /// transaction (contract section 17.4 step 3).
    pub(crate) fn unwalked_rows(&self, root: &Path) -> Result<Vec<RelinkCandidate>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, path, file_name, size, content_hash FROM photos
             WHERE path NOT IN (SELECT path FROM temp.scan_walked)",
        )?;
        let rows = stmt.query_map([], read_candidate)?;
        let mut out = Vec::new();
        for row in rows {
            let row = row?;
            if is_under(&row.path, root) {
                out.push(row);
            }
        }
        Ok(out)
    }

    /// Relink `deferred` against `vanished`, rows of this root that were not
    /// walked and whose file is absent, then upsert the deferred paths left over
    /// (contract section 17.4 step 2). Files are hashed before the write
    /// transaction opens. Returns `None`, with nothing written, when `cancel` is
    /// set during the hashing. `root_ok` re-reads the marker inside the
    /// transaction; a changed marker is [`CatalogError::RootUnavailable`].
    pub(crate) fn relink_deferred(
        &mut self,
        root: &Path,
        deferred: &[ScannedPhoto],
        vanished: &[RelinkCandidate],
        cancel: Option<&CancelToken>,
        root_ok: &dyn Fn() -> bool,
    ) -> Result<Option<RelinkReport>> {
        let mut report = RelinkReport::default();
        let mut indexed = HashSet::new();
        for photo in deferred {
            if self.id_for(&photo.path)?.is_some() {
                indexed.insert(photo.path.to_string_lossy().into_owned());
            }
        }
        let Some(plans) = plan_relink(deferred, &indexed, vanished, cancel, &mut report) else {
            return Ok(None);
        };
        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Ok(None);
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !root_ok() {
            return Err(CatalogError::RootUnavailable {
                root: root.to_path_buf(),
            });
        }
        let mut relinked = HashSet::new();
        for plan in &plans {
            let Some(old) = vanished.iter().find(|v| v.id == plan.id) else {
                continue;
            };
            // The plan was made outside this transaction, so confirm it. A row
            // that moved, a path now taken or a file that came back all leave
            // the deferred path to the plain upsert below.
            let current: Option<String> = tx
                .query_row("SELECT path FROM photos WHERE id = ?1", [plan.id], |r| {
                    r.get(0)
                })
                .optional()?;
            let taken: bool = tx
                .prepare_cached("SELECT 1 FROM photos WHERE path = ?1")?
                .exists([&plan.new_path])?;
            if current.as_deref() != Some(old.path.as_str()) || taken || !file_absent(&old.path) {
                report.unconfirmed.push(plan.new_path.clone());
                continue;
            }
            apply_relink(&tx, plan)?;
            relinked.insert(plan.new_path.clone());
            report
                .relinked
                .push((old.path.clone(), plan.new_path.clone()));
        }
        {
            let mut upsert = tx.prepare(UPSERT_SQL)?;
            for photo in deferred {
                if !relinked.contains(photo.path.to_string_lossy().as_ref()) {
                    execute_upsert(&mut upsert, photo)?;
                }
            }
        }
        tx.commit()?;
        Ok(Some(report))
    }

    /// Delete `doomed` in one transaction, after `root_ok` re-read the marker
    /// inside it, re-statting each row immediately before its delete so a file
    /// that reappeared is kept (contract section 17.4 step 3). Returns the paths
    /// deleted. A changed marker is [`CatalogError::RootUnavailable`] with
    /// nothing deleted.
    pub(crate) fn prune_doomed(
        &mut self,
        root: &Path,
        doomed: &[String],
        root_ok: &dyn Fn() -> bool,
    ) -> Result<Vec<String>> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !root_ok() {
            return Err(CatalogError::RootUnavailable {
                root: root.to_path_buf(),
            });
        }
        let mut pruned = Vec::new();
        {
            let mut delete = tx.prepare("DELETE FROM photos WHERE path = ?1")?;
            for path in doomed {
                if file_absent(path) && delete.execute([path])? > 0 {
                    pruned.push(path.clone());
                }
            }
        }
        tx.commit()?;
        Ok(pruned)
    }

    /// Delete the rows of files that still exist but whose type is switched off
    /// in Options > File Types. The same guard as [`Self::prune_doomed`] on the
    /// root, without its absence check: the file is deliberately kept.
    pub(crate) fn prune_switched_off(
        &mut self,
        root: &Path,
        paths: &[String],
        root_ok: &dyn Fn() -> bool,
    ) -> Result<Vec<String>> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !root_ok() {
            return Err(CatalogError::RootUnavailable {
                root: root.to_path_buf(),
            });
        }
        let mut pruned = Vec::new();
        {
            let mut delete = tx.prepare("DELETE FROM photos WHERE path = ?1")?;
            for path in paths {
                if delete.execute([path])? > 0 {
                    pruned.push(path.clone());
                }
            }
        }
        tx.commit()?;
        Ok(pruned)
    }

    /// Up to `limit` rows with no cached hash, ordered by id.
    pub fn pending_hashes(&self, limit: usize) -> Result<Vec<PendingHash>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, path, size, mtime_unix FROM photos
             WHERE content_hash IS NULL ORDER BY id LIMIT ?1",
        )?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let rows = stmt.query_map([limit], |r| {
            Ok(PendingHash {
                id: r.get(0)?,
                path: r.get(1)?,
                size: r.get::<_, i64>(2)? as u64,
                mtime_unix: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Record `hash` for row `id`, observed at `size` and `mtime_unix`. Writes
    /// only when the row's current size and mtime still equal the observed
    /// ones; returns whether it wrote.
    pub fn record_hash(
        &self,
        id: i64,
        hash: &ContentHash,
        size: u64,
        mtime_unix: Option<i64>,
    ) -> Result<bool> {
        let n = self.conn.execute(
            "UPDATE photos SET content_hash = ?1, hash_size = ?2, hash_mtime_unix = ?3
             WHERE id = ?4 AND size = ?2 AND mtime_unix IS ?3",
            rusqlite::params![hash.as_str(), size as i64, mtime_unix, id],
        )?;
        Ok(n == 1)
    }

    /// A catalog path whose recorded content hash equals `hash`.
    ///
    /// When duplicate rows exist, prefer a path that still names a regular
    /// file. Return the first row when every matching path is absent so the
    /// caller can report the stale catalog identity.
    pub fn has_photo_with_hash(&self, hash: &ContentHash) -> Result<Option<PathBuf>> {
        let mut stmt = self
            .conn
            .prepare("SELECT path FROM photos WHERE content_hash = ?1 ORDER BY id")?;
        let rows = stmt.query_map([hash.as_str()], |row| row.get::<_, String>(0))?;
        let mut first = None;
        for row in rows {
            let path = PathBuf::from(row?);
            if first.is_none() {
                first = Some(path.clone());
            }
            if std::fs::metadata(&path).is_ok_and(|meta| meta.is_file()) {
                return Ok(Some(path));
            }
        }
        Ok(first)
    }

    /// Whether any row records exactly `size` bytes. A cheap gate: a source
    /// whose size no library row has cannot be a duplicate, so the import
    /// engine skips hashing it ahead of the copy (WI-16).
    pub fn has_rows_with_size(&self, size: u64) -> Result<bool> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM photos WHERE size = ?1",
            [size as i64],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

    /// The library row whose content equals `hash`, among rows of `size`
    /// bytes whose file is still on disk (WI-16).
    ///
    /// A row with a recorded hash is matched on it. A row with no hash yet
    /// (`hash_pending`) is hashed on demand: the file is re-statted before and
    /// after the read, skipped if its stat moved, and the hash is recorded
    /// through [`CatalogIndex::record_hash`] so the next call reads it back.
    /// A row whose file is gone never matches. Returns the row id and path.
    pub fn find_duplicate_of(
        &self,
        size: u64,
        hash: &ContentHash,
    ) -> Result<Option<(i64, PathBuf)>> {
        let rows: Vec<(i64, String, Option<i64>, Option<String>)> = {
            let mut stmt = self.conn.prepare(
                "SELECT id, path, mtime_unix, content_hash FROM photos
                 WHERE size = ?1 ORDER BY id",
            )?;
            let mapped = stmt.query_map([size as i64], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?;
            mapped.collect::<std::result::Result<_, _>>()?
        };
        let stat = |path: &str| {
            std::fs::metadata(path)
                .ok()
                .filter(|m| m.is_file())
                .map(|m| (m.len(), m.modified().ok().and_then(system_time_to_unix)))
        };
        for (id, path, mtime_unix, recorded) in rows {
            if !stat(&path).is_some_and(|(len, _)| len == size) {
                continue;
            }
            match recorded {
                Some(text) => {
                    if text == hash.as_str() {
                        return Ok(Some((id, PathBuf::from(path))));
                    }
                }
                None => {
                    if stat(&path) != Some((size, mtime_unix)) {
                        continue;
                    }
                    let Ok(h) = hash_file(&path) else {
                        continue;
                    };
                    if stat(&path) != Some((size, mtime_unix)) {
                        continue;
                    }
                    self.record_hash(id, &h, size, mtime_unix)?;
                    if h.as_str() == hash.as_str() {
                        return Ok(Some((id, PathBuf::from(path))));
                    }
                }
            }
        }
        Ok(None)
    }

    /// Hash one bounded batch of pending rows synchronously (package :46).
    /// Each file is re-statted before and after hashing and skipped when its
    /// stat no longer matches the row. Returns the number recorded. The
    /// background thread that drives this is deferred.
    pub fn hash_pending(&mut self, limit: usize) -> Result<usize> {
        let mut recorded = 0;
        for p in self.pending_hashes(limit)? {
            let stat = |path: &str| {
                std::fs::metadata(path)
                    .ok()
                    .map(|m| (m.len(), m.modified().ok().and_then(system_time_to_unix)))
            };
            if stat(&p.path) != Some((p.size, p.mtime_unix)) {
                continue;
            }
            let Ok(h) = hash_file(&p.path) else {
                continue;
            };
            if stat(&p.path) != Some((p.size, p.mtime_unix)) {
                continue;
            }
            if self.record_hash(p.id, &h, p.size, p.mtime_unix)? {
                recorded += 1;
            }
        }
        Ok(recorded)
    }

    /// Paths grouped by equal content hash, groups of two or more, each group
    /// sorted and the groups sorted by their first path.
    pub fn exact_duplicates(&self) -> Result<Vec<Vec<String>>> {
        let mut stmt = self.conn.prepare(
            "SELECT content_hash, path FROM photos WHERE content_hash IN (
                 SELECT content_hash FROM photos WHERE content_hash IS NOT NULL
                 GROUP BY content_hash HAVING COUNT(*) > 1)
             ORDER BY content_hash, path",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut groups: Vec<Vec<String>> = Vec::new();
        let mut last: Option<String> = None;
        for row in rows {
            let (h, path) = row?;
            if last.as_deref() == Some(h.as_str()) {
                if let Some(g) = groups.last_mut() {
                    g.push(path);
                }
            } else {
                groups.push(vec![path]);
                last = Some(h);
            }
        }
        groups.sort();
        Ok(groups)
    }
}

/// A row that may be relinked: not walked, or not in the scanned set.
pub(crate) struct RelinkCandidate {
    pub(crate) id: i64,
    pub(crate) path: String,
    file_name: Option<String>,
    size: i64,
    hash: Option<String>,
}

fn read_candidate(r: &rusqlite::Row<'_>) -> rusqlite::Result<RelinkCandidate> {
    Ok(RelinkCandidate {
        id: r.get(0)?,
        path: r.get(1)?,
        file_name: r.get(2)?,
        size: r.get(3)?,
        hash: r.get(4)?,
    })
}

/// One confirmed pairing of a new path with a vanished row.
struct RelinkPlan<'a> {
    new_path: String,
    photo: &'a ScannedPhoto,
    id: i64,
}

/// Pair `scanned` with `vanished` under the rules of
/// [`CatalogIndex::relink_scanned`], hashing as needed. Writes nothing. Returns
/// `None` when `cancel` is set before a photo is considered.
fn plan_relink<'a>(
    scanned: &'a [ScannedPhoto],
    indexed: &HashSet<String>,
    vanished: &[RelinkCandidate],
    cancel: Option<&CancelToken>,
    report: &mut RelinkReport,
) -> Option<Vec<RelinkPlan<'a>>> {
    let mut plans: Vec<RelinkPlan<'a>> = Vec::new();
    for p in scanned {
        if cancel.is_some_and(CancelToken::is_cancelled) {
            return None;
        }
        let new_path = p.path.to_string_lossy().into_owned();
        if indexed.contains(&new_path) {
            continue;
        }
        let (name, _) = split_path(&new_path);
        let candidates: Vec<&RelinkCandidate> = vanished
            .iter()
            .filter(|v| v.file_name == name && v.size == p.size as i64)
            .collect();
        if candidates.is_empty() {
            continue;
        }
        let hashed: Vec<&&RelinkCandidate> =
            candidates.iter().filter(|v| v.hash.is_some()).collect();
        if hashed.is_empty() {
            report.unconfirmed.push(new_path);
            continue;
        }
        let Ok(h) = hash_file(&p.path) else {
            report.unconfirmed.push(new_path);
            continue;
        };
        let matches: Vec<i64> = hashed
            .iter()
            .filter(|v| v.hash.as_deref() == Some(h.as_str()))
            .map(|v| v.id)
            .collect();
        match matches.len() {
            0 if hashed.len() < candidates.len() => report.unconfirmed.push(new_path),
            0 => {}
            1 => plans.push(RelinkPlan {
                new_path,
                photo: p,
                id: matches[0],
            }),
            _ => report.ambiguous.push(new_path),
        }
    }
    let mut claims: HashMap<i64, usize> = HashMap::new();
    for plan in &plans {
        *claims.entry(plan.id).or_default() += 1;
    }
    let (plans, contested): (Vec<_>, Vec<_>) = plans.into_iter().partition(|p| claims[&p.id] == 1);
    report
        .ambiguous
        .extend(contested.into_iter().map(|p| p.new_path));
    Some(plans)
}

/// Point the planned row at its new path, keeping its id.
fn apply_relink(tx: &Transaction, plan: &RelinkPlan<'_>) -> Result<()> {
    let (file_name, folder) = split_path(&plan.new_path);
    let mtime = plan.photo.modified.and_then(system_time_to_unix);
    tx.execute(
        "UPDATE photos SET path = ?1, file_name = ?2, folder = ?3, mtime_unix = ?4,
             hash_size = ?5, hash_mtime_unix = ?4
         WHERE id = ?6",
        rusqlite::params![
            plan.new_path,
            file_name,
            folder,
            mtime,
            plan.photo.size as i64,
            plan.id
        ],
    )?;
    Ok(())
}

/// Whether stored `path` is under `root`, on components (contract section 17.4).
/// Stored paths are lossy text, so the root is compared in the same form.
pub(crate) fn is_under(path: &str, root: &Path) -> bool {
    Path::new(path).starts_with(Path::new(root.to_string_lossy().as_ref()))
}

/// Every `(id, path)` under `root`, with the prefix confirmed on components.
fn rows_under(conn: &Connection, root: &Path) -> Result<Vec<(i64, String)>> {
    let mut stmt = conn.prepare("SELECT id, path FROM photos")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
    let mut out = Vec::new();
    for row in rows {
        let row = row?;
        if is_under(&row.1, root) {
            out.push(row);
        }
    }
    Ok(out)
}

/// `path`, known to be under `old`, at the same place under `new`.
///
/// A stored path is the platform's native text for the real path, which is what
/// the walk, `canonicalize` and [`Path::join`] produce, and rows are found by
/// comparing that text exactly. So this builds with `join` and never normalises
/// separators: a row rewritten to `/` on Windows would miss the row a scan
/// stores for the same file (`a_rebased_row_is_the_row_a_later_scan_finds`).
fn rebased(path: &str, old: &Path, new: &Path) -> String {
    let old = old.to_string_lossy();
    let rest = Path::new(path)
        .strip_prefix(Path::new(old.as_ref()))
        .unwrap_or(Path::new(""));
    if rest.as_os_str().is_empty() {
        new.to_string_lossy().into_owned()
    } else {
        new.join(rest).to_string_lossy().into_owned()
    }
}

/// Rewrite each `(id, destination)` in two steps, so a chain of renames inside
/// one tree cannot trip the UNIQUE constraint on a row about to move out of the
/// way.
fn place_moves(conn: &Connection, moves: &[(i64, String)]) -> Result<()> {
    let mut park = conn.prepare("UPDATE photos SET path = ?1 WHERE id = ?2")?;
    for (id, _) in moves {
        park.execute((format!("\0rebase:{id}"), id))?;
    }
    let mut place =
        conn.prepare("UPDATE photos SET path = ?1, file_name = ?2, folder = ?3 WHERE id = ?4")?;
    for (id, dest) in moves {
        let (file_name, folder) = split_path(dest);
        place
            .execute((dest, file_name, folder, id))
            .map_err(|e| unique_as_taken(e, dest))?;
    }
    Ok(())
}

/// A UNIQUE failure on `dest` is the same refusal as the pre-check's.
fn unique_as_taken(e: rusqlite::Error, dest: &str) -> CatalogError {
    if e.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) {
        CatalogError::PathAlreadyIndexed {
            path: dest.to_owned(),
        }
    } else {
        e.into()
    }
}

/// True only when the file is really gone. A permission error or a transient
/// failure is not absence, so its row is kept (contract section 17.4).
pub(crate) fn file_absent(path: &str) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(_) => false,
        Err(e) => matches!(
            e.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
        ),
    }
}

/// Read-only inspection of the index file at `path`, as [`CatalogIndex::open`]
/// does before any write. A missing or empty file passes: open creates it.
pub fn probe_index(path: &Path) -> Result<()> {
    match std::fs::metadata(path) {
        Ok(m) if m.len() == 0 => Ok(()),
        Ok(_) => probe_connection(open_immutable(path)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(CatalogError::io(path, e)),
    }
}

/// `PRAGMA integrity_check` on the index file at `path`, opened immutable.
/// Returns the check's rows joined by newlines: exactly `ok` for a sound file.
pub fn integrity_check_file(path: &Path) -> Result<String> {
    let conn = open_immutable(path)?;
    let mut stmt = conn.prepare("PRAGMA integrity_check")?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    let lines = rows.collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(lines.join("\n"))
}

/// The `file:` URI for `path` with `immutable=1`. `%`, `?` and `#` are
/// percent-encoded, and so are spaces and every non-ASCII byte.
fn immutable_uri(path: &Path) -> String {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    uri_for_path_text(&absolute.to_string_lossy())
}

/// The URI text for an absolute path. A Windows verbatim prefix (`\\?\C:\`,
/// `\\?\UNC\server\share\`), which `canonicalize` returns, is dropped first:
/// left in, its `?` became the URI authority and SQLite refused the file.
/// A UNC path keeps an empty authority (`file:////server/share/...`).
fn uri_for_path_text(text: &str) -> String {
    let text = text.replace('\\', "/");
    let text = if let Some(rest) = text.strip_prefix("//?/UNC/") {
        format!("//{rest}")
    } else if let Some(rest) = text.strip_prefix("//?/") {
        rest.to_string()
    } else {
        text
    };
    let mut uri = String::from("file:");
    if text.starts_with("//") {
        // A UNC path: an empty authority, then the path.
        uri.push_str("//");
    } else if !text.starts_with('/') {
        // A Windows drive path: file:/C:/...
        uri.push('/');
    }
    for b in text.bytes() {
        match b {
            b'%' | b'?' | b'#' | b' ' | 0x80..=0xff | 0..=0x1f => {
                uri.push_str(&format!("%{b:02X}"));
            }
            _ => uri.push(b as char),
        }
    }
    uri.push_str("?immutable=1");
    uri
}

/// Open `path` read-only as an immutable file: SQLite takes no locks and
/// never creates a `-wal` or `-shm` beside it.
fn open_immutable(path: &Path) -> rusqlite::Result<Connection> {
    Connection::open_with_flags(
        immutable_uri(path),
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
}

/// Read-only inspection of an existing index file, before any write. Refuses
/// a newer version, a negative version, and a version-0 file whose content is
/// not a `photos` table.
fn probe_existing(path: &Path) -> Result<()> {
    probe_connection(Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    ))
}

/// [`probe_existing`] over an already attempted read-only open.
fn probe_connection(opened: rusqlite::Result<Connection>) -> Result<()> {
    let unusable = |e: rusqlite::Error| CatalogError::SchemaUnusable {
        reason: format!("cannot read as a SQLite index: {e}"),
    };
    let conn = opened.map_err(unusable)?;
    let version: i32 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(unusable)?;
    let has_photos: bool = conn
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'photos')",
            [],
            |r| r.get(0),
        )
        .map_err(unusable)?;
    let objects: i64 = conn
        .query_row("SELECT COUNT(*) FROM sqlite_master", [], |r| r.get(0))
        .map_err(unusable)?;
    drop(conn);
    if version > SCHEMA_VERSION {
        return Err(CatalogError::SchemaTooNew {
            found: version,
            supported: SCHEMA_VERSION,
        });
    }
    if version < 0 {
        return Err(CatalogError::SchemaUnusable {
            reason: format!("negative schema version {version}"),
        });
    }
    if version == 0 && !has_photos && objects > 0 {
        return Err(CatalogError::SchemaUnusable {
            reason: "unversioned file with no photos table".to_owned(),
        });
    }
    Ok(())
}

/// Run every pending step and the version bump in one transaction. Any step
/// error rolls back, leaving the file at its previous version and shape.
fn migrate_with(conn: &mut Connection, steps: &[Step]) -> Result<()> {
    let current: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let target = steps.len() as i32;
    if current < 0 {
        return Err(CatalogError::SchemaUnusable {
            reason: format!("negative schema version {current}"),
        });
    }
    if current >= target {
        return Ok(());
    }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for step in &steps[current as usize..] {
        step(&tx)?;
    }
    tx.pragma_update(None, "user_version", target)?;
    tx.commit()?;
    Ok(())
}

fn column_names(tx: &Transaction, table: &str) -> Result<Vec<String>> {
    let mut stmt = tx.prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

/// Version 0 to 1: the e24b548 shape. Idempotent over the pre-contract
/// shapes: a missing `photos` table is created, and an older table without
/// the increment 10 media columns gains them.
fn step_to_v1(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS photos (
             id         INTEGER PRIMARY KEY,
             path       TEXT NOT NULL UNIQUE,
             size       INTEGER NOT NULL,
             mtime_unix INTEGER,
             extension  TEXT NOT NULL
         );",
    )?;
    // Every media column is a rebuildable projection: `media_kind` and
    // `decode_capability` from the extension at upsert, `declared_colour`
    // from a header read (`probe_media`), `duration_ms` from a demuxer.
    let existing = column_names(tx, "photos")?;
    for (column, ty) in MEDIA_COLUMNS {
        if !existing.iter().any(|c| c == column) {
            tx.execute_batch(&format!("ALTER TABLE photos ADD COLUMN {column} {ty};"))?;
        }
    }
    tx.execute_batch("CREATE INDEX IF NOT EXISTS idx_photos_ext ON photos(extension);")?;
    Ok(())
}

/// Version 1 to 2: Phase 2 metadata projections, content hash, file name and
/// folder (backfilled from path), and the keyword and album tables.
fn step_to_v2(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        "ALTER TABLE photos ADD COLUMN file_name TEXT;
         ALTER TABLE photos ADD COLUMN folder TEXT;
         ALTER TABLE photos ADD COLUMN has_edits INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE photos ADD COLUMN star INTEGER;
         ALTER TABLE photos ADD COLUMN caption TEXT;
         ALTER TABLE photos ADD COLUMN hidden INTEGER;
         ALTER TABLE photos ADD COLUMN capture_date TEXT;
         ALTER TABLE photos ADD COLUMN capture_date_source TEXT;
         ALTER TABLE photos ADD COLUMN gps_lat REAL;
         ALTER TABLE photos ADD COLUMN gps_lon REAL;
         ALTER TABLE photos ADD COLUMN content_hash TEXT;
         ALTER TABLE photos ADD COLUMN hash_size INTEGER;
         ALTER TABLE photos ADD COLUMN hash_mtime_unix INTEGER;
         CREATE TABLE photo_keywords (
             photo_id INTEGER NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
             keyword  TEXT NOT NULL,
             UNIQUE (photo_id, keyword)
         );
         CREATE TABLE album_members (
             photo_id INTEGER NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
             album    TEXT NOT NULL,
             UNIQUE (photo_id, album)
         );
         CREATE INDEX idx_photos_name_size ON photos(file_name, size);
         CREATE INDEX idx_photos_hash ON photos(content_hash);
         CREATE INDEX idx_album_members_album ON album_members(album);",
    )?;
    let rows: Vec<(i64, String)> = {
        let mut stmt = tx.prepare("SELECT id, path FROM photos")?;
        let it = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        it.collect::<std::result::Result<_, _>>()?
    };
    let mut update = tx.prepare("UPDATE photos SET file_name = ?1, folder = ?2 WHERE id = ?3")?;
    for (id, path) in rows {
        let (file_name, folder) = split_path(&path);
        update.execute((file_name, folder, id))?;
    }
    Ok(())
}

/// The media columns increment 10 added, and their SQLite types.
const MEDIA_COLUMNS: [(&str, &str); 4] = [
    ("media_kind", "TEXT"),
    ("decode_capability", "TEXT"),
    ("declared_colour", "TEXT"),
    ("duration_ms", "INTEGER"),
];

/// One photo's upsert. The extension and path projections are rewritten on
/// every upsert; the probed colour and the cached hash survive only while
/// size and mtime are unchanged.
const UPSERT_SQL: &str = "INSERT INTO photos
         (path, size, mtime_unix, extension, media_kind, decode_capability, file_name, folder)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
     ON CONFLICT(path) DO UPDATE SET
         declared_colour = CASE
             WHEN photos.size = excluded.size AND photos.mtime_unix IS excluded.mtime_unix
             THEN photos.declared_colour
         END,
         content_hash = CASE
             WHEN photos.size = excluded.size AND photos.mtime_unix IS excluded.mtime_unix
             THEN photos.content_hash
         END,
         hash_size = CASE
             WHEN photos.size = excluded.size AND photos.mtime_unix IS excluded.mtime_unix
             THEN photos.hash_size
         END,
         hash_mtime_unix = CASE
             WHEN photos.size = excluded.size AND photos.mtime_unix IS excluded.mtime_unix
             THEN photos.hash_mtime_unix
         END,
         size = excluded.size,
         mtime_unix = excluded.mtime_unix,
         extension = excluded.extension,
         media_kind = excluded.media_kind,
         decode_capability = excluded.decode_capability,
         file_name = excluded.file_name,
         folder = excluded.folder";

fn execute_upsert(stmt: &mut rusqlite::Statement<'_>, photo: &ScannedPhoto) -> Result<()> {
    let mtime = photo.modified.and_then(system_time_to_unix);
    // The split: `media_kind` follows the extension the content proves
    // (`photo.extension`), but `decode_capability` follows what the decoder
    // will really do, and it gates on the on-disk extension before it sniffs.
    // A file with no extension holding JPEG is a still that cannot decode yet.
    let kind = fotella_image::media_kind_for_extension(&photo.extension).map(|k| k.as_str());
    let capability = crate::scan::decode_capability_for(
        &crate::scan::disk_extension(&photo.path),
        &photo.extension,
    )
    .map(|c| c.as_str());
    let path = photo.path.to_string_lossy();
    let (file_name, folder) = split_path(&path);
    stmt.execute(rusqlite::params![
        path.as_ref(),
        // SQLite integers are i64; a photo's size always fits.
        photo.size as i64,
        mtime,
        &photo.extension,
        kind,
        capability,
        file_name,
        folder
    ])?;
    Ok(())
}

/// `file_name` and `folder` projections of a stored path.
fn split_path(path: &str) -> (Option<String>, Option<String>) {
    let p = Path::new(path);
    (
        p.file_name().map(|n| n.to_string_lossy().into_owned()),
        p.parent().map(|d| d.to_string_lossy().into_owned()),
    )
}

const ROW_COLUMNS: &str = "id, path, star, caption, hidden, capture_date, capture_date_source, \
                           gps_lat, gps_lon, content_hash, has_edits";

fn read_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<PhotoRow> {
    let lat: Option<f64> = r.get(7)?;
    let lon: Option<f64> = r.get(8)?;
    Ok(PhotoRow {
        id: r.get(0)?,
        path: r.get(1)?,
        star: r.get(2)?,
        caption: r.get(3)?,
        keywords: Vec::new(),
        hidden: r.get(4)?,
        albums: Vec::new(),
        capture_date: r.get(5)?,
        capture_date_source: r.get(6)?,
        gps: lat.zip(lon),
        content_hash: r.get(9)?,
        has_edits: r.get(10)?,
    })
}

fn load_lists(conn: &Connection, row: &mut PhotoRow) -> Result<()> {
    let list = |sql: &str| -> Result<Vec<String>> {
        let mut stmt = conn.prepare_cached(sql)?;
        let it = stmt.query_map([row.id], |r| r.get::<_, String>(0))?;
        Ok(it.collect::<std::result::Result<_, _>>()?)
    };
    let keywords = list("SELECT keyword FROM photo_keywords WHERE photo_id = ?1 ORDER BY rowid")?;
    let albums = list("SELECT album FROM album_members WHERE photo_id = ?1 ORDER BY rowid")?;
    row.keywords = keywords;
    row.albums = albums;
    Ok(())
}

/// One photo's projected metadata.
#[derive(Clone, Debug, PartialEq)]
pub struct PhotoRow {
    /// Working identity (stable across moves and relinks, not rebuilds).
    pub id: i64,
    /// Current path.
    pub path: String,
    /// Star flag.
    pub star: Option<bool>,
    /// Caption.
    pub caption: Option<String>,
    /// Keywords, in sidecar order.
    pub keywords: Vec<String>,
    /// Hidden flag.
    pub hidden: Option<bool>,
    /// Album tokens, in sidecar order.
    pub albums: Vec<String>,
    /// Capture date.
    pub capture_date: Option<String>,
    /// `exif`, `fotella` or `mtime`.
    pub capture_date_source: Option<String>,
    /// `(lat, lon)`.
    pub gps: Option<(f64, f64)>,
    /// Cached blake3 hex.
    pub content_hash: Option<String>,
    /// Whether the sidecar holds an edit stack.
    pub has_edits: bool,
}

/// Which hidden rows a query returns. NULL hidden counts as not hidden.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HiddenFilter {
    /// Hidden rows are left out.
    #[default]
    Exclude,
    /// Hidden rows are included.
    Include,
    /// Only hidden rows.
    Only,
}

/// Query sort order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortKey {
    /// By path.
    #[default]
    Path,
    /// By file name, ties by path.
    FileName,
    /// By capture date, NULLs last, ties by path.
    CaptureDate,
}

/// A library query.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    /// Case-insensitive substring over file name, caption and keywords.
    pub text: Option<String>,
    /// Album tokens the caller matched against `text` by title. A row that is a member of any of them also matches `text`. Ignored when `text` is empty.
    pub text_albums: Vec<String>,
    /// Only starred rows.
    pub starred_only: bool,
    /// Hidden handling.
    pub hidden: HiddenFilter,
    /// Only members of this album token.
    pub album: Option<String>,
    /// Only rows carrying this keyword (case-insensitive).
    pub keyword: Option<String>,
    /// Sort order.
    pub sort: SortKey,
}

/// Result of [`CatalogIndex::relink_scanned`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RelinkReport {
    /// `(old path, new path)` pairs relinked in place.
    pub relinked: Vec<(String, String)>,
    /// New paths with more than one confirmed candidate, skipped.
    pub ambiguous: Vec<String>,
    /// New paths whose candidates had no cached hash, skipped.
    pub unconfirmed: Vec<String>,
}

/// A row awaiting a content hash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingHash {
    /// Row id.
    pub id: i64,
    /// Path to hash.
    pub path: String,
    /// Size recorded in the row.
    pub size: u64,
    /// Mtime recorded in the row.
    pub mtime_unix: Option<i64>,
}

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
    /// Why this build cannot decode the file, derived on read from the stored
    /// extension and the on-disk extension; `None` when it can.
    pub undecodable_reason: Option<String>,
}

fn system_time_to_unix(t: SystemTime) -> Option<i64> {
    t.duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A unique temporary directory, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static N: AtomicUsize = AtomicUsize::new(0);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "fotella-catalog-{tag}-{}-{nanos}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const V1_DDL: &str = "CREATE TABLE photos (
             id INTEGER PRIMARY KEY,
             path TEXT NOT NULL UNIQUE,
             size INTEGER NOT NULL,
             mtime_unix INTEGER,
             extension TEXT NOT NULL,
             media_kind TEXT,
             decode_capability TEXT,
             declared_colour TEXT,
             duration_ms INTEGER
         );
         CREATE INDEX idx_photos_ext ON photos(extension);";

    fn columns(path: &Path) -> Vec<String> {
        let c = Connection::open(path).unwrap();
        let mut s = c
            .prepare("SELECT name FROM pragma_table_info('photos')")
            .unwrap();
        let rows = s.query_map([], |r| r.get::<_, String>(0)).unwrap();
        rows.map(|r| r.unwrap()).collect()
    }

    fn user_version(path: &Path) -> i32 {
        Connection::open(path)
            .unwrap()
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap()
    }

    fn fake(path: &str, size: u64, mtime: u64) -> ScannedPhoto {
        ScannedPhoto {
            path: PathBuf::from(path),
            size,
            modified: Some(UNIX_EPOCH + std::time::Duration::from_secs(mtime)),
            extension: "jpg".to_owned(),
        }
    }

    fn real(path: &Path) -> ScannedPhoto {
        let m = std::fs::metadata(path).unwrap();
        ScannedPhoto {
            path: path.to_path_buf(),
            size: m.len(),
            modified: m.modified().ok(),
            extension: "jpg".to_owned(),
        }
    }

    #[test]
    fn fresh_database_lands_at_schema_version() {
        let dir = TempDir::new("fresh");
        let db = dir.0.join("index.sqlite");
        let idx = CatalogIndex::open(&db).unwrap();
        assert_eq!(idx.schema_version().unwrap(), SCHEMA_VERSION);
        drop(idx);
        assert_eq!(user_version(&db), SCHEMA_VERSION);
        // A zero-byte file is fresh too.
        let empty = dir.0.join("empty.sqlite");
        std::fs::write(&empty, b"").unwrap();
        assert_eq!(
            CatalogIndex::open(&empty)
                .unwrap()
                .schema_version()
                .unwrap(),
            2
        );
        let mem = CatalogIndex::open_in_memory().unwrap();
        assert_eq!(mem.schema_version().unwrap(), SCHEMA_VERSION);
        // Reopening a current file changes nothing.
        assert_eq!(
            CatalogIndex::open(&db).unwrap().schema_version().unwrap(),
            2
        );
    }

    #[test]
    fn version_one_shape_upgrades_keeping_rows() {
        let dir = TempDir::new("v1");
        let db = dir.0.join("index.sqlite");
        {
            let c = Connection::open(&db).unwrap();
            c.execute_batch(V1_DDL).unwrap();
            c.execute(
                "INSERT INTO photos (id, path, size, mtime_unix, extension) \
                 VALUES (7, '/lib/trip/a.jpg', 10, 5, 'jpg')",
                [],
            )
            .unwrap();
        }
        let idx = CatalogIndex::open(&db).unwrap();
        assert_eq!(idx.schema_version().unwrap(), 2);
        assert_eq!(idx.id_for("/lib/trip/a.jpg").unwrap(), Some(7));
        let (name, folder): (String, String) = idx
            .conn
            .query_row(
                "SELECT file_name, folder FROM photos WHERE id = 7",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((name.as_str(), folder.as_str()), ("a.jpg", "/lib/trip"));
        let row = idx.photo("/lib/trip/a.jpg").unwrap().unwrap();
        assert!(!row.has_edits);
        assert_eq!(row.star, None);
    }

    #[test]
    fn older_shape_without_media_columns_upgrades() {
        let dir = TempDir::new("v0");
        let db = dir.0.join("index.sqlite");
        {
            let c = Connection::open(&db).unwrap();
            c.execute_batch(
                "CREATE TABLE photos (id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE,
                     size INTEGER NOT NULL, mtime_unix INTEGER, extension TEXT NOT NULL);
                 INSERT INTO photos (path, size, mtime_unix, extension)
                 VALUES ('/l/b.tif', 3, 0, 'tif');",
            )
            .unwrap();
        }
        let idx = CatalogIndex::open(&db).unwrap();
        assert_eq!(idx.schema_version().unwrap(), 2);
        let facts = idx.media_facts("/l/b.tif").unwrap().unwrap();
        assert_eq!(facts.decode_capability.as_deref(), Some("contract"));
        drop(idx);
        let cols = columns(&db);
        for c in [
            "media_kind",
            "duration_ms",
            "file_name",
            "content_hash",
            "star",
        ] {
            assert!(cols.iter().any(|x| x == c), "missing {c}");
        }
    }

    #[test]
    fn immutable_probe_handles_awkward_paths_and_creates_no_side_files() {
        let dir = TempDir::new("immutable");
        // Windows forbids `?` in a file name (os error 123), so the Windows
        // name drops it. The verbatim prefix still puts a `?` in the path
        // there, which the URI must not carry into its authority.
        let name = if cfg!(windows) {
            "a dir # with and %20"
        } else {
            "a dir # with ? and %20"
        };
        let sub = dir.0.join(name);
        std::fs::create_dir_all(&sub).unwrap();
        let db = sub.join("library index.sqlite");
        drop(CatalogIndex::open(&db).unwrap());
        let uri = immutable_uri(&db);
        assert!(uri.starts_with("file:") && uri.ends_with("?immutable=1"));
        assert!(!uri.contains(' ') && !uri.contains('#'));
        assert_eq!(uri.matches('?').count(), 1);
        let before = std::fs::read(&db).unwrap();
        probe_index(&db).unwrap();
        assert_eq!(integrity_check_file(&db).unwrap(), "ok");
        let names: Vec<_> = std::fs::read_dir(&sub)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(
            names,
            vec![std::ffi::OsString::from("library index.sqlite")]
        );
        assert_eq!(std::fs::read(&db).unwrap(), before);
    }

    #[test]
    fn uri_drops_the_windows_verbatim_prefix() {
        assert_eq!(
            uri_for_path_text(r"\\?\C:\Users\a b\index.sqlite"),
            "file:/C:/Users/a%20b/index.sqlite?immutable=1"
        );
        assert_eq!(
            uri_for_path_text(r"\\?\UNC\server\share\index.sqlite"),
            "file:////server/share/index.sqlite?immutable=1"
        );
        assert_eq!(
            uri_for_path_text(r"\\server\share\index.sqlite"),
            "file:////server/share/index.sqlite?immutable=1"
        );
        assert_eq!(
            uri_for_path_text(r"C:\x\index.sqlite"),
            "file:/C:/x/index.sqlite?immutable=1"
        );
        assert_eq!(
            uri_for_path_text("/tmp/x?y.sqlite"),
            "file:/tmp/x%3Fy.sqlite?immutable=1"
        );
    }

    #[test]
    fn newer_version_is_refused_byte_identical() {
        let dir = TempDir::new("new");
        let db = dir.0.join("index.sqlite");
        {
            let c = Connection::open(&db).unwrap();
            c.execute_batch(V1_DDL).unwrap();
            c.pragma_update(None, "user_version", 99).unwrap();
        }
        let before = std::fs::read(&db).unwrap();
        let err = CatalogIndex::open(&db).err().unwrap();
        assert!(matches!(
            err,
            CatalogError::SchemaTooNew {
                found: 99,
                supported: 2
            }
        ));
        assert!(err.to_string().contains("left untouched"));
        assert_eq!(std::fs::read(&db).unwrap(), before);
    }

    #[test]
    fn unversioned_unrelated_file_is_refused_byte_identical() {
        let dir = TempDir::new("other");
        let db = dir.0.join("index.sqlite");
        {
            let c = Connection::open(&db).unwrap();
            c.execute_batch("CREATE TABLE notes (x TEXT); INSERT INTO notes VALUES ('k');")
                .unwrap();
        }
        let before = std::fs::read(&db).unwrap();
        let err = CatalogIndex::open(&db).err().unwrap();
        assert!(matches!(err, CatalogError::SchemaUnusable { .. }));
        assert!(err.to_string().contains("left untouched"));
        assert_eq!(std::fs::read(&db).unwrap(), before);
    }

    fn failing(_: &Transaction) -> Result<()> {
        Err(CatalogError::SchemaUnusable {
            reason: "injected failure".to_owned(),
        })
    }

    #[test]
    fn interrupted_migration_rolls_back() {
        let dir = TempDir::new("interrupt");
        let db = dir.0.join("index.sqlite");
        {
            let c = Connection::open(&db).unwrap();
            c.execute_batch(V1_DDL).unwrap();
            c.execute(
                "INSERT INTO photos (path, size, extension) VALUES ('/x/a.jpg', 1, 'jpg')",
                [],
            )
            .unwrap();
        }
        let steps: [Step; 2] = [CatalogIndex::schema_steps()[0], failing];
        assert!(CatalogIndex::open_with_steps(&db, &steps).is_err());
        assert_eq!(user_version(&db), 0);
        let cols = columns(&db);
        for c in ["file_name", "folder", "star", "content_hash", "has_edits"] {
            assert!(!cols.iter().any(|x| x == c), "{c} survived a rollback");
        }
        // The real steps still upgrade it afterwards.
        let idx = CatalogIndex::open(&db).unwrap();
        assert_eq!(idx.count().unwrap(), 1);
    }

    #[test]
    fn upsert_fills_file_name_and_folder() {
        let idx = CatalogIndex::open_in_memory().unwrap();
        idx.upsert(&fake("/p/q/IMG_1.JPG", 4, 1)).unwrap();
        let (n, f): (String, String) = idx
            .conn
            .query_row("SELECT file_name, folder FROM photos", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!((n.as_str(), f.as_str()), ("IMG_1.JPG", "/p/q"));
    }

    #[test]
    fn record_hash_refuses_when_stat_moved() {
        let idx = CatalogIndex::open_in_memory().unwrap();
        idx.upsert(&fake("/a/x.jpg", 10, 100)).unwrap();
        let id = idx.id_for("/a/x.jpg").unwrap().unwrap();
        let h = crate::hash::hash_bytes(b"x");
        assert!(!idx.record_hash(id, &h, 11, Some(100)).unwrap());
        assert!(!idx.record_hash(id, &h, 10, Some(101)).unwrap());
        assert!(idx.record_hash(id, &h, 10, Some(100)).unwrap());
        assert_eq!(
            idx.photo("/a/x.jpg")
                .unwrap()
                .unwrap()
                .content_hash
                .as_deref(),
            Some(h.as_str())
        );
        assert!(idx.pending_hashes(10).unwrap().is_empty());
        // Same stat keeps the hash; a changed size drops it.
        idx.upsert(&fake("/a/x.jpg", 10, 100)).unwrap();
        assert!(idx
            .photo("/a/x.jpg")
            .unwrap()
            .unwrap()
            .content_hash
            .is_some());
        idx.upsert(&fake("/a/x.jpg", 12, 100)).unwrap();
        assert!(idx
            .photo("/a/x.jpg")
            .unwrap()
            .unwrap()
            .content_hash
            .is_none());
        assert_eq!(idx.pending_hashes(10).unwrap().len(), 1);
    }

    #[test]
    fn hash_lookup_prefers_a_path_that_is_still_a_regular_file() {
        let dir = TempDir::new("hash-lookup");
        let absent = dir.0.join("absent.jpg");
        let present = dir.0.join("present.jpg");
        std::fs::write(&present, b"same bytes").unwrap();
        let idx = CatalogIndex::open_in_memory().unwrap();
        idx.upsert(&fake(&absent.to_string_lossy(), 10, 100))
            .unwrap();
        idx.upsert(&real(&present)).unwrap();
        let hash = crate::hash::hash_bytes(b"same bytes");
        let absent_id = idx.id_for(&absent).unwrap().unwrap();
        let present_id = idx.id_for(&present).unwrap().unwrap();
        assert!(idx.record_hash(absent_id, &hash, 10, Some(100)).unwrap());
        let stat = real(&present);
        assert!(idx
            .record_hash(
                present_id,
                &hash,
                stat.size,
                stat.modified.and_then(system_time_to_unix),
            )
            .unwrap());
        assert_eq!(idx.has_photo_with_hash(&hash).unwrap(), Some(present));
    }

    #[test]
    fn exact_duplicates_group_equal_bytes() {
        let dir = TempDir::new("dups");
        let a = dir.0.join("a.jpg");
        let b = dir.0.join("b.jpg");
        let c = dir.0.join("c.jpg");
        std::fs::write(&a, b"same bytes").unwrap();
        std::fs::write(&b, b"same bytes").unwrap();
        std::fs::write(&c, b"other").unwrap();
        let mut idx = CatalogIndex::open_in_memory().unwrap();
        idx.upsert_all(&[real(&a), real(&b), real(&c)]).unwrap();
        assert_eq!(idx.pending_hashes(2).unwrap().len(), 2);
        assert_eq!(idx.hash_pending(10).unwrap(), 3);
        let groups = idx.exact_duplicates().unwrap();
        let want = vec![
            a.to_string_lossy().into_owned(),
            b.to_string_lossy().into_owned(),
        ];
        assert_eq!(groups, vec![want]);
        assert_ne!(idx.id_for(&a).unwrap(), idx.id_for(&b).unwrap());
    }

    #[test]
    fn relink_unique_match_keeps_id() {
        let dir = TempDir::new("relink");
        let new = dir.0.join("moved").join("a.jpg");
        std::fs::create_dir_all(new.parent().unwrap()).unwrap();
        std::fs::write(&new, b"photo bytes").unwrap();
        let scanned = real(&new);
        let gone = dir.0.join("old").join("a.jpg");
        let mut idx = CatalogIndex::open_in_memory().unwrap();
        let mut old = scanned.clone();
        old.path = gone.clone();
        idx.upsert(&old).unwrap();
        let id = idx.id_for(&gone).unwrap().unwrap();
        let h = crate::hash::hash_bytes(b"photo bytes");
        assert!(idx
            .record_hash(id, &h, old.size, old.modified.and_then(system_time_to_unix))
            .unwrap());
        let report = idx.relink_scanned(std::slice::from_ref(&scanned)).unwrap();
        assert_eq!(report.relinked.len(), 1);
        assert_eq!(idx.id_for(&new).unwrap(), Some(id));
        assert_eq!(idx.id_for(&gone).unwrap(), None);
        assert_eq!(
            idx.photo(&new).unwrap().unwrap().content_hash.as_deref(),
            Some(h.as_str())
        );
    }

    #[test]
    fn relink_two_candidates_is_ambiguous() {
        let dir = TempDir::new("ambig");
        let new = dir.0.join("a.jpg");
        std::fs::write(&new, b"dup").unwrap();
        let scanned = real(&new);
        let h = crate::hash::hash_bytes(b"dup");
        let mut idx = CatalogIndex::open_in_memory().unwrap();
        for old_dir in ["gone1", "gone2"] {
            let mut old = scanned.clone();
            old.path = dir.0.join(old_dir).join("a.jpg");
            idx.upsert(&old).unwrap();
            let id = idx.id_for(&old.path).unwrap().unwrap();
            idx.record_hash(id, &h, old.size, old.modified.and_then(system_time_to_unix))
                .unwrap();
        }
        let report = idx.relink_scanned(std::slice::from_ref(&scanned)).unwrap();
        assert!(report.relinked.is_empty());
        assert_eq!(report.ambiguous, vec![new.to_string_lossy().into_owned()]);
        assert_eq!(idx.id_for(&new).unwrap(), None);
    }

    #[test]
    fn relink_without_cached_hash_is_unconfirmed() {
        let dir = TempDir::new("unconf");
        let new = dir.0.join("a.jpg");
        std::fs::write(&new, b"bytes").unwrap();
        let scanned = real(&new);
        let mut idx = CatalogIndex::open_in_memory().unwrap();
        let mut old = scanned.clone();
        old.path = dir.0.join("gone").join("a.jpg");
        idx.upsert(&old).unwrap();
        let report = idx.relink_scanned(std::slice::from_ref(&scanned)).unwrap();
        assert!(report.relinked.is_empty());
        assert_eq!(report.unconfirmed, vec![new.to_string_lossy().into_owned()]);
        assert!(idx.id_for(&old.path).unwrap().is_some());
    }

    #[test]
    fn move_path_keeps_id_and_projections() {
        let mut idx = CatalogIndex::open_in_memory().unwrap();
        idx.upsert(&fake("/a/one.jpg", 1, 1)).unwrap();
        idx.upsert(&fake("/a/two.jpg", 1, 1)).unwrap();
        let id = idx.id_for("/a/one.jpg").unwrap().unwrap();
        let meta = DurableMetadata {
            star: Some(true),
            keywords: Some(vec!["k".to_owned()]),
            ..Default::default()
        };
        assert!(idx
            .project_metadata("/a/one.jpg", &meta, None, None, true)
            .unwrap());
        assert!(idx.move_path("/a/one.jpg", "/b/renamed.jpg").unwrap());
        let row = idx.photo("/b/renamed.jpg").unwrap().unwrap();
        assert_eq!(
            (row.id, row.star, row.keywords.clone(), row.has_edits),
            (id, Some(true), vec!["k".to_owned()], true)
        );
        assert!(!idx.move_path("/a/missing.jpg", "/b/x.jpg").unwrap());
        assert!(matches!(
            idx.move_path("/b/renamed.jpg", "/a/two.jpg"),
            Err(CatalogError::PathAlreadyIndexed { .. })
        ));
    }

    fn query_fixture() -> CatalogIndex {
        let mut idx = CatalogIndex::open_in_memory().unwrap();
        for p in ["/l/a_beach.jpg", "/l/b.jpg", "/l/c.jpg", "/l/d.jpg"] {
            idx.upsert(&fake(p, 1, 1)).unwrap();
        }
        let s = |v: &str| v.to_owned();
        let a = DurableMetadata {
            star: Some(true),
            albums: Some(vec![s("trip")]),
            ..Default::default()
        };
        let b = DurableMetadata {
            caption: Some(s("Sunset at the Pier")),
            keywords: Some(vec![s("Family"), s("dog")]),
            ..Default::default()
        };
        let c = DurableMetadata {
            hidden: Some(true),
            capture_date: Some(s("2020-01-01T00:00:00")),
            ..Default::default()
        };
        idx.project_metadata(
            "/l/a_beach.jpg",
            &a,
            Some(("2021-05-05T10:00:00", "exif")),
            None,
            false,
        )
        .unwrap();
        idx.project_metadata(
            "/l/b.jpg",
            &b,
            Some(("2019-01-01T00:00:00", "exif")),
            Some((1.0, 2.0)),
            false,
        )
        .unwrap();
        idx.project_metadata(
            "/l/c.jpg",
            &c,
            Some(("1999-01-01T00:00:00", "exif")),
            None,
            false,
        )
        .unwrap();
        idx
    }

    fn paths(rows: &[PhotoRow]) -> Vec<&str> {
        rows.iter().map(|r| r.path.as_str()).collect()
    }

    #[test]
    fn query_filters_search_and_sorts() {
        let idx = query_fixture();
        let all = idx.query(&Query::default()).unwrap();
        assert_eq!(paths(&all), ["/l/a_beach.jpg", "/l/b.jpg", "/l/d.jpg"]);
        let inc = Query {
            hidden: HiddenFilter::Include,
            ..Default::default()
        };
        assert_eq!(idx.query(&inc).unwrap().len(), 4);
        let only = Query {
            hidden: HiddenFilter::Only,
            ..Default::default()
        };
        assert_eq!(paths(&idx.query(&only).unwrap()), ["/l/c.jpg"]);
        let text = |t: &str| Query {
            text: Some(t.to_owned()),
            ..Default::default()
        };
        assert_eq!(
            paths(&idx.query(&text("BEACH")).unwrap()),
            ["/l/a_beach.jpg"]
        );
        assert_eq!(paths(&idx.query(&text("pier")).unwrap()), ["/l/b.jpg"]);
        assert_eq!(paths(&idx.query(&text("fam")).unwrap()), ["/l/b.jpg"]);
        let star = Query {
            starred_only: true,
            ..Default::default()
        };
        assert_eq!(paths(&idx.query(&star).unwrap()), ["/l/a_beach.jpg"]);
        let album = Query {
            album: Some("trip".to_owned()),
            ..Default::default()
        };
        assert_eq!(paths(&idx.query(&album).unwrap()), ["/l/a_beach.jpg"]);
        let kw = Query {
            keyword: Some("FAMILY".to_owned()),
            ..Default::default()
        };
        assert_eq!(paths(&idx.query(&kw).unwrap()), ["/l/b.jpg"]);
        let by_date = Query {
            sort: SortKey::CaptureDate,
            hidden: HiddenFilter::Include,
            ..Default::default()
        };
        assert_eq!(
            paths(&idx.query(&by_date).unwrap()),
            ["/l/b.jpg", "/l/c.jpg", "/l/a_beach.jpg", "/l/d.jpg"]
        );
    }

    #[test]
    fn text_albums_widen_the_text_match() {
        let mut idx = CatalogIndex::open_in_memory().unwrap();
        idx.upsert(&fake("/l/member.jpg", 1, 1)).unwrap();
        idx.upsert(&fake("/l/my_trip.jpg", 1, 1)).unwrap();
        let m = DurableMetadata {
            caption: Some("Sunset".to_owned()),
            albums: Some(vec!["tok9".to_owned()]),
            ..Default::default()
        };
        idx.project_metadata("/l/member.jpg", &m, None, None, false)
            .unwrap();
        let with = Query {
            text: Some("trip".into()),
            text_albums: vec!["tok9".into()],
            hidden: HiddenFilter::Include,
            ..Query::default()
        };
        assert_eq!(
            paths(&idx.query(&with).unwrap()),
            ["/l/member.jpg", "/l/my_trip.jpg"]
        );
        let without = Query {
            text_albums: Vec::new(),
            ..with
        };
        assert_eq!(paths(&idx.query(&without).unwrap()), ["/l/my_trip.jpg"]);
    }

    #[test]
    fn projection_override_wins_and_none_clears() {
        let mut idx = query_fixture();
        let c = idx.photo("/l/c.jpg").unwrap().unwrap();
        assert_eq!(c.capture_date.as_deref(), Some("2020-01-01T00:00:00"));
        assert_eq!(c.capture_date_source.as_deref(), Some("fotella"));
        let b = idx.photo("/l/b.jpg").unwrap().unwrap();
        assert_eq!(b.gps, Some((1.0, 2.0)));
        assert_eq!(b.keywords, ["Family", "dog"]);
        let over = DurableMetadata {
            gps: Some((3.0, 4.0)),
            ..Default::default()
        };
        idx.project_metadata("/l/b.jpg", &over, None, Some((1.0, 2.0)), false)
            .unwrap();
        let b = idx.photo("/l/b.jpg").unwrap().unwrap();
        assert_eq!(b.gps, Some((3.0, 4.0)));
        assert!(b.keywords.is_empty());
        assert_eq!(b.caption, None);
        assert!(!idx
            .project_metadata("/l/none.jpg", &over, None, None, false)
            .unwrap());
    }

    #[test]
    fn delete_cascades_to_child_tables() {
        let idx = query_fixture();
        idx.delete_by_path("/l/b.jpg").unwrap();
        let n: i64 = idx
            .conn
            .query_row("SELECT COUNT(*) FROM photo_keywords", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
    }
}
