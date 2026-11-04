# Phase 3 contract: the import journal and ImportState

Status: frozen at Phase 3 increment 0 (P3-I0), 2026-11-03. Authority: ruling 6 of `Areas/Work/Projects/Fotella/Prep/2026-11-03-Phase-2-and-3-Increment-Plan.md`, the Phase 3 work package (`2026-10-31-Phase-3-Work-Package.md`, Acceptance and settled advisor questions) and section 3 of the Argon plan review. P3-I1 to P3-I5 consume this document. Section 17 was added at P3-I3. A change to a row here and to its typed form in `crates/fotella-catalog/src/{import,library,watch}.rs` lands in the same commit or not at all. Every table row below has a typed counterpart named in section 15.

Settled inputs this contract does not reopen: one journal row per file inside a shoot-level manifest; every state transition is durable; the catalog photo id is identity, platform file ids are rename hints, and equal hashes never merge two photos; mounted-volume DCIM discovery is the 1.0 camera path and PTP/MTP returns an explicit unsupported result.

## 1. ImportState values

The serialized form is the code byte in the journal (section 5). The token is the stable text form for logs, tests and this document. Codes are never reused or renumbered.

| Code | Token | Meaning: what is durably true when this state is the entry's latest record | Terminal | Erase-eligible |
|---|---|---|---|---|
| 1 | `intent` | The source identity (section 7) and the destination path are recorded. No byte of the destination or the staging file is promised to exist. | no | no |
| 2 | `staged` | The staging file (section 11) holds the full copy and was flushed with `sync_all`. The record carries the byte length and BLAKE3 computed while streaming from the source. | no | no |
| 3 | `published` | The staging file was renamed onto the destination with the no-overwrite primitive (section 13), and the destination's parent directory was synced where the platform supports it. The record carries the destination's file key. | no | no |
| 4 | `verified` | An uncached read of the destination (section 14, R2) matched the staged length and BLAKE3, and a re-stat of the source matched its recorded identity. | no | no |
| 5 | `cataloged` | The destination's sidecar is published, its index row and content hash are committed, and its library membership is committed. | no | yes |
| 6 | `erased` | The source file was unlinked. Only ever reached from `cataloged` on an eligible shoot with erase requested. | yes | yes |
| 7 | `duplicate` | The source's length and BLAKE3 equal an already cataloged photo whose bytes were re-verified through the uncached path. No destination was written. The record carries that photo's catalog id. The two photos are not merged. | yes | yes |
| 8 | `failed` | The entry stopped. The record carries a reason code (section 6). The source is untouched. When the reason is `erase_source_changed` the entry was `cataloged` first, so the photo remains in the library and it is the file now at the source path that is untouched. | yes | no |
| 9 | `cancelled` | The user cancelled before this entry reached a terminal state. The source is untouched. | yes | no |

`cataloged` is not terminal because `erased`, or `failed` with reason `erase_source_changed`, may follow it.

## 2. Transitions

Each append happens only after the filesystem work in the "Work before the append" column is durable. A transition not in this table is illegal and refused with no write.

| From | To | Work before the append | Meaning |
|---|---|---|---|
| none | `intent` | none; the journal append and its sync come before the first byte is copied | the import of this entry is promised |
| `intent` | `staged` | re-stat the source against its recorded identity (section 7), then create the staging file with `create_new`, stream the source into it while hashing, `sync_all` the file; a `Changed` result is `failed(source_changed)` before any staging file exists (added at P3-I2) | the copy exists and is flushed |
| `intent` | `duplicate` | hash the source; find a cataloged photo with equal length and BLAKE3; re-verify that photo uncached | the bytes are already in the library, found before any copy |
| `staged` | `duplicate` | the streamed BLAKE3 equals a cataloged photo re-verified uncached; remove the staging file | the bytes are already in the library, found in the one read of the source |
| `staged` | `published` | `rename_no_replace(staging, destination)`, then sync the destination's parent directory | the destination is visible and its name is durable |
| `published` | `verified` | uncached read of the destination matches length and BLAKE3; source re-stat matches identity | the destination bytes are on the device |
| `verified` | `cataloged` | publish the sidecar, commit the index upsert and `record_hash`, commit library membership | the photo is in the library |
| `cataloged` | `erased` | `shoot_erase_eligible` holds, erase was requested, re-stat the source and compare it to its recorded identity under section 7 immediately before the unlink; on `Same`, or `NeedsContentCheck` with BLAKE3 equal to the staged hash, unlink the source and sync the source's parent; a source already absent counts as unlinked | the card copy is gone |
| `cataloged` | `failed` | the same re-stat returned `Changed`, or `NeedsContentCheck` with a different BLAKE3; nothing is unlinked; reason `erase_source_changed` only | the path holds a file this shoot did not catalog; that file is untouched, the catalogued photo stays in the library |
| `intent`, `staged`, `published`, `verified` | `failed` | for `verify_mismatch`, remove the destination if and only if its file key equals the published key | the entry stopped, the source is intact |
| `intent`, `staged`, `published`, `verified` | `cancelled` | remove this entry's staging file if present | the user stopped the shoot |

A `cataloged` entry is in the library. A failed erase unlink or parent sync leaves it `cataloged` and is reported, never recorded as `failed`. The one exception is the identity change above, recorded as `failed(erase_source_changed)`; a failed re-stat or content read also leaves the entry `cataloged` and reported. Repeating an entry's current state with an identical record is a no-op and succeeds (idempotent); repeating it with a different detail is illegal. The journal API absorbs the identical repeat before it consults the transition table, so `ImportState::can_advance_to(s, s)` is `false` for every `s`.

## 3. Recovery from each latest state

`recover` reads the journal, and for each entry acts on its latest state. A second `recover` run over the result appends no record and changes no file (two-pass convergence, ruling 8). Recovery never deletes a file it cannot prove is its own: a staging file is provably ours by its derived name, a destination only by a file key equal to the one recorded at `published`.

| Latest state | Filesystem found | Recovery action |
|---|---|---|
| `intent` | staging file present | remove it, then rerun the entry from `intent` |
| `intent` | destination present | `failed(destination_collision)`; the destination is not ours, because `staged` precedes any rename; it is left untouched |
| `intent` | neither | rerun from `intent` |
| `staged` | staging file present, uncached length and BLAKE3 match the record | continue to `published` |
| `staged` | staging file present, mismatch | remove it, recopy; an identical result re-appends the same `staged` (no-op), a different one is `failed(source_changed)` |
| `staged` | staging absent, destination present, uncached match | the rename happened before the append: sync the parent, append `published` with the destination's file key |
| `staged` | staging absent, destination present, mismatch | `failed(destination_collision)`; destination untouched |
| `staged` | neither | recopy, same rule as the mismatch row |
| `published` | destination present | sync the parent again, continue to `verified` |
| `published` | destination absent | `failed(io)` |
| `verified` | any | continue to `cataloged`; the sidecar partial update and the index upsert are idempotent |
| `cataloged` | source present | nothing, unless erase was requested and the shoot is eligible; then erase by section 2, including the re-check |
| `cataloged` | source absent | append `erased` only if erase was requested and the shoot is eligible; otherwise report `source_missing` and append nothing |
| terminal | any | nothing |

A deferred erase run through recovery re-checks like any other, and a shoot holding a `failed(erase_source_changed)` entry is ineligible.

Added at P3-I2:

| Shoot found | Recovery action |
|---|---|
| no complete record (empty file, torn header, or a whole header and a torn `ShootOpened`) | `retire` the file. No intent was durable and no byte was copied, so nothing was promised. The name and the decoded prefix prove the file is the journal's own. |
| `ShootOpened` and no intent | nothing. It holds no work, and it stays until a later retirement policy removes it. |
| not sealed, with intents | drive each recorded entry by the table above. Recovery never seals, so section 12 keeps the shoot ineligible and every source survives. |

Cancellation is durable only at its append. A crash after a staging file was removed and before the `cancelled` records leaves the entry's earlier state, and recovery continues the import by the table above. Once the catalog steps of an entry have begun, a cancel request waits for that entry to reach `cataloged`, so no committed row sits on a `cancelled` entry. A recovery with cancel requested starts no erase.

## 4. Journal API

P3-I1 implements this API on the store. "Allowed" is the set of latest states the call accepts. Every write appends one or more framed records and then `sync_data`s the journal file; creating a shoot file also syncs the journal directory.

| Call | Allowed | Effect | Idempotent |
|---|---|---|---|
| `ImportJournal::open(dir)` | any | Reads every shoot file. Never writes. Refuses an unknown future version with `VersionTooNew` and a corrupt file with `Corrupt`, both without mutation. Reports each torn tail. | yes |
| `begin_shoot(dest_root, erase_requested)` | none | New shoot id, new shoot file, `ShootOpened` record. | no, each call is a new shoot |
| `add_intent(shoot, entry, source, destination)` | entry absent, or `intent` with the same payload | `Intent` record. Refused after `seal`. | yes, same payload; a different payload is refused |
| `seal(shoot, file_count)` | shoot open, not sealed | `Sealed` record. The manifest is complete. Refused if `file_count` differs from the intents present. | yes, same count |
| `advance(shoot, entry, state)` | per section 2 | `State` record. | yes, same state and detail |
| `fail(shoot, entry, reason)` | `intent`, `staged`, `published`, `verified`; `cataloged` with reason `erase_source_changed` only | `State(failed)` record. | yes, same reason |
| `cancel(shoot)` | any | `State(cancelled)` for every entry in `intent`, `staged`, `published` or `verified`; `cataloged` entries stay `cataloged`. | yes |
| `view(shoot)` | any | Read-only `ShootView`: shoot record, sealed count, latest state per entry. | yes |
| `erase_eligible(shoot)` | any | `shoot_erase_eligible(&view(shoot))`. | yes |
| `recover()` | any | Section 3. Implemented by the import engine (`fotella-app`, `import::Importer::recover`), not on the store, because its actions copy, rename, sync and commit to the catalog; it drives the store only through the calls above (amended at P3-I1). | yes, two-pass convergence |
| `retire(shoot)` | every entry terminal | Deletes the shoot file and syncs the directory. An absent file succeeds. | yes |
| `Importer::cancel(shoot)` | any | Engine call, added at P3-I2: removes the staging file of every entry in `intent`, `staged`, `published` or `verified`, then calls `cancel`. A destination is not removed. A failed staging removal returns an error with nothing recorded. | yes |

Before its first append in a session, the writer truncates a torn tail to the last complete record and syncs. That is the only truncation the journal ever performs, and the reader never performs it.

## 5. On-disk framing

The journal lives outside the catalog index, one file per shoot, `<journal dir>/<shoot id>.fjournal`, under the application data directory that holds the catalog database. Its version is independent of the SQLite `SCHEMA_VERSION` (`crates/fotella-catalog/src/index.rs`), and neither moves the other.

| Offset | Size | Field | Rule |
|---|---|---|---|
| 0 | 8 | magic | bytes `46 4F 54 4A 52 4E 4C 00`, ASCII `FOTJRNL` then NUL |
| 8 | 2 | version | u16 little-endian; this contract is version `1` |
| 10 | 2 | flags | u16, must be 0 in version 1 |
| 12 | 4 | reserved | u32, must be 0 in version 1 |
| 16 | n | frames | zero or more frames, back to back |

| Frame part | Size | Rule |
|---|---|---|
| length | 4 | u32 little-endian payload length, 1 to 1 048 576 inclusive |
| payload | length | one record, section 6 |
| check | 16 | the first 16 bytes of BLAKE3 over the 4 length bytes followed by the payload |

| Condition when reading | Result | Mutation |
|---|---|---|
| empty file | zero records, `valid_len` 0, no torn tail | none |
| 1 to 15 bytes that are a prefix of a valid version 1 header | torn header: zero records, `valid_len` 0, the torn byte count | none |
| first 8 bytes are not the magic, or a short file that is not a header prefix | `NotAJournal` | none |
| version greater than 1 | `VersionTooNew { found, supported: 1 }` | none |
| version 0, or flags or reserved non-zero | `Corrupt { offset }` | none |
| final frame has 1 to 3 length bytes, or declares more bytes than remain, or fails its check with nothing after it | torn tail: records before it, `valid_len` at its start, the torn byte count | none |
| a frame fails its check and bytes follow it, a length of 0 or over the maximum with bytes following, or a payload that does not decode | `Corrupt { offset }` | none |

A torn record never happened. Because every append follows its filesystem work (section 2), the work it described is redone or adopted by recovery (section 3).

## 6. Record kinds and fields

A payload is one kind byte followed by fields as a one-byte tag, a u32 little-endian length, then the bytes. Tags appear in ascending order, each at most once. An unknown kind or tag, a missing required tag or a wrong length in version 1 is `Corrupt`; a new kind or field needs version 2.

| Kind | Code | Required tags |
|---|---|---|
| `ShootOpened` | 1 | 1 shoot id, 4 root, 5 created, 6 erase requested |
| `Intent` | 2 | 1, 2 entry, 7 to 12 source identity, 13 destination |
| `State` | 3 | 1, 2, 3 state, plus the detail tags for that state below |
| `Sealed` | 4 | 1, 20 file count |

| Tag | Name | Encoding |
|---|---|---|
| 1 | shoot id | 8 bytes; rendered as 16 lowercase hex; generated by the P3-I1 store, the typed form only converts it |
| 2 | entry | u32 LE, 0-based index within the shoot |
| 3 | state | u8, a code from section 1 |
| 4 | root | UTF-8 `RootId` token (section 8) |
| 5 | created | i64 LE Unix seconds |
| 6 | erase requested | u8, 0 or 1 |
| 7 | source path | path encoding, below |
| 8 | source length | u64 LE |
| 9 | source mtime seconds | i64 LE Unix seconds |
| 10 | source mtime nanoseconds | u32 LE, below 1 000 000 000 |
| 11 | mtime granularity | u8, section 7 |
| 12 | source device | u64 LE volume or device id |
| 13 | destination path | path encoding |
| 14 | length | u64 LE, detail of `staged` |
| 15 | BLAKE3 | 32 bytes, detail of `staged` |
| 16 | file key | 16 bytes, detail of `published` |
| 17 | photo id | i64 LE catalog id, detail of `cataloged` and `duplicate` |
| 18 | reason code | u16 LE, detail of `failed` |
| 19 | reason text | UTF-8, optional detail of `failed` |
| 20 | file count | u32 LE |

Path encoding: one form byte then the bytes. Form 1 is Unix raw `OsStr` bytes, form 2 is Windows UTF-16LE code units. A reader on the other family refuses the record as `Corrupt` rather than guess.

| Reason code | Token | Raised when |
|---|---|---|
| 1 | `source_changed` | a re-stat or a recopy no longer matches the recorded source identity or staged hash |
| 2 | `verify_mismatch` | the uncached read differs from the staged length or BLAKE3 |
| 3 | `destination_collision` | the destination exists and is not provably this entry's |
| 4 | `disk_full` | a write returned no space |
| 5 | `io` | any other I/O failure, with the error in the reason text |
| 6 | `source_missing` | the source is gone before `verified` |
| 7 | `erase_source_changed` | the re-stat or content check immediately before an erase unlink no longer matches the recorded source identity; the source is not unlinked |

Adding a reason code does not move the journal version: a new reason value is neither a new record kind nor a new tag.

## 7. Source identity

| Field | Meaning |
|---|---|
| `path` | the source path as discovered on the mounted volume, made absolute, not resolved through symlinks |
| `len` | byte length from the stat |
| `mtime_secs`, `mtime_nanos` | the mtime as the stat reports it, Unix seconds and the nanosecond remainder (tags 9 and 10) |
| `granularity` | the mtime resolution of the source volume's filesystem |
| `device` | the volume or device id from the stat (`st_dev`, or the Windows volume serial number) |

| Granularity | Code | Filesystems | Same-mtime rule |
|---|---|---|---|
| `Fine` | 1 | anything not listed below, and anything not identified | equal seconds and nanoseconds |
| `TwoSecond` | 2 | FAT12, FAT16, FAT32, exFAT (macOS `msdos`, `exfat`; Linux `vfat`, `msdos`, `exfat`; Windows `FAT`, `FAT32`, `exFAT`) | seconds differ by at most 2, nanoseconds ignored |

Two sources are the same source when path, length and device are equal and the mtimes are equal under the recorded granularity. On a `TwoSecond` volume an mtime that differs by a whole number of hours, within 2 seconds, is a local-time shift across a remount, not proof of change: the result is `NeedsContentCheck`, and the source is the same only if its BLAKE3 equals the staged hash. Any other difference is `Changed`. Filesystem detection is P3-I1 platform work; the tuple only records the answer.

## 8. Root identity

A library root is a directory Fotella indexes in place. A root is recognised by a marker, never by its mount path, because mount paths change across a remount (`/Volumes/Card` against `/Volumes/Card 1`, a new drive letter).

| Item | Rule |
|---|---|
| Marker | a file `.fotella-root` at the root, contents `fotella-root v1\n<token>\n` |
| Token | `fr-` then 16 lowercase hex characters, opaque, generated once when the root is added |
| Same root | a mounted directory whose marker token equals a persisted root's token; the root's path is updated, its rows rebase in P3-I3 |
| Marker absent or unreadable | the root is unavailable; nothing under it is pruned (`CatalogError::RootUnavailable`) |
| Two paths, one token | a cloned disk: both are unavailable until the user picks one |
| Import source volumes | not roots; a card is identified per file by section 7 |

Persistence, reopen, duplicate and nested roots are section 17 (added at P3-I3).

## 9. Watcher events

The watcher (P3-I4, behind `notify` per section 16) emits `WatchEvent { root: RootId, kind: WatchKind }`, where `WatchKind` is one of the rows below and nothing else. Paths are absolute and under the event's root. Ordering holds within one root, never across roots.

| Event | Consumer action |
|---|---|
| `Created { path }` | stat, and upsert. `watch_admits` accepted the file when it was emitted, so a refused name never arrives; the consumer takes the `Admission` again for the extension |
| `Modified { path }` | stat; a changed length or mtime queues a rehash; a path with no row is handled as `Created` |
| `Removed { path }` | delete nothing: the row stays, an absent file is hidden on read (section 17.9), and the next complete pass relinks or prunes it (section 17.4). The path may be a directory. Never prune while the root is unavailable |
| `Renamed { from, to }` | `watch::apply_rename(index, from, to)`: `File` moved one row, `Directory { rows }` moved the rows under it, `NotIndexed` means upsert `to` if it is a file, `CatalogError::PathAlreadyIndexed` means rescan the root |
| `RenamedFrom { path }` | an unpaired half: treat as `Removed`; a later scan relinks by content hash |
| `RenamedTo { path }` | an unpaired half: treat as `Created` |
| `Overflow` | events were lost: `Library::spawn_rescan_root(id, db, ScanOptions::library_default())`, the bounded scan of P3-I3 over this root only, and no patch-up. A rescan refused with `ScanActive` runs again when the running pass ends, because that pass may have walked past the loss |
| `RootLost` | the root became unavailable: report it, and prune nothing under it |
| `RootFound { path }` | the marker reappeared, possibly at a new path: `Library::add_root(path)` (section 8), then as for `Overflow`. The watcher is already armed at `path` |

`WatchKind::action` returns the row above as a typed `WatchAction`, so the rows have one reading.

Never emitted: staging files (section 11), sidecar temporaries `.fotella.ini.<pid>-<n>.tmp`, the root marker `.fotella-root`, the persisted set of roots `fotella-library.roots` and its temporary, a SQLite index and its companions (`*.sqlite`, `*.sqlite-wal`, `*.sqlite-shm`, `*.sqlite-journal`), and any path inside an excluded directory, an export directory or a nested root.

Amended at P3-I4, because the engine found what the rows did not say. The single name predicate is still `is_watch_ignored(name)`; it gained the library file and the SQLite names, because `--index` can place an index under a root (`crates/fotella-app/src/main.rs:55`) and its write-ahead log would otherwise be sniffed on every write. A name cannot say whether a directory holds an export marker, so the path rule is `is_watch_ignored_path(root, path, options)`, which applies `is_watch_ignored` to every component and adds the directory rules. `ScanOptions` reaches it through `WatchService::new`, and they must be the options that root's scans use. The `Created` and `Modified` rows now say the engine admits first; the `Modified` row's no-row clause exists because an empty `.dat` refused at creation is admitted once it is filled. The `Removed` row said "mark the row missing", and the index has no such state: section 17.9 already hides an absent file on read and section 17.4 reconciles it, so the row now says that. `Renamed` gained directories and its fallbacks, because `move_path` returns `false` for a directory.

| Case the vocabulary has no slot for | Rule |
|---|---|
| A directory arrives whole (`Create`, or an unpaired rename target) | it reports nothing for its contents, so the engine walks it under the scan rules and emits one `Created` per admitted file. A walk that hits `DIR_EXPAND_MAX_ENTRIES` (65,536, a guard and not a measured capacity) or finds anything unreadable emits `Overflow` instead of a partial answer |
| A directory renamed inside the root | one `Renamed { from, to }` carrying the directory paths |
| A directory removed or moved out | `Removed` or `RenamedFrom` with the directory path; its rows stay, as the row above says |
| A rename to a name a scan refuses, or to a path already gone | `RenamedFrom { from }` |
| A rename out of an ignored name, such as a publish from staging | `RenamedTo { to }`, once, whichever events reported it |
| A rename into an ignored name or an excluded directory | `RenamedFrom { from }` |
| A remove reported for a file that exists, which FSEvents' sticky flags produce | `Modified`, because the disk decides |
| A create or modify for a path already gone, a symlink, or a directory's own modify | nothing |

### 9.1 The engine's runtime rules

Added at P3-I4. `watch::WatchService` is the engine; `watch::Translator` is its mapping, with no thread and the time passed in, so all three backends' event shapes are tested on any platform.

| Item | Rule |
|---|---|
| Start | `WatchService::start(LibraryRoot)` returns at once; the root's thread makes every filesystem call. A token already running is `WatchError::AlreadyWatching`. A cloned root (section 8) is not started until `pick_root` |
| When a change is covered | only once `state(id)` is `RootWatchState::Watching`. The gap-covering scan starts after that. See the start cost below |
| Stop | `stop(id)` sets a flag and returns at once, without joining a thread that may be on a hung mount. Nothing more is queued for that root; what is queued stays readable. Dropping the service stops every root |
| Threads | one thread and one `notify` watcher per root, so a hung marker read or a slow walk stalls only its own root. Ordering holds within a root, never across, as this section already said |
| Consumer | a bounded channel, `WATCH_QUEUE_EVENTS` (4,096), read with `try_event` or `recv_timeout`. No callback: the engine never runs consumer code. The consumer's filesystem work is the stat and `Admission` in the rows above, which a frozen event cannot carry and which would be stale if it did |
| What the engine does so the consumer need not | `lstat` to tell a file from a directory, admission, the ignored-path rule and its marker reads, the disk check that classifies an FSEvents rename half, directory walks, and every root marker read |
| Backpressure | `notify`'s thread never waits: it `try_send`s to a raw queue, `RAW_QUEUE_EVENTS` (16,384) per root. A root's thread waits for room in the consumer channel. So a slow consumer backs up into the raw queue, the one place events can be lost, where the loss is detected. Both sizes are guards, not measured capacities |
| Overflow, detected | exactly three signals, never inferred from timing or counts: `Event::need_rescan()` (inotify `Q_OVERFLOW`, FSEvents `MUST_SCAN_SUBDIRS`), an `Err` from the `notify` stream with the root still available, and a failed `try_send` to the raw queue. Adjacent undelivered `Overflow`s are one. One already delivered is never merged with, because its rescan may be over |
| Overflow on Windows, not detected | `notify` 8.2.1 cannot report it. `handle_event` (`notify-8.2.1/src/windows.rs:331`) ignores `_bytes_written`, so a zero-byte completion decodes an empty buffer and emits nothing, and it has no `ERROR_NOTIFY_ENUM_DIR` arm, so that code takes the unknown-error arm, which logs and unwatches the directory. Read from the source, not observed at runtime. This engine cannot detect either case |
| Rename pairing | a `From`, or an FSEvents `Any` whose path is absent, holds its place in the root's output order for `RENAME_PAIR_WINDOW` (250 ms); a later event waits behind it, so nothing overtakes. With a tracker (inotify) a pair needs equal trackers, and that tracker's `Both` is not a second event. With none (Windows, FSEvents) a pair is a guess, so it is made only for a rename in place or a move that keeps the name; anything else stays two halves, because a wrong pair would give one photo's identity to another. An `Any` whose path exists also holds, because FSEvents gives no order. Past the window a half goes out unpaired |
| Root loss | the marker is read every `ROOT_PROBE_INTERVAL` (2 s) and at once on an event touching the root or its marker. `RootLost` is emitted once per outage. Marker absent, unreadable or holding another token is a loss, the rule of section 17.8 |
| Events for an unavailable root | the watcher is dropped, what was held is discarded and every further report is dropped, including `Overflow`. `RootFound` rescans, so nothing is owed |
| Root return | while lost the thread reads the marker at the last path, its siblings, each mounted volume from `VolumeSource`, and the last 1 to 4 path components on each volume. One holder is the root. Two holders stay lost: a clone, section 8. It does not search disks, which keeps section 17.8's rule |
| Re-arm order | arm at the new path, then emit `RootFound`, so the consumer's rescan sees everything after it |
| A watcher that will not start | `RootLost`, state `ArmFailed { reason }`, and a retry each probe. `RootFound` follows a success. An inotify watch limit lands here, with the root `Available` in `Library::status` |
| Start cost | one `watch()` call took 17 to 23 s from the Rust test binary on the macOS machine this was written on (four calls: 23.2, 17.2, 17.0, 16.9 s), blocked in `FSEventStreamStart` on its `f2d_register_rpc` to `fseventsd`. A Swift probe with the same flags, path and run-loop scheduling started in 0.00 s. The cause is not established and a bundled app is unmeasured. Hence a start that returns at once, a `Starting` state, and the coverage row above |

## 10. ScanOptions and ScannedPhoto

Frozen as they stand in `crates/fotella-catalog/src/scan.rs`. `ScannedPhoto` is built by struct literal in other crates, so a new field would edit those consumers; Phase 3 carries its new per-file facts (file key, source identity) in the types of sections 7 and 13, not on `ScannedPhoto`.

| Type | Field | Meaning |
|---|---|---|
| `ScanOptions` | `excluded_dir_names: Vec<String>` | directory names skipped case-insensitively; default the legacy scratch names plus `.git`, `.svn` |
| `ScanOptions` | `follow_symlinks: bool` | default `false` |
| `ScanOptions` | `skip_hidden_dirs: bool` | default `false`; prunes dot-directories only, never files |
| `ScannedPhoto` | `path: PathBuf` | as the walk produced it |
| `ScannedPhoto` | `size: u64` | byte length |
| `ScannedPhoto` | `modified: Option<SystemTime>` | mtime |
| `ScannedPhoto` | `extension: String` | lower-case extension that matched `PHOTO_EXTENSIONS` |

P3-I3 adds exactly two `ScanOptions` fields, both defaulting to off so every `ScanOptions::default()` caller is unaffected: `cancel: Option<CancelToken>`, checked once per walked entry, a set token ending the scan with a cancelled result and no partial upsert; and `max_entries: Option<u64>`, a bound on walked entries, reaching it ending the scan with a truncated result that names the count.

Read at P3-I3 with section 17, which keeps that paragraph's meaning and adds to it. Both fields landed as written and no third was added. "No partial upsert" is a guarantee of the scan primitive: `Scanner::scan` returns `CatalogError::ScanStopped` on a cancelled or truncated walk and never a partial `Vec`, and a batch is never half-committed. It does not mean the index is untouched: the library scan commits whole batches as it goes and a cancelled pass keeps them (section 17.3). `ScanOptions::default()` stays unbounded, as frozen; the library scan uses `ScanOptions::library_default()`.

One amendment to what this section froze. The nested root boundary of section 17.1 applies to every walk, so plain `Scanner::scan` with default options, the path `main.rs` still uses, now skips a directory below its start that holds a `.fotella-root` file. A caller of `Scanner::scan` receives no report of what was skipped, because that call returns only the photos; `ScanEnd::nested_roots` reaches the callers of `Scanner::scan_each` and the library scan.

Amended at P3-I3b. `Scanner::scan` still fails on an unreadable entry, as it did when this section froze, because it returns only photos and a skipped entry would be a silent gap. The walk now reads past an unreadable descendant (section 17.1), so `scan` makes that check at the end: a walk that completed with anything in `ScanEnd::unreadable` is `CatalogError::Io` at the first path named there, with no partial list. The callers of `Scanner::scan_each` and the library scan get the list instead.

Amended at P3-I4. No field changed. `ScanOptions` is now also the watcher's path rule, through a `pub(crate)` name check the walk shares. `Scanner::scan_each` also serves the engine's directory walk, with `max_entries` set to `DIR_EXPAND_MAX_ENTRIES` whatever the options say. The library scan's per-root entry is `Library::rescan_root` and `Library::spawn_rescan_root`, section 17's pass over one token's rows; `spawn_rescan_root` returns `LibraryError::RootNotFound` for an unknown token before any thread starts.

## 11. Staging file name

| Item | Rule |
|---|---|
| Form | `.fotella-import-<shoot id>-<entry>.part`, shoot id as 16 lowercase hex, entry in decimal zero-padded to at least 8 digits; `is_staging_name` accepts exactly what `staging_name` produces |
| Place | the destination's own directory, so the publish rename stays on one volume |
| Derivation | `staging_name(shoot, entry)`, from the journal alone, so recovery finds it without listing a directory |
| Scanner | ignored with no scanner change: `part` is not in `PHOTO_EXTENSIONS` |
| Watcher | ignored by `is_watch_ignored` |
| Sidecar cleanup | no collision: the sidecar sweep touches only `.fotella.ini.<pid>-<n>.tmp` |

## 12. Shoot-level erase eligibility

One function decides it: `shoot_erase_eligible(view: &ShootView) -> bool`. Eligibility is not the decision to erase; erase also needs `erase requested` on the shoot.

| Condition | Eligible |
|---|---|
| shoot not sealed | no |
| sealed, zero entries | no |
| sealed, entry count differs from the sealed file count | no |
| any entry's latest state is `intent`, `staged`, `published`, `verified`, `failed` or `cancelled` | no |
| sealed, counts match, every entry's latest state is `cataloged`, `erased` or `duplicate` | yes |

Batch progress never makes erase safe: one entry short of `cataloged` blocks the whole shoot (Argon falsification 2).

As a chosen fail-safe, eligibility is evaluated once at the start of an erase pass, and the pass continues over the other entries after a refusal. A later pass finds a recorded `failed` entry and the shoot ineligible, so any entry still `cataloged` at that point (because of a crash or a transient failure during the pass) keeps its source and is never auto-erased; there is no re-request path in 1.0.

## 13. The no-overwrite rename primitive

`fotella_core::rename_no_replace(from, to)` and its test seam `rename_no_replace_with(from, to, before_move)`, hoisted at this increment from `crates/fotella-ui/src/gallery/desk.rs`, which now delegates to it. `fotella-catalog` depends on `fotella-core` to reach it.

| Platform | Call | Existing destination |
|---|---|---|
| macOS | `renamex_np` with `RENAME_EXCL` | fails, both files unchanged |
| Linux | `renameat2` with `RENAME_NOREPLACE` | fails, both files unchanged |
| Windows | `MoveFileW` without `MOVEFILE_REPLACE_EXISTING` | fails, both files unchanged |
| other targets | none | `Unsupported` |

It never falls back to a copy. A cross-volume rename fails; the staging rule of section 11 keeps the publish on one volume.

## 14. Requirements the later increments must meet

| Id | Problem found at HEAD | Requirement | Falsified by |
|---|---|---|---|
| R1 | `CatalogIndex::move_path` (`crates/fotella-catalog/src/index.rs`) commits the SQLite row without syncing the file's parent directory, and no `sync_all`, `sync_data` or `fsync` appears in `crates/fotella-catalog/src/` | P3-I1 syncs the staging file, then after the publish rename syncs the destination's parent directory, before the journal advances to `published`; the source's parent is synced after an erase unlink | a fault at the checkpoint after the rename and before the parent sync, recovered per section 3 |
| R2 | a size plus BLAKE3 read straight after a flush is answered from the page cache, so it cannot see the device | P3-I1 verification reads through its own uncached path behind a `VerifyRead` seam: macOS `F_FULLFSYNC` on the writer and `F_NOCACHE` on a fresh reader, Linux `POSIX_FADV_DONTNEED` on a fresh reader after `sync_all`, Windows `FILE_FLAG_NO_BUFFERING` with sector-aligned reads | a one-byte on-disk mutation of the destination after publish: verification must fail with `verify_mismatch`, the corrupt destination must be removed by file key, the source must survive, and erase must stay blocked |

## 15. Typed form

| Contract row | Rust item in `fotella-catalog` |
|---|---|
| section 1 | `import::ImportState` (`code`, `token`, `from_code`, `is_terminal`, `is_erase_eligible`) |
| section 2 | `ImportState::can_advance_to` |
| sections 5 and 6 | `import::{JOURNAL_MAGIC, JOURNAL_VERSION, MAX_PAYLOAD, Record, encode_header, encode_frame, decode_journal, read_journal, Decoded, TornTail, JournalError, FailReason}` |
| section 7 | `import::{SourceIdentity, MtimeGranularity, SourceMatch}` |
| section 8 | `library::{RootId, ROOT_MARKER_NAME}` |
| section 9 | `watch::{WatchEvent, WatchKind, WatchAction, WatchKind::action, RenameApplied, apply_rename, is_watch_ignored, is_watch_ignored_path, watch_admits, DIR_EXPAND_MAX_ENTRIES}` |
| section 9.1 | `watch::{WatchService, RootWatchState, WatchError, ENGINE_TICK, RENAME_PAIR_WINDOW, ROOT_PROBE_INTERVAL, RAW_QUEUE_EVENTS, WATCH_QUEUE_EVENTS}`; test seams `#[doc(hidden)]`: `watch::{Translator, RawSink, RawSource, raw_queue}` |
| section 10 | `scan::{ScanOptions, ScannedPhoto}`, unchanged; the per-root pass is `library::Library::{rescan_root, spawn_rescan_root}` |
| section 11 | `import::{ShootId, staging_name, is_staging_name}` |
| section 12 | `import::{ShootView, shoot_erase_eligible}` |
| section 13 | `fotella_core::{rename_no_replace, rename_no_replace_with}` |
| section 17 | `scan::{CancelToken, ScanStop, ScanEnd, Scanner::scan_each, LIBRARY_SCAN_MAX_ENTRIES}`, `library::{Library, LibraryRoot, RootStatus, AddOutcome, LibraryError, ScanProgress, ScanPhase, ScanHandle, RootScanResult, RootScanReport, LibraryScanReport, LIBRARY_FILE_NAME, SCAN_BATCH_PHOTOS, SCAN_PROGRESS_ENTRIES}`, `CatalogIndex::{rebase_root, rebase_or_delete_root, delete_under_root}`; the application seam is `fotella-app`'s `library::AppLibrary` |
| section 18 | `device::{DeviceInterface, Device, DirectDevice, DirectProtocol, Discovery, DeviceError, DeviceEvent, DeviceMonitor, VolumeSource, OsVolumes, DCIM_DIR_NAME, MOUNT_POLL_INTERVAL}` |

The journal store, `recover`, the platform filesystem detection and `VerifyRead` are P3-I1. The typed form here encodes, decodes and decides; it opens no file for write. At P3-I1 the store is `fotella_catalog::journal::ImportJournal`, the platform calls (file and directory sync, file key, mtime granularity, `VerifyRead`) are `fotella_core::durable`, and `recover` is `fotella-app`'s `import::Importer::recover` (section 4).

At P3-I2 the fault seam is `fotella-app`'s `import::{Checkpoint, CheckpointKind, Fault, FaultHook, HookState, ImportError}`, reached through `Importer::with_fault_hook`, replacing `with_observer`. A checkpoint fires before the step it fronts, one per step at its own call site, so a crash there means the step did not happen. The cancel path is `Importer::cancel_flag` and `Importer::cancel`. Amended at P3-I2: section 2 `intent` to `staged` row, the section 3 additions, the section 4 `Importer::cancel` row and this paragraph. No code, token or framing byte changed. The contract is committed apart from its code at P3-I2, as at P3-I1, by the increment brief.

Amended at P3-I2b: the checkpoint kinds `EraseSourceRestat` and `EraseContentCheck`, the re-check of a source against its recorded identity immediately before an erase unlink, the reason `FailReason::EraseSourceChanged` (code 7, `erase_source_changed`), and the transition `cataloged` to `failed`, which `ImportState::can_advance_to` allows and the journal store limits to that reason. The journal version did not change.

## 16. Licence sign-offs

Read 2026-11-03 from the crate sources in the local cargo registry and the crates.io API. Neither crate is added to any `Cargo.toml` at this increment.

| Crate | Version read | Licence | Verdict | Reason |
|---|---|---|---|---|
| `notify` | 8.2.0 (local), 8.2.1 latest stable | `CC0-1.0`, file `LICENSE-CC0` | approved for P3-I4 at 8.2.x | A public-domain dedication with no copyleft or notice obligation, compatible with the workspace's `MIT OR Apache-2.0`. CC0 section 4a grants no patent licence; recorded, not blocking for a filesystem watcher. Direct dependencies are permissive (MIT, Apache-2.0, ISC for `inotify`, Zlib OR Apache-2.0 OR MIT for the `objc2` crates, Unlicense OR MIT for `walkdir`). The 5.x and 6.0 lines were `CC0-1.0 OR Artistic-2.0`; pin the 8.x line. |
| `rfd` | 0.17.2 latest stable | `MIT`, file `LICENSE` | approved for P3-I5 at 0.17.x with default features only | MIT is compatible and needs its notice in the third-party notices. The default Linux backend is `xdg-portal` through `pollster`, with no GTK. The `gtk3` feature links the system GTK3 (LGPL) and is not approved; enabling it needs its own review. Direct dependencies are MIT, Apache-2.0 OR MIT, or Zlib OR Apache-2.0 OR MIT. |

Verify: `grep -m1 '^license' ~/.cargo/registry/src/*/notify-8.2.0/Cargo.toml ~/.cargo/registry/src/*/rfd-0.17.2/Cargo.toml`.

Taken up at P3-I4: `notify = "=8.2.1"` in `crates/fotella-catalog/Cargo.toml` and no other manifest. `CC0-1.0` was already on the `deny.toml` allow list.

## 17. Bounded scan, cancellation and the persisted library

Added at P3-I3, 2026-11-04. Every row has a typed counterpart in section 15.

### 17.1 The bound

| Item | Rule |
|---|---|
| Walked entry | one entry the walk yields past the exclusion filter, of any type, at depth 1 or deeper. The root itself is not counted. A pruned directory counts nothing and its contents are never read. A descendant's read failure counts as one more entry, so a directory that cannot be listed counts twice: its own entry, then the failure |
| Unreadable descendant | a walk error at depth 1 or deeper is not retried and does not end the walk. It is counted, its path goes in `ScanEnd::unreadable`, and the cancel and bound checks run as after any entry. A metadata error on a counted file names that file there and skips the photo. A read failure that carries no path, which walkdir reports for a failed directory iteration, names the walk's start, so a library pass prunes nothing under that root |
| The walk's start | an error reading the start at depth 0 ends the walk with that error |
| `max_entries: Some(n)` | the scan ends `Truncated` with `walked == n` once the n-th entry has been handled, whether or not another entry exists. A tree of exactly n entries is `Truncated`: the bound is reached, and the scan does not read past it to find out |
| `max_entries: Some(0)` | the scan ends `Truncated` with `walked == 0` before the root is opened, so no entry is read. A token already set wins, as in 17.2. A library pass with this bound commits nothing and does no reconcile |
| `max_entries: None` | no bound; `ScanOptions::default()` |
| Library bound | `LIBRARY_SCAN_MAX_ENTRIES`, 10 000 000 per root, set by `ScanOptions::library_default()`. It is a guard on a pathological tree, not a measured capacity, and a library tree above it never completes a pass, which is reported, never hidden |
| Symlinks | not followed by default (section 10), so a bound is a bound on one tree |
| Nested root boundary | a directory below the walk's start holding a file named `.fotella-root` is not entered. It is named in `ScanEnd::nested_roots`, so what it hides is reported. A marker is honoured by presence, whatever its contents. This holds for every walk, including plain `Scanner::scan` (section 10) |

### 17.2 Cancellation

`CancelToken` is checked before each walked entry and before each row of the end-of-pass reconcile. Cancel wins over truncation at the same entry. A scan blocked inside one directory read or one bounded head read cannot be interrupted, so the boundary is the next entry, not a wall-clock promise. A token already set before the scan starts ends it at `walked == 0`.

### 17.3 What a cancelled pass leaves

A pass commits one transaction per batch, of up to `SCAN_BATCH_PHOTOS` (256) photos.

| A pass that ends | Whole committed batches | The batch in hand | Deferred paths | Relink | Prune |
|---|---|---|---|---|---|
| `Complete` | kept | committed | resolved | yes | yes |
| `Cancelled` | kept | discarded | discarded | no | no |
| `Truncated` | kept | committed | discarded | no | no |
| pass failure (below) | kept | discarded | discarded | no | no |

A pass failure is what `RootScanResult::Failed` reports: the root at depth 0 could not be read after passing its status check, the root marker was lost or replaced mid-pass, or a SQLite transaction failed. An unreadable descendant is none of these. Such a pass ends `Complete`, commits what it read, relinks and prunes, and names what it skipped in `ScanEnd::unreadable`. A failure after the walk ended, at the relink or the prune, keeps what those steps had already committed.

A later pass owes everything the stopped pass did not commit. A row's id, hash and projections survive any number of passes over an unchanged file. After a stopped pass, one complete pass brings the index to the state an uninterrupted pass would have, and a further complete pass changes no row. Rows for files deleted since the last complete pass stay until a complete pass; the gallery already hides a row whose file is gone.

### 17.4 The end of a complete pass

Paths walked this pass are held in a temporary table on the scan's own connection, with no schema change.

1. A path new to the index whose `(file_name, size)` equals a row under this root is deferred during the batches instead of upserted. No stat is taken for this.
2. Relink runs over the deferred list under the rules of `relink_scanned`, with vanished rows limited to this root: a row under this root, not walked, not under any path in `ScanEnd::unreadable`, whose file is absent. Limiting it stops a new path taking a row from a root that is offline or from a directory the walk could not read. Hashing happens outside the write transaction. Inside the relink transaction the marker is read again, before any row is written; if it no longer holds this root's token nothing is relinked or upserted and the root reports `RootUnavailable`. Then the deferred paths are upserted.
3. Prune works from the same vanished rows, so it stats only the rows under this root that were not walked and were not under an unreadable path. A row whose file exists is kept, whatever the walk saw. Inside the delete transaction the marker is read again; if it no longer holds this root's token nothing is deleted and the root reports `RootUnavailable`.

`RootUnavailable` at either step reaches the caller as `RootScanResult::Failed` carrying its text, and later roots still run. Reading the marker inside the transaction narrows the race with a marker being lost or replaced. It does not close it, because a marker file is not transactional and can change straight after the read.

Absence means not found and nothing else. A row's file is absent only when its stat fails with `NotFound` or `NotADirectory`. Any other failure, permission denied for one, counts as the file existing, so the row is neither relinked away nor pruned.

The rule on unreadable paths is separate from absence and covers what absence cannot. A mode `0000` directory already fails the stat with permission denied. A mode `0111` directory is searchable but not listable, so a file gone from it stats as `NotFound`, and only the unreadable rule keeps its row. A file gone from an unread directory therefore keeps its row until a pass can read that directory. A deferred path whose only twin is under an unread directory is upserted as a new row, since that twin is not a vanished row.

"Under this root" is `Path::starts_with` on path components, never a string prefix. Root paths are stored canonical. Rows in a directory that became excluded after they were indexed are kept, because their files exist.

### 17.5 The yield seam

`Library::spawn_scan(db_path, options) -> ScanHandle` runs the pass on its own thread with its own `CatalogIndex`.

| `ScanHandle` call | Effect |
|---|---|
| `try_progress() -> Option<ScanProgress>` | never blocks; the next undelivered report |
| `cancel()` | sets the token and returns at once |
| `is_finished() -> bool` | never blocks |
| `join() -> Result<LibraryScanReport, LibraryError>` | blocks until the thread ends |

`ScanProgress { root, phase, walked, photos, committed }` is sent after every batch commit, at least every `SCAN_PROGRESS_ENTRIES` (1 024) walked entries so a tree without photos still reports, and every `SCAN_PROGRESS_ENTRIES` rows in the reconcile (`ScanPhase::{Walking, Reconciling}`). A row a report counts as committed is visible to any other connection.

The call sequence for a window: open the window first; spawn the scan; on the UI tick drain `try_progress` and read new rows through the store; on close call `cancel` and then `join`. The window wiring is not part of P3-I3: `crates/fotella-app/src/main.rs` still scans before the window opens, and that change belongs to the seat owning `crates/fotella-app/src/**`.

The application seam is `fotella-app`'s `library::AppLibrary`, declared in `lib.rs` only and not yet called by the binary. It pairs one `Library` with the application store, `SidecarMetadata`, and every method delegates. A mutation and `AppLibrary::scan` use the store's one connection, and `scan` holds that connection's lock for the whole pass, so its progress callback must not call the store; a caller that reads rows during a pass uses `AppLibrary::spawn_scan`, which opens its own connection. The acceptance cases of P3-I3 drive every mutation and every row query through this seam.

### 17.6 The persisted set

The set of roots lives in `fotella-library.roots` (`LIBRARY_FILE_NAME`) beside the catalog database, not in the database, because the index is rebuildable and the set of folders a user chose is not. `SCHEMA_VERSION` does not move.

| Item | Rule |
|---|---|
| Format | UTF-8 lines. `fotella-library v1`; then one `root <token> <hex>` per row, `<hex>` being the section 6 path encoding in lowercase hex; then `check <hex>`, the BLAKE3 of every byte before that line |
| Write | temporary file in the same directory, `sync_all`, rename over the old file, sync the directory |
| Absent file | an empty library. `open` never writes |
| Newer version | `VersionTooNew`, no mutation |
| Damaged file or failed check | `Corrupt`, no mutation. It is never read as an empty library, which would drop every root |
| Order | row order is add order and is preserved |

### 17.7 Adding, moving and removing

`Library::add_root(path, index)` canonicalizes `path`, then takes the first matching row:

| Case | Result | Writes |
|---|---|---|
| not a directory, or cannot canonicalize | `NotADirectory` | none |
| same directory as a row, by canonical path or by device and file id | duplicate: `AlreadyPresent` | none |
| strictly inside a persisted root, or strictly containing one | nested: `NestedRoot { inner, outer }` | none |
| marker file exists but does not parse | `MarkerMalformed`; never overwritten | none |
| marker token is a persisted root's, and that root's path no longer bears the token | moved: `Relocated { from }` | rows rebased, then the file |
| marker token is a persisted root's, and that root's path still bears the token | cloned: `Cloned { other }`, both rows kept | the file |
| marker token unknown to this library | a root re-added or carried over: `Added`, its token kept | the file |
| no marker | `Added`, a new token | marker with `create_new`, synced, then the file |

Duplicate: one row per directory, so adding it again is a success that changes nothing. Nested: one owner per photo. A nested add is refused in either direction, before any marker is written and before the moved-token branch, so a root moved inside another root is refused like any other nested add and reports `Absent` until the user resolves it. The outer root's scan does not enter it (17.1), so its photos do not gain second rows with new ids.

`CatalogIndex::rebase_root(old, new)` rewrites every row under `old` in one transaction, keeping ids, hashes and projections and updating `file_name` and `folder`. A destination path already indexed is `PathAlreadyIndexed` and rolls the whole rebase back. The rows move first and the file second, so a crash between them leaves the root `Absent` and a repeat of the add finds no row to move and finishes.

`Library::remove_root(id, index)` deletes the rows under the root's path in one transaction, then rewrites the file, so a crash between them leaves a present root with no rows, which a scan repairs. It touches no photo, no sidecar and no marker, and works on an offline root. Re-adding the directory reuses the token; the rows are new, so photo ids are new, and durable metadata returns from the sidecars.

`Library::pick_root(id, keep_path, index)` keeps the row of `id` at `keep_path` and drops that token's other rows. Each dropped path's index rows go through `CatalogIndex::rebase_or_delete_root(old, new)`, one immediate transaction that decides row by row. A row whose rebased destination is already indexed is deleted and the row at that destination stands, keeping its id, its hash and its child rows; the deleted row's keywords and albums go with it by cascade, and its durable metadata returns from the sidecars. Every other row moves to the kept path keeping its id, hash and child rows. A destination under the dropped path is itself moving, so it does not count as indexed. `rebase_root` stays all-or-nothing for the relocation, where a collision means something is wrong and nothing should move. Any other index error returns with the file unwritten. The rows move first and the file second, so a crash between them leaves two rows and a repeat of the pick finishes. It touches no photo, no sidecar and no marker.

`remove_root`, a relocation and `pick_root` return `ScanActive` while a scan from this `Library` is running. Cancel and join first.

### 17.8 Reopen

`Library::status(root)` is computed from the disk on each call, and no status removes a row.

| Status | Condition | Scan |
|---|---|---|
| `Available` | the path is a directory whose marker holds this token | yes |
| `Absent` | the path is missing or not a directory | no |
| `MarkerMissing` | a directory with no marker | no |
| `MarkerUnreadable` | the marker exists but cannot be read or does not parse | no |
| `TokenMismatch { found }` | another root's marker; a different disk at this mount point | no |
| `Cloned { paths }` | two rows share this token (section 8) | no, until `pick_root(id, path)` keeps one row |

A non-`Available` root is reported in `RootScanResult::Unavailable`, and nothing under it is pruned. Reopen cannot search disks, so a moved root reports `Absent` until `add_root` is given its new path, or until the watcher reports `RootFound` (section 9.1), whose consumer calls `add_root`.

### 17.9 A scan during an import

A scan may run while an import is in flight against the same root. They use separate connections in WAL mode and share no state; the journal stays the only authority on import state.

| Point | Rule |
|---|---|
| Staging files | invisible to `admit` (section 11) |
| A destination published, not yet `cataloged` | a scan may index it. The row implies nothing: `cataloged` and erase eligibility read the journal alone |
| The importer's upsert over a scan's row | keeps the id; its `record_hash` fills the hash |
| A scan's upsert over the importer's row | keeps the id and the hash, because size and mtime are unchanged |
| `verify_mismatch` removes a destination a scan indexed | the row stays until the next complete pass prunes it; the file is gone, so the gallery hides it |
| An import commits a file after the walk passed its folder | the file exists, so 17.4's prune keeps the row. The next pass walks it |
| Write contention | batch transactions stay short and take the 5 second busy wait. A `SQLITE_BUSY` at the importer's `commit_row` is a `failed(io)` today; a retry belongs to the seat owning `import.rs` |

Obligations left on the seat owning `crates/fotella-app/src/**`, which this contract records and P3-I3 does not implement:

- `Importer` should not run against a root that is `Relocated` or removed while its shoot is open. A rebase leaves journal destinations under the old path, so recovery ends such an entry `failed(io)` and its source survives.
- `MembershipWrite` remains a read check (row present, under the plan's root directory, hash recorded). It should grow to check that the plan's root is `Available` in the library and the destination is under that root's current path.

## 18. The device interface

Added at P3-I4. Mounted-volume DCIM discovery is the 1.0 camera path, and PTP or MTP returns an explicit unsupported result, the settled input at the head of this contract. `device::DeviceInterface` is the single interface. Everything the operating system answers is behind `device::VolumeSource`, the same shape as `VerifyRead`, so no test needs a real mount.

| Item | Rule |
|---|---|
| `VolumeSource` | `mounted_volumes() -> io::Result<Vec<PathBuf>>`, `direct_devices() -> io::Result<Vec<DirectDevice>>`, `mount_parents() -> Vec<PathBuf>` |
| `OsVolumes` | macOS: the directories in `/Volumes`, not the boot volume's symlink. Linux: `/proc/self/mountinfo` entries under `/media`, `/run/media` and `/mnt`. Windows: `D:` to `Z:` where a stat succeeds. Only the macOS arm has been compiled or run. `cargo check --target x86_64-pc-windows-msvc` stops in the bundled SQLite C build on this machine, and no Linux target is installed, so the other two arms have never been type-checked |
| `Device` | `MountedVolume { path }` or `Direct(DirectDevice { protocol: Ptp \| Mtp, name })` |
| `DeviceInterface::devices()` | everything attached now, volumes first; a source failure is `DeviceError::List` |
| `DeviceInterface::discover(&Device)` | `Result<Discovery, DeviceError>` |
| `Discovery::Dcim { volume, dcim, folders }` | a directory named `DCIM` directly on the volume, any case, not through a symlink. `folders` is its immediate non-hidden subdirectories, sorted. DCF names are not parsed, so a phone's `Camera` is found as `100CANON` is. An empty `DCIM` is still this result |
| `Discovery::NoDcim { volume }` | a readable volume with none; a file named `DCIM` does not count |
| `Discovery::Unsupported { device }` | every `Device::Direct`, reading nothing, through an arm with no platform condition, so it is one result on all three platforms. **It is `Ok`, never an error** |
| `DeviceError` | real failures only: `List`, `VolumeUnavailable { path }`, `Read { path, source }` |
| `DeviceInterface::monitor()` | a `DeviceMonitor` on its own thread, with `try_event` and `recv_timeout`, stopped by drop without joining. `DeviceEvent::Attached(Device)` and `Detached(Device)`; what is present at start arrives as `Attached` |
| Mount notification | the mount list is diffed every `MOUNT_POLL_INTERVAL` (2 s), and a `notify` watch on `mount_parents()` wakes that diff early. The diff is the truth, the wake-up only shortens the wait, and Windows has no wake-up. A list that cannot be read reports nothing, never every device detached |
| Direct enumeration | `OsVolumes::direct_devices` returns an empty list on every platform, because no platform call enumerates PTP or MTP yet. The unsupported result is reachable through `discover` and a `VolumeSource` that reports one, not yet from a real camera |
| Not an import source of record | a volume is a place to find `DCIM`. A card is identified per file by section 7, and it is not a root (section 8) |
