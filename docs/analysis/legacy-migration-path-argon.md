# `fotella-legacy`: Legacy Library Migration Path Design

> Argon design pass for the Antigravity workstream (subscription quota exhausted). Part 1 only: the migration path from a real legacy library into the SQLite index. Part 2 already has its own design analysis.

## Proven vs Unproven

**Proven:**
- The `.pmp` on-disk 4-byte count is the raw, unshifted element count. Verified against 25 real `.pmp` files written by the legacy photo manager under Wine.
- `fotella-catalog` already ships a scanner, a rebuildable SQLite index, and a byte-exact lossless legacy sidecar reader/writer.
- The legacy app runs under Wine on this machine; Iteration 1 generated real `.pmp` files that way.

**Unproven:**
- The row-to-filename join topology between `imagedata_*.pmp` and `catdata_*.pmp`.
- The `catdata.category` integer values that distinguish folder, virtual album, starred album, and People album.
- Where album membership is actually stored (the legacy sidecar key, `.pal` XML, or a `.pmp` column).
- The star bitmask in `imagedata_fileflags.pmp`.
- The timestamp epoch and units in the date columns.

## 1. Migration Pipeline, Ordering, and Source Authority

The migration is a deterministic two-source reconciliation that merges portable sidecar truth (the legacy sidecar) with centralized database caches (`db3/*.pmp`, `contacts.xml`, `.pal` files) into `fotella-catalog`'s SQLite index.

### Read order and attachment targets

1. **Stage 1: Identity pre-load (`contacts.xml`)**
   - **Read:** Parse `contacts.xml` from the legacy appdata directory and any local copy inside `db3/`.
   - **Land in SQLite:** Populate the `persons` / `contacts` table (`contact_id` primary key, display name, email, modified timestamp).
2. **Stage 2: Catalog and virtual album table scan (`catdata_*.pmp`, `albumdata_*.pmp`, `.pal`)**
   - **Read:** Load `catdata` columns (`token`, `filename`, `category`, `description`, `location`, `inisync`) and `albumdata` (`date`). Scan the albums directory for `.pal` XML files if present. **Unproven:** whether the legacy app 3.9 relies solely on `catdata` plus the legacy sidecar the album-level section sections for virtual albums, or needs `.pal` files as a primary source.
   - **Land in SQLite:** Create rows in `albums` (virtual albums, starred collections, people albums) and `folders` (physical directories), keyed by the legacy app's album token. Exact token syntax is **unproven**.
3. **Stage 3: Filesystem walk and the legacy sidecar ingestion (via `fotella-catalog`)**
   - **Read:** Run the existing scanner across watched roots. For every folder, invoke the existing byte-exact legacy sidecar reader.
   - **Attachment:**
     - Folder-level keys (the album-level section name, date, category, `P2category`): attach to the `folders` table.
     - Album definitions (`[.album:<id>]` sections): upsert into the `albums` table.
     - Per-file keys (`star=yes`, `caption=`, `keywords=`, `crop=rect64(...)`, `rotate=rotate(...)`, `filters=`, `redeye=1`, `albums=...`, face `rect64` tokens): attach to `media_items`, `media_edits`, `album_memberships`, and `face_annotations`, keyed by `(folder_id, filename)`.
4. **Stage 4: Columnar database overlay (`imagedata_*.pmp`)**
   - **Read:** Open all `imagedata_*.pmp` columns in lockstep after verifying every file shares an identical 4-byte element count N in its 20-byte header.
   - **Row join (join topology unproven):** Join row i in [0, N) to a physical file via `(imagedata_parent[i], filename_column[i])` where `parent` indexes into `catdata` or `imagedata` itself. The exact filename column name and parent target table are **unproven**.
   - **Attachment:** Backfill any photo on disk whose folder lacked a flushed legacy sidecar. Attach cached dimensions (`width`, `height`, `edit_width`, `edit_height`), timestamps (`creation`, `modified`, `updated`), hashes (`uid64`, `fdbhash`), and face columns (`facerect`, `facerectdata`, `personalbumid`, `personalbumrecs`).

### Source authority rules (when sources disagree)

1. **Per-photo edits, stars, captions, keywords, crops, rotations:** The legacy sidecar is authoritative. It is the durable, portable record; users move folders between machines. `imagedata_*.pmp` is a startup cache. Exception: if `catdata.inisync` (polarity **unproven**) flags a folder as having unflushed DB edits and the legacy sidecar mtime is older than the `imagedata_updated.pmp` mtime, prefer `imagedata`.
2. **Keywords (IPTC/XMP embedded in JPEG vs the legacy sidecar vs `.pmp`):** union all keyword sets; never drop a tag because one source omitted it.
3. **Person display names:** `contacts.xml` is authoritative over any raw string cached in the legacy sidecar or `.pmp`.
4. **Virtual album metadata (title, description, date):** `catdata_*.pmp` and `albumdata_*.pmp` are authoritative unless overridden by a newer `[.album:<id>]` block in a local legacy sidecar.
5. **Non-binary database files (`*.db` such as `facetemplatesV2.db`, `profilephotos.db`, `thumbindex.db`):** ignored for metadata authority. Treated strictly as disposable biometric and thumbnail caches.

## 2. Rust Interface in `fotella-legacy`

### Reused types

- From `fotella-legacy`: the existing `PmpColumn` / `PmpHeader` / `PmpValue` reader primitives from Iteration 1.
- From `fotella-catalog`: `CatalogDb` (SQLite handle), `LosslessIni` (lossless struct from the existing reader), and `ScanRoot`.

### New types and signatures (`fotella_legacy::migration`)

```rust
use std::path::{Path, PathBuf};
use fotella_catalog::{CatalogDb, LosslessIni};
use crate::pmp::PmpError;

pub struct MigrationConfig {
    pub db3_dir: PathBuf,
    pub contacts_xml: Option<PathBuf>,
    pub albums_dir: Option<PathBuf>,
    /// Maps Windows/Wine drive prefixes to host POSIX paths.
    pub path_remap: Vec<(String, PathBuf)>,
}

#[derive(Debug, Default, Clone)]
pub struct MigrationReport {
    pub contacts_imported: usize,
    pub albums_imported: usize,
    pub photos_matched: usize,
    pub orphan_pmp_rows: usize,
    pub ini_conflicts_resolved: usize,
    pub warnings: Vec<MigrationWarning>,
}

#[derive(Debug, Clone)]
pub enum MigrationWarning {
    ColumnCountMismatch { table: String, column: String, expected: u32, found: u32 },
    UnmappedWindowsPath(String),
    OrphanAlbumReference { file: PathBuf, album_token: String },
    AmbiguousFaceMapping { file: PathBuf, reason: String },
    CorruptSidecar { path: PathBuf, detail: String },
}

#[derive(Debug)]
pub enum MigrationError {
    DatabaseLocked(PathBuf),
    Pmp(PmpError),
    Catalog(fotella_catalog::CatalogError),
    Io(std::io::Error),
}

pub struct RawCategoryRow {
    pub row_idx: u32,
    pub token: String,
    pub filename: String,
    pub category: u32,
    pub description: String,
    pub location: String,
    pub inisync: u8,
    pub date: Option<f64>,
}

pub struct RawImageRow {
    pub row_idx: u32,
    pub parent: u32,
    pub filetype: u32,
    pub fileflags: u32,
    pub width: u32,
    pub height: u32,
    pub rotate: u32,
    pub crop64: u64,
    pub uid64: u64,
    pub filters: String,
}

pub fn preflight_check(cfg: &MigrationConfig) -> Result<Vec<MigrationWarning>, MigrationError>;
pub fn read_category_table(db3_dir: &Path) -> Result<Vec<RawCategoryRow>, MigrationError>;
pub fn reconcile_folder_metadata(
    folder_path: &Path,
    ini: &LosslessIni,
    pmp_rows: &[RawImageRow],
    inisync_dirty: bool,
) -> Vec<MigrationWarning>;
pub fn migrate_legacy_library(
    cfg: &MigrationConfig,
    catalog: &mut CatalogDb,
) -> Result<MigrationReport, MigrationError>;
```

## 3. What Cannot Be Determined Without Running the legacy app

1. **Row-to-filename resolution in `imagedata`:** the field list has `parent` and `uid64` but no filename, while `catdata` has `filename`. It is **unproven** whether `imagedata` shares row indices 1:1 with `catdata`, whether an unlisted `imagedata_filename.pmp` exists, or whether `parent` points into `catdata` rows while another column holds the basename.
2. **`catdata.category` enumeration values:** which integers distinguish a physical folder, a user-created virtual album, a starred virtual album, and a People album.
3. **Album membership storage:** whether adding a photo to a custom album writes an `albums=<token>` key under `[filename.jpg]`, writes a `[.album:<token>]` header, writes `.pal` XML under the albums directory, or packs membership into an `imagedata` column.
4. **Star flag encoding in `.pmp`:** The legacy sidecar writes `star=yes`; which bitmask in `imagedata_fileflags.pmp` represents it is **unproven**.
5. **Timestamp epoch and units:** whether the date columns use Windows FILETIME, Unix epoch seconds, or OLE Automation TDateTime (days since 1899-12-30).

## 4. Executable Experiment Under Wine

Run these steps to resolve the five unknowns above.

The install directory, executable, AppData directory and sidecar file names in the blocks below (`Legacy3\legacy_app.exe`, `Legacy2/db3`, `Legacy2Albums`, `legacy-sidecar`) are placeholders for the retired product's real names, which this repository does not record. Substitute the real names before running.

### Step 1: isolated Wine prefix and test assets

```bash
export WINEPREFIX="$HOME/tmp/gf_legacy_exp"
export TEST_PICS="$WINEPREFIX/drive_c/test_photos"
mkdir -p "$TEST_PICS/sub_a"

# 3 deterministic 400x300 JPEGs
convert -size 400x300 xc:red   "$TEST_PICS/sub_a/01_plain.jpg"
convert -size 400x300 xc:green "$TEST_PICS/sub_a/02_starred.jpg"
convert -size 400x300 xc:blue  "$TEST_PICS/sub_a/03_album_and_crop.jpg"
```

### Step 2: baseline run (unmodified scan)

```bash
wine "C:\\Program Files (x86)\\Google\\Legacy3\\legacy_app.exe" &
```

In the legacy app, set Folder Manager to scan only `C:\test_photos`, remove all other folders. Wait 10 seconds for indexing, then exit the legacy app. Snapshot the baseline:

```bash
LEGACY_APPDATA="$WINEPREFIX/drive_c/users/$USER/Local Settings/Application Data/Google"
cp -r "$LEGACY_APPDATA/Legacy2/db3" "$HOME/tmp/snap_0_baseline_db3"
cp -r "$LEGACY_APPDATA/Legacy2Albums" "$HOME/tmp/snap_0_baseline_albums" 2>/dev/null || true
cp "$TEST_PICS/sub_a/legacy-sidecar" "$HOME/tmp/snap_0_legacy.ini" 2>/dev/null || true
```

### Step 3: mutate stars, albums, captions, crops

Relaunch the legacy app. Star `02_starred.jpg`. On `03_album_and_crop.jpg` add caption `CAPTION_MARKER_XYZ`, apply a 50% center crop, and add it to a new album named `ALBUM_MARKER_777` (also add `02_starred.jpg`). Exit cleanly, wait 3 seconds. Snapshot:

```bash
cp -r "$LEGACY_APPDATA/Legacy2/db3" "$HOME/tmp/snap_1_mutated_db3"
cp -r "$LEGACY_APPDATA/Legacy2Albums" "$HOME/tmp/snap_1_mutated_albums" 2>/dev/null || true
cp "$TEST_PICS/sub_a/legacy-sidecar" "$HOME/tmp/snap_1_legacy.ini"
```

### Step 4: inspect and decode artefacts

```bash
cat "$HOME/tmp/snap_1_legacy.ini"
ls -la "$HOME/tmp/snap_1_mutated_db3"/imagedata_*.pmp "$HOME/tmp/snap_1_mutated_db3"/catdata_*.pmp
grep -rnIa "02_starred.jpg" "$HOME/tmp/snap_1_mutated_db3/"
grep -rnIa "ALBUM_MARKER_777" "$HOME/tmp/snap_1_mutated_db3/" "$HOME/tmp/snap_1_mutated_albums/"
cmp -l "$HOME/tmp/snap_0_baseline_db3/imagedata_fileflags.pmp" \
       "$HOME/tmp/snap_1_mutated_db3/imagedata_fileflags.pmp"
cargo test -p fotella-legacy -- --nocapture
```

**Verification criteria:**
- Byte-diffing `imagedata_fileflags.pmp` at the `02_starred.jpg` row isolates the exact u32 star bit.
- Dumping `catdata_filename.pmp` beside `imagedata_parent.pmp` proves how `imagedata` rows link to filenames and folder paths.
- Inspecting `albumdata_date.pmp` against today's date confirms the timestamp epoch.

## 5. Idempotence and Failure Behaviour

### Second run (idempotence)

All SQLite writes use deterministic keys (`(folder_path, filename)` for media items, `contact_id` for people, `legacy_token` for albums) via `INSERT ... ON CONFLICT DO UPDATE`. Every migrated item records `legacy_source_hash` and `modified_in_fotella: bool`. On a second run: if `modified_in_fotella == false` the row is updated in place to match the legacy app; if true, fotella's user edits win and are never clobbered by stale legacy app data. No duplicate albums, face boxes, or keywords are inserted.

### Partial library

- **Missing `db3/`:** degrade to sidecar-only migration (Stages 1 and 3). Every the legacy sidecar is imported; the report notes that `db3/` was absent.
- **Missing or corrupt `.pmp` column:** log `ColumnCountMismatch` and skip only that column. If a structural join column is corrupt, fall back to the legacy sidecar authority for all folders on disk.
- **Orphan `.pmp` rows (photo deleted on disk):** do not insert ghost rows; increment `orphan_pmp_rows`.

### Library actively in use by the legacy app

The legacy app writes `imagedata_*.pmp` non-atomically (each column is a separate file; a mid-flush read yields mismatched element counts). Detection in `preflight_check`: attempt an exclusive non-blocking lock on `catdata_token.pmp` and `imagedata_uid64.pmp`; check for any `.pmp` mtime within the last 3 seconds; read all `imagedata_*.pmp` 20-byte headers and assert an identical element count, retrying once after 500ms. If locks fail or counts stay divergent, abort before the SQLite transaction and return `Err(MigrationError::DatabaseLocked(db3_dir))`, telling the user to close the legacy app first.
