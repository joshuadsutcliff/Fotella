# Phase 2 increment 4 ledger

Phase 2 increment 4 ran on 2026-11-03. It closes two package rows, expanded search and virtual albums, and carries over one item from increment 3: setting a capture date now re-sorts the open grid. The plan is `Areas/Work/Projects/Fotella/Prep/2026-11-03-Phase-2-and-3-Increment-Plan.md`, ruling 1. The contract is `docs/2026-11-03-phase-2-seam-and-timestamp-contract.md`. Its sections 1 to 3 are unchanged, and this increment adds section 4.

## Seat override

The Codex seat is barred until 2026-11-04 00:19 MST. Claude Code carried both halves, including the Codex-owned paths `crates/fotella-ui/src/**` and `crates/fotella-app/src/**`, and recorded the override in the work commit message. Workers held disjoint files, one writer per file. Round 1: a sonnet worker took the seam and `Query`. Round 2, in parallel: a sonnet worker took the app and the roundtrip test, and an opus worker took the gallery; a follow-up to that worker enabled the album commands and added the dialog key guard.

## Search surface found before the change

`Query.text` matched file name, caption and keywords, but no album (`index.rs`, the `rows.retain`). The store's `matching` passed only star and hidden. The gallery searched locally on file name and on the display caption, which is the file name and not the sidecar caption. Its tooltip said keywords and albums were not searched. Album titles had no storage. The legacy `[.album:<token>] name=` sections appeared only as preserved test data.

## What landed

- `crates/fotella-ui/src/metadata.rs`:
  - `AlbumInfo` (`:105`) and `SearchQuery` (`:114`).
  - Seven seam methods with refusing defaults, starting at `search` (`:143`).
- `crates/fotella-catalog/src/index.rs:1041`: `Query.text_albums` widens the text match to members of albums whose title matched.
- `crates/fotella-app/src/albums.rs`: `AlbumBook` (`:46`), `create` (`:136`) and `describe` (`:163`). Records are `[fotella.album:<token>]` sections in `fotella-albums.ini`, which sits beside the index database. Tokens are `fa-` plus 16 hex characters.
- `crates/fotella-app/src/metadata.rs`: `with_album_book` (`:82`), `change_membership` (`:261`) on the keywords partial-update path, `search` (`:346`), the trait `capture_order` (`:375`) and `albums` (`:379`); `main.rs` wires the book.
- `crates/fotella-ui/src/gallery/albums.rs`: `ask_search` (`:36`), `pick_album` (`:88`), `album_membership` (`:158`), `resort` (`:201`) and `album_panel` (`:276`).
- `crates/fotella-ui/src/gallery.rs`: the per-entry display `rank` (`:1413`), with `pos_of` (`:2282`) and `refilter` (`:2289`). `properties.rs:97,134` resort after a date set and after a revert. `commands.rs:379` enables New Album.
- Tests:
  - Roundtrip: `album_title_survives_restart` (`:870`), `album_membership_survives_a_move` (`:931`) and `search_by_caption_keyword_file_name_and_album` (`:994`), each driven through `SidecarMetadata`.
  - Ten gallery tests, `gallery.rs:12183-12358`.
  - Unit tests in `albums.rs`, the seam and `index.rs`.

## Decisions taken this round

- An album's title and description live in one library file, `fotella-albums.ini`, beside the catalog database. They are not stored per folder, because an album spans folders and a per-folder copy would fork the title.
- The book has no index projection and the schema does not change; `SCHEMA_VERSION` stays 2. The app reads the book fresh on each call and resolves title matches to tokens before running the query.
- Membership stays per photo in the sidecar, so a lost book loses only titles. Every indexed token still lists as an album, titled by its token, and it can be titled again.
- The legacy app's album sections are never read or written. The search test asserts that the legacy name "Trip" finds nothing.
- The re-sort uses a display rank and permutes no per-photo vector, so selection, thumbnails and held metadata follow the photo.

## Verification

Run on macos-build-host on 2026-11-03 by the conductor, on the bytes that were committed.

- `cargo test -p fotella-app --test catalog_metadata_roundtrip`: `test result: ok. 11 passed; 0 failed`, exit 0. The 8 earlier tests are unchanged.
- `cargo test --workspace`: 79 result lines, summing to 865 passed, 0 failed and 9 ignored, exit 0. The first attempt was stopped by the background time limit inside the existing `hundred_megapixel_image_stays_within_budget` test, on a loaded host. It did not fail, and the rerun passed.
- `cargo clippy --workspace --all-targets -- -D warnings`: exit 0 on the first run. The only warning is the existing `block v0.1.6` future-incompatibility notice.
- `cargo fmt --all -- --check`: exit 0.
- The one existing test that changed is `the_keyboard_walks_the_menus_and_skips_disabled_items`. Two assertions were replaced in place: the expected enabled File labels became the three-item list New Album, Keep Metadata on Export and Exit, and the Up-wraps-to-the-bottom cursor moved from the second live item to the third. Two assertions were added for the extra Down and Up steps through the third item. Coverage is intact.

## Commits

`7b4d6e6` is the work, and `e61a267` is the contract. Both carry `[skip ci]` and are pushed. After the push, `git log --oneline -4` read `e61a267`, `7b4d6e6`, `022b7f7`, `052dae0`, `git status --short` was empty, and `git rev-list --left-right --count HEAD...origin/main` read `0 0`. This ledger is committed separately.

## Left open

- Folders still sort by their newest file modified time, not by capture date. This is a separate defect, recorded here and not fixed.
- No app run. Search, albums and the re-sort are verified by tests only.
- Moving a photo is not yet done through the app store. The move test uses the increment 1 sequence (`move_records`, then `move_path`), which belongs to P2-I5.
- The album book has no in-folder copy. Its backup is the application data directory.
- Carried over from increment 3, still open: the production courtesy read still has no legacy file name, GPS is not derived from EXIF, the provenance-after-move rule is unresolved, and Linux, Windows and hosted CI have not been run. Courtesy read closed 2026-11-03 by ruling: deferred to 1.x, the production value stays None.
