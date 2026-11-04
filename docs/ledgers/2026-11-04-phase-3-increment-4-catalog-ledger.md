# Phase 3 increment 4, catalog half ledger

Contract `dbe2696`, code `bf9114a`, on top of `80945d9`. Changed: `crates/fotella-catalog/**`, `Cargo.lock`, the Phase 3 contract and this ledger. **P3-I4 is not closed:** the app half follows on the Codex lane, and the workspace gates belong to that close. `cargo test --workspace` and workspace clippy were not run here, by the brief.

## What landed

`notify = "=8.2.1"` in the catalog manifest only. `watch::Translator` maps inotify, FSEvents and Windows event shapes to the nine frozen kinds, with no thread and the time passed in. `watch::WatchService` runs it against real watchers. `device::DeviceInterface` is the device interface. `Library::{rescan_root, spawn_rescan_root}` give `Overflow` its bounded per-root pass. `WatchKind::action` and `apply_rename` make the consumer rows typed, so the app half has one reading.

## Decisions

- **The engine admits, the consumer upserts.** The engine applies `watch_admits` and the path rule. The consumer still stats and takes the `Admission`, because a frozen event cannot carry them. `Modified` with no row is handled as `Created`, since an empty `.dat` refused at creation is admitted once filled.
- **`is_watch_ignored` amended, not filtered around.** It gained `fotella-library.roots`, its temporary and the `*.sqlite` family, because `--index` can sit under a root. A name cannot reveal an export marker, so `is_watch_ignored_path` applies it per component and adds the directory rules, including nested roots.
- **Directories.** The vocabulary has no slot. Arriving whole, a directory is walked to per-file `Created`; past 65,536 entries, or with anything unreadable, it is `Overflow`. Renamed, it is one `Renamed`, and `apply_rename` rebases its rows.
- **`Removed` row amended.** It said "mark the row missing", and the index has no such state. It now says what sections 17.4 and 17.9 already do: delete nothing, and let the next complete pass reconcile.
- **Untracked renames pair conservatively.** Only a rename in place or a move keeping the name pairs, because a wrong pair gives one photo's identity to another.
- **Two choices taken against the advisor's recommendation:** one thread per root rather than one for all, so a hung mount stalls only itself; relocation candidates from `VolumeSource` rather than an app-called `offer_root_path`.

## Watcher runtime rules, contract section 9.1

- **Start:** `start` returns at once and the thread does the filesystem work. A change is only covered once the state is `Watching`.
- **Stop:** `stop` sets a flag and never joins; queued events stay readable.
- **Threads:** one thread and one `notify` watcher per root.
- **Consumer:** one bounded channel of 4,096, with no callback.
- **Unavailable root:** the watcher is dropped and every report discarded. `RootFound` rescans, so nothing is owed.
- **Overflow, detected:** `need_rescan()`, a `notify` stream `Err` with the root present, or a failed `try_send` to the 16,384 raw queue. Nothing is inferred.
- **Root:** the marker is read every 2 s and on any event touching it. Re-arm precedes `RootFound`. Two holders of a token stay lost.

## Device interface

`discover(&Device) -> Result<Discovery, DeviceError>`, with `Discovery::{Dcim { volume, dcim, folders }, NoDcim { volume }, Unsupported { device }}`. `Unsupported` is `Ok`, for every `Device::Direct`, through an arm with no platform condition. OS answers sit behind `VolumeSource`. `monitor()` diffs the mount list every 2 s, and a `notify` watch on the mount parents wakes it early.

## Planted faults, each reverted

All in `tests/watch_and_device.rs`, `real_` tests skipped, every run exit 101. SHA-256 of `watch.rs`, `device.rs` and `library.rs` matched after restore; the restored run passed 73 of 73. The clippy fix below came after this pass and changes only `RawSource::recv_timeout`.

| # | Fault | Failing tests |
|---|---|---:|
| 1, 2 | `Overflow` action not a rescan; rescan flag ignored | 2, 3 |
| 3, 4 | raw queue loss not recorded; rescan covers every root | 1, 1 |
| 5, 6, 7 | unpaired source maps to `Created`; `RenamedTo` action a removal; unpaired target emitted as `Modified` | 4, 2, 4 |
| 8, 9 | untracked halves always pair; inotify `Both` not swallowed | 1, 2 |
| 10, 11 | predicate drops the sidecar temporary; drops the SQLite names | 2, 2 |
| 12, 13 | path rule drops excluded parents; drops export and nested parents | 3, 2 |
| 14, 15 | a lost root still emits; a clone located as its first holder | 1, 1 |
| 16 | partial directory walk accepted | 2 |
| 17 | unsupported is an error | 3 |
| 18 | failed mount read detaches everything | 1 |

## Verification

| # | Command | Result | Exit |
|---|---|---|---:|
| 1 | `cargo test -p fotella-catalog` | 273 passed, 0 failed (77 in `watch_and_device`) | 0 |
| 2 | `cargo clippy -p fotella-catalog --all-targets -- -D warnings` | clean | 0 |
| 3 | `cargo fmt --all -- --check` | clean | 0 |

Clippy first failed, exit 101, on one `manual_ok` in `RawSource::recv_timeout`. Fixed in the code, then all three gates rerun in order. The table is that rerun.

## Left open

- **Windows overflow is undetectable through `notify` 8.2.1, and may kill the watch silently.** From the source, not observed: a zero-byte completion emits nothing, and `ERROR_NOTIFY_ENUM_DIR` takes the arm that unwatches the directory. The Overflow acceptance behaviour does not hold on Windows until this is answered.
- **`watch()` took 17 to 23 s per call** from the Rust test binary here, blocked in `FSEventStreamStart`; a Swift probe with the same flags started in 0.00 s. Cause not established, bundled app unmeasured. It is why `watch_and_device` takes about 100 s.
- **Only macOS has been compiled or run.** The Linux and Windows `OsVolumes` arms have never been type-checked, and the inotify and Windows shapes are tested as constructed events, not from those backends.
- **No real camera reaches `Unsupported` yet.** `OsVolumes::direct_devices` is empty everywhere.
- **Mount notification is a diff with a wake-up**, not a native callback; Windows has only the 2 s diff.
- Ignored-path checks read markers per ancestor per event; the cost under a burst is unmeasured. Queue sizes are guards, not measurements.
- A removed export marker emits nothing, so that directory's photos wait for the next pass.
