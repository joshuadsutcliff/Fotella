# Phase 2 increment 2 ledger

Phase 2 increment 2 ran on 2026-11-03. It closes the package rows stars and filter, captions, tags, and hidden state (vault `Areas/Work/Projects/Fotella/Prep/2026-10-31-Phase-2-Work-Package.md:15`, plan `Areas/Work/Projects/Fotella/Prep/2026-11-03-Phase-2-and-3-Increment-Plan.md:30`). It wires the sidecar, the index and the library together for those four fields.

## Seat override

The Codex seat is barred until the weekly reset at 2026-11-04 00:19 MST (plan `:16`). Claude Code carried both halves and took the Codex-owned paths `crates/fotella-ui/src/**`, `crates/fotella-app/src/{main,lib,raw,metadata}.rs`, `crates/fotella-app/tests/catalog_metadata_roundtrip.rs` and `crates/fotella-app/tests/phase0_integrity_e2e.rs` (one `Config` field). Claude Code was the only writer on every file; where a second worker touched a file (the acceptance test, the app metadata module and shell.rs), it ran after the first had finished, never concurrently. The app half was built in a separate worktree, so the two halves never compiled each other mid-edit.

## What landed

- `crates/fotella-app/src/metadata.rs`: `SidecarMetadata` (`:36`), `project_all` (`:108`), `write` (`:167`), `impl MetadataStore for SidecarMetadata` (`:193`).
- `crates/fotella-app/src/main.rs`: the `project_all` call (`:293`) and the `metadata:` config field (`:312`).
- `crates/fotella-ui/src/metadata.rs:53`: `trait MetadataStore`.
- `crates/fotella-ui/src/gallery/meta.rs`: `toggle_star` (`:121`), `toggle_hidden` (`:125`), `apply_meta_filter` (`:150`), `save_caption` (`:215`), `add_keywords` (`:232`), `remove_keyword` (`:253`).
- `crates/fotella-ui/src/gallery/shell.rs`: "Show Starred Only" (`:488`) and "Show Hidden Photos" (`:493`).
- `crates/fotella-ui/src/gallery/edit_screen.rs`: `caption_row` (`:1427`, used at `:317`).
- `crates/fotella-ui/src/gallery.rs`: the `admitted` check in `refilter` (`:2245`, field at `:1423`).
- `crates/fotella-app/tests/catalog_metadata_roundtrip.rs:522`: `stars_captions_keywords_hidden_through_the_app_store`.
- Eight new gallery tests in `crates/fotella-ui/src/gallery.rs:11441-11589`, from `the_star_toggles_on_the_selection_and_saves_each_way` to `no_metadata_loads_defaults_and_refuses_saves`.

Catalog side: no catalog file changed. The projections in the authority table (`docs/2026-11-01-phase-2-authority-and-migration.md:31-34`: `photos.star`, `photos.caption`, `photo_keywords`, `photos.hidden`) and the query paths (`Query.starred_only`, `HiddenFilter`, `Query.keyword`, text search over caption and keywords) already existed from increment 1. They sit in `crates/fotella-catalog/src/index.rs`: `project_metadata` (`:386`), `pub fn query` (`:448`), and the v2 migration DDL for `star` (`:833`) and `photo_keywords` (`:843`). What was missing was a production caller of `project_metadata`; filters would have run against NULLs. `SidecarMetadata::project_all` at startup fixes that.

## Decisions taken this round

- A save writes only the one touched key, so an untouched field stays Unset and can still be seeded.
- Every write is read-modify-write from disk with no cache. A non-UTF-8 sidecar is refused with zero writes; otherwise the write is published durably and the one row is reprojected. This interleaves with the edit store, which also re-reads bytes at save.
- The legacy INI file name is a constructor argument. Production passes none, so the app makes no startup writes. The courtesy read runs only in the test, with the `.legacy.ini` placeholder.
- Per-photo and per-folder projection failures are reported as refusals, and the pass continues.
- Derived capture date and GPS are passed as none. EXIF is P2-I3.
- Gallery filtering reuses the search's shown subset, so folder grouping holds. Multi-selection star or hide sets all on unless all are already on, then all off.

## Verification

Run on the macOS host (macos-build-host) on 2026-11-03, in this order.

- `cargo test -p fotella-app --test catalog_metadata_roundtrip`: `test result: ok. 7 passed; 0 failed`, exit 0.
- `cargo test --workspace`: 79 test result lines, 810 passed, 0 failed, 9 ignored, exit 0.
- `cargo clippy --workspace --all-targets -- -D warnings`: exit 0. The only warning is the existing future-incompatibility notice for `block v0.1.6`.
- The six increment 1 tests are unchanged.

## Commit

`00318d7` (re-derive the long form with `git rev-parse 00318d7`), pushed to origin main, `[skip ci]`. After the push, `git log --oneline -1` read `00318d7 p2i2: stars, captions, keywords and hidden state through the sidecar, the index and the library [skip ci]`, `git status --short` read empty, and `git rev-list --left-right --count HEAD...origin/main` read `0 0`. This ledger is committed separately, because a ledger cannot name the commit that contains it.

## Left open

- No app run. The surfaces are verified by unit tests only.
- The production courtesy read has no configured legacy file name.
- P2-I3 must feed derived EXIF capture date into `project_all`.
- The provenance-after-move rule from increment 1 is still open.
- Edit > Copy Text and Paste Text stay disabled.
- `cargo fmt --all -- --check` still fails from increment 1. These files were not formatted, to keep the diff inside the increment.
- Linux and Windows not run, hosted CI not run.
