AGENT: claude-code
CRATES: grainfold-app, grainfold-ui (Cargo.lock gains the two path deps)
STATUS: done

## Deliverable

The stopgap `Loader` is gone. `grainfold-app/src/thumbs.rs` adds `ThumbLoader`, a `grainfold_ui::loader::Loader` over `grainfold_thumb::ThumbCache`:

- At the 256 px edge it stats the file for its mtime and builds a `ThumbKey`. A hit decodes the stored PNG with `grainfold_image::decode_bytes`; a miss decodes, inserts and returns.
- Other edges (the lightbox asks for 2560) skip the cache, because the pack has no eviction.
- One `Mutex` keeps the pack single-writer. It is held for one pack read or one append, never across a decode.
- The index flushes every 256 inserts and at exit. A corrupt cache is deleted and rebuilt.
- New `--thumbs <dir>` flag, defaulting to `~/Library/Caches/grainfold/thumbs-<fnv1a(root)>`. At exit the app prints hits, misses, generated, failed and entries.
- `gallery.rs`: `THUMB_EDGE` is now `pub`. Results are no longer one iced message each. The gallery holds the receiver, subscribes to `window::frames()` only while thumbnails are pending, and drains everything ready once per frame.

## Deviation from the brief

The brief asks for both a `Loader` and `ThumbPool` plus `try_recv`. Those conflict. `ThumbPool` is a FIFO, and it would drop the pipeline's newest-first ordering and its skipping of cells the user has scrolled past. So **`ThumbPool` is not used.** The pipeline threads are the workers, and the per-frame `try_recv` drain is in the gallery.

The miss path also skips `grainfold_thumb::generate`, for two reasons:

1. **Orientation.** `grep -rni orient` over `grainfold-image/src` and `grainfold-thumb/src` finds nothing, so `generate` loses the EXIF orientation. `decode.rs` applies it, and the test `exif_orientation_is_applied_before_caching` checks it on a hand-built orientation-6 JPEG.
2. **Cost.** Bench `/tmp/gf-stage-bench`, all 1,127 JPEGs, 9 threads, release build:
   - stopgap: 1849 / 1856 ms, 14.6 s user
   - Lanczos3 via `thumbnail_from_rgba` after a 512 px pre-shrink: 2772 / 2733 ms, 21.3 s user
   - `generate`: 3973 ms, 31.1 s user
   - **shipped (area shrink to 256, fast PNG): 1905 / 1837 ms, 15.1 s user**
   
   PNG size is about the same in every case (about 102 KB). Area filter against Lanczos3 quality was **not compared visually**.

## Measurements

Command: `/usr/bin/time -l /tmp/gf-app-target/release/grainfold /tmp/gf-photos --index /tmp/gf-index.sqlite --thumbs /tmp/gf-thumbs --smoke`. Round 2 corpus (1,127 Photos-derivative JPEGs), 9 workers. For a cold run, `rm -rf /tmp/gf-thumbs` first. Final build, three runs each:

| | round 2 (no cache) | cold | warm |
|---|---|---|---|
| first screen, 81 thumbnails | 638.6 / 285.4 ms | 274.7 / 286.6 / 293.7 ms | 130.9 / 134.8 / 137.7 ms |
| all 1,127, 0 failed | 1834.3 / 1700.7 ms | 1984.4 / 1967.8 / 1884.4 ms | **83.1 / 83.5 / 100.0 ms** |
| hits / misses | n/a | 0 / 1127 | 1127 / 0 |
| real / user | n/a | 2.27 to 2.73 s / 15.6 s | 0.31 s / 0.64 s |
| max RSS | 498 MB | 496 to 500 MB | 376 to 379 MB |

The lightbox (uncached) opened in 4.8 to 17.6 ms across those six runs. The pack is 115,121,669 bytes and the index 40,593 bytes. The no-flag form, `grainfold /tmp/gf-photos --smoke`, created `~/Library/Caches/grainfold/thumbs-e33f4914fbb7d5a5` and ran cold in 1934.6 ms, then warm in 449.3 ms (that warm run predates the lock fix). The cache summary printed after every run, so `gallery::run` returns after `iced::exit()` and the explicit flush runs.

**Bug found and fixed.** Warm all-thumbnails first measured 449 to 450 ms at `--workers` 1, 4 and 9 alike, and a frame trace showed about 42 results per frame. The cause was `if let Ok(Some(t)) = self.lock().cache.get(..)`: in edition 2021 the guard lives through the block, so every PNG decode ran under the lock. Binding the lookup first cut it to 72 to 100 ms. The per-frame drain alone had only taken it from 450 to 433 ms. I did not measure the drain's effect once the lock was fixed.

## Gates (actual output)

- `cargo build --workspace`: `Finished dev profile`. The only warning is future-incompat `block v0.1.6` from iced, which predates this round.
- `cargo test -p grainfold-ui -p grainfold-app`: app 8 passed, 0 failed. Five are new: reopened hit returns identical pixels; mtime change regenerates; other edge bypasses the cache and bad or missing files error; corrupt cache is rebuilt; EXIF orientation. UI 17 passed, 0 failed.
- `cargo clippy -p grainfold-ui -p grainfold-app --all-targets -- -D warnings`: after a `touch` both crates re-checked, `Finished`, no warnings.

## Not determined

- No camera originals tested. The corpus tops out around 2.4k px, and none of its 733 orientation tags is anything but 1, so rotation is only unit-tested.
- No frame-pacing numbers while scrolling the real app. `window::frames()` may pause while the window is occluded, which would delay results. Not tested.
- Two app instances on one folder would both append to the same pack. There is no file lock.

## For the next agent

- **Kiro, `grainfold-image`:** apply EXIF orientation in `decode_file`/`decode_bytes`. Then my `decode.rs` can go.
- **Kiro, `grainfold-thumb`:** PNG is the wrong container. 102 KB per 256 px thumbnail is about 2.5x compression, so a 100k-photo library carries a pack of about 10 GB, and JPEG or WebP would be far smaller. `generate` also needs a cheap pre-shrink before Lanczos3 (numbers above), and compaction is still missing. Any producer writing unrotated thumbnails under the same `ThumbKey` will collide with mine.
- **Kiro, `grainfold-catalog`:** `prune_missing` and `prune_to_paths` are in the working tree but not wired in while that crate is mid-edit. Next round, `scan_and_index` should call `prune_to_paths` and drop its stat filter, and the round-trip test's `count() == 2` becomes 1.
- `/tmp/gf-stage-bench` sits outside the workspace and is throwaway.
