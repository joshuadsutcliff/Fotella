> **Out of date.** This page was written on 2026-10-15 and says there is no editing, albums, stars, export or print. All of those are wired at head 149c946. The current statement is `docs/features.md` in the repository, and the front page is `README.md`. [kiro 2026-11-07]

# Status

As of 2026-10-15, after two build rounds.

## What works

| Capability | Evidence |
|---|---|
| The workspace builds clean | `cargo build --workspace` |
| The test suite passes | 31+ tests, zero failures |
| Scan a folder in place | `fotella <folder>` |
| Index it and read it back | rows in the SQLite index match the files found |
| Read and write the legacy sidecar byte-exactly | round-trip test with unknown keys |
| Decode JPEG and PNG | `fotella-image` |
| Generate and cache thumbnails off the UI thread | about 615 per second on 1,127 real images |
| Show real photos in a zoomable grid with a lightbox | `fotella <folder>`, and `--smoke` scripts it |
| Hold frame rate at 50,000 items | no presented frames lost at 60 Hz |
| The AI contract: jobs, provenance, budgets, atomic indexes | `fotella-ai-core`, tested |
| Read the legacy photo manager's `.pmp` column store | validated against 25 files the legacy app wrote |

## What does not work yet

Almost everything else. In rough order of what a user would notice:

- No editing. No crop, straighten, tune, red eye or text.
- No albums, stars, captions, keywords or quick tags.
- No dark mode or themes. The interface is unthemed.
- No RAW, HEIC, AVIF or JPEG XL. No video playback.
- No faces, no maps, no collages, no print, no export.
- No cloud drives, no network sharing.
- No AI actually running: no model, no inference, no network client.
- Migration from a legacy library into the index is in progress, and face names are not migrated.

## Honest caveats

- The thumbnail corpus was derivative files from a Photos library, not camera originals. Real 12 megapixel
  files will decode more slowly.
- The interface benchmark uses placeholder textures rather than decoded images, and no human has judged the
  scrolling by eye.
- Each benchmark configuration ran once or three times, not enough for statistical confidence.
- One transitive dependency produces a future-incompatibility warning. It is not a Fotella crate.

## Effort

Estimated at 11 to 15 engineer-months for a credible modern 1.0, or 7 to 9 months for strict parity with
the legacy app. That estimate was revised upward during design, because the original figure predated the RAW, video,
AI and cloud subsystems being added to scope.
