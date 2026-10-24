# Increment 10 wide still decoder contract and video frame seam, 2026-10-23

Plan row 10: "Wide still decoder contract: add one codec family per fixture set, then expose the video frame contract." Acceptance test: `wide_decoder_contract_preserves_depth_and_colour`.

Claude Code built this increment alone, from HEAD 4cd079a, on sigmamini (macOS, Darwin 27.0.0, Apple M4). A second agent verifies it.

## Result

Every still decoder now returns one result, `fotella_image::DecodedSource`. JPEG, PNG and TIFF decode through it at native depth, and the RAW worker's frame enters it unchanged. TIFF is the one codec family this increment adds. It turns on through a feature flag on the existing `image` dependency, and `Cargo.lock` gains no package. A 16-bit TIFF reaches the version 2 executor as 16-bit samples with its embedded profile, and the app's version 2 export of a TIFF goes that way. `fotella-video` now holds the frame contract, a leased frame queue and frame capture into the working format. It has no decoder, playback or transcoding, as the brief asked. The catalog carries `media_kind`, `decode_capability`, `declared_colour` and `duration_ms` as rebuildable projections.

The acceptance test passes. Three planted faults each made it fail: a narrowing of the 16-bit sample path, a dropped profile, and a profile kept in the descriptor but not applied to the pixels.

## The shared contract

`crates/fotella-image/src/source.rs`.

```text
DecodedSource
  metadata: SourceMetadata
    family               Jpeg | Png | Tiff | Raw
    width, height        display order when orientation_applied
    orientation          EXIF 1..=8
    orientation_applied  true for rasters; false for RAW (develop applies it)
    bits_per_sample      8 or 16 for a raster; the sensor's for RAW
    channels, alpha
    colour: InputColour  Raster(SourceColour::Embedded(ProfileInfo) | AssumedSrgb)
                         | Camera { make, model, matrices }
  pixels: SourcePixels   EncodedRaster(EncodedRaster) | LinearRaw(LeasedRawFrame)
  preview: Option<EmbeddedPreview>
  diagnostics: Vec<Diagnostic { kind: Assumption | Fallback, text }>
```

- `EncodedRaster` holds `NativeSamples::U8` or `NativeSamples::U16`, interleaved, in display order, plus the parsed profile and the decode lease. Conversion into the working space is a separate step. `to_working(governor)` builds a whole leased frame, and `tile_source()` feeds the tiled and contiguous executor paths. Both read the native samples, in runs of 256 pixels through two fixed scratch buffers (6,144 bytes).
- `LinearRaw` wraps `LeasedRawFrame` as the worker returns it, lease included. It enters the working space through `raw::plan` and `raw::develop` as before. `DecodedSource::from_raw` records a missing orientation, a missing as-shot white balance and missing colour matrices as assumptions.
- Diagnostics today: `no embedded ICC profile; the samples are taken as sRGB` for an untagged raster, `only the first TIFF image (IFD 0) is decoded` for every TIFF, and the three RAW assumptions above. No path in this build is a fallback, so no `Fallback` diagnostic is emitted yet.
- `preview` is `None` for every family. No decoder in this build returns an embedded preview.
- Families are checked by the detected format, not by what the linked `image` can decode. `rawler` enables `image`'s default formats for the worker build, so feature unification links BMP, GIF, WebP and the rest into workspace builds. The contract refuses each of them with `ImageError::UnsupportedFormat` ("the decoder contract enables JPEG, PNG and TIFF only"), rather than decoding a family nobody enabled.
- PSD is refused by its `8BPS` signature, before any decode: `PSD stays recognised but unsupported until a tested decoder is chosen`.
- Floating-point samples are refused: `floating-point samples carry no declared transfer; refused until a fixture settles their reading`.

### Existing decoders behind it, output unchanged

`decode_working_bytes` (and so `decode_working_file`) now runs through the contract: `decode_source_bytes`, then the raster's conversion. A verbatim copy of the earlier body stays in `colour.rs`'s tests as `legacy_decode_working_bytes`. `contract_matches_the_earlier_working_decode` compares the two on JPEG and on PNG in 8 and 16 bits, grey, grey with alpha, RGB, RGBA, untagged and Display P3 tagged: 10 layouts. Pixel bits, orientation and colour record are identical on all 10. The export tests that call `decode_working_file` pass unchanged.

One behaviour changed: `decode_working_bytes` used to decode whatever format `image` guessed, which under feature unification included BMP and WebP. It now refuses those. No production path calls it with such a file.

`decode_bytes`, `decode_file` and `decode_file_governed`, the RGBA8 path for thumbnails and the version 1 renderer, are untouched. They are the frozen byte path's input, so they do not move behind the contract. Their only change is that `tif` and `tiff` are now in `DECODABLE_EXTENSIONS`, so thumbnails and the version 1 renderer can open a TIFF as RGBA8. That reaches no stored golden, and no golden changed.

### Colour and the increment 8 clamp

An embedded profile converts through `Transform::to_working`, from the source profile into linear Rec.709. The increment 8 defect sits in the other direction, where the linear working profile is the *source* (`Transform::from_working`) and moxcms clamps its negative channels at the linear curve. In `to_working` the working profile is the destination, and negatives survive. The acceptance test shows it: Display P3 red arrives as (1.2251, -0.0420, -0.0197) after the executor, with the published matrix column at (1.2249, -0.0420, -0.0197). `colour::tests::embedded_profile_is_converted_and_recorded` shows the same on a PNG. Every new decode path therefore uses the non-clamping direction, and none uses `from_working`.

Not covered: an input profile with lookup tables goes through moxcms's table path, and no fixture checks negative values on that path.

### The TIFF profile

`image` 0.25.10's TIFF decoder returns no ICC profile, even when tag 34675 is present. `tests/tiff_probe.rs` pins that, together with the rest of what the decoder does in this version: `Rgb16`, `Rgba16` and `L16` come back at 16 bits, orientation tag 274 is read, and 16-bit grey with alpha is refused. `source.rs` therefore reads tag 34675 from IFD 0 itself, in classic and BigTIFF, little and big endian, with type BYTE or UNDEFINED, inline or by offset, and a 64 MiB ceiling. A tag that is present but unreadable is an `ImageError::Colour` and is never dropped. `the_tiff_icc_reader_finds_refuses_and_bounds_the_tag` covers found, inline, absent, out of range, wrong type, oversized, and wrong byte order. The header probe seeks to the tag instead of reading the whole file.

## TIFF: the codec family, and its fixture evidence

`crates/fotella-image/Cargo.toml`: `features = ["jpeg", "png", "tiff"]` on the existing pinned `image = "=0.25.10"`, in both the dependency and the dev-dependency. `tiff` 0.11.3, `fax`, `weezl`, `half`, `quick-error` and `zune-jpeg` were already in `Cargo.lock`, because `rawler` enables `image`'s default formats. `git diff HEAD -- Cargo.lock` shows only new edges on `fotella-video`, to `fotella-core`, `fotella-edit`, `fotella-image` and `thiserror 1.0.69`, all already locked. **No new external crate.**

Fixtures are written by `crates/fotella-image/tests/support/tiff.rs` from the TIFF 6.0 baseline tags: one uncompressed strip, chunky, little-endian, with optional tags 274 and 34675. They are not produced by the decoder's own encoder, so a fixture is an independent oracle for what the file holds. An external reader (`sips`) was not run on them, because this session had no approval for it.

`crates/fotella-image/tests/tiff_family.rs`, 9 tests, all passing:

| Test | Evidence |
|---|---|
| `sixteen_bit_samples_reach_the_contract_unnarrowed` | `0x8000, 0x8080, 0x80ff, 0x0001, 0xffff, 0x0000` come back as exactly those `U16` samples; `bits_per_sample` 16; untagged reports `AssumedSrgb` plus its assumption diagnostic |
| `an_eight_bit_tiff_reports_eight_bits` | An 8-bit file says 8, not 16 |
| `a_tagged_tiff_carries_exactly_its_profile` | Display P3 and sRGB tags each come back as `Embedded` with that profile's exact `ProfileInfo` and bytes; no sRGB assumption is reported |
| `an_unreadable_profile_tag_is_refused_not_dropped` | An offset past the file end and a non-ICC payload are both `ImageError::Colour`; the probe records `Refused` |
| `orientation_is_applied_in_display_order` | Orientation 6, stored 3 x 2, decodes to 2 x 3 with every 16-bit sample where the EXIF definition puts it |
| `sixteen_bit_alpha_and_grey_keep_their_depth` | RGBA16 alpha is 40000/65535 exactly; grey 0x8000 and 0x8080 stay distinct; 16-bit grey with alpha is a decode error |
| `psd_and_disabled_families_are_refused_by_name` | PSD refused through bytes, the governed file decode and the probe; BMP magic refused as not enabled |
| `governed_decode_and_conversion_hold_exact_leases` | A budget one byte under `file + 2 x 6 x 851` refuses with nothing open; the decode lease is the native 5,106 bytes; the working frame lease is 851 x 16; the tile source gives the same bits as `to_working` at tile edge 16 over a 37 x 23 frame; settled after |
| `the_header_probe_reports_depth_and_declared_colour` | `TIFF, 3 x 2, 16 bits, 3 channels`, `embedded ICC: Display P3 (ICC 4.3, 598 bytes, digest fe15a50911f62099)` |

## Acceptance test

`crates/fotella-edit/tests/wide_decoder.rs`, `wide_decoder_contract_preserves_depth_and_colour`. The path is a file on disk, then `decode_source_file_governed`, then `EncodedRaster::tile_source`, then `plan_float_work` and `execute_plan` on a version 2 record, then the executor's working frame. The test also runs `to_working` and an export through the executor.

Depth. An untagged 16-bit RGB TIFF, 8 x 4. Adjacent samples share a high byte and differ in the low byte (`0x2000` and `0x2041`, and so on), so any 8-bit narrowing makes them equal. Each working value must match an sRGB decode of `sample / 65535`, written in the test and sharing no code with the conversion, within 1e-6. Each same-high-byte pair must stay ordered and distinct, through both the executor and `to_working`.

Colour. The same six 16-bit patches are tagged Display P3 and then sRGB:

- The descriptor must equal `Embedded(profile.info())` for each.
- P3 primaries must land on the published P3-to-Rec.709 columns within 2e-3, with negatives intact. Under the sRGB tag they must stay at the primaries.
- A 0x8000 and 0x8080 grey pair must differ by the 16-bit step within 5 percent, so the tagged path is depth-checked too.
- The export's `ColourRecord` must carry the declared profile, with `SourceSpace::Measured`.
- The two tags must give red values more than 0.2 apart. A mislabelled file cannot pass both arms.

Real output, `cargo test -p fotella-edit --test wide_decoder -- --nocapture`:

```text
depth: 96 samples through the executor and to_working, worst error 7.120e-9 against the 16-bit reference; 96 same-high-byte pairs kept apart
colour: Display P3 red -> [1.2251202, -0.042033516, -0.01965198], sRGB red -> [0.9999887, -6.830877e-6, 4.5451943e-6]
test wide_decoder_contract_preserves_depth_and_colour ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

### Planted faults

Git blob hash of `crates/fotella-image/src/source.rs` before planting: `a5cbb390b7d9edefa53ed4dce17d9a4eba90875f`.

| Run | Planted change in `source.rs` | Result |
|---|---|---|
| N1, the required narrowing | The `ImageRgb16` arm keeps its samples as `(v >> 8) * 257`: 16-bit storage, 8-bit values, and `bits_per_sample` still says 16 | Failed: `executor: sample 0 = 0x2000 decoded to 0.014443844, expected 0.014350239651263492 (an 8-bit path gives 0.014443843596092545)` |
| C1, dropped colour | The parsed profile is discarded for TIFF | Failed: `DisplayP3: the descriptor must name the embedded profile`, `left: Raster(AssumedSrgb)`, `right: Raster(Embedded(ProfileInfo { description: Some("Display P3"), ... }))` |
| C2, mislabelled colour | The descriptor keeps the profile, but the conversion ignores it | Failed: `DisplayP3 patch 0 channel 0: got 1, expected 1.2249 (all three: [1.0, 0.0, 0.0])` |

After each revert, the file hashed to `a5cbb390b7d9edefa53ed4dce17d9a4eba90875f` again, `grep -rn PLANTED crates/` found nothing, and the test passed.

## The app path

`SidecarEdits::export_v2` (`crates/fotella-app/src/edits.rs`) sends a `.tif` or `.tiff` original through `decode_source_file_governed` and the contract's tile source. It passes the decode's colour record to the export and records the decode row as `TIFF decode: CPU` through the new `fotella_edit::source_decode_node`. `a_tiff_export_decodes_through_the_contract_at_native_depth` exports a 16-bit TIFF with an Exposure stack. A TIFF exports as JPEG (quality 90), so the test sends both references through the same JPEG encode. The export equals the JPEG of the 16-bit render and differs from the JPEG of the 8-bit render. The decode row is `TIFF decode: CPU`.

JPEG and PNG keep their RGBA8 path into `export_v2`, with `AssumedSrgb`. That path drops a 16-bit PNG to 8 bits and ignores embedded profiles, and it did so before this increment too. Moving them onto the contract would change the pixels of existing version 2 stacks on those files, which the bump rule reserves for a new render version. That choice is not mine to make here (see "What remains open").

## The video frame contract

`crates/fotella-video/src/{frame,queue,capture}.rs`. The new dependencies are `fotella-core`, `fotella-image` and `thiserror`, plus `fotella-edit` for tests only. All are internal or already locked.

| Type | What it carries |
|---|---|
| `VideoFrame` | `FramePayload`, `VideoColour`, `timestamp: MediaTime`, `duration: MediaTime`, and its `MemoryLease` |
| `FramePayload` | `Yuv(YuvPlanes)` or `Texture(ExternalTexture)` |
| `YuvPlanes` | `YuvFormat { subsampling: Yuv420 / Yuv422 / Yuv444, bits: 8..=16 }`, luma size, `y`, `cb`, `cr` as `PlaneData::U8` or `U16` |
| `ExternalTexture` | platform handle, format name, size, `requested_bytes` |
| `VideoColour` | `primaries` (BT.709, BT.601 625 and 525, BT.2020, Display P3, unspecified), `transfer` (BT.709, sRGB, linear, PQ, HLG, unspecified), `matrix` (BT.709, BT.601, BT.2020 NCL, identity, unspecified), `range` (limited, full) |
| `MediaTime` | `value: i64` in units of `1 / timescale` |
| `FrameQueue` | bounded by frames and by leased bytes, FIFO, a `PressureRelief` registered with the governor |
| `CapturedStill` | the `LinearImage`, its lease, the source frame's timestamp, duration and colour, and the capture's diagnostics; `tile_source()` for the executor |

Leases:

- `VideoFrame::alloc_yuv` leases the planes' exact bytes as `MemoryKind::Queue` before any plane exists, and `debug_assert`s that the capacities equal the lease.
- `wrap_texture` leases `requested_bytes` as `MemoryKind::Gpu` before it takes the texture.
- `capture_still` leases `w x h x 16` as `CpuPixels` before the output exists, and holds no other buffer.

Each refusal allocates nothing. The queue refuses a frame past either ceiling and hands the frame back. Under pressure, `MemoryGovernor::relieve_pressure` drains the queue and returns its bytes, which is how a still job takes memory back from video.

Capture applies range, then matrix to R'G'B', then transfer to linear (extended to negatives by symmetry), then primaries to Rec.709 (computed from the chromaticities with a D65 white). Nothing is clamped. Tests:

- `the_primaries_matrices_match_published_values`: Display P3 and BT.2020 (BT.2087) to BT.709 within 1e-3.
- A limited-range BT.709 grey (Y 126) captures to the inverse OETF of (126 - 16) / 219 within 1e-6.
- BT.709 red (63, 102, 240) captures within 0.02 of (1, 0, 0). Code 16 is black in limited range and 16/255 in full range. BT.601 coefficients give a different colour from the same codes.
- 10-bit codes 502 and 503, which share their top eight bits, stay distinct and match their references within 1e-6.
- BT.2020 green captures to (-0.588, 1.133, -0.101) in Rec.709, negatives intact.
- Leases are exact; a one-byte-short budget refuses frames, textures and captures with nothing open; the queue's frame and byte ceilings and its relief work; texture capture and PQ are refused with their reasons.
- `a_captured_still_renders_through_the_version_2_executor`: a captured frame goes through `plan_float_work` and `execute_plan` like a decoded photo, and an empty stack returns its pixels unchanged.

Capture states its assumptions as diagnostics. The one that needs a decision: `the BT.709 transfer is inverted as the BT.709 OETF, giving scene light, not as BT.1886 display light`. Fotella's working space is scene-referred, so I chose the inverse OETF. A player that shows BT.1886 light will look darker than the captured still in mid-tones. The other diagnostics are chroma upsampled by repetition, and BT.709 assumed for unspecified fields.

## The catalog fields

`crates/fotella-catalog/src/index.rs`. New columns on `photos`: `media_kind TEXT`, `decode_capability TEXT`, `declared_colour TEXT`, `duration_ms INTEGER`.

- An index made before this increment gains them through guarded `ALTER TABLE ... ADD COLUMN` on open, and its rows are backfilled from their extensions (`an_index_from_before_the_media_columns_gains_them`).
- `media_kind` (`still`, `raw`, `video`) and `decode_capability` (`contract`, `raw-worker`, `recognised-unsupported`, `video-undecoded`) are rewritten from the extension on every upsert, from the tiers `fotella-image` owns.
- `declared_colour` is written by `probe_media`, a header read that decodes no pixels. Text: `embedded ICC: ...`, `none declared; decode assumes sRGB`, `refused: ...`, `not probed: ...`, or for RAW `camera RGB; the RAW worker reads the colour matrices at decode`. An upsert that sees a changed size or modification time clears it.
- `duration_ms` stays NULL: no demuxer exists.
- `media_facts_are_projections_that_rebuild_identically` scans a library of a tagged TIFF, an untagged TIFF, a PSD and a DNG, probes it, drops the index, rebuilds it, and gets identical facts.

## v1 byte path

The version 1 dispatcher, kernels and writers are unchanged. `git diff --quiet HEAD -- crates/fotella-edit/tests/goldens crates/fotella-edit/tests/render_version.rs` exits 0. No golden was regenerated.

## Verification

- `cargo test --workspace --no-fail-fast`: exit 0, 68 result lines, 599 passed, 0 failed, 4 ignored. The four ignored are the same four as at increments 8 and 9: `thumb_bench`, `display_patch_set_matches_monitor_transform`, `unported_v2_op_returns_not_in_render_version` and `measure_isolation_cost`. `increment7_budget` passed its 8 tests in 353.16 s. This increment adds 27 tests: `contract_matches_the_earlier_working_decode` 1, `source` unit tests 4, `tiff_family` 9, `tiff_probe` 1, `wide_decoder` 1, the app's TIFF export 1, `fotella-video` 7 and `media_facts` 3. Increment 9 recorded 571 and then added `an_export_records_its_nodes_for_the_backend_report` after its run, so HEAD carries 572, and 572 + 27 = 599 matches the count observed.
- The end-to-end display test was not re-run with `--ignored`. This increment does not touch the display path.

- `cargo clippy --workspace --all-targets`: no warnings or errors apart from the existing future-incompatibility note on the third-party `block` crate. The first run flagged six warnings in new code: an oversized enum variant from an inline parsed profile (now boxed), the same in the app's `ExportSource` (boxed), a complex closure type (named), a large `Err` variant on `FrameQueue::push` (boxed), an identity operation and two `chunks_exact` calls in tests. All six are fixed.
- `cargo fmt --check` was not a gate, as at increments 8 and 9.

## What remains open

| Item | State | The step that closes it |
|---|---|---|
| JPEG and PNG into the app's version 2 export | RGBA8 and `AssumedSrgb`, as before this increment: a 16-bit PNG narrows and an embedded profile is ignored | A ruling on the bump rule: move them onto the contract under a new render version, keeping version 2's behaviour for existing stacks |
| Export depth | Every export, 16-bit TIFF included, encodes 8-bit sRGB JPEG or PNG. The contract keeps 16 bits from the file to the executor's working frame; the narrowing at export is the one this increment leaves in place | A 16-bit or float output container (16-bit PNG or TIFF) in `fotella-export`, with its own render-contract and lease rows |
| Thumbnails and version 1 renders of TIFF | RGBA8 through `decode_file`, profile ignored, as for JPEG and PNG | Route thumbnails through the contract's conversion when the display path manages thumbnails |
| TIFF coverage | Uncompressed baseline strips only in fixtures; IFD 0 only; float samples, 16-bit grey with alpha, CMYK and Lab refused or untested | Fixtures for LZW, Deflate and PackBits, tiled TIFF, multi-page TIFF, and a ruling on float TIFF's transfer |
| Lookup-table input profiles | Converted through the engine's tables, with no fixture checking negatives there | An extended-range fixture with an A2B0 input profile against an independent reference |
| RAW behind the contract on a real file | `from_raw` tested on a synthetic leased frame only. The real-DNG arm needs `FOTELLA_RAW_DNG`, and `/Users/josh/Fotella-Corpus/raw` sits outside this session's readable directories | Run the corpus through `decode_leased_with_report` and `DecodedSource::from_raw` |
| Embedded previews | `None` for every family | Read TIFF SubIFD and JPEG and RAW thumbnails into `EmbeddedPreview` |
| Next families | BMP, GIF still frame, TGA and WebP are linked by unification but refused by the contract; HEIC and AVIF (`libheif-rs`) and JPEG XL (`jxl-oxide`) would each be a new crate | One family per round, each with fixtures; the new crates need the council or Josh |
| Video decode, playback, HDR | None. PQ and HLG are refused; texture capture needs a readback | A demuxer and decoder choice (new crates), a player through the shared display path, and an HDR working-space ruling |
| BT.709 transfer reading on capture | Inverse OETF (scene light), stated in a diagnostic | A council or Josh ruling: scene light or BT.1886 display light |
| The captured still as an asset | A leased `LinearImage` the executor renders. Not written to a file, not registered in the catalog, and with no export colour record of its own | A lossless 16-bit or float still container, catalog registration with the source video and timestamp as provenance, and an export record that names the video's colour |
| Video in the scanner | `VIDEO_EXTENSIONS` feed `media_kind` only; the scanner admits photos only | Admit video when the gallery can show it |
| `probe_media` in the app | Exists and is tested; the app's scan does not call it | Call it on scan or on first view |
| Lease edges | `decode_source_bytes` and `decode_working_bytes` are ungoverned, as `decode_working_bytes` was. Parsed profiles (under a few KB) and the header probe's ICC read (64 MiB at most) are not leased. The moxcms transform state per conversion is not passed to `MemoryGovernor::report` | Route the governed paths only, and report the transform estimate as increment 8's display path does |
| Windows and Linux | Not compiled (only `aarch64-apple-darwin` is installed) | Build and run the suite on each |

## Reproduce

```text
cargo test -p fotella-edit --test wide_decoder -- --nocapture
cargo test -p fotella-image --test tiff_family --test tiff_probe -- --nocapture
cargo test -p fotella-image --lib source colour
cargo test -p fotella-video
cargo test -p fotella-catalog --test media_facts -- --nocapture
cargo test -p fotella-app --bin fotella a_tiff_export
cargo test --workspace --no-fail-fast
cargo clippy --workspace --all-targets
git diff --quiet HEAD -- crates/fotella-edit/tests/goldens crates/fotella-edit/tests/render_version.rs
git diff HEAD -- Cargo.lock
```
