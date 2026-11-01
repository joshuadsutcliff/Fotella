---
type: note
date: 2026-10-15
status: active
project: Fotella
tags: [work, reference, planning]
---

# fotella: ratified Rust design and build plan

The council unanimously ratified this design on 2026-10-15. Companion to
the vault note on the reverse engineering and Rust scope (2026-10-15), which records the reverse engineering, and to
[[NexusSystemMonitor]] for the shared method.

## How it was ratified

Four agents each proposed a design from a distinct angle, the coordinator merged them, and the merged text
went through three votes because unanimous agreement was required on one identical document.

| Round | Codex | Kiro | Antigravity | Claude Code |
|---|---|---|---|---|
| 1, on the merge | DISAGREE, 6 fixes | DISAGREE, 1 fix | AGREE, 3 conditions | DISAGREE, 3 fixes |
| 2, on the corrected text | DISAGREE, 2 defects | AGREE | AGREE | DISAGREE, 1 defect |
| 3, on the final text | AGREE | AGREE | AGREE | AGREE |

Two things are worth recording about that process. The largest single correction came from Kiro against its
own earlier number: the effort estimate was revised upward from 6 to 9 engineer-months to 11 to 15, because
the earlier figure predated the RAW, video, AI and cloud subsystems being added to scope. And in round 2,
Codex and Claude Code independently found the same two places where a fix had been applied to one sentence
and not its counterpart, which is exactly the class of error a second read catches and a single pass does
not.

Recorded positions from the rounds: Kiro withdrew its own incorrect count of 39 `.fen` dialogs and its
precondition that no `.pmp` reader start before the widths were proven. Antigravity withdrew its caveat that
the codecs still needed decompiling. Claude Code withdrew its proposed deferral of the legacy importer,
which the width proof lifted.

## The name

The product is **fotella**, chosen unanimously by the council on 2026-10-15 after Josh ruled that the name
must not be the legacy photo manager or derived from it. Four names were proposed, three of which were preferred, and
`fotella` took three votes with the fourth agent moving to it as its second choice. The crate prefix is
`fotella-`, the CLI command is `fotella`, and the repository and this folder share the name.

Discarded on hard evidence: `sable`, `larch`, `spry`, `lumen`, `halide` and `aperture` are all occupied on
crates.io, checked 2026-10-15 with
`curl -s -o /dev/null -w '%{http_code}' https://crates.io/api/v1/crates/<name>`, which returned 200 for each
and 404 for `fotella`, `stills`, `viewbox`, `lightproof` and `albumen`. `stills` was the runner up and
Claude Code's first preference; it was rejected because in film and video a still is a frame pulled from
footage, which would mislead in a product that plays video.

Recorded against the name by the council, and carried here rather than hidden: `fotella.com` and
`fotella.org` are held by unrelated parties, so search ownership is not clean, real trademark clearance in
USPTO and EUIPO classes 9 and 42 is required before any public launch, and the compound has no inherent
photographic meaning so it has to be taught.

## Contents

The ratified text follows, unaltered from the version all four agents voted on.

---

# fotella: consolidated Rust design, for ratification

Built by the coordinator from four proposals: Claude Code on architecture and legacy-parity UI, Codex on
the AI layer, Kiro CLI on modern feature parity and the build plan, Antigravity on media, integrations and
the face model. This document is the thing being voted on. Every item is either AGREED, meaning all four
proposed it or nobody objected, or OPEN, meaning the council must settle it now.

## 0. Facts settled since the proposals were written

- **The `.pmp` element widths are proven, not inferred.** A second REA sweep decompiled every codec. Tag 3 is
  1 byte, tag 5 is 2, tags 1 and 7 are 4, tags 2 and 4 are 8, and tags 0 and 6 are strings. The dispatcher
  routes each tag through a thread-safety wrapper, which is why its call targets differ from the codec
  addresses. The count is stored as `(count << 1) | flag`. This closes the only inferred part of the data
  model, so **the `.pmp` importer no longer has a blocking unknown** and Claude Code's conditional deferral
  is lifted.
- **A count in the brief was wrong.** The payload holds 46 `.fen` dialogs, not 39, sampled 2026-10-15 with
  `find payload -iname '*.fen' | wc -l`. Claude Code caught it. About 22 of the 46 serve dead services by
  Claude Code's classification, so the re-authoring load is roughly two dozen dialogs, not 46.
- **OPEN, raised by Claude Code:** the width proof establishes the element strides, but whether the 4-byte
  count written to disk is the raw count or the shifted `(count << 1) | flag` form is **not** established.
  A misread doubles or halves every column. Verify against a real `.pmp` before the importer relies on
  either reading. This is the last ambiguity in the container format.

## 1. Product shape

A native, offline-first photo manager in Rust that mirrors the legacy photo manager's interface and workflow, modernised,
with an optional AI layer. Josh's framing is explicit: AI is **supplemental**. With every model disabled the
product must still scan, index, search, edit, export and migrate a legacy library.

## 2. Workspace

AGREED crates: `fotella-catalog`, `fotella-image`, `fotella-edit`, `fotella-thumb`, `fotella-faces`, `fotella-geo`,
`fotella-ui`, `fotella-export`, `fotella-app`. Added by review: **`fotella-fen`** owns the re-authored dialog
interpreter, since section 4 adopts one and no crate claimed it. The legacy sidecar lossless round-trip lives
in `fotella-catalog`, and the read-only `.pmp` reader lives in a separate `fotella-legacy` crate so the legacy
container logic can be deleted once migration is done. Added by the AI proposal: `fotella-ai-core`, `fotella-ai-local`,
`fotella-ai-cloud`, and `fotella-agent` later. Added by the media proposal: `fotella-video`, `fotella-cloud`.

AGREED principle: core crates carry no UI dependency, and decoders run in crash-isolated processes so a
malformed image cannot take down the application. Antigravity adds the transport requirement: frames cross
that boundary by `IOSurface` Mach ports on macOS and shared memory elsewhere, never through byte pipes.

## 3. OPEN DECISION 1, the UI stack

- Claude Code recommends **iced**, gated by a two-week spike that must demonstrate the virtualised grid at
  scale, with **egui** as the named fallback, and **gpui** deferred until Zed ships a stable standalone crate.
- The original dossier hedged between egui and gpui or slint.
- Antigravity's video plan assumes **wgpu** underneath, which iced and egui both allow.

Vote: adopt iced, gated by the spike, with egui as the recorded fallback. Say AGREE or DISAGREE with a
reason.

## 4. OPEN DECISION 2, layout fidelity

- AGREED: mirror the legacy layout. Tier 1 parity means the tri-pane shell, the Photo Tray, the folder-header
  grid, the zoom slider, 1up and 2up, and the keyboard shortcuts.
- AGREED: do **not** decode the `.yt` skin codec and do **not** ship Google's bitmaps, fonts or strings.
- Claude Code proposes a `.fen`-style dialog interpreter with content re-authored by us. 46 dialogs exist.
- Antigravity proposes preserving the working Wine 11 install as a **dynamic reference oracle** for
  comparing behaviour, moved out of `/tmp` with the `Z: -> /` mapping removed. Codex specifies the
  containment: keep one hashed, immutable master copy of the installation, and run disposable copies with
  networking blocked, `Z: -> /` removed before launch, and no host folder links. The installation is
  unsigned, so it is evidence held at a known risk, not a trusted tool.

Vote: adopt both, that is a re-authored dialog interpreter plus a preserved **dynamic** reference oracle,
subject to the containment in the bullet above. Raised by Codex, Antigravity and Claude Code.

## 5. OPEN DECISION 3, the theming engine

- Claude Code: a theme token engine shipping Classic, Light and Dark.
- Antigravity: four presets, Classic Light, Dark, Pro 18 percent grey and OLED Black, with OS auto-switching
  and TOML customisation.

Vote: adopt the four-preset token engine with TOML customisation and OS auto-switching. This supersedes the
three-theme version.

## 6. Photo, RAW and video pipeline

AGREED: XMP writeback is in scope for metadata and face tags, using an XML library plus `little_exif` for
the EXIF write path.

AGREED: a float, colour-managed RAW pipeline rather than the legacy photo manager's 8-bit path, with `rawler` primary and
`libraw` bindings as fallback for exotic sensors. Wide formats via `image`, `zune-jpeg`, `libheif-rs` for
HEIC and AVIF including HDR gain maps, and `jxl-oxide` for JPEG XL.

AGREED: a built-in video player in `fotella-video` using `ffmpeg-next` with hardware decode through
VideoToolbox into `wgpu`, audio through `cpal`, covering MP4, MOV, MKV, HEVC, AV1 and more, with basic trim
and export. A full timeline editor is deferred.

## 7. Faces

AGREED: cut the legacy photo manager's 2006 EBGM engine, `Red.dll` and `red.cfg`, outright. Replace with an Apache-2.0 local
ONNX pipeline running through `ort` using the **CoreML execution provider, with the Neural Engine used
where supported**, **YuNet** for detection and **AuraFace-v1** for embeddings, with `usearch` and HDBSCAN for
clustering, preserving the legacy photo manager's manual face box and unnamed-versus-ignored workflow. Per Codex, the Neural
Engine is not a separate execution provider, so the application must report which processor it actually
used rather than claiming one, and must retain CPU fallback.

## 8. Cloud, network and storage

AGREED: `opendal` backs Google Drive v3 and the applicable Synology backends. PhotoKit and iCloud are
**not** `opendal` targets, because PhotoKit is a framework API rather than a filesystem: both get native
macOS bridges. Immich-style sync and LAN sharing on top.

IMPORTANT CORRECTION from the media proposal, refined by Codex: Google Photos **removed full-library read
scopes on 2025-03-31**, so background full-library read sync is impossible, while Library API access
remains for media the application itself created. Use the Google Photos Picker API plus a Takeout importer
for bulk ingest, and append only for upload. The ratified design must not promise read sync.

Also from Codex, and independently from Claude Code: `opendal` covers Google Drive and the applicable
Synology backends, but it does not provide PhotoKit or iCloud semantics. PhotoKit is a framework API rather
than a filesystem, so it needs its own native macOS bridge and is not an `opendal` backend. Reading
`Photos.sqlite` directly is prohibited.

## 9. The AI layer

AGREED: AI is optional infrastructure. AI output is a rebuildable cache, never library truth. Every derived
record carries asset revision, model and weight digest, preprocessing version, prompt version, confidence,
runtime, timestamp and user disposition. Changing an embedding model creates a new index generation swapped
atomically.

AGREED local runtimes: ONNX Runtime via `ort` for vision, `mistral.rs` for text and vision-language,
`llama.cpp` via `llama-server` as a sidecar, Ollama as a user-managed endpoint, and Candle kept for
experiments only. Ship `mistral.rs` first and add adapters from measured demand.

AGREED cloud: cloud AI is **off by default**, with per-data-class consent, request and monthly budgets,
credentials in the macOS keychain, visible usage accounting, and fallback constrained to the user's own
provider and privacy allowlists. One internal capability contract with native adapters for OpenRouter,
Anthropic, OpenAI and Google. OpenRouter keeps its own adapter so model pricing, fallback routing and zero-retention filters
survive. Capabilities are discovered and cached, never inferred from a model name. Structured output is
validated against local JSON Schemas, and proposed edits get local bounds checks and previews. Default to
sending generated previews rather than originals.

AGREED features, all review-queued: natural language search that renders as editable, explainable filter
chips; auto tags and captions written only after acceptance; culling and ranking; duplicate and near
duplicate detection; face naming; edit suggestions.

AGREED interface: a stable MCP read surface plus confirmation-gated proposal tools, so agents such as Codex
and Antigravity can read the library and propose changes but can never act autonomously.

CUT: autonomous edits, deletion, publishing, album reorganisation or background upload. Generative fill and
image generation. Cloud face recognition or uploading face crops.

## 10. Legacy migration

AGREED: read `.pmp`, the legacy sidecar and `contacts.xml` so an existing user keeps stars, captions, keywords,
crops, albums and face names. The legacy sidecar writer must be custom and lossless, not a generic INI crate.
The legacy backup folder is honoured. SQLite is a rebuildable index only, and sidecars remain authoritative.
**Write** support for `.pmp` is cut. Reading the legacy thumbnail block store is cut because thumbnails are
rebuildable, and because the record layout inside a block is still undecoded, while face identity maps
through `contacts.xml` paired with the legacy sidecar `rect64` hashes and `.pmp` `personalbumrecs`.

OPEN, raised by Codex and Antigravity together: face name migration is **not** settled by the proven
`.pmp` widths. Before promising it, the mapping among `contacts.xml`, `personalbumrecs`, the rectangles and
filenames must be proven separately. Recorded as an open item, not as a deliverable.

## 11. Cut outright

the legacy app's web albums, Google Plus, Blogger, TiVo, Gmail and FTP upload, and online print ordering, all dead.
Gift CDs, backup-to-disc sets and the screen saver. The legacy photo manager's EBGM engine. Decoding `.yt`. Writing `.pmp`.

The legacy photo manager's filter library is replaced by a modern filter set, with one carve-out. The twelve filters on the
Effects tab are kept, because sections 4 and 15.1 and the layout spec require exact parity with the legacy photo manager 3.9's
twelve Effects-tab tiles: the ten compiled native filters Sharpen, Sepia, B&W, Warmify, Saturation, Soft
Focus, Glow, Filtered B&W, Focal B&W and Graduated Tint, plus the two Picnik filter graphs Film Grain and
Tint. Only native filters outside that tab are cut. This cut does not reach the twelve core Effects-tab
filters.

## 12. Deferred past 1.0

Movie Maker transitions and multi-page posters. Exotic collage modes beyond Pile, Grid and Contact Sheet.
Google Earth KML and KMZ export. The justified grid and Survey view. gpui.

## 13. Build sequence and effort

1. Walking skeleton: in-place scan, SQLite index, virtualised grid, lightbox, JPEG display. 4 to 6 weeks.
2. Catalogue correctness: the legacy sidecar round-trip, non-destructive op list, migration. Adds 6 to 8 weeks.
3. Editing and export: tuning maths, modern filters, export and print. Part of the above overlap.
4. Media: RAW float pipeline, wide formats, the video player and `fotella-video`.
5. Faces: detect, embed, cluster, naming workflow.
6. AI: provenance, jobs and privacy first, then semantic search and duplicates, then tags, captions and
   culling, then cloud adapters.
7. Cloud and network: `opendal` VFS and the provider integrations.

Total for a credible **modern** 1.0 including float RAW, the video player, faces, AI and cloud: **11 to 15
engineer-months**. A strict **legacy-parity** 1.0, meaning walking skeleton, catalogue correctness, editing
and RAW, and faces, is **7 to 9 engineer-months**. Cloud and network is the softest estimate of the set.

This supersedes the earlier 6 to 9 figure, which was Kiro's own pre-revision number carried into the merge
before those four subsystems existed. Both Kiro and Codex independently identified that as an error, and
Kiro stated that the earlier number already assumed no AI, no float RAW, no video and no cloud, so
describing the modern layer as additive on top of it was double counting.

## 13a. Release gates carried from review

- Confirm the licences of the YuNet and AuraFace-v1 models before release. The design states Apache-2.0 and
  Claude Code recorded that it had not verified it.
- Verify the `.pmp` count encoding against a real file before the importer ships.
- Prove the face-name mapping among `contacts.xml`, `personalbumrecs`, rectangles and filenames before
  promising face-name migration.
- The Wine reference oracle is unsigned software held at a recorded risk, never on the shipping path.

## 14. The vote

Vote AGREE or DISAGREE on this document as a whole. If you DISAGREE, state precisely which numbered section
and what change makes it acceptable. Unanimity is required before any code is written. Silence is not
agreement.

## 15. Added after ratification

Three blocks arrived from Josh on 2026-10-17 and 2026-10-18. They attach to the ratified sequence rather
than replacing it. Numbering follows the sequence in section 13.

### 15.1 Interface parity, scales with the window. Attaches to step 1 and step 3.

- Every element measured against the real legacy captures and expressed as a scalable metric, not a magic
  number. Must respond dynamically to display resolution and window size. This is the largest open item in
  `docs/TODO.md`.
- Palette matches the legacy photo manager: pale grey surfaces, blue selection, muted blue strip, green primary actions. The
  current dark theme is the largest single visual difference from the reference.
- Icon buttons by default, with labels togglable. Filename captions off by default, togglable in the same
  place. Both toggles live in a new toolbar settings menu, which also hosts the performance controls in
  15.2.
- Supersedes nothing in section 4. Section 4 fixed the layout; this fixes the measurement and the tokens.

### 15.2 Performance settings. Attaches to step 3 and to section 2's decode-isolation rule.

- CPU or GPU execution, user selectable, in the manner of Adobe's applications. The setting exists and the
  choice persists, but no backend runs on the GPU today. The settings panel carries an unconditional
  `GPU_UNAVAILABLE_REASON`: every decode and every edit op runs on the CPU, and choosing GPU falls back to
  the CPU with that reason stated in its own line. The panel must say this plainly rather than imply an
  acceleration path that does not exist. When a GPU backend is built, the ops that actually run on it must
  be named at that point; until then there are none to name. The resolved side: the code is right that
  nothing is accelerated, so the plan is corrected to describe a setting that selects an intent and reports
  the real backend, not a live CPU/GPU dispatch.
- A memory budget the user can raise or lower, likewise user-facing. It caps the thumbnail cache alone, on
  disk and in memory, and is not a cap on the whole program. Lowering it evicts the least recently used
  thumbnails at once. The decode worker count is a separate setting with its own stepper, and the resident
  index is not bounded by this budget. The measured baseline to design against is a cold pass over 1,127
  photos at about 498 MB resident with 9 workers. The resolved side: the settings panel's narrower scope
  is the honest one, so the plan is corrected to it; the earlier claim that the budget also bounded the
  worker count and the resident index was wrong.
- Both settings persist across restarts and are visible in one place. The toolbar settings menu in 15.1 is
  that place unless review decides otherwise.
- Section 7 already requires the application to report which processor a face model actually used. The same
  rule applies here: report the real backend per operation, do not claim the whole program moved to the GPU.

### 15.3 Film grain determinism. Attaches to step 3 as a defect, not a feature.

- `fotella-image/src/ops.rs:229` seeds the grain from an FNV-1a hash of the operation's input buffer rather
  than the source photo's identity. Two confirmed consequences: an earlier operation changes the grain, and
  a downscaled preview hashes differently from a full-size export so the two never agree. Round 11 reported
  the opposite and that report is wrong.
- Required fix: seed from the source photo's identity. The preview and the export must then agree at any
  preview scale, and changing an earlier operation must not reshuffle the grain.
- This is a correctness item ahead of the remaining eight effects in step 3, because the same seeding rule is
  shared by the noise-shaped ops.

The new monochrome and spatial effects are implemented in linear-light Rec.709 under the named assumption
`color_model: linear-rec709`. This does not reproduce the legacy photo manager 3.9's gamma-space byte maths exactly: midtones
land darker and the green channel reads brighter than the legacy photo manager's 2011 output. The plain B&W tile stays on the
legacy gamma path, Rec.601 on gamma-encoded bytes, until sidecars carry a version field to gate the change,
so saved `saturation=0` edits keep re-rendering the way they were saved.

### 15.4 Effect of this addition on the sequence and the estimate

Steps 1 to 3 absorb 15.1 and 15.2 as user-facing work over machinery that largely exists. 15.3 is a bug fix
inside step 3. No step is added and the 11 to 15 engineer-month total in section 13 stands unchanged;
inference, since neither block was costed independently by the council.

## 16. RATIFIED, 2026-10-27: release milestones, scope of 1.0 and the forecast unit

**Status: ratified on 2026-10-27 by the section 14 vote.** The three voters were Claude Code, Codex and
Antigravity, with Kiro's role carried by Codex. The first round returned one unconditional AGREE and two
conditional DISAGREEs. Antigravity agreed outright. Claude Code asked that 16.1 stop claiming section 13's
parity definition was unchanged while 16.2 changes it, and stop counting video as part of parity. Codex asked
that 16.2 drop its promise to preserve `faces=` entries through a sidecar round trip, which contradicted the
doctrine. Both conditions were applied in commit `917134b`, and the second round was unanimous. Three frontier
advisors (Fable, Astra and Argon) ruled on the open threads on 2026-10-27. Their agreement was the input to
the vote, not a substitute for it. The rulings, their disagreements and the evidence are recorded in the
vault at `Areas/Work/Projects/Fotella/Decisions/2026-10-27-Advisor-Rulings-1.0-Scope-and-Estimate.md`.
Sections 0 to 15 are not edited. Where this section conflicts with them, this section states the change.

### 16.1 Release milestones. Amends section 13.

This is the single place these milestones are defined. Every other document, including `docs/TODO.md`,
points here and does not restate them.

- **Legacy parity** is section 13's strict-parity list (walking skeleton, catalogue correctness, editing and
  RAW, faces), less the legacy photo manager migration per 16.2.
- **Core photo 1.0** is the first release. It contains:
  - device and folder import as the 2026-10-20 doctrine and the import scope define it, including the
    durable copy, verify, journal and recover core
  - the catalogue and the non-destructive op list
  - editing and export, including printing
  - colour-managed RAW through the isolated worker
  - interface parity (15.1) and performance settings (15.2)
  - accessibility items E8a to E8d
  - CI, packaging and signing
  - Windows, macOS and Linux, per the cross-platform requirement Josh set on 2026-10-17
  It excludes automated face detection, embedding, clustering and the naming workflow, the video player,
  AI inference, and cloud and network.
- **1.1** completes legacy parity with faces (section 7), and adds the video player.
- **1.2** adds the modern layer: AI (section 9) and cloud and network (section 8).

### 16.2 Face-name migration. Amends sections 1, 10, 13 (step 2) and 13a.

The 2026-10-20 doctrine says it wins over older notes. It states "No two-way compatibility work, ever" and
"Import means importing photos from devices and folders. It never means importing the legacy photo manager." Section 10's
AGREED read of `.pmp`, the legacy sidecar and `contacts.xml` to migrate face names is therefore out of active
scope. The same doctrine supersedes the migration wording in two earlier places: section 1's requirement that
the product "migrate a legacy library", and the "migration" item in section 13 step 2. Neither puts
migration in scope for any milestone 16.1 defines.

Reading a stray legacy sidecar beside imported photos for stars and captions remains an optional one-way
courtesy. Fotella does not modify that file and makes no promise to interpret or round-trip legacy `faces=`
entries.

The catalogue does write that file today. `save` in `crates/fotella-app/src/edits.rs` stores the edit stack in
the folder's legacy sidecar through the lossless writer in `crates/fotella-catalog/src/ini.rs`, which keeps
every key it does not model, and `crates/fotella-catalog/tests/catalog.rs` asserts at line 146 that a `faces=`
entry survives an edit verbatim. That conflicts with the doctrine's "never a format Fotella writes". The write
path owes the legacy photo manager nothing and is not a compatibility promise. Whether the code should stop writing the file, or
the doctrine should be narrowed to "not as a primary store", is an open item for Josh. This section does not
decide it.

### 16.3 Release gates. Amends section 13a.

| Gate | Disposition |
|---|---|
| 1 YuNet and AuraFace-v1 licences | Narrowed. The upstream licence files read MIT (YuNet model directory, copyright 2020 Shiqi Yu) and Apache-2.0 (AuraFace-v1), so no noncommercial term blocks the gate. It stays open only for the licence of the exact weights file at a pinned revision, recorded at adoption. Attaches to 1.1. |
| 2 `.pmp` count encoding vs a real file | Closed. `proves_count_on_disk_is_raw_unshifted_count_across_real_pmp_files` in `crates/fotella-legacy/src/lib.rs` asserts against `catdata_catpri.pmp`. The test stays as a regression guard. |
| 3 Face-name mapping proven | Removed from active scope by 16.2. It returns as an entry condition, ahead of any migration code, if the doctrine is amended. |
| 4 Wine oracle off the shipping path | Kept as an artifact-content invariant, checked against the packaged artifacts in CI. |

The `rawler` LGPL-2.1 obligation already attaches to the `fotella-raw-worker` binary, as recorded in
`crates/fotella-image/Cargo.toml`. Core photo 1.0's artifacts ship its notices and source offer.

### 16.4 The forecast unit. Amends section 13's totals and supersedes 15.4's "stands unchanged".

Engineer-months are retired as a delivery forecast. No engineer writes this code, and the project has no
measured relation between that unit and elapsed time. Section 13's 7 to 9 and 11 to 15 figures remain as
historical estimates for the scopes they priced. Forecasts are stated in calendar time, with agent working
time and human waiting time (signatures, credentials, approvals, platform hardware) counted separately. They
are re-derived from independently accepted outcomes.

The forecast for core photo 1.0 on Windows, macOS and Linux is **8 to 12 calendar weeks of agent build from
the approval of this section, low confidence**, plus human waiting time. The first reforecast follows seven
active build days.

### 16.5 Sequence for core photo 1.0. Amends section 13's order for this milestone.

1. Reconcile `docs/TODO.md` and this plan. Every open to-do item carries its milestone.
2. CI on every push: `cargo test`, `cargo clippy`, and `cargo deny` with GPL and AGPL denied and LGPL-2.1
   explicitly allowed for `rawler` inside the `fotella-raw-worker` binary, the obligation 16.3 accepts, so the
   licence rule fails the build instead of relying on review. Add an installable application-plus-worker
   baseline.
3. The durable import core, ordered by data-loss risk.
4. Device adapters, the colour-managed RAW remainder, the editing remainder and E8a to E8d, with platform
   acceptance running alongside.
5. Packaging and signing, gate 4 and the `rawler` release materials.

Dependency decisions carried into this sequence:
- The colour engine stays `moxcms`, with Little CMS reserved for a demonstrated tolerance failure, as
  recorded in `crates/fotella-image/Cargo.toml`.
- Inference for 1.1 uses `ort` first. `tract` takes over if `ort` fails a packaging and signing spike on
  any required platform or `cargo deny` flags it.
- FFmpeg for 1.1 is a bundled, version-pinned, LGPL-only build, dynamically linked by the isolated video
  worker.

### 16.6 Correction to 15.1

15.1's sentence "The current dark theme is the largest single visual difference from the reference" (line
282) is stale. `crates/fotella-ui/src/theme.rs` samples the captures' pale grey palette (canvas `0xe2e2e2`,
toolbar and rail `0xe8e8e8`, blue selection), and the palette item in `docs/TODO.md` is closed. The 15.1
text is left as ratified, and this note records the correction.

[claude-code 2026-10-27]

### 16.7 AMENDED 2026-10-28: platform order, the edit store's file and the signing tier. Amends 16.1, 16.2, 16.4 and 16.5.

**Status: decided on 2026-10-28 by three frontier advisors (Fable, Astra and Argon) under Josh's delegation.**
Josh said the advisors decide the items this section left open, so these decisions bind the plan. They were
not put to the section 14 vote. The rulings, the disagreements and the evidence are recorded in the vault at
`Areas/Work/Projects/Fotella/Decisions/2026-10-28-Second-Advisor-Round-Four-Decisions.md`. The text of 16.1
to 16.6 is not edited; this subsection states each change. The round's fourth decision, where the advisors'
raw rulings are kept, does not bear on this plan.

**Platform order. Amends 16.1's platform bullet and the basis of 16.4's forecast.** Decided two to one: Fable
and Argon for, Astra against.
- Core photo 1.0 ships its desktop application on macOS.
- The cross-platform requirement Josh set on 2026-10-17 is unchanged. From the first CI commit, 1.0's CI
  builds and runs the test suite on Windows, macOS and Linux. No 1.0 code adds a platform-conditional path
  without a seam the other two targets compile against.
- A new milestone, **1.0.1**, is Windows and Linux desktop parity and packaging, each platform after its own
  live pass. Its first item is the macOS-only display probing in `crates/fotella-image/src/display.rs`. 1.0.1
  ships before 1.1.
- 16.4's 8 to 12 calendar weeks was priced on all three platforms. The Windows and Linux share of its 2 to 3
  week platform acceptance and packaging allowance moves to 1.0.1; macOS packaging stays in 1.0. No new figure
  is adopted here. The seven-day reforecast re-derives 1.0 for macOS and states 1.0.1 separately. Argon's 5 to
  7 weeks is recorded as the only figure priced for this scope, and is not adopted.
- Reopens it: the three-target CI green at the seven-day reforecast with window-initialisation smoke tests
  passing on Windows and Linux (Argon), after which Josh may fold both back into 1.0. A library that lives
  mainly on Windows or Linux changes which platform ships first, not the principle (Fable).

**The edit store's file. Decides the open item in 16.2's last paragraph.** Unanimous: the code violates the
doctrine, and the doctrine stands as written, not narrowed to "not as a primary store". Before 1.0 the edit
store moves from the legacy sidecar to a Fotella-owned, versioned sidecar file in each folder.
- The lossless writer in `crates/fotella-catalog/src/ini.rs` is kept and pointed at the new file. Whoever builds
  the change picks its name and records it there. The 2026-10-21 separate edit record design suggests a
  `.fotella.ini`-shaped file and leaves the name to be ratified.
- The store writes only Fotella's own sections today (`[fotella.edit:<file>]` and `[fotella.undo:...]`), so
  migration copies those sections, and the legacy section names `crates/fotella-edit/src/sidecar.rs` still
  reads, and nothing else. It never deletes, rewrites or truncates the legacy sidecar. The new file is written
  atomically and reopened and verified before a migration counts as done. Retries are idempotent. A
  conflicting destination or an unrecognised record is a visible error, never an empty stack or a silent
  overwrite. Stack payloads and render versions are kept as written. An interrupted migration is tested.
- Fotella no longer claims to preserve `faces=` or any other legacy key across its writes, because it no
  longer writes that file. The application's test becomes "a save leaves the legacy sidecar byte-identical"
  (Fable), in place of `an_edit_and_its_undo_survive_a_fresh_store_and_keep_legacy_keys` in
  `crates/fotella-app/src/edits.rs`. The `faces=` assertion at `crates/fotella-catalog/tests/catalog.rs:146`
  stays only as a test of the writer's unknown-key preservation, without the legacy framing.
- The interface text that tells the user edits live in the legacy sidecar (`crates/fotella-ui/src/gallery.rs`,
  `gallery/shell.rs` and `gallery/commands.rs`) changes with it.
- The optional one-way courtesy read of stars and captions stays 1.x. When it lands it states its merge
  precedence, so a first edit never drops an imported star or caption (Argon).
- Reopens it: evidence that the migration cannot preserve existing records reliably delays the cutover until
  it can. It does not reopen the doctrine (Astra).

**Signing tier. Amends 16.1's "CI, packaging and signing" and 16.5 step 5.** Unanimous. 1.0 is a personal-use
tier: ad-hoc signing (`codesign -s -`), no paid certificates and no notarisation.
- 1.0 ships a CI-built, versioned, installable artifact, an `.app` in a disk image, containing the application
  and the RAW worker. It is packaged in the shape later signing consumes, with clean-machine install and launch
  evidence, gate 4's artifact check, and the `rawler` notices and source offer.
- Windows and Linux artifacts, each with a SHA-256 manifest, arrive with 1.0.1.
- Before any binary goes to another person, a distribution gate applies: Developer ID signing, the hardened
  runtime and notarisation on macOS; Authenticode, for example Azure Trusted Signing, on Windows; signed
  checksums or authenticated release artifacts on Linux.
- Known risk: ad-hoc signing does not exercise hardened-runtime library validation, so a fault loading or
  talking to the RAW worker can stay hidden until the gate is turned on (Argon). The mitigation is an early
  test that launches the worker from the installed artifact (Astra).
- Reopens it: a concrete external audience, or a public release inside the 1.0 window, brings the
  distribution gate into 1.0.

**16.5 as amended, for core photo 1.0.**
1. Unchanged.
2. CI as stated, on Windows, macOS and Linux, with a macOS installable application-plus-worker baseline.
3. New: the edit store moves to the Fotella-owned sidecar, with the migration above. It comes this early
   because the migration's cost rises with every saved edit.
4. The durable import core, ordered by data-loss risk (16.5 step 3).
5. 16.5 step 4, with platform acceptance on macOS only. Windows and Linux acceptance moves to 1.0.1.
6. Packaging and ad-hoc signing at the personal-use tier, gate 4, and the `rawler` release materials.

[claude-code 2026-10-28]

## 17. 2026-10-30 pre-mortem and release gates

The Fotella 1.0 pre-mortem ran on 2026-10-30 in two rounds with three independent frontier advisors:
Fable, Astra and Argon. All three returned NOT NEAR.

- Fable: 12 to 16 calendar weeks of agent build for a macOS 1.0 Josh can run, plus the distribution gate.
  Four of the six unstarted items sit on the critical path, and three are first contact with operating-system
  APIs or physical hardware where the project has no estimation history. Fable treats 8 to 12 weeks as a
  floor for a narrower scope.
- Argon: 12 to 16 calendar weeks for a locally usable macOS 1.0, plus the distribution gate. Its basis is
  unstarted import, the unresolved edit-store cutover, broken end-to-end RAW edit and export paths, absent
  release engineering, and almost no manual release-build exercise.
- Astra: 8 to 12 calendar weeks remains a low-confidence planning envelope until the seven-active-day
  reforecast replaces it. Several weeks of substantial build work remain. Unbuilt import and missing
  acceptance support that finding, while the pre-mortem supplies no measured basis for shortening the
  envelope or promoting 12 to 16 weeks from a forecast split to the expected duration.

The merged planning range is 12 to 16 calendar weeks of agent build for macOS 1.0, with the external
distribution gate additional. Astra disputes promoting that range over the ratified 8 to 12 week
low-confidence envelope before the seven-active-day measurement.

### 17.1 Ranked release gates

Open means the cause must be resolved or accepted before the release tier it affects. Closed means a
fact-sheet correction in the pre-mortem retired the cause. Open after correction means the correction
narrowed the cause without removing the remaining gate.

| Rank | Release gate | Likelihood x impact | State and recorded dispute |
|---|---|---|---|
| 1 | Build and accept device and folder import, including first contact with hardware and operating-system device APIs. | H x H | Open. No advisor disputes the gate. |
| 2 | Complete the cutover from the legacy sidecar to the Fotella-owned store without forking or losing edits. | H x H | Open. Astra disputes the claim that a planned second store proves two writers are currently active. |
| 3 | Exercise helper launch and dynamic-library loading under a hardened-runtime ad-hoc build before the external-distribution gate. | H x H | Open for external distribution. All three disputed the original scope. Fable and Astra remove IPC from the claim; Argon adds that codesign hardened runtime can be exercised before a paid certificate exists. |
| 4 | Establish three-target CI and cross-platform seams for the 18 macOS-gated files before macOS 1.0 and 1.0.1 platform work diverge. | H x H | Open. Argon disputes treating 16 Rust files and 2 Cargo manifests as 18 missing source counterparts, while accepting the absent implementations and CI as high risk. |
| 5 | Reconcile the plan, README, vault hub, handoffs and runbook against one named current record. | H x H | Open after correction. The README scaffold claim is closed; the other stale records remain. Fable lowers impact to H x M, and Astra says this plan already names the authoritative record. |
| 6 | Explain the 2026-10-23 SIGABRT or obtain release-build evidence that bounds it. | M x H | Open. Its native origin remains a hypothesis. |
| 7 | Complete hands-on acceptance of user workflows on a release build. | H x M | Open. No advisor disputes the gate. |
| 8 | Fix bundle and path identity before release and preserve deliberate Grainfold compatibility readers only. | M x H | Open after correction. Fotella writers already emit Fotella keys, which closes the live dual-prefix corruption framing. Argon disputes the original row and keeps only the bounded identity choice. |
| 9 | Ship rawler LGPL-2.1 materials and resolve the product-name trademark question before external distribution. | M x M | Open. Astra disputes combining the verified release-material obligation with an unverified trademark claim; track them as separate checks. |
| 10 | Prove the colour-management claim with compositor observations and export-pixel comparisons. | H x H | Open. No advisor disputes the gate. |
| 11 | Make RAW v2 edit, reopen and export work through the ordinary user path, including the default metadata choice. | H x H | Open. Promoted into the top ten by all three in round two. |
| 12 | Preserve a new edit when save fails and navigation follows. | M x H | Open. Promoted into the top ten by all three in round two. |
| 13 | Make Undo Delete use an atomic no-overwrite restore. | M x H | Open. Fable and Argon dispute critical severity and assess the race as lower likelihood; Astra keeps the gate as written. |
| 14 | Remove path bytes and file length from saved grain identity so relocation does not change the render. | H x M | Open. No advisor disputes the gate. |
| 15 | Meet startup and export performance contracts on a representative large library and full-resolution v1 export. | M x H | Open. Promoted into the top ten by all three in round two. |
| 16 | Price and accept E8a to E8d on the wgpu surface. | H x M | Open. Astra disputes treating those four items as proof that an accessibility bridge is required. |
| 17 | Assign the seven-active-day reforecast, define an active build day and keep the measurement ledger. | M x M | Open. Astra disputes the prediction that the reforecast will fail to occur, while agreeing that it needs an owner. |
| 18 | Remove single-machine and unpushed-work exposure. | L x H | Closed by correction. Pushed source and the synced vault retire the stated cause; all three agreed only low residual exposure from the then-untracked vault notes remained. |
| 19 | Keep ratification authority and later amendments explicit, and verify the reported inline-commit incidents before relying on them. | M x L | Open. Astra disputes the governance-leak reading because section 16.7 cites Josh's delegation; Fable and Argon retain the concern. |

Round two added two unranked gates. Produce one current-tree test tally and triage the prior restricted-run
failures, whose 643 passed, 17 failed and 5 ignored total does not match the current 661 test declarations.
Price native text input, IME, standard menu and shortcut behaviour for the wgpu surface.

### 17.2 Fact-sheet corrections that amend planning assumptions

- Cargo.toml lists 19 workspace members.
- The sidecar and export writers already emit Fotella keys. Grainfold readers remain as deliberate
  compatibility paths.
- The 18 macOS-gated files are real: 16 Rust files and 2 Cargo manifests. The manifests show target-gated
  dependencies and are not missing source modules, so both facts must stay visible.
- The 8 to 12 week forecast in section 16.4 priced Windows, macOS and Linux. Section 16.7 now promises a
  macOS desktop release for 1.0 and moves Windows and Linux desktop parity and packaging to 1.0.1. The wider
  historical 11 to 15 engineer-month estimate also priced faces, video, AI, cloud and network beyond core
  photo 1.0. No shorter forecast follows from those scope corrections until the seven-active-day reforecast.
- Current exports convert into and embed the output sRGB profile. They do not preserve the source ICC profile
  on the output.
- The archived 28 RAW worker aborts are probe reports, identified by the worker probe symbol, and do not count
  as 28 product crashes.
- Test declarations and the earlier restricted-environment result are separate counts until one fresh run on
  the same tree produces one tally and the earlier failures are triaged.
- The README scaffold claim was retired during the pre-mortem. Its statement about never moving originals
  also needed the Delete-to-Trash exception, which belongs in the repository README correction.
- FOTELLA_TEST_LIBRARY names the folder the application opens. The application may write sidecars beside
  those photos and may move photos to the Trash.
