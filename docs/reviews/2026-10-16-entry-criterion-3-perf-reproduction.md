# Entry criterion 3: performance reproduction

Verified by the coordinator 2026-10-16 on macos-build-host against the round 3 release binary
(`/tmp/gf-app-target/release/fotella`, built 2026-10-16 02:58 from commit `86899b7`), using the same
corpus round 3 used: `/tmp/gf-photos`, 1,127 `.jpeg` files in 4 folders, plus 63 `.THM` files that the
scanner does not count as decodable. Cache `/tmp/gf-perf-thumbs`, index `/tmp/gf-perf-index.sqlite`,
9 decode workers, Apple M-series.

This settles the claim the council classified as self-reported. Fable and Sol both required it, and Sol
specifically noted that a cache which never invalidates would produce the same numbers, so the staleness
probe below matters as much as the timings.

## Cold run, cache cleared

```
SMOKE first_screen items=81 ready=81 failed=0 ms=622.3
SMOKE lightbox index=0 ok=true ms=14.6
SMOKE lightbox index=1 ok=true ms=13.0
SMOKE all_thumbs items=1127 ready=1127 failed=0 ms=2018.1 queued=0
thumbnail cache: 0 hits, 1127 misses, 1127 generated, 0 failed, 1127 entries
        2.77 real        15.59 user         0.82 sys
           498401280  maximum resident set size
```

| Measure | Round 3 claim | Reproduced |
|---|---|---|
| all 1,127 thumbnails | 1967.8 to 1984.4 ms | 2018.1 ms |
| user time | 15.6 s | 15.59 s |
| real time | 2.27 to 2.73 s | 2.77 s |
| max RSS | 496 to 500 MB | 498.4 MB |
| hits / misses | 0 / 1127 | 0 / 1127 |

**One measure does not reproduce.** Cold `first_screen` came in at 622.3 ms against a claimed 274.7 to
293.7 ms. Everything else on the cold pass is within about 2 percent, and the user time matches to two
significant figures, so the discrepancy is in the first-screen path rather than the thumbnail pipeline.
Recorded as a mismatch rather than explained away. A likely cause is a cold page cache on a machine that
had been running other builds, but that is inference and was not tested.

## Warm runs, 10 iterations, cache intact

```
99.7  95.6  83.3  100.0  83.3  95.6  133.6  84.1  79.2  99.6   (ms)
```

Every run: `1127 hits, 0 misses, 0 generated, 0 failed, 1127 entries`.

- Median 95.6 ms, mean 95.4 ms, min 79.2 ms, max 133.6 ms.
- Round 3 claimed 83.1 / 83.5 / 100.0 ms. The median sits inside that range, so the claim holds, but the
  spread is wider than three samples suggested: one run in ten reached 133.6 ms.

## Staleness probe

`touch` on a single source file, then rerun:

```
SMOKE all_thumbs items=1127 ready=1127 failed=0 ms=83.3 queued=0
thumbnail cache: 1126 hits, 1 misses, 1 generated, 0 failed, 1128 entries
```

Exactly one miss and one regeneration for the one touched file. The cache does invalidate on mtime change
rather than serving stale bytes, so the warm timings are a real cache hit and not a no-op.

Note the entry count moved from 1127 to 1128. The regenerated thumbnail is written under a new key and the
old one is left in the pack. This demonstrates the missing compaction pass that Kiro disclosed in round 3:
the pack grows by one orphan entry per changed file.

## Verdict

Entry criterion 3 is **satisfied**, with one unexplained cold first-screen mismatch recorded above.
