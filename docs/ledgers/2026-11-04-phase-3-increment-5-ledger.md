# Phase 3 increment 5 ledger

Started from `5033199`. The plan gives this crate pair to the Codex seat. The Codex lane wrote part of this increment and was cut off by its usage limit before anything compiled. Claude completed it under the authorised seat override, because that seat was out of quota for hours. The workspace close is under Verification. Linux and Windows runs remain open.

## What landed

- **Folder Manager and tree.** Persisted roots with status, a real tree with parent folders, remove, clone pick, scan progress, and on screen what a scan skipped: unreadable descendants, nested libraries and refused sidecars.
- **Add Folder, Add File.** `rfd` pickers through the seam. Add File indexes a photo inside an available root. Window-first startup is below.
- **Guided Import.** Mounted-volume DCIM discovery, a journal-driven progress line per shoot, the explicit unsupported answer for a direct device as a capability, and a visible erase refusal.

## Kept from the Codex lane, and what it had wrong

Kept: the `rfd` pin, `lib.rs`, the `AppScanHandle` progress, finish and cancel methods, the shape of the gallery types and trait (fields changed), the messages and menu wiring, the panel layout, and the window-first direction of `main.rs`.

Completed or corrected:

- A failed scan join respawned the scan on every tick, and any refused sidecar caused one. `join_reporting` now returns refusals beside the report.
- A root added during a scan was never scanned, and a mutation during a scan got `ScanActive`. Mutations now stop the pass and the scan stays owed. `snapshot()` statted every row on the window's thread every 150 ms, and joined the sidecar projection there. Both moved to threads, and a snapshot is cached by revision.
- Every adopted batch closed the open photo and dropped the selection. Adoption now carries state by path, waits for an open photo or dialog, and runs about once a second while scanning.
- `window::frames` ran forever once a library existed. It now runs only while busy.
- A blocked erase never reached the panel, the panel offered erase on any eligible shoot even with nothing left to erase, and every Import requested erase. Import and "Import, then offer erase" are now separate buttons.
- The projection dropped capture-date order and used captions where the grid wants file names. A cancelled picker reported "Folder added", and a non-photo reported "Added".
- Import walked with the failing `scan`, so one bad card directory refused the card, on the window's thread. A corrupt library or refused start folder stopped the window opening. `Importer::recover` had no caller; it now runs once at startup.

## Decisions

- **One default library.** The default index is `library.sqlite`, not one per folder. The roots file lives beside the database, so per-folder databases shared one roots file and indexed every root into each. A test's database in the shared temp directory hit exactly this. Old `index-<tag>.sqlite` files are orphaned and rebuildable.
- **Add File outside a root is refused,** with a message saying to add the folder. A silent copy would surprise, and a row outside membership is what the brief forbids. A guided import lands in `Imported Photos` under the first available root.
- **Scripted and smoke runs are held until the first scan lands,** so they run the real startup with a deterministic order. **The first projection is read before the window opens:** it reads the index and stats rows without walking, so a session restore has its photo.
- **Dependency.** `rfd = "=0.17.2"`, default features, in `crates/fotella-app/Cargo.toml` only, consuming the contract section 16 sign-off. No `gtk3` in the tree. Its notice is added to `THIRD-PARTY-NOTICES.md`, as the sign-off requires.

## The startup change and the defect it closes

`main.rs` ran the legacy unbounded scan before the window, so the window blocked and an unreadable subdirectory failed the binary. The legacy call is removed. The window opens on the index, its first tick spawns the bounded scan, and rows arrive as found. Read back on the real binary: `--smoke` and an `--edit-script` run over a tree with a `chmod 000` subfolder both exit 0.

## Acceptance cases

The UI section of `import_crash_resume.rs` adds 12 through `LibraryController`. The six named: root added reaches the index, removed root loses rows and keeps files, mounted-volume import reaches journal and index, direct device unsupported, erase refusal visible, skipped directories on screen. Six more: root added during a scan, remove during a scan, Add File, refused sidecar with no respawn, unreadable library opens, absent and marker-missing status. `gallery.rs` adds 8 unit tests, including adoption by path and the held script.

## Existing assertions changed

- `scan_index_and_list_round_trip`: index count after a deleted file went from 2 to 1, because the library's complete pass prunes (contract section 17.4).
- `two_album_exports_add_no_photos_and_never_export_an_export`: the root marker is now expected beside the original and in the file count (contract section 8). Its database moved to its own directory, a setup change.

## Verification

All on the final tree, in order, exit 0: `cargo test -p fotella-app --test import_crash_resume` 148 passed, 0 failed; `cargo test -p fotella-app` 241 passed, 0 failed, 16 ignored; `cargo test -p fotella-ui` 218 passed, 0 failed; `cargo clippy -p fotella-app -p fotella-ui --all-targets -- -D warnings` clean; `cargo fmt --all -- --check` clean. The ignored `display_e2e` was also run by hand: 1 passed.

Workspace close, on `78f9cb4`, in order, nothing to fix: `cargo test -p fotella-app --test import_crash_resume` 148 passed, 0 failed, 0 ignored, exit 0; `cargo test -p fotella-catalog` 273 passed, 0 failed, 0 ignored, exit 0; `cargo test --workspace --no-fail-fast` 1292 passed, 0 failed, 40 ignored, 86 result lines, about 61 minutes, exit 0 (1272 at the I4 close plus this increment's 20); `cargo clippy --workspace --all-targets -- -D warnings` clean, exit 0; `cargo fmt --all -- --check` clean, exit 0. Clippy prints one future-incompat note for `block` 0.1.6, through `metal` and `wgpu-hal`, not from this increment.

## Left open

- Neither panel was looked at on a real screen: the script language cannot open them. A test builds their views for every root status. The native pickers have not been clicked. The watcher and device monitor are not wired to the window, so outside changes need a reopen and devices a Refresh. The I4 watcher defects stand: rename then scan blanks metadata, and rescans block.
- An adoption clears Undo Delete, says so, and resets session rank, and a live search answer is not re-asked. Root status stats on the window's thread, so a hung network mount could stall it.
- Refusal notices are in memory: after a restart a shoot shows its journal states and why erase is not offered, not each entry's message. A quit during an import is finished by recovery at next launch; there is no cancel button.
- The `notify` notice row is added at `eba8fd5`, a release-document obligation discharged. The `notify` and `rfd` verdicts are still not in `docs/licence-gates.md`. Linux and Windows are unrun, and the rfd `xdg-portal` path is unexercised.

[claude 2026-11-04, workspace close the same day]
