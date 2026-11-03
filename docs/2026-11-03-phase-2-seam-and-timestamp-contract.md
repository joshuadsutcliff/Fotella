# Phase 2 seam and timestamp contract

Frozen 2026-11-03 in Phase 2 increment 3. It freezes three things: the `fotella-app` to `fotella-ui` metadata seam, the capture-date normaliser, and the semantics of clearing a field. The code matches it row for row; a change to any row below is a contract change and is recorded here first. It extends `docs/2026-11-01-phase-2-authority-and-migration.md` (sections 2, 3 and 5 stay frozen) and inherits ruling 1 of the plan of record: a gate drives the mutation and the query through the application store, never the catalog directly.

## 1. The metadata seam

The UI crate defines the seam and never touches storage. The app crate implements it over the folder sidecar and the catalog index. `fotella-ui` has no dependency on `fotella-catalog`; every value crosses the seam as a plain string or a seam type.

| Item | Defined in | Owned by | Rule |
|---|---|---|---|
| `trait MetadataStore` | `crates/fotella-ui/src/metadata.rs` | UI defines, app implements (`SidecarMetadata`, `crates/fotella-app/src/metadata.rs`) | `Send + Sync + 'static`. Every method returns `Result<_, String>`. |
| `PhotoMeta` | UI | UI reads, app fills | `star`, `caption`, `keywords`, `hidden` from the sidecar on disk; `capture: Option<CaptureDate>` from the index row, because the derived value exists only in the projection. |
| `CaptureDate { value, source }` | UI | app fills | `value` is always the canonical form of section 2. `source` is `CaptureSource::{Exif, Fotella, Mtime}`, mapping one to one to `photos.capture_date_source`. |
| `MetaField` | UI | UI picks | `Star`, `Caption`, `Keywords`, `Hidden`, `CaptureDate`. |
| `load(photo)` | UI | app runs the read | Fresh from disk for the four sidecar fields, no cache. `capture` is the index row's value and source, `None` when the photo has no row. |
| `save(photo, field, meta)` | UI | app owns the write | Partial update: writes the one key for `field`, publishes the sidecar durably, reprojects the one row. Not used for `CaptureDate`; the app refuses it with a reason. |
| `set_capture_date(photo, text)` | UI | app owns the write and the normalising | `text` is raw user input. The app normalises it (section 2); an unparseable value is refused with the reason and zero writes. On success it writes the override, reprojects, and returns the stored `CaptureDate` (source `Fotella`). |
| `clear(photo, field)` | UI | app owns the write | Section 3. Returns the reloaded `PhotoMeta`. |
| `matching(filter)` | UI | app runs the query | Star and hidden filters through `Query`. `None` means no index. |
| Refusals | | app reports, UI shows | The app returns `Err(reason)` naming the photo and the cause; the UI shows the reason in the status line and changes no state. `NoMetadata` refuses every write with "metadata is not stored in this session". |
| Default methods | UI | | `set_capture_date` and `clear` have default bodies that refuse, so a store without dates still compiles. |

The library order is the app's: at launch the app orders each folder's photos by `SortKey::CaptureDate` through `SidecarMetadata::query` (capture date ascending, undated last, then path). Folders keep their newest-mtime date and order, because turning a canonical string back into a `SystemTime` would be a second date parser. If the query fails the app reports it and falls back to file name order. The UI shows entries in the order it is handed.

## 2. The capture-date normaliser

One function produces the canonical form: `fotella_catalog::normalise_capture_date(raw: &str) -> Option<String>` in `crates/fotella-catalog/src/timestamp.rs`. The mtime path uses its sibling `capture_date_from_unix(secs: i64) -> Option<String>` in the same file. No other place formats a capture date.

Canonical output: `YYYY-MM-DDTHH:MM:SS`, 19 ASCII characters, zero padded. It sorts lexicographically in time order, which `query`'s `ORDER BY p.capture_date` relies on.

Accepted input, after trimming ASCII whitespace and trailing NUL bytes:

| Form | Example | Origin |
|---|---|---|
| `YYYY:MM:DD HH:MM:SS` | `2019:05:05 10:00:00` | EXIF `DateTimeOriginal` raw ASCII |
| `YYYY-MM-DDTHH:MM:SS` | `2019-05-05T10:00:00` | canonical, the sidecar key |
| `YYYY-MM-DD HH:MM:SS` | `2019-05-05 10:00:00` | user input |
| `YYYY-MM-DD HH:MM` or `YYYY-MM-DDTHH:MM` | `2019-05-05 10:00` | user input, seconds become `00` |
| `YYYY-MM-DD` | `2019-05-05` | user input, time becomes `00:00:00` |

Rejected: mixed date separators, any other separator, fractional seconds, a time zone suffix, year `0000` (the camera zero date `0000:00:00 00:00:00`), month outside 1 to 12, a day past the month's end (leap years by the Gregorian rule), hour above 23, minute or second above 59, and anything else. A rejected value is never stored and never guessed at.

| Caller | Behaviour |
|---|---|
| Derivation (`fotella-app`) | EXIF `DateTimeOriginal`, primary IFD, normalised: source `exif`. Absent or rejected: the file's modification time through `capture_date_from_unix`, in UTC: source `mtime`. File unreadable: no derived date. |
| Display (`thumbs.rs` `photo_info`, the "Taken" row) | The normalised value. A rejected value shows no row. |
| Sidecar write (`write_metadata`) | Normalises the override; a rejected value is `EditError::Parse` before any key is set. |
| Sidecar read (`read_metadata`) | An empty value reads as absent. A non-empty value is normalised (repaired to canonical in memory, the bytes are not rewritten); a rejected value is `EditError::Parse`, the same rule as a bad bool or GPS pair. |

The mtime fallback is UTC because EXIF time is zoneless wall-clock time and a local-time mtime would sort differently on two machines. A photo whose date comes from mtime can therefore sit a few hours off its true wall-clock time; Adjust Date is the fix.

## 3. Clear against partial update

The authority table names the capture date "authoritative only when the Fotella override key exists". Clear therefore removes the key; it does not write an empty value.

| Operation | Sidecar | Index |
|---|---|---|
| Partial update (`write_metadata`, `save`, `set_capture_date`) | Writes each `Some` field. A `None` field leaves its key exactly as found. | The row is reprojected whole from the sidecar just read. |
| Clear (`clear_metadata`, `clear`) | Removes the named keys from `[fotella.meta:<file>]`. The `<key>.seed` sibling stays, so a seeded value never comes back. Every other key and section rides through byte-exact. Clearing an absent key changes nothing and publishes nothing. | The row is reprojected whole. An absent override projects the derived value with its source, `exif` or `mtime`. |
| Projection (`project_metadata`) | Never writes. | Mirrors the sidecar: a `None` field is NULL or empty; an absent capture override takes the derived date. |

Both paths agree because the projection is always computed from the sidecar after the write, never from the change that was asked for.

## 4. The album record

Added 2026-11-03 in Phase 2 increment 4. Sections 1 to 3 are unchanged. Album membership was already frozen as a per-photo field (authority table row `albums`: the sidecar key `albums` holds an escaped comma list of opaque tokens, projected to `album_members(photo_id, album)`, sidecar wins). What this section freezes is where a Fotella-created album's own title and description live. The record is not a per-photo field, so it is not a row of `AUTHORITY_TABLE` and that table keeps nine rows.

| Item | Rule |
|---|---|
| Location | One file per library, `fotella-albums.ini`, beside the catalog database (`index_path.with_file_name("fotella-albums.ini")` in `crates/fotella-app/src/main.rs`). Not in a folder sidecar, because an album spans folders and a per-folder copy would fork the title. |
| Format | The lossless INI the folder sidecar uses. One section per album, `[fotella.album:<token>]`, with keys `title` and `description`, each encoded with the sidecar's text escaping (`encode_text` and `decode_text`). Unknown sections and keys ride through byte-exact. |
| Key | The token. A Fotella token is `fa-` plus 16 lowercase hex characters from a blake3 hash over the title, the description, the time, the process id and a counter, regenerated on collision with a book token or an indexed token. Tokens are opaque and are never derived from the title, so a rename never touches a photo. |
| Authority | The book is authoritative for title and description. The sidecar stays authoritative for membership. A title is trimmed and must be non-empty; an empty title is refused with zero writes. |
| Index projection | None, and no schema change (`SCHEMA_VERSION` stays 2). The app reads the book fresh on every call and resolves a title match to tokens before the query (`Query.text_albums`). |
| Write path | The same durable publish as the folder sidecar (`crate::sidecar::publish`). Membership changes go through the partial update of section 3 with the full new `albums` list, then the row is reprojected. Adding a present token or removing an absent one writes nothing. The legacy INI is never opened for write. |
| Backup path | The application data directory that holds the catalog database. There is no in-folder copy. |
| Recovery path | Membership never depends on the book: it is rebuilt from the sidecars like every other authoritative field. A lost or absent book means every indexed token still lists as an album, with the token as its title and an empty description, until it is titled again (`describe_album` on an untitled indexed token creates its record). An unreadable book is refused untouched: every album read and write returns the reason naming the file. |
| Legacy | The legacy app's album sections (`[.album:<token>]` with `name=`, and `[album]`) are never read and never written. A legacy token seeded into `albums` lists under its token until Fotella titles it. |

### Seam additions in this increment

Additive only; every existing row of section 1 holds. Each method below has a default body, so a store without albums still compiles.

| Item | Rule |
|---|---|
| `AlbumInfo { token, title, description, members }` | `title` is the record title or the token; `members` is the indexed member count. |
| `SearchQuery { text, album, filter }` and `search(query)` | One search over caption, keywords, file name and album title, narrowed to one album's members when `album` is set and by the star and hidden filter. `None` means no index; the gallery then falls back to its own file-name match. |
| `albums()`, `create_album`, `describe_album`, `add_to_album`, `remove_from_album` | The app owns every write and refuses with the reason; the UI holds only what the store returns. |
| `capture_order()` | Every indexed photo in capture-date order. After a successful Adjust Date or its revert, the gallery re-sorts the open grid within each folder to this order through a per-entry display rank; per-photo state follows the photo, and folders keep their order and bounds. `None` or a refusal keeps the order. |

Still open: folders sort by their newest file modified time, not by capture date. That is a separate defect and is not changed here.

## 5. The move and the clipboard

Added 2026-11-03 in Phase 2 increment 5. Sections 1 to 4 are unchanged. The in-app move follows section 4 of the authority contract (`docs/2026-11-01-phase-2-authority-and-migration.md`); this section freezes the store method that carries it out, the copy, and the UI's part.

| Item | Rule |
|---|---|
| Sections that travel with a move | Every per-file kind in the folder's `.fotella.ini`: `fotella.edit:<file>` (with its `raw.*` develop keys and `export_metadata`), `fotella.undo:<file>`, `fotella.redo:<file>`, `fotella.meta:<file>` (with its `<key>.seed` siblings). The pre-rename `grainfold.{edit,undo,redo}:` spellings travel too and are written under the current prefix. This is `MOVED_KINDS` in `crates/fotella-edit/src/sidecar.rs`. The album book (section 4) is per library and does not move. The legacy INI is never written: a moved photo's legacy section stays where it was. |
| Sections that travel with a copy | `fotella.edit:<file>` and `fotella.meta:<file>` only (`copy_records`). Undo and redo are session history and a copy starts a new one. A copy is a new identity with its own index row; its albums membership comes with its meta section. |
| `move_photo(photo, folder) -> Result<PathBuf, String>` | Seam method with a refusing default. The app (`SidecarMetadata`) moves the photo into `folder` under the same file name and returns the new path. |
| `copy_photo(photo, folder) -> Result<PathBuf, String>` | The same shape. Copies the bytes with `create_new` and `sync_all`, publishes the destination sidecar if a section was carried, then adds and projects the new row. The source file, sidecar and row are untouched. |
| Refusals | Checked before any write, each with the reason and zero writes: the photo's own folder, a destination that is not a directory, a photo that is not a file, any entry already at the destination name, any record section for the name already in the destination sidecar (`RecordsExist`, records are never merged), a destination path already indexed, and (move only) a photo with no index row. There is no automatic rename on collision. |
| Move order | 1. the image file, by `hard_link` then `remove_file`, which never overwrites and refuses a cross-volume move with the OS error (no copy-then-delete fallback); 2. the destination `.fotella.ini`; 3. the source `.fotella.ini`; 4. the index row, by `move_path` keeping the row id, then reprojected from the destination sidecar. The destination sidecar is published before the source so a crash between them duplicates the records rather than losing them. A photo with no sections skips steps 2 and 3, and a source sidecar that does not exist is never created. |
| What the UI owns | An in-app clipboard, not the system clipboard: Cut and Copy capture the selection's paths and change nothing; Paste sends each photo in order to `move_photo` (Cut) or `copy_photo` (Copy) with the folder of the focused photo as the destination, stops at the first refusal and names how many succeeded. The grid follows the returned path. Cut clears the clipboard after a paste; Copy keeps it. Invert Selection selects every shown photo not selected, and focus lands on the first of the new selection. The UI never touches the file system or storage for these. |
| Not covered yet | Crash recovery. A failure or crash after step 1 leaves what was done in place, and the error names the step. Reconciling a half-done move across the four things above is Phase 2 increment 6. Moving a whole folder and the provenance of a moved photo's legacy section are also not covered. |

## 6. Recovery, the duplicate chip and the conflict badge

Added 2026-11-03 in Phase 2 increment 6. Sections 1 to 5 are unchanged. Ruling 9 of the increment plan defers the interactive merge surface out of 1.0; this section freezes what ships in its place, and the recovery that section 5 left open.

| Item | Rule |
|---|---|
| `duplicates() -> Result<Option<Vec<Vec<PathBuf>>>, String>` | Seam method with a default of `Ok(None)`. The app returns `CatalogIndex::exact_duplicates` as groups of two or more indexed paths that share an exact content hash. `None` means no index, and the gallery then offers no chip. Import-time dedupe is unchanged. |
| The duplicate chip | A toggle on the existing toolbar's Filters column, not a separate screen and not a new `MetaFilter` field. When on, the gallery intersects what it shows with the union of the store's groups. It writes nothing. |
| `conflicts(photos) -> Result<Vec<PathBuf>, String>` | Seam method with a default of an empty list. The app returns the photos among `photos` with any key that `classify` reports as `Provenance::Conflict`. Read-only: it never resolves, and the Fotella value stays authoritative, per the authority contract. |
| The conflict badge | A non-blocking line in the status bar, held beside the album status, naming how many shown photos are in conflict. It opens no dialog and blocks no action. There is no merge dialog in 1.0. |
| Fault seam | Test-only. The store routes every sidecar publish through `publish_with`, and fires a `MoveStep` hook after each move step completes: `File`, `DestSidecar`, `SrcSidecar`, `IndexRow`. An `Err` from the hook stops the move there, as a crash would, and the error names the step. |
| `recover_move(photo, folder) -> Result<PathBuf, String>` | Caller-invoked with the original move's arguments. It inspects the image file, the destination sidecar, the source sidecar and the index row, finishes whichever of the four is undone, in the move's order, and returns the new path. A second call with the same arguments changes no byte and no row. It never overwrites, never merges records into a destination section that differs from the source's, and refuses with the reason, changing nothing, when: the file is at neither path; the move never started (the file is only at the source, so the caller uses `move_photo`); the file is at both paths with different bytes (equal bytes remove the old name); the records differ between the two sidecars; or the index row is at both paths or at neither. Detecting a half-done move library-wide, without its arguments, is Phase 3 journal work. |
| The grid after a move or copy | The thumbnail loader is given the entry's new path, so a moved or copied photo loads like any other. A capture-date re-sort groups entries by the folder each one is in now, not by the folder index ranges the grid was built with. |
