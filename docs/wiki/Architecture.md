# Architecture

Fotella is a Cargo workspace of 21 crates under `crates/`. The interface is built with iced 0.14
(`crates/fotella-ui/Cargo.toml`). An egui build exists only as a recorded fallback that one example uses. The
ratified design is `docs/2026-10-15-Ratified-Design-and-Build-Plan.md`, and the mdBook in `book/` explains the
internals.

## Crates

| Crate | Purpose |
|---|---|
| `fotella-app` | The `fotella` executable. It wires the crates below into the app and owns the metadata, album, import and output-job stores. |
| `fotella-ui` | The library window, thumbnail grid, Edit screen, slideshow, timeline, compare, print and collage views (iced). |
| `fotella-core` | Shared policy with no UI dependency: memory governor, performance and theme settings, compute backend choice, durable-write helpers, platform capability report. |
| `fotella-catalog` | In-place folder scanner, the SQLite index, library roots, import journal state, and a lossless INI sidecar reader and writer. |
| `fotella-image` | Decode (including HEIC on macOS and Windows), ICC colour management, the float pipeline, and the isolated RAW worker. |
| `fotella-thumb` | Off-thread thumbnail generation and the packed thumbnail cache. |
| `fotella-edit` | The non-destructive edit model: operations, undo journal, sidecar storage, rendering. |
| `fotella-export` | JPEG and PNG export with a metadata policy and an embedded output profile. |
| `fotella-print` | PDF, raster and print-spool output, page layout and collage composition. |
| `fotella-update` | In-app updates: the signed feed, the version decision, the once-a-day throttle state, the verified download, install detection and the platform hand-off. It is the only crate that uses the network. |
| `fotella-gpu` | Preview kernels and a display lookup table on wgpu. The app keeps the kernels off in the preview and uses the sRGB fallback for display. |
| `fotella-legacy` | A read-only reader for a legacy photo catalogue database format. |
| `fotella-ai-core` | Provider-neutral building blocks for the optional AI layer. |
| `fotella-agent` | Read-only MCP access to a catalog, with a review-only proposal queue. Not in the installers and not reached by the app. |
| `fotella-video`, `fotella-faces`, `fotella-geo`, `fotella-cloud` | Library code for video frames, face detection, places and cloud drive discovery. No screen in the app reaches them in 1.1.0. |
| `fotella-fen`, `fotella-ai-local`, `fotella-ai-cloud` | Reserved. Not implemented. |

## Design rules that show in the code

- **The sidecar wins.** The index is a projection that can be rebuilt. Every metadata read goes to the sidecar on
  disk (`crates/fotella-app/src/metadata.rs`).
- **The UI names intent and the app does the work.** `fotella-ui` defines traits such as `LibrarySurface` and
  `OutputSurface`, and `fotella-app` implements them, so the UI holds no store and no spool.
- **Untrusted input is isolated.** RAW decode runs in a separate process under a timeout and a memory ceiling. See
  [RAW Support](RAW-Support.md).
- **Licence scope is enforced.** The LGPL RAW engine links only into `fotella-raw-worker` behind an off-by-default
  feature (`deny.toml`, `docs/licence-gates.md`).
- **Updates are verified before install.** The feed and each download are checked with a minisign signature against a
  public key built into the app. See [Updates](Updates.md).

## Where to read next

`book/src/architecture.md`, `docs/2026-10-17-legacy-ui-layout-spec.md` for the interface layout, and the contracts
under `docs/2026-11-*` for import, edit journal and print.
