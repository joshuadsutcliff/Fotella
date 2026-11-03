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
