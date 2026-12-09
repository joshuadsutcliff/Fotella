# Phase 2 increment 1 ledger

Phase 2 increment 1 ran on 2026-11-01. Package: catalog and durable metadata (vault `Areas/Work/Projects/Fotella/Prep/2026-10-31-Phase-2-Work-Package.md`). The package risk line (`:50`) blocks acceptance until the authority table and the migration contract exist, so this increment builds those two and the smallest slice that can be tested against them. Extraction rows come from the 2026-11-01 inventory (`Areas/Work/Projects/Fotella/Prep/2026-11-01-Source-Readings-Artcraft-and-Face-Models.md`); every row used here is behaviour reference only, and no code was copied from PhotoCraft or LightCraft.

## Seat override

The Codex seat was barred this round. Hermes sampled the weekly sink at seven_day 90 at 2026-11-01 13:12 MST (`~/.claude/enforcement/codex/state/codex-usage.json`), and nothing spawns on that seat until the weekly reset at 2026-11-04 00:19 MST. Claude Code therefore took the Codex-owned path `crates/fotella-app/tests/catalog_metadata_roundtrip.rs` (package `:24`). No other Codex-owned file was edited: nothing under `crates/fotella-ui/src/**` and none of `crates/fotella-app/src/{main,lib,edits,sidecar}.rs`.

## What landed

- `docs/2026-11-01-phase-2-authority-and-migration.md`: the authority and provenance table, identity across moves, the migration contract with its decision table, the sidecar write policy and hashing.
- `crates/fotella-catalog/src/authority.rs` (new): `AUTHORITY_TABLE`, `rule`, the `fotella.meta:<file>` key constants, the legacy courtesy keys, `SEEDABLE_KEYS`, `OWNED_META_KEYS`, the value codec, `DurableMetadata`, `Provenance`, `seed_as_fotella` and `classify`.
- `crates/fotella-catalog/src/index.rs`: the `PRAGMA user_version` contract (`SCHEMA_VERSION = 2`, `STEPS`, `migrate_with` in one transaction, a read-only probe before any write, `open_with_steps` and `schema_steps` as the test seam), the metadata projection, `query`, `move_path`, `relink_scanned`, the bounded hashing queue (`pending_hashes`, `record_hash`, `hash_pending`) and `exact_duplicates`. The `CREATE TABLE IF NOT EXISTS` plus ad-hoc column path is gone.
- `crates/fotella-catalog/src/error.rs`: `SchemaTooNew`, `SchemaUnusable`, `PathAlreadyIndexed`.
- `crates/fotella-catalog/src/hash.rs` (new): streaming blake3 `ContentHash`, `hash_reader`, `hash_file`, `hash_bytes`.
- `crates/fotella-catalog/src/ini.rs`: `LosslessIni::parse_bytes`.
- `crates/fotella-catalog/Cargo.toml`: `blake3 =1.8.7`, `default-features = false, features = ["pure"]`.
- `crates/fotella-edit/src/sidecar.rs`: `read_metadata`, `seed_metadata_from_legacy`, `write_metadata`, `move_records`, `move_records_within`; `error.rs` gains `RecordsExist`; `lib.rs` re-exports them.
- `crates/fotella-app/tests/catalog_metadata_roundtrip.rs`: six tests (courtesy import, restart, edit every field, search, filter and sort, move and reopen with the legacy INI byte-identical after every write and after the move; future schema refused without mutation; interrupted migration; sidecar and index disagreement; equal bytes with distinct identities; unreadable sidecar refused untouched).
- `docs/licence-gates.md` gate 15: the blake3 closure licences, read from the published crates.

## Decisions taken this round

- Version 0: a brand-new SQLite file and the pre-contract index both read `user_version` 0. Version 0 with the known `photos` table is the one legacy shape, upgraded by step 1; version 0 with an empty schema is fresh; version 0 with any other content is refused as unusable. After open the version must equal `SCHEMA_VERSION`.
- The newer-version refusal runs on a read-only connection before any pragma, because `journal_mode = WAL` rewrites the database header.
- Star is a yes or no flag matching the legacy key (`star=yes`), not a 0 to 5 rating.
- Capture date and GPS are derived from EXIF and become authoritative only through a Fotella override key (`capture_date`, `gps`). Content hash is index-only and never written to the sidecar.
- A seed from the legacy INI is recorded by `<key>.seed` and happens once (package `:45`).
- "Does not parse" means not valid UTF-8, because `LosslessIni::parse` keeps malformed lines losslessly. Fotella then refuses and writes nothing, and never writes a `.bak` (inventory `:102`).
- `photos.id` is stable across in-app moves and scan relinks, but not across an index rebuild; the sidecar's (folder, file name) pair carries identity across a rebuild.

## Deferred to the next increment

- The background thread that drives the bounded hashing batch. This round ships the synchronous bounded `hash_pending(limit)` call and the eager `hash_bytes` path.
- EXIF reading for derived capture date and GPS; the projection takes them as arguments.
- The two-writer conflict UI. The `Conflict` provenance state is detected; nothing asks the user yet.
- Provenance after a move needs a rule. The `<key>.seed` records travel with the sections, but the destination folder has no legacy INI, so `classify` sees no legacy value against a recorded seed and reports `LegacyChangedSinceSeed`, or `Conflict` once the user has edited, for every seeded field. The rule must either carry the observed legacy value with the move or treat an absent legacy file as unchanged.
- Cache rebuild, partial folder-move recovery, the legacy-writer-after-cutover conflict and undo-to-empty interleaved with metadata (package `:19`), and injected failed saves for metadata writes.
- Invert Selection, the albums and virtual albums surfaces, the Properties and EXIF surfaces, and all grid UI (Codex-assigned).
- Perceptual grouping and transactional import stay outside Phase 2 (package `:15`). Face and video work belong to 1.1.

## Verification

Run on the macOS host (macos-build-host) on 2026-11-01.

- `cargo clippy --workspace --all-targets -- -D warnings`. Outcome: `Finished`, exit 0. The only warning is the existing future-incompatibility notice for `block v0.1.6`.
- `cargo test -p fotella-catalog -p fotella-edit -p fotella-app --no-fail-fast`. Outcome: exit 0, every binary `test result: ok`; `catalog_metadata_roundtrip` 6 passed, `fotella-catalog` unit 33 passed, `fotella-edit` unit 15 passed, `phase0_integrity_e2e` 13 passed with 4 ignored as before.
- `cargo +1.95 build --workspace --all-targets --target-dir target-195`. Outcome: `Finished`, exit 0, with `cargo 1.95.0 (f2d3ce0bd 2026-03-21)`.
- `cargo deny --locked check bans licenses`. Outcome: `bans ok, licenses ok`.

Hosted CI: not run. Run 41353375075 at `e24b548` failed every OS job before any step, with the annotation "The job was not started because recent account payments have failed or your spending limit needs to be increased"; the run before it, 41336024646 at `c637d8a`, was green. The hosted legs are blocked on Josh's GitHub billing, not on the tree.

## Unverified

- `cargo fmt --all -- --check` fails on the six Rust files this round wrote (`authority.rs`, `hash.rs`, `index.rs`, `fotella-edit` `lib.rs` and `sidecar.rs`, and the acceptance test). Running rustfmt was not approved in this session, so the fix is one `cargo fmt --all` before the next acceptance run, whose fmt-check step will otherwise fail.
- The future-schema acceptance test makes its too-new file by editing the SQLite header bytes (`user_version` at offset 60, journal-mode bytes 18 and 19). That exercises the refusal, but not a file that a real newer Fotella wrote. The catalog unit test builds its too-new file through rusqlite.
- Windows and Linux were not run locally, and hosted CI could not start.
