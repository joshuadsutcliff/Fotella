# Phase 2 authority table and migration contract

Source of the contract: the Phase 2 increment 1 conductor contract
(`target/p2i1/contract.md`). Citations below use `path:line`. Package means
`Areas/Work/Projects/Fotella/Prep/2026-10-31-Phase-2-Work-Package.md`; inventory
means `Areas/Work/Projects/Fotella/Prep/2026-11-01-Source-Readings-Artcraft-and-Face-Models.md`.
Rows from other repositories are behaviour reference only: no code is taken
from photocraft or lightcraft. [claude-code 2026-11-01]

## 1. Purpose

The package's risk line says "Acceptance is blocked until the authority table
and migration contract exist" (package :50). This document is both. It also
carries the identity, sidecar write and hashing rules that the table and the
contract depend on.

`crates/fotella-catalog/src/authority.rs` is the typed form that consumers use.
The document and `AUTHORITY_TABLE` must agree row for row: nine rows, one per
`Field`, in the order of the table in section 2. If one changes, the other
changes in the same commit.

## 2. Authority and provenance

The package requires each field to be classified as authoritative or derived,
with a named backup and recovery path (package :19). All authored keys live in
the section `[fotella.meta:<file>]` of the folder's `.fotella.ini`
(`META_SECTION_PREFIX = "fotella.meta:"`).

| Field | Authority | Serialized key | Index projection | Backup path | Recovery path | Sidecar and index disagree |
|---|---|---|---|---|---|---|
| star | authoritative | `star` = `yes` or `no` | `photos.star` INTEGER 0/1/NULL | `.fotella.ini` travels with the folder and the user's folder backup | re-read sidecar, reproject | sidecar wins; index row reprojected |
| caption | authoritative | `caption` = escaped text (empty means cleared) | `photos.caption` TEXT | same | same | sidecar wins |
| keywords | authoritative | `keywords` = escaped comma list | table `photo_keywords(photo_id, keyword)` | same | same | sidecar wins |
| hidden | authoritative | `hidden` = `yes` or `no` | `photos.hidden` INTEGER | same | same | sidecar wins |
| albums | authoritative | `albums` = escaped comma list of album tokens | table `album_members(photo_id, album)` | same | same | sidecar wins |
| capture date | derived from EXIF DateTimeOriginal; authoritative only when the Fotella override key exists (Adjust Date) | `capture_date` = `YYYY-MM-DDTHH:MM:SS`, override only | `photos.capture_date` TEXT and `photos.capture_date_source` TEXT (`exif`, `fotella`, `mtime`) | EXIF in the photo; override in the sidecar | re-read EXIF (mtime fallback), apply override | override wins; otherwise re-derive from the file |
| GPS | derived from the EXIF GPS IFD; authoritative only when the override key exists | `gps` = `<lat>,<lon>` decimal degrees, override only | `photos.gps_lat` REAL, `photos.gps_lon` REAL | EXIF in the photo; override in the sidecar | re-read EXIF, apply override | override wins; otherwise re-derive |
| content hash | derived, index only, never in the sidecar | none | `photos.content_hash` TEXT (blake3 hex), `hash_size` INTEGER, `hash_mtime_unix` INTEGER (observed identity at hash time) | none needed, rebuildable from the bytes | rehash the file | index value discarded when size or mtime differ from the observed identity; rehash |
| edit stack refs | authoritative | sections `fotella.edit:<file>`, `fotella.undo:<file>`, `fotella.redo:<file>` (existing, unchanged) | `photos.has_edits` INTEGER 0/1 | sidecar | re-read sidecar | sidecar wins |

The caption key is metadata and stays distinct from the `Op::Text` overlay keys
(package :19). The package also requires that metadata moves preserve the
Phase 0 sidecar contract (package :50); the edit sections above are unchanged
for that reason.

### Provenance rule

The settled rule is "provenance-based merge, with explicit user choice only for
a true two-writer conflict. Fotella-authored values remain authoritative;
untouched legacy values may seed empty Fotella fields once" (package :45).

An untouched legacy value seeds an empty Fotella field exactly once. The seed is
recorded by a sibling key `<key>.seed`, whose value is the raw legacy value
observed when the seed happened (for example `star.seed=yes`). A present
`<key>.seed` means "already seeded once, never seed again". Only five keys are
seedable: star, caption, keywords, hidden and albums (`SEEDABLE_KEYS`). Capture
date and GPS are never seeded from the legacy INI.

`classify(key, fotella, seed, legacy)` returns one of six `Provenance` states.

| State | Meaning | What it does |
|---|---|---|
| `Unset` | no Fotella value and no seed record | nothing to project; the field is empty |
| `Fotella` | Fotella-authored, no seed record | Fotella value stands; legacy is ignored |
| `Seeded` | seeded once; Fotella value still equals the seed and legacy still equals the seed | Fotella value stands; nothing to report |
| `FotellaSinceSeed` | seeded, then edited in Fotella; legacy unchanged since the seed | Fotella wins |
| `LegacyChangedSinceSeed` | seeded, Fotella untouched, legacy changed since the seed | not re-imported (a seed happens once); reported |
| `Conflict` | seeded, then both Fotella and legacy changed | the true two-writer conflict; the only case that asks the user |

The conflict resolution UI is deferred to the next increment. This round
classifies and reports the state; it does not resolve it.

## 3. Legacy courtesy read

Fotella may read five keys from the photo's `[<filename>]` section of the legacy
app's own per-folder INI. The read is one way: Fotella never opens that file for
write (design plan `docs/2026-10-15-Ratified-Design-and-Build-Plan.md:377-379`).

| Constant | Key | Value shape | Legacy audit citation |
|---|---|---|---|
| `LEGACY_KEY_STAR` | `star` | true only for exactly `yes` (trimmed, case-insensitive) | `Areas/Work/Projects/Fotella/Reviews/2026-10-30-Legacy-Parity-Audit/20-Part2-Library-People-View.md:24` |
| `LEGACY_KEY_CAPTION` | `caption` | text | same file `:26` |
| `LEGACY_KEY_KEYWORDS` | `keywords` | comma list, split on plain `,`, trimmed, empties dropped | same file `:27` |
| `LEGACY_KEY_HIDDEN` | `hidden` | true only for exactly `yes` | same file `:37` |
| `LEGACY_KEY_ALBUMS` | `albums` | comma list of tokens | same file `:39` |

The package's literal name `.legacy.ini` (package :19) is a placeholder for the
legacy app's own per-folder INI. The name appears nowhere in Fotella's sources;
`.fotella.ini` is Fotella's own file and Fotella "creates or modifies no other
file in the folder" (inventory :100, citing `fotella-app/src/sidecar.rs:1-9`,
`:33-37`). Byte identity therefore means Fotella never opens the legacy INI for
write, and the acceptance test asserts it stays byte-identical after every
metadata write and after the move (package :19).

## 4. Identity across moves

The package requires identity across moves to be defined before schema work
(package :19).

- Durable identity: the (folder, file name) pair that names the photo's sections
  in that folder's `.fotella.ini`. It survives an index rebuild because it lives
  in the sidecar.
- Working identity: `photos.id` (INTEGER PRIMARY KEY). It is stable across
  in-app moves and scan relinks, because both update `photos.path` on the
  existing row. It does not survive dropping and rebuilding the index; the
  sidecar carries identity across that.
- `photos.path` is mutable. `photos.file_name` and `photos.folder` are
  projections of it and are updated with it.
- In-app move: the file is renamed, every `fotella.*:<file>` section (edit,
  undo, redo, meta) is carried from the source folder's `.fotella.ini` into the
  destination folder's `.fotella.ini` (renamed if the file name changed) and
  removed from the source, and `CatalogIndex::move_path(old, new)` updates the
  row in place, keeping `id` and every projection.
- Scan relink: after a scan, a row whose path vanished and a scanned path not in
  the index are paired when the file name and size match and the new file's
  blake3 equals the vanished row's cached `content_hash`. Exactly one candidate
  pairs. Zero or more than one is skipped: the row is left for prune and the new
  path is inserted as a new row by the normal upsert. A vanished row with no
  cached hash cannot be confirmed and is skipped.

The relink rule follows row B5 (inventory :86; lightcraft
`crates/engine/src/cmd/missing.rs:399`, `:421`, `:508`), which pairs missing
files by name and size confirmed by content hash and skips ambiguous matches.
It is behaviour reference only.

## 5. Migration contract

The package settles "eager forward migrations in one transaction, gated by
`PRAGMA user_version`; refuse newer schemas untouched" (package :44).

- `pub const SCHEMA_VERSION: i32 = 2;`
- Version 1 is the exact shape commit `e24b548` creates: `photos(id INTEGER
  PRIMARY KEY, path TEXT NOT NULL UNIQUE, size INTEGER NOT NULL, mtime_unix
  INTEGER, extension TEXT NOT NULL, media_kind TEXT, decode_capability TEXT,
  declared_colour TEXT, duration_ms INTEGER)` plus `idx_photos_ext`.
- Version 2 adds the Phase 2 columns and tables of section 2, plus `file_name
  TEXT`, `folder TEXT` (backfilled from `path`), `has_edits INTEGER NOT NULL
  DEFAULT 0`, and indexes on `(file_name, size)` and `content_hash`. Child tables
  use `REFERENCES photos(id) ON DELETE CASCADE`, and the connection enables
  `PRAGMA foreign_keys = ON` after migration.

### Open sequence

1. If the file does not exist or is zero bytes: create it and run every step
   from 0, then set `user_version`.
2. Otherwise first open a separate read-only connection
   (`OpenFlags::SQLITE_OPEN_READ_ONLY`), read `PRAGMA user_version` and whether a
   `photos` table exists, close it, and only then decide.
3. All pending steps plus the final `PRAGMA user_version = N` run inside one
   transaction. Any step error rolls back, so the file stays at its previous
   version and shape.
4. Only after commit set `journal_mode = WAL`, then run the existing
   `backfill_media_kinds`.
5. After open, `user_version` must equal `SCHEMA_VERSION`, or open fails.

The newer-version refusal happens on the read-only connection before any
pragma, because `journal_mode = WAL` rewrites the database header. A refusal
with zero writes needs the version read to come first.

### Decision table

| File state | `user_version` | `photos` table | Outcome |
|---|---|---|---|
| missing or zero bytes | not read | not read | create fresh, run every step from 0 |
| exists | greater than `SCHEMA_VERSION` | any | `CatalogError::SchemaTooNew { found, supported }`, zero writes |
| exists | negative | any | `CatalogError::SchemaUnusable { reason }`, zero writes |
| exists | 0 | present | pre-contract legacy shape; upgraded by the steps |
| exists | 0 | absent, `sqlite_master` empty | treated as fresh |
| exists | 0 | absent, any row in `sqlite_master` | `CatalogError::SchemaUnusable { reason }`, zero writes |
| exists | 1 up to `SCHEMA_VERSION` minus 1 | not distinguished | upgrade in place |
| exists | equal to `SCHEMA_VERSION` | not distinguished | no steps pending; open |

### Version 0

In SQLite a brand-new file and the pre-contract index both read `user_version`
0. Version 0 with the known `photos` table is therefore the one legacy shape,
upgraded by step 1. Step 1 is idempotent: it adds any missing media column, so
both the `e24b548` shape and older shapes without media columns upgrade. Version
0 with an empty schema is fresh. Version 0 with any other content is refused as
unusable. After open the version must equal `SCHEMA_VERSION`.

### Test seam

`type Step = fn(&rusqlite::Transaction) -> Result<()>`, `STEPS: [Step; 2]`, and
`fn migrate_with(conn: &mut Connection, steps: &[Step]) -> Result<()>`. A
`#[doc(hidden)] pub fn open_with_steps(path, steps: &[Step])` and a
`#[doc(hidden)] pub fn schema_steps() -> &'static [Step]` let app-level
integration tests inject a failing step (for example `[schema_steps()[0],
failing]`) for the interrupted-migration case in the acceptance test (package
:19). `pub fn schema_version(&self) -> Result<i32>` reports the stored version.
The old `CREATE TABLE IF NOT EXISTS` plus ad-hoc `ALTER` path is removed from
`init`.

### Behaviour references

- A4 (inventory :75): photocraft `crates/format/src/migrate.rs:16-31`
  (`migrate_with` at `:16`), empty `STEPS` at `:13`, error text at
  `crates/format/src/lib.rs:61`. It refuses a newer format without mutation,
  refuses version 0, and applies forward steps in order. Fotella takes the gate
  logic. It differs in two ways: photocraft versions JSON manifests, not SQLite
  `PRAGMA user_version`, and Fotella accepts the one legacy version 0 shape above
  where photocraft refuses version 0.
- B4 (inventory :85): lightcraft `crates/catalog/src/journal.rs:1-8`, `:57`,
  `:65-69`, with `VERSION = 9` at `:79`. It refuses a newer format untouched.
  Fotella takes that rule, not LightCraft's append-only JSON-lines storage.

Both are behaviour reference only.

## 6. Sidecar write policy

- `LosslessIni::parse_bytes(bytes: Option<&[u8]>) -> Result<LosslessIni>`:
  `None` (no file) or whitespace-only input yields a fresh document; input that is
  not valid UTF-8 returns `CatalogError::SidecarEncoding`, and the caller must
  not write. Otherwise it calls `parse`.
- `LosslessIni::parse` is infallible and keeps malformed lines losslessly as
  opaque comment lines (`crates/fotella-catalog/src/ini.rs:177-181`). Invalid
  UTF-8 is therefore the only "does not parse" trigger.
- Fotella refuses and leaves the file untouched rather than write a `.bak` and
  replace. It never writes a backup copy and never replaces an unreadable file.
- The writer touches only `OWNED_META_KEYS` (star, caption, keywords, hidden,
  albums, capture_date, gps) and their `.seed` siblings inside
  `[fotella.meta:<file>]`. Unknown keys in that section are preserved.

Behaviour references:

- B1 (inventory :82): lightcraft `crates/meta/src/xmp_merge.rs:1-19`, with
  `merge_xmp` at `:209`. Its byte-preserving merge is the same principle as
  `LosslessIni`, applied to XMP. It corroborates `LosslessIni`; it is not
  reusable code.
- B2 (inventory :83): lightcraft `crates/engine/src/sidecar.rs:488-509`, with
  the backup at `:456`. It treats unreadable as error and no write, and
  whitespace-only as fresh, both of which Fotella takes. Its third branch, which
  writes `.bak-<stamp>` and then replaces an unparseable file, is the part ruled
  against (inventory :102): it conflicts with byte identity, so Fotella refuses
  instead.
- B3 (inventory :84): lightcraft `crates/engine/src/sidecar.rs:424`, `:448`. Its
  owned-property lists are the model for `OWNED_META_KEYS`, the explicit owned-key
  table.
- B27 and B28 (inventory :88, :89): craft-libs `craft-atomic` and
  `craft-settings` stay refused as dependencies, per the package ("Refuse
  `craft-settings` and `craft-atomic` dependencies", package :40). The ruling
  stands; Fotella keeps its existing sidecar and settings code.

## 7. Hashing

The package settles "lazy bounded background hashing for library scans, eager
hashing while import already reads the bytes. Cache by observed identity and
invalidate on change" (package :46).

- `hash_reader` streams in 64 KiB chunks, `hash_file` hashes a path, and
  `hash_bytes` is the eager path used while import already holds the bytes. A
  `ContentHash` is 64 lowercase hex characters.
- The cache key is the observed identity: `content_hash`, `hash_size` and
  `hash_mtime_unix` on the row. An upsert nulls all three when size or mtime
  changed.
- `pending_hashes(limit)` returns rows with a NULL hash, ordered by `id`, with a
  bounded `LIMIT`. `record_hash` writes only if the row's current size and mtime
  still equal the observed ones, and returns false otherwise. `hash_pending(limit)`
  runs one bounded batch synchronously, re-statting each file and skipping any
  whose stat no longer matches. `exact_duplicates()` groups paths by equal
  `content_hash` with a count above one, sorted.
- The background driver thread is deferred. This round ships the bounded batch
  call only.

Dependency: `blake3 = { version = "=1.8.7", default-features = false, features =
["pure"] }` in `crates/fotella-catalog/Cargo.toml`.

blake3 1.8.7 licence: `CC0-1.0 OR Apache-2.0 OR Apache-2.0 WITH LLVM-exception`, read on 2026-11-01 from the published crate (crates.io API `version.license`, and the extracted `blake3-1.8.7/Cargo.toml:29`, with `LICENSE_A2`, `LICENSE_A2LLVM` and `LICENSE_CC0` present). Fotella takes it under Apache-2.0. The closure under `default-features = false, features = ["pure"]` (`cargo tree -p fotella-catalog -i blake3`) is `arrayvec 0.7.8`, `cfg-if 1.0.5`, `constant_time_eq 0.4.2` (`CC0-1.0 OR MIT-0 OR Apache-2.0` per crates.io), `cpufeatures 0.3.1` (`MIT OR Apache-2.0` per crates.io; x86 and x86_64 targets only, pulling `libc`) and the build dependency `cc 1.8.0`. `cargo deny --locked check bans licenses` is the gate over that closure (licence gate 15) and reported `bans ok, licenses ok` on 2026-11-01.

Precedent for the `pure` feature is row A13 (inventory :81): photocraft
`crates/format/src/store.rs:58` and `crates/format/Cargo.toml:24` use BLAKE3 as a
hex content key with `default-features = false, features = ["pure"]`. The
feature drops the SIMD C and assembly built through `cc`. Its speed effect is
unmeasured. The row is behaviour reference only.

## 8. Out of scope this round

- Perceptual grouping and transactional import remain outside this phase
  (package :15).
- The UI (grid, Properties) is Codex-assigned and the seat is barred this round.
- Face and video work is 1.1.
