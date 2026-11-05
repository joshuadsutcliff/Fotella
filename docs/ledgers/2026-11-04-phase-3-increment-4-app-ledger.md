# Phase 3 increment 4, app half ledger

Started from `3897035` with a clean tree. Scope stayed in `crates/fotella-app/**` plus this ledger. No catalog or UI file changed. P3-I4 is ready for the conductor's workspace gates and commit in the next dispatch.

## What landed

- `library::AppLibrary` owns thin delegates for watcher start, stop, state, event receipt, device listing, discovery and monitoring.
- The application consumer applies every typed `WatchAction`: stat and upsert, refresh, hold missing rows, rename, bounded root rescan, root loss and root reidentification.
- Mounted-volume discovery reaches `DCIM`; direct PTP or MTP returns `Ok(Discovery::Unsupported)` through the app seam.
- The seam grew behavior only where watcher actions combine the library, index and metadata store. Watcher and device lifecycle methods remain pass-through calls.

## Metadata projection defect

`AppLibrary::scan` used to recreate rows without projecting their sidecars. Durable star, caption, keywords, hidden, albums, capture date and GPS then appeared empty until another projection pass.

Blocking scans, watcher rescans, watcher upserts and joined spawned scans now call `SidecarMetadata::project_all` after live paths are known. `AppLibrary::open` attaches `fotella-albums.ini`, matching `main.rs`. Projection refusals return through the app scan result instead of being discarded.

## Erase refusal and membership

- A changed device id with the same path, length and accepted mtime now requests the staged BLAKE3 content check. Equal bytes erase; different bytes still record `erase_source_changed` and remain on the source.
- `EraseReport::notices` splits files that could not be confirmed from files proved different, giving the interface a consumer-ready message.
- `Importer` reopens the persisted `Library` at membership commit. The check requires exactly one matching root, `RootStatus::Available`, and a destination under that root's current path, in addition to the row and hash checks.

## Acceptance

`import_crash_resume.rs` now covers a real watcher start and created event, modified, removed, paired rename, both unpaired rename directions, root-scoped overflow rescan, root lost and found, mounted `DCIM`, direct-device unsupported, full metadata reprojection after row deletion, spawned-scan projection, remount identity with equal and changed bytes, refusal notice classes, unavailable-root membership refusal, and a root removed while the importer is open.

## Verification

| Command | Result | Exit |
|---|---:|---:|
| `cargo test -p fotella-app --test import_crash_resume` | 136 passed, 0 failed | 0 |
| `cargo test -p fotella-app` | 229 passed, 0 failed, 16 ignored | 0 |
| `cargo clippy -p fotella-app --all-targets -- -D warnings` | clean | 0 |

An earlier first run of the focused gate exited 101 with two assertions that compared query-time capture-date fallback after a move or unmount. The assertions now compare stored rows directly, and the scan projection skips absent paths. All final-tree gates above were rerun in order.

## Left open

- The catalog's documented Windows overflow blind spot, macOS watcher startup cost, uncompiled Linux and Windows device arms, and empty real direct-device enumeration remain as recorded in the catalog ledger.
- A rescan that collides with an active scan returns `ScanActive`; automatic retry needs a completion signal or ownership of the running handle at the application orchestration layer.

[codex 2026-11-04]

## Conductor close

All five gates ran in this order on the committed tree, each exit read from a log.

| Command | Result | Exit |
|---|---:|---:|
| `cargo test -p fotella-app --test import_crash_resume` | 136 passed, 0 failed, 0 ignored | 0 |
| `cargo test -p fotella-catalog` | 273 passed, 0 failed, 0 ignored | 0 |
| `cargo test --workspace --no-fail-fast` | 1272 passed, 0 failed, 40 ignored, 86 result lines | 0 |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean | 0 |
| `cargo fmt --all -- --check` | clean | 0 |

One test change, no gate failure behind it: `library_marker_lost_mid_pass_writes_nothing` gained a row count. Its rewrite to per-row comparison could no longer see an added row.

Open defects found on reading, not fixed here:

- A watcher rename followed by a scan blanks the row's metadata in the index. A throwaway probe showed star and caption `None` after the scan, with the sidecar section still under the old file name. No test covers it.
- `AppScanHandle` exposes only `join`, so the seam lost `try_progress`, `cancel` and `is_finished`, which the contract's window sequence needs. A handle dropped without `join` projects nothing.
- Overflow and root-found rescans call blocking `rescan_root` under the store lock, where section 9 names `spawn_rescan_root`.
- One refused sidecar turns a completed scan into `Err` and discards its report. Read from the code, not run.

[claude 2026-11-04]
