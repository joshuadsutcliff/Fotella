# Phase 6A print contract (P6A-I0)

Date 2026-11-06. Authority: Phase 6 plan sections 3.3 to 3.11 (`Areas/Work/Projects/Fotella/Prep/2026-11-05-Phase-6-Print-and-Video-Plan.md` in the vault), the 2026-11-06 Astra and Fable rulings, `docs/2026-11-06-phase-6a-print-spike.md` (the spike) and Kiro's 2026-11-05 licence ruling. This document freezes the 6A surface for P6A-I1 onward.

**Citation base.** Every `path:line` without a prefix is at commit `e590bf120432191b36e66c8dfe5ea57a0de8b11d` on branch `p6a-i0-skeleton` (the compile-only skeleton, parent `3c03adf`). It is not on `main`. Citations marked `main:` are at `main` head `6ebb094`. Skeleton paths are verified with `git show p6a-i0-skeleton:<path> | sed -n '<line>p'`.

**Status of the three-host skeleton gate.** Passed on 2026-11-06 at `e590bf1`. `cargo check --workspace --locked` printed `Finished` and `cargo deny --locked check licenses bans` printed `bans ok, licenses ok` on `macos-build-host`, on `plex` (ssh) and on `sigmagamehostvm` (ssh). `plex` and `sigmagamehostvm` report `rustc 1.99.1`, and both ran from a `git archive` of that commit.

## 1. Decisions flagged for Josh

| Id | Decision | Where |
|---|---|---|
| D1 | The two rulings conflict on the source snapshot. Astra item 10 requires a sealed private disk snapshot. Fable item 10 requires no retained copy. The conductor froze Fable's route (section 5). The reason: a copy doubles disk for a 64-input collage, and the hash rechecks catch a same-size, same-mtime change before a file is published and before `EndDoc` on the Windows sink. Astra's falsifier is adopted as the I1 and I2c gate. Josh reviews this choice before I1 opens. | section 5 |

## 2. Core types

Core owns generic job state. Concrete requests stay in `fotella-print`.

| Item | Citation |
|---|---|
| `OutputJobId(pub u64)` | `crates/fotella-core/src/output.rs:5-6` |
| `OutputProgress { completed_units, total_units }` | `crates/fotella-core/src/output.rs:9-13` |
| `OutputJobState<R, E>`, eleven variants | `crates/fotella-core/src/output.rs:17-30` |
| `OutputJobState::token` | `crates/fotella-core/src/output.rs:34-48` |
| module exported | `crates/fotella-core/src/lib.rs` (`pub mod output;`, one line added at `e590bf1`) |
| `CancelToken`, already in core | `main:crates/fotella-core/src/cancel.rs:8` |

## 3. Print types and bounds

Geometry is in points.

| Item | Citation |
|---|---|
| Bounds: `MAX_PAGES_PER_JOB` 64, `MAX_SLOTS_PER_PAGE` 36, `MAX_COLLAGE_INPUTS` 64, `MAX_PRINT_DPI` 600, `MAX_PAGE_PIXELS` 70,000,000, `BAND_ROWS` 256 | `crates/fotella-print/src/layout.rs:5-12` |
| `PaperSize`, nine variants, `token`, `parse`, `size_pt` | `layout.rs:15-28`, `:33`, `:53`, `:74` |
| `Orientation`, `MarginPt`, `FitMode` (`token` `:100`, `parse` `:107`) | `layout.rs:80`, `:86`, `:94` |
| `OutputProfile { Srgb, DisplayP3 }`, `token`, `parse`, `builtin_profile` | `layout.rs:117-120`, `:123`, `:130`, `:139` |
| `PrintTemplate`, `token` `:165`, `parse` `:175` | `layout.rs:148` |
| `PlacementSlot`, `PageLayout`, `LayoutDocument` | `layout.rs:195`, `:206`, `:214` |
| `CollageMode` (token only, no parser), `CollageSpec`, `layout_collage` | `collage.rs:7`, `:17`, `:28`, `:40` |
| `OutputTarget { PdfFile, RasterFile, PrintSpool }` | `lib.rs:20-33` |
| `OutputSource`, `OutputSources` | `lib.rs:38-48`, `:51` |
| `SpoolJobReceipt`, `OutputReport` | `lib.rs:54-58`, `:61-69` |
| `OutputError`, ten variants, `token` | `lib.rs:72-83`, `:87-100` |
| `compose_band`, `write_pdf`, `validate_pdf` (all `todo!()` bodies) | `compose.rs:9`, `pdf.rs:10`, `validate.rs:8` |
| `fotella-print` manifest: `fotella-core`, `fotella-image`, `fotella-export` only; workspace member added | `crates/fotella-print/Cargo.toml:8-11`, `Cargo.toml` (one `members` line) |

Amendments to plan 3.9, all compiled:

- `OutputSource` holds path, content hash, stat (`fotella_core::durable::SourceStat`), file key (`[u8; 16]`), edit record, metadata and colour (`lib.rs:38-48`). The plan's sketch lacked stat and file key.
- `OutputProfile` is `Srgb` and `DisplayP3` only (`layout.rs:117-120`). `builtin_profile` maps onto `main:crates/fotella-image/src/colour.rs:113-120`.
- `SourceStat` is `main:crates/fotella-core/src/durable.rs:173`, `stat_source` is `:190`, `file_key` is `:93`.

## 4. Serialized tokens

| Surface | Tokens | Status |
|---|---|---|
| `PaperSize` | `letter`, `legal`, `tabloid`, `a4`, `a3`, `photo_4x6`, `photo_5x7`, `photo_8x10`, `custom:<w_pt>x<h_pt>` | compiled, `layout.rs:33`, `:53` |
| `PrintTemplate` | `single`, `multi_up:<rows>x<cols>`, `contact_sheet:<rows>x<cols>` | compiled, `layout.rs:165`, `:175` |
| `CollageMode` | `grid`, `mosaic`, `frame_mosaic`, `contact_sheet` | compiled, `collage.rs:17` |
| `FitMode` | `contain`, `cover` | compiled, `layout.rs:100`, `:107` |
| `OutputProfile` | `srgb`, `display_p3` | compiled, `layout.rs:123`, `:130` |
| `OutputJobState` | `queued`, `reserving`, `rendering`, `flushing`, `validating`, `publishing`, `submitting`, `succeeded`, `unknown`, `cancelled`, `failed` | compiled, `output.rs:34-48`, pinned by the test at `output.rs:55-93` |
| `OutputError` | `layout_bounds`, `destination_exists`, `memory_refused`, `spool_unavailable`, `spool_failed`, `validation_failed`, `source_changed`, `source_decode`, `io`, `cancelled` | compiled, `lib.rs:87-100`; the test at `lib.rs:107-139` pins nine of the ten, and I1 adds `memory_refused` when `MemoryError` can be built in that test |
| `EditStep` print-pdf | `print-pdf=<path>:<template>:<paper>:<dpi>` | not compiled, owned by I3 |
| `EditStep` print-spool | `print-spool=<template>:<paper>` | not compiled, owned by I3 |
| `EditStep` collage | `collage=<mode>:<paper>:<dpi>:<out_path>` | not compiled, owned by I3 |

The three `EditStep` tokens are reserved strings. The frozen code owner is the Codex lane at I3, which adds them to `EditStep` (`main:crates/fotella-ui/src/edit.rs:112`; the plan cites `:107`, which has moved). A token change after this commit needs a contract amendment.

## 5. Source snapshot (decision D1)

At enqueue the app captures, per source: path, blake3 content hash, `SourceStat`, file key, edit record, metadata and colour (`lib.rs:38-48`). The composer reads only this capture. No byte copy of the source is retained.

| Moment | Check | Failure |
|---|---|---|
| Before each band | stat recheck against the captured `SourceStat` | `OutputError::SourceChanged { path }` |
| Before publish, after validation | content hash recomputed through the uncached reader | `SourceChanged` |
| Before the spool intent is written | content hash recomputed | `SourceChanged` |
| Windows GDI sink, after the last band and before `EndDoc` | content hash recomputed; on mismatch `AbortDoc` | `SourceChanged` |

A `SourceChanged` job leaves no output and no stage. The publish check runs before the cancel point, so a changed source never becomes visible in a file. The intent check runs before the intent record (section 8), so a refused job leaves no intent. CUPS submits a staged and validated PDF, so the intent check covers it. The Windows sink sends bands to the spooler after the intent, so it needs its own check before `EndDoc`, and that refusal leaves an intent whose outcome is recorded as `source_changed`.

**Limits.** An uncooperative external writer that restores the original bytes between two checks is outside this contract. A band already composed may have read changed bytes, and the final hash refuses the job. Same-size, same-mtime replacement is caught by the hash recheck and not by the stat recheck. If the publish-time hash of 64 inputs exceeds the band budget on `sigmagamehostvm`, the Fable item 10 fallback hashes only inputs whose stat changed. That fallback fails the gate below for the same-size same-mtime case, so it needs Josh's word before it is used, and the contract then states the same-second rewrite window.

**Gate at I1 (Astra's falsifier).** A replacement, and an in-place same-size same-mtime edit, between two bands must each end in `source_changed` with no output. Mixed output fails the gate. I2c repeats both cases on the Windows sink, where each must end in `AbortDoc` with no spool output.

## 6. Lifecycle and cancellation

States are the eleven in section 4, unchanged after I0a. Transitions run in the order `queued`, `reserving`, `rendering`, `flushing`, `validating`, `publishing`, then either `submitting` or `succeeded`. `succeeded`, `cancelled`, `failed` and `unknown` are terminal. `unknown` arises only from `submitting` (`spool/mod.rs:19-28`).

| State | Cancel point | Outcome of a cancel |
|---|---|---|
| `queued` | any time | `cancelled`, no resource held |
| `reserving` | admission wait (I0c), refusal timeout 5 s | `cancelled`, stage removed by its guard |
| `rendering` | between bands and between photos | `cancelled`, stage removed |
| `flushing` | before the flush call | `cancelled`, stage removed |
| `validating` | before the verify read and between validator reads | `cancelled`, stage removed |
| `publishing` | last token check before the rename (plan 3.6 step 6) | wins: no output, no stage |
| `publishing`, after the rename | none | loses: reports the published outcome (R1) |
| `submitting` | before the intent record | `cancelled`, nothing spooled |
| `submitting`, after the intent record | none that promises | cancel cannot promise that nothing printed |

The rename is the linearization point for file output (`main:crates/fotella-core/src/durable.rs:1164`; tests `main:crates/fotella-core/tests/publisher.rs:423` and `:441`).

Policy targets from Astra item 7: cancel observed within 250 ms, admission timeout 5 s, shared unit of work completes or yields within 1 s. These are targets and no measurement backs them yet. Fable item 7(c) sets the wait bound at twice the longest unit of work measured on `sigmagamehostvm`, and I1 reprices it from that measurement. A single blocking call (the flush, the verify read) is bounded by the call and not by the token, and I1 and I2a measure it.

## 7. Memory, colour and fonts

**Memory.** Every allocation sits under a lease taken before allocation. Admission before source decode is P6A-I0c, in progress, and its shape stays `inferred` until it compiles. I1 gates on 16 pages at 300 DPI from 64 inputs under a 64 MiB budget with `peak_leased_bytes <= 48 MiB`.

**Colour.** Output profiles are `Srgb` and `DisplayP3` (`layout.rs:117-120`). Embedded RGB and grey ICC profiles on import keep converting to the working space, AdobeRGB included. `BuiltinProfile` stays `Srgb`, `DisplayP3`, `LinearRec709` (`main:crates/fotella-image/src/colour.rs:113-120`, verified). An AdobeRGB output preset is 1.1 work.

**Font.** Liberation Sans 2.1.5 Regular and Bold, as already embedded in `crates/fotella-edit/assets/fonts/liberation-2.1.5/`. Digests and rights are in `docs/asset-register.md`. Each face maps 2327 code points (spike). The face is used unmodified and unsubsetted. CJK, Arabic and emoji captions are out of 1.0 scope. A missing glyph renders the font's `.notdef`, and I1's golden tests it.

**Slot-size route.** Each photo renders at full size and is resampled in the print crate, one photo at a time, with leases released between photos. A governed slot-size mode in the edit surface is a fallback only if I1's measurement fails, and that reopens the P4-I2b surface.

**Live Photo.** Two catalog rows linked by `live_photo_content_id`, with no new `MediaKind` variant. P6B owns it.

## 8. Spool

`SpoolRunner` carries a deadline on both calls (`spool/mod.rs:37-40`). `SpoolRequest` is `spool/mod.rs:10-16`, `SpoolAttempt` is `:19-28`, `SpoolLookup` is `:31-35`.

| OS | Submit | Receipt | Lookup |
|---|---|---|---|
| macOS, Linux (CUPS) | `lp -d <queue> -t <nonce> -n <copies> <file>` | the printed request id | by id: `lpstat -W not-completed -o <queue>`, then `-W completed`. By nonce: IPP `Get-Jobs` with `requesting-user-name` and `my-jobs` through `ipptool`, reading `job-name`. A missing `ipptool` yields `LookupFailed`, so the job is `Unknown` |
| Windows (GDI) | `StartDocW` with `lpszDocName = nonce` (and `lpszOutput` for the test queue), `StretchDIBits` per band, `EndDoc`, `AbortDoc` on error | the positive `StartDocW` value, with `EndDoc` success | `EnumJobs` where it answers; an absent result is not evidence |

The Windows adapter judges by return values, because `GetLastError` is stale after successful spooler calls (spike). `lpstat -W completed` also lists cancelled jobs, so only the IPP `job-state` separates `canceled` from printed.

**Rules.**

- Every submission carries a client nonce in its title. Only a positive match resolves an outcome.
- The submission intent is persisted before the spooler is invoked.
- `Unknown` is durable across restart. The store is an app-owned append-only journal beside `library.sqlite`, on the import-journal precedent (`main:crates/fotella-app/src/import.rs:2`), and not a catalog schema step. The journal holds an `intent` record (job id, queue, nonce, copies, artifact path, UTC time) and an `outcome` record. On restart an `intent` with no `outcome` becomes `Unknown`. Record encoding and file name belong to I3.
- There is no automatic retry from `Unknown`. Retry is a user action.
- A crash after the intent may leave an uncertain job when nothing printed. That outcome is accepted.
- The caller's timeout does not free the worker. The worker owns its resources until the call returns.
- Fotella never silently retries. Exactly-once spooling is not promised.

## 9. PDF model

Pages are raster bands from the one band composer (`compose.rs:9`), written as image XObjects with an `/ICCBased` stream, PDF 1.7 header, `/MediaBox [0 0 w h]` within 0.01 pt. A small streaming writer in `fotella-print` writes them, with no external crate. `pdf-writer` 0.15.0 is rejected: it accumulates one `Vec<u8>` (spike, `src/chunk.rs:34-38`), so 16 incompressible 2550 by 3300 RGB pages need 385.2 MiB against a 64 MiB budget. At 16 pages the spike measured 602,767,360 bytes peak RSS accumulating and 12,533,760 bytes writing each band to the file.

**Selection falsifier.** The product writer fails the 16 page, 64 input case under 64 MiB at I1 or I2a. `validate_pdf` (`validate.rs:8`) reads through `UncachedReader` (`main:crates/fotella-core/src/durable.rs:540`) and checks header, `xref` offsets, trailer, `/Count`, `/MediaBox` and `/ICCBased`. Format parsing stays out of core. Searchable PDF text is a separate scope decision.

## 10. Oracle

Tool: pypdfium2 5.15.0 on pdfium 159.0.8146.0, host-installed under a scratch directory, never in the build (`docs/asset-register.md`). The expected image is computed from the fixture specification by the harness's own geometry routine and shares no code with Fotella (spike, `ci/spike/p6a-i0a/` on branch `p6a-i0a-spike`). One set of tolerances holds on all three OSes, since the six control and negative PDFs rasterise to byte-identical pixels on every host.

| Metric | Control max | Frozen tolerance |
|---|---|---|
| `best_shift` | 0,0 | exactly 0,0 |
| `max_tile_mad` | 5.1507 | 10.0 |
| `patch_max_delta` | 2.2264 | 4.0 levels |
| `frac_over_8` | 0.023018 | 0.03 |

A page passes only when every line holds. Negatives and margins: wrong photo fails `max_tile_mad` by 24.7x and `patch_max_delta` by 63.5x; wrong crop (1 cell) fails `best_shift` and `max_tile_mad` by 6.4x; wrong colour (red +12) fails `patch_max_delta` by 3.3x and `frac_over_8` by 2.7x. Limits: a colour error of 4 levels or fewer on a patch passes, `max_tile_mad` alone cannot gate colour, and the numbers rest on two control PDFs of one fixture at 100 DPI. I2a may tighten them for the lossless PDF sink through a new control run, and the new run replaces this table. Coverage: band composer at I1, PDF sink at I2a, Windows sink at I2c.

## 11. Evidence of the spool rows

The spool rows of the freeze rest on three `acknowledged` receipts (spike, Spool legs): `macos-build-host` (macOS 27.0.1, queue `fotella-hold`, job `fotella-hold-2`), `plex` (Ubuntu 24.04.4, same queue and job id) and `sigmagamehostvm` (Windows Server 2022, `Microsoft Print to PDF`, job `8`). Receipts and oracle logs are under `ci/lan-logs/2026-11-06/p6a-i0a/`.

Limits:

- Both CUPS queues are disabled. No real device was reached and no job was seen completing by printing.
- CUPS has no completed-by-printing state in this evidence.
- Windows ran over SSH in session 0 only. A console session was not run.
- The `Microsoft Print to PDF` queue returns no job after completion, so lookup there proves nothing by absence.

I4 adds a separate real-queue receipt matrix. A skipped test on a host without a queue is `incomplete`, and a green cargo run alone does not certify three-OS spool acceptance.

## 12. Open limits

- **`unsafe_code`.** No such lint exists. `rg -n 'unsafe_code' Cargo.toml crates/*/Cargo.toml crates/*/src/lib.rs` prints nothing, so the Windows adapter's FFI needs no lint change.
- **Windows dependency.** `windows-sys = "=0.61.2"` with `Win32_Storage_Xps`, `Win32_Graphics_Gdi` and `Win32_Foundation` enters the manifest at I2c. The skeleton manifest has no such line (`Cargo.toml:8-11`).
- **Validation gap.** Between validation and rename another process with write access can change the stage (plan 3.6). The hash recheck in section 5 narrows that window and does not close it.
- **Admission.** I0c compiled and closed at `84bc50c`: `crates/fotella-core/src/memory.rs` (`admit`, `AdmissionPermit`, `UnitGuard`).

## 13. Obligations and assets

The 6A rows R1, R5 and R6, with R7 to R9 as pointers, are in `Areas/Work/Projects/Fotella/Prep/Lifecycle-Obligation-Register.md` in the vault. R1 and R6 landed at I0b (`0a7e917`, `320ab35`, `e17fc64`). R5 is open until I2b, I2c and I4. The asset register is `docs/asset-register.md`. The increment ledger is `docs/ledgers/2026-11-06-phase-6a-increment-ledger.md`.

## 14. Freeze checklist

| Plan 3.4 freeze item | Section |
|---|---|
| 3.9 types | 2, 3 |
| 3.10 tokens | 4 |
| lifecycle states after I0a | 6 |
| source snapshot | 5 |
| cancellation boundaries | 6 |
| colour scope | 7 |
| font | 7 |
| PDF model | 9 |
| slot-size route | 7 |

## 15. Amendments at P6A-I1 (2026-11-06)

Each changes a frozen row above because the code could not honour it as written.

- **`compose_band`.** It takes `permit: &AdmissionPermit` and returns `LeasedBand`, RGB8 in the output profile, not RGBA8: the frozen signature had no way to lease, and every sink wants RGB. `BandComposer` is the job path, and `compose_band` is random access that replans per call and does no hash recheck.
- **`plan_document(doc, sources, budget_bytes)`.** New. Each source plans under `max(budget * 3 / 4 - rasters - band, samples + 24 MiB)`. `DocumentPlan.minimum_budget_bytes` is the stated minimum. A fixed per-source budget refused 12 MP and 24 MP photos under a 1 GiB governor, recorded in `crates/fotella-print/tests/large_sources.rs`. Sinks use `BandComposer::with_plan`, the admitting plan's decision.
- **Permit mode.** A document with any tiled source runs one Exclusive permit for the whole job, because `plan_image_work` serializes every non-contiguous plan and `execute_plan_admitted` requires it. So section 6's unit and yield policy applies only to contiguous documents. Under a generous budget ordinary photos run Shared and yield; a test proves it. Falsifier: a real job starves the UI for longer than the operator accepts, which then needs an exclusive hold per photo in core.
- **`edit_record`.** The bytes of the photo's whole `.fotella.ini` sidecar captured at enqueue, keyed by the source path's file name. Empty means identity. Read by `fotella_edit::sidecar::read_record_bytes`. I3 captures these bytes.
- **Captions.** Bundled faces only, through `render_text_float_governed_bundled`, so a caption cannot change with the host's fonts. Section 7's `.notdef` clause is tested in `crates/fotella-print/tests/rulings.rs` against the font's own cmap, on `macos-build-host` only.
- **Raster route.** `write_raster` is single-page, always spills, and refuses Display P3 with `layout_bounds` because `export_tiled` embeds sRGB. The final hash recheck precedes `export_tiled`, so the window between that recheck and its publish stays open, as in section 12's validation gap.
- **Collage margins** equal `spacing_pt`, since `CollageSpec` has no margin field. Background alpha is ignored, since bands are RGB8.
- **Decision D1** was not reviewed by Josh before I1 opened. The lane brief ordered I1 and replaced Josh's decisions with the rulings, so Fable's route stands as frozen in section 5.

**Measurements on `macos-build-host`, debug build.** 16 pages from 64 inputs under 64 MiB: peak leased 44,274,720 bytes against the 48 MiB bar, longest band 956 ms and 946 ms over two runs, longest photo 576 ms, worst cancel latency 2.68 ms and 26.1 ms over two runs, between units. Section 6's 1 s unit target has no margin here, and it is unmeasured on `sigmagamehostvm`, so Fable item 7(c)'s wait bound is still not repriced. A single render is not interruptible: cancel is observed between photos and bands.

## 16. Amendments at P6A-I2a (2026-11-06)

- **`write_pdf`.** It takes `governor: &MemoryGovernor` and `job_id: OutputJobId`, since the frozen signature could not lease. It plans, admits and publishes itself, through `publish_new_verified`. `validate_pdf` takes an `UncachedReader`, a permit and a cancel token; `validate_pdf_file` opens the reader.
- **One image per page, uncompressed.** Stacked band images can seam at fractional positions, so bands stream into one image stream with an exact `/Length`. No deflate edge entered the lock, so a Letter page at 300 DPI is about 25 MiB and the 16-page case is 403,928,065 bytes. Compression can be added later without changing this contract's tokens.
- **Order at the publisher.** The source hash recheck runs inside the publisher's validator step, right after the structure check, because the publisher has no hook between validation and its last cancel check. The order in section 5 holds.
- **Size bound.** A file that could reach a ten-digit xref offset limit (`PDF_MAX_OFFSET`, 9,999,999,999) is refused `layout_bounds` before staging: 48 A3 pages at 600 DPI refuse, 47 do not. The frozen `MAX_PAGES_PER_JOB` alone would have allowed an invalid file.
- **`check_document`.** Each page must equal `page_size_pt(paper, orientation)` within 0.01 pt, pixel sizes are range-checked before any cast, and a slot that rounds to zero pixels is refused.
- **Orientation.** The probe does not expose orientation, so each source plans for its stored size and its transpose, taking the worse. An orientation-6 JPEG and a `Rotate` record complete at exactly the minimum.
- **Limit: free disk.** Planning and rendering read free temporary disk separately. A flip can move a tiled render to a larger edge, and then the permit's child governor refuses it with `memory_refused`. It fails cleanly with no output. Untested.

**Evidence on `macos-build-host`, debug build.** 16 pages from 64 files under 64 MiB: peak leased 45,331,904 bytes against the 48 MiB bar. Oracle pypdfium2 5.15.0 on pdfium 159.0.8146.0, frozen tolerances unchanged: control `best_shift` 0,0, `max_tile_mad` 0.3333, `patch_max_delta` 0, `frac_over_8` 0. Wrong photo fails `max_tile_mad` by 24.7x and `patch_max_delta` by 63.75x; wrong crop fails `best_shift` at 1,1 and `max_tile_mad` by 6.38x; wrong colour fails `patch_max_delta` by 3x and `frac_over_8` by 2.52x. Oracle coverage is `Srgb` at 100 DPI on this host only: Display P3 is checked for its ICC bytes and was not rasterised, and `plex` and `sigmagamehostvm` have not run this gate. Oracle tests are ignored unless `--include-ignored` is passed, and then an unset `FOTELLA_ORACLE_PYTHON` panics.

## 17. Amendments at P6A-I3 (2026-11-06)

- **Journal.** Section 8 left encoding and file name to I3. The file is `output-journal.fojl` beside `library.sqlite`, with spool artifacts in `output-artifacts/` beside it (`crates/fotella-app/src/output_worker.rs:62-66`). An 8 byte header (`FOTOUTJ` plus a version) precedes `fotella_catalog::import::frame_payload` frames, each followed by a file flush. A frame is torn only when the file ends before the length its header gives; its bytes are copied to `output-journal.fojl.torn-<seconds>` and the file is cut to the last whole frame. A frame that fits and fails its check, or a frame header under four bytes, is corrupt (WI-06, 2026-11-10): the file is renamed to `output-journal.fojl.corrupt-<seconds>` and never deleted, a fresh journal starts with the records that still check, every job they leave unresolved is listed as outcome unknown with the journal preserved, nothing is retried, and `OutputWorker::journal_notice` carries one notice. A journal with a bad magic, a newer version, an oversize length or a record that does not decode is left untouched: spool is refused and file output keeps working.
- **Version 1 records print.** Section 15 says empty means identity, and a folder sidecar with no section for this photo reads as an empty version 1 record, so that case is the identity too. A non-empty version 1 record renders through the frozen byte renderer the export uses (`compose.rs` `render_v1`, `v1_source_plan`) and is not migrated. It leases 16x the source RGBA8 as the export does, so a large version 1 photo can refuse with `memory_refused`. One version 1 render is not interruptible and does not yield a Shared unit. A non-empty version 1 record on a RAW photo refuses, as export does.
- **Enqueue thread.** Capture hashes every source inside `enqueue`, so the gallery runs it off the UI thread and ignores a second press until the answer arrives.
- **Band route copies.** `RasterJob` has no copy count, so the Windows route refuses `copies != 1` at enqueue.
- **Retry.** One retry per `Unknown` job, across restart. The retried job stays `unknown`. A file route retry resends the stored artifact after checking its hash. A band route retry works within the session only, since sources are not journalled.
- **Artifacts.** An artifact is kept on `Unknown` and deleted on acknowledge or refuse. At open only artifacts the journal names as resolved are removed, so a crash before the intent leaks one.
- **Limit.** Two app instances on one journal are not guarded: one shows the other's in-flight job as `unknown`.

## 18. Amendments at P6A-I4 (2026-11-07)

- **Journal truncation.** A journal cut always goes through its own write handle, since an append handle on Windows cannot set the file's length. A failed append rolls back. If the rollback also fails, the journal is marked broken for the session: spool refuses and file output keeps working.
- **Artifacts.** This replaces the section 17 rule. An artifact is removed once no job sharing it is running or is an `unknown` that can still be retried. So it also goes on a `Found` lookup, and at open for a retried original. Limit: a runner still alive past its deadline is invisible to the table and can lose the file, and that job stays `unknown`.
- **Found state.** A nonce lookup of exactly `ipp-state:7` or `ipp-state:8` resolves to `failed` with token `spool_failed`, since the spooler says the job was cancelled or aborted. It is outcome kind 5, and the journal version stays 1, so an older build refuses a journal holding it and leaves it untouched. Any other `Found` state shows `Spooled`, which means accepted and not printed.
- **Restored `failed` rows.** Such a job reappears on every open, since nothing dismisses it. The conductor kept this so a restart cannot lose the fact that it did not print.
- **Retry.** A retry that ends before its intent is written gives the original its one retry back.
- **R1 wording.** A cancel at `PublishCheckpoint::BeforeRename` loses and reports the published outcome. The winning point is the last token check, per section 6, and both cases are tested.
- **Known limits, not fixed.** On the band route the hash recheck before the intent acquires scratch from the parent governor while the job's permit is held, so a job at the budget's edge could fail cleanly before the intent (read from the code, not run). `cancellable` stays true briefly between the last token check and `BeforeRename`; the outcome reported is still true.

**Evidence.** `ci/lan-logs/2026-11-07/p6a-i4/MATRIX.md`. Section 11's limits still hold: disabled CUPS queues, no physical device, Windows session 0 only.
