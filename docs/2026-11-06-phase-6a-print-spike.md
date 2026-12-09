# Phase 6A print evidence spike (P6A-I0a)

Run on 2026-11-06 from `3c03adf`. Authority: Phase 6 plan sections 3.4, 3.7 and 3.8, with the 2026-11-06 Astra and Fable rulings where they differ. Harness: branch `p6a-i0a-spike`, `ci/spike/p6a-i0a/`. Receipts and oracle logs: `ci/lan-logs/2026-11-06/p6a-i0a/`. No product crate moved, and no PDF, wheel or third-party binary entered the tree.

## Spool legs

| OS | Host, account, session | Queue | Job id | Outcome |
|---|---|---|---|---|
| macOS 27.0.1 | `macos-build-host`, `josh`, console (Aqua domain, no tty) | `fotella-hold`, disabled | `fotella-hold-2` | acknowledged |
| Ubuntu 24.04.4 | `plex`, `josh`, ssh | `fotella-hold`, disabled | `fotella-hold-2` | acknowledged |
| Windows Server 2022 | `sigmagamehostvm`, `sigmagamehostvm\josh`, ssh, session 0 | `Microsoft Print to PDF` | `8` | acknowledged |

The `plex` record the brief carried, no CUPS and no `lpstat`, predates the queue work of 2026-11-05 18:57 local, which installed `cups` 2.4.7 and the queue. `systemctl is-active cups` printed `active` today, so the Linux leg ran and is not `incomplete`.

### What the CUPS legs settled

- `lp -d <queue> -t <nonce> -n 1 <file>` works on both hosts and prints `request id is fotella-hold-2 (1 file(s))`. The request id is the receipt.
- `lpstat -W not-completed -o <queue>` and `-W completed` list jobs by id with no title on both hosts, so the plan's nonce lookup through `lpstat` cannot work. Lookup through `lpstat` is by request id.
- The nonce is reachable through IPP `Get-Jobs` with `requesting-user-name` and `my-jobs` set: `get-jobs-not-completed.test` and `get-jobs-completed.test` in the harness returned `job-name` equal to the nonce on both hosts. The stock `get-jobs.test` printed job id and state and omitted `job-name`.
- `ipptool` comes from `cups-ipp-utils` on Ubuntu, and `lpq` is absent on `plex`. A host without `ipptool` cannot resolve a lost request id by nonce, and that lookup reports `LookupFailed`, which leaves the job `Unknown`.
- `lpstat -W completed` also lists cancelled jobs, as `cancel` on the spike's own job showed. Only the IPP `job-state` separates `canceled` from a printed job.
- Limit: both queues are disabled, so nothing reached a device and no job has been seen completing by printing. The earlier held `fotella-hold-1` on each host was left alone, and the spike's jobs were cancelled after read-back.

### What the Windows leg settled

- `DOCINFOW.lpszOutput` set to a file writes a PDF from `Microsoft Print to PDF` with no prompt in an OpenSSH session. This closes the plan's `inferred` claim for session 0. A console session was not run.
- The section 3.7 sequence ran with `StretchDIBits` over 5 bands of 256 rows. Band returns were `256,256,256,256,76`, `EndDoc` returned 1, and the device reported 5100 by 6600 at 600 DPI with offset 0,0.
- `AbortDoc` after `StartPage` returned 1 and left no output file.
- `StartDocW`'s positive return is the job id. `Get-PrintJob` on `Microsoft Print to PDF` returned no job after completion, while the discard queue with `KeepPrintedJobs` read back job 7 by nonce as `Printed`. An absent job proves nothing, which matches the plan's rule that only a positive match resolves an outcome.
- `GetLastError` is stale after successful spooler calls, so the adapter judges by return values.

## Oracle

pypdfium2 5.15.0 on pdfium 159.0.8146.0, licence `BSD-3-Clause, Apache-2.0, dependency licenses` from the wheel's `METADATA`. It is installed under a scratch directory on each host and never enters the build. Wheels by SHA-256:

- macOS arm64: `2671c87cea5c80200e082f07029cb42ba320157d0878b84fb37f8f75c92e5e93`
- Linux x86_64: `837520be94ab80285a5ac0db3ba7d1a331b1c811b69246f273b1c18a1923aea5`
- Windows x64: `eaa06c2e059ae0bd520acd67259a2ee29e15fc1751a566f4e2ac29ec345646f7`

The expected image comes from `fixture.py`, which shares no code with Fotella: US Letter at 100 DPI, 850 by 1100 cells, with patches, a grey ramp, a colour ramp, fine bars and a frame, all on whole cells. Its PNG hashes to the same `abe2ed1d40abb068` prefix on all three hosts, and each of the six PDFs rasterises to byte-identical pixels on all three, so **one set of tolerances holds on every OS**.

| PDF | Role | MAD | Max tile | Over 8 | Patch delta | Shift |
|---|---|---|---|---|---|---|
| `base` (sips) | control | 0.2098 | 2.2513 | 0.008081 | 1.1757 | 0,0 |
| `win_band` (driver, `StretchDIBits`) | control | 0.4653 | 5.1507 | 0.023018 | 2.2264 | 0,0 |
| `win_base` (driver, `FillRect`) | excluded | 0.1626 | 7.5703 | 0.003281 | 0.0 | 0,0 |
| `neg_wrong_photo` | negative | 48.947 | 246.9688 | 0.307803 | 253.9213 | 0,0 |
| `neg_wrong_crop` (1 cell) | negative | 8.4287 | 63.75 | 0.04819 | 1.2244 | 1,1 |
| `neg_wrong_colour` (red +12) | negative | 0.5009 | 5.0521 | 0.08122 | 13.007 | 0,0 |

The control pair is the sips PDF and the driver's raster PDF, two producers from different code bases. `win_base` is excluded because the product sink never draws vector rectangles. Its 7.57 tile comes from one row, y=449, painted one cell above the grey ramp across its full width; the worker measured this, and whether the driver or pdfium's snapping causes it is unverified.

### Frozen tolerances

A page passes only when every line holds. Tolerance is set above the larger control.

| Metric | Control max | Tolerance | Negative that it decides, and its margin over tolerance |
|---|---|---|---|
| `best_shift` | 0,0 | exactly 0,0 | wrong crop, 1 cell |
| `max_tile_mad` | 5.1507 | 10.0 | wrong crop 6.4x, wrong photo 24.7x |
| `patch_max_delta` | 2.2264 | 4.0 levels | wrong colour 3.3x, wrong photo 63.5x |
| `frac_over_8` | 0.023018 | 0.03 | wrong colour 2.7x, wrong crop 1.6x, wrong photo 10.3x |

Each negative fails by at least 3x on a deciding metric, or by an exact shift. `max_tile_mad` alone cannot gate colour, since the wrong-colour page scores 5.05 and sits under the 5.15 control. A colour error of 4 levels or fewer on a patch passes. The numbers rest on two control PDFs of one fixture at 100 DPI, and `Microsoft Print to PDF` sets the upper control, so I2a may tighten them for the lossless PDF sink through a new control run.

## Picks

**Caption font.** Liberation Sans 2.1.5 Regular and Bold, already embedded, per both rulings. `crates/fotella-edit/assets/fonts/liberation-2.1.5/LiberationSans-Regular.ttf` hashes to `76d04c18ea243f426b7de1f3ad208e927008f961dc5945e5aad352d0dfde8ee8`, and `LiberationSans-Bold.ttf` to `788abee4c806d660e8aee46689dd8540cd4bb98da03dcc9d171ce3efd99a9173`, both equal to `UPSTREAM.md`. Each maps 2327 code points, confirmed by fontTools. The corpus `caption_corpus.txt` is fully covered for ASCII, dates, Latin-1, Latin Extended, Greek, Cyrillic and common symbols. CJK, Arabic and emoji lines are missing, and they are out of 1.0 caption scope.

**PDF writer.** `pdf-writer` 0.15.0, crate SHA-256 `f5e456864a7a304047bff84977dc6fb162bd956475d40ba50b2dcecaada7f753`, is `MIT OR Apache-2.0` (`Cargo.toml:36`). It accumulates: `Pdf` wraps a `Chunk` holding one `Vec<u8>` (`src/chunk.rs:34-38`), `finish` returns it (`src/lib.rs:307`), and `Stream` copies a whole slice with no incremental API (`src/object.rs:1148-1160`, worker read). A 2550 by 3300 RGB page is 24.08 MiB, so 16 incompressible pages are 385.2 MiB and 64 pages are 1540.8 MiB, against a 64 MiB budget and the 48 MiB peak bar. Measured in a scratch crate at 16 pages: 602,767,360 bytes peak RSS accumulating, 12,533,760 bytes writing each band straight to the file.

Fable's ruling 2 therefore selects **a small streaming writer in `fotella-print`**, and `pdf-writer` does not enter the lock. Using its chunks with hand-managed file structure also worked, but it depends on cutting `endobj` out of the crate's pretty-printed output, and it still needs the same xref and stream code. Astra's ruling asks that the writer complete the 16-page case, which the scratch stream mode did; the product writer proves it again at I1 and I2a.

## What I0 can rely on

The `lp` flags, the request-id receipt, the IPP nonce route, `lpszOutput` without a prompt in session 0, `StretchDIBits` per band, `AbortDoc`, the oracle and its tolerances, the font and the writer route. Lifecycle tokens in section 3.10 stay as written.

It cannot rely on a real device, a completed-by-printing state on CUPS, or a Windows console session.
