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
