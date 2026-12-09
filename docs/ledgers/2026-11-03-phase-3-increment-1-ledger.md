# Phase 3 increment 1 ledger

P3-I1 ran on 2026-11-03. It builds the import engine and its journal store against the frozen contract `docs/2026-11-03-phase-3-import-journal-and-importstate-contract.md`, governed by rulings 5 and 7 of `Areas/Work/Projects/Fotella/Prep/2026-11-03-Phase-2-and-3-Increment-Plan.md`.

## Seat override

The Codex seat is barred until 2026-11-04 00:19 MST. Claude Code therefore carried the Codex-owned paths `crates/fotella-app/src/import.rs`, its `lib.rs` line and `crates/fotella-app/tests/import_crash_resume.rs`, and both commits record it. The conductor wrote the contract amendment. Two opus workers ran in sequence on disjoint files: wave 1 did the platform calls and the store, wave 2 did the engine and the acceptance test. A sonnet worker wrote this ledger.

## What landed

- Contract amendment `b0a2c9e`: section 4's `recover()` row now says recover is implemented by the engine, `fotella-app` `import::Importer::recover`, because it copies, renames, syncs and commits to the catalog. Section 15 names the P3-I1 homes. No other row changed, and no third section-14 requirement was found.
- `crates/fotella-core/src/durable.rs`: `flush_file` (`sync_all` at :21, then macOS `F_FULLFSYNC` at :25), `sync_dir` (`F_FULLFSYNC` at :49, fsync at :54), `sync_parent`, `file_key` (dev plus inode, 16 bytes), `is_two_second_volume`, `stat_source`, the `VerifyRead` trait and `UncachedRead` (macOS `F_NOCACHE` at :258, Linux `POSIX_FADV_DONTNEED` at :269, Windows `FILE_FLAG_NO_BUFFERING` with 4096-aligned reads), and 4 tests. `fotella-core` gains a `blake3 =1.8.7` pure edge, no new crate, and Cargo.lock changes by one line.
- `crates/fotella-catalog/src/journal.rs`: `ImportJournal` and `StoreError` per contract sections 4 and 5, `sync_data` after each append (:328), the torn-tail truncation before the first append (:314), and 12 tests in `crates/fotella-catalog/tests/journal_store.rs`.
- `crates/fotella-app/src/import.rs`: `Importer::run`, `erase`, `recover`. Every intent is durable and the shoot sealed before any byte copies. Then staging `flush_file` (:507) and the staged append, `rename_no_replace` (:539), and `sync_parent` (:553) before `advance(Published)` (:562), so the file and its parent are synced before the journal advances (ruling 5). Verification reads through `self.verify.len_and_blake3` (:576), the `UncachedRead` seam (ruling 7). A mismatch removes the destination only when its file key equals the published key (:584 to :587). Sidecar, index upsert plus `record_hash`, and membership come before the cataloged append. Erase is gated on `shoot_erase_eligible` and an erase request, with the source parent synced after unlink (:741).
- `crates/fotella-app/tests/import_crash_resume.rs`, the roundtrip section, 6 tests: commit order step by step, finished shoot cataloged then erased, recover converges over a finished shoot (two passes, journal bytes unchanged), the falsification, the verify seam called once per entry, and destination collision. No crash injection.
- Falsification (ruling 7, R2): `import_on_disk_mutation_after_publish_fails_verify_and_blocks_erase` flips one byte of the published destination in place, then flushes. Entry 0 ends `failed(verify_mismatch)`, the destination is removed by file key, the source survives byte for byte, `erase_eligible` is false, `erase()` reports blocked, and the other two entries reach cataloged. It passed.

## Decisions taken this round

- `recover` lives in the engine, by contract amendment `b0a2c9e`.
- Library membership, until root persistence in P3-I3: the index row is present, its path is under the plan's root directory, and its content hash is recorded. `recover` has no plan, so it skips the under-root check.
- `ShootId`: blake3 over time nanos, pid, an atomic counter and a stack address, first 8 bytes; `create_new` with 8 bounded retries. No new crate.
- The sidecar is published through `SidecarMetadata::write` with an empty `DurableMetadata` (the idempotent partial update), then `project_all` for the new row.
- `Importer::new` takes a `CatalogIndex` as a second connection to the catalog database, because `SidecarMetadata` keeps its index private. `main.rs` uses the same pattern.
- The engine module is declared in `fotella-app` `lib.rs` only, not `main.rs`, since the binary uses none of it yet.
- The observer seam observes only and cannot inject a fault.
- The store refuses an intent that leaves an entry gap, and refuses intents after seal even when identical.

## Verification

Run on macos-build-host on 2026-11-03 by the conductor, sequential, against the committed bytes, with no concurrent cargo.

- `cargo test -p fotella-app --test import_crash_resume`: `ok. 6 passed; 0 failed`, exit 0.
- `cargo test -p fotella-app --test catalog_metadata_roundtrip`: `ok. 22 passed; 0 failed`, exit 0.
- `cargo test --workspace`: 82 result lines, 948 passed, 0 failed, 9 ignored, exit 0. That is 926 from P3-I0 plus 6 `import_crash_resume`, 12 `journal_store` and 4 `durable` tests. Run detached with an exit marker.
- `cargo clippy --workspace --all-targets -- -D warnings`: exit 0. The only warning is the existing `block v0.1.6` notice.
- `cargo fmt --all -- --check`: exit 0.
- No test was weakened.

## Commits

`b0a2c9e` is the contract amendment, with 1 file. `eee5c7c` is the engine, store and acceptance test, with 10 files. Each carries `[skip ci]` and was pushed. After the push, `git log --oneline -4` read `eee5c7c`, `b0a2c9e`, `21228ee`, `b93f0a8`. `git status --short` was empty, and `git rev-list --left-right --count HEAD...origin/main` read `0 0`. This ledger is committed separately.

## Left open

- Duplicate detection (intent to duplicate, staged to duplicate) is deferred. The engine never emits duplicate.
- The Linux branches of `durable.rs` were never compiled here. The Windows branches only type-check: the conductor re-ran `cargo check -p fotella-core --target x86_64-pc-windows-msvc` and it finished with exit 0, but `fotella-catalog` for that target stopped at the `libsqlite3-sys` C build on this Mac, and nothing Windows ran. Cross-OS runs wait for phase close.
- Recovery paths other than convergence are untested until the P3-I2 fault matrix. The torn-header repair in the store cannot be reached through the API and has no test.
- A public index accessor on `SidecarMetadata` would retire the second connection.
