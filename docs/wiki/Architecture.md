# Architecture

Fotella is a Cargo workspace of twenty crates under `crates/`. The interface is built with iced 0.14
(`crates/fotella-ui/Cargo.toml`). An egui build exists only as a recorded fallback used by one example. The
ratified design is `docs/2026-10-15-Ratified-Design-and-Build-Plan.md`; the mdBook in `book/` explains the
internals.

## Crates

| Crate | Purpose |
|---|---|
| `fotella-app` | The `fotella` executable: wires the crates below into the application, owns the metadata, album, import and output-job stores. |
| `fotella-ui` | The library window, thumbnail grid, Edit screen, slideshow, timeline, compare, print and collage views (iced). |
| `fotella-core` | Shared policy with no UI dependency: memory governor, performance settings, compute backend choice, durable-write helpers, platform capability report. |
| `fotella-catalog` | In-place folder scanner, the SQLite index, library roots, import journal state, and a lossless INI sidecar reader and writer. |
| `fotella-image` | Decode, ICC colour management, the float pipeline, and the isolated RAW worker. |
| `fotella-thumb` | Off-thread thumbnail generation and the packed thumbnail cache. |
| `fotella-edit` | The non-destructive edit model: operations, undo journal, sidecar storage, rendering. |
| `fotella-export` | JPEG and PNG export with a metadata policy and an embedded output profile. |
| `fotella-print` | PDF, raster and print-spool output, page layout and collage composition. |
| `fotella-gpu` | Five WGSL pixel kernels and a display lookup table on wgpu. The application keeps the kernels off in the preview and takes the sRGB fallback for the display table at this head. |
| `fotella-video` | Video frame format and the frame-capture seam into still editing. No decoder. |
| `fotella-legacy` | A read-only reader for a legacy photo catalogue database format. |
| `fotella-ai-core` | Provider-neutral building blocks for the optional AI layer. |
| `fotella-agent` | Read-only MCP access to a catalog, with a review-only proposal queue. Not wired into the application. |
| `fotella-faces`, `fotella-geo`, `fotella-fen`, `fotella-cloud`, `fotella-ai-local`, `fotella-ai-cloud` | Placeholders. Not implemented. |

## Design rules that show in the code

- **The sidecar wins.** The index is a projection that can be rebuilt; every metadata read goes to the sidecar on
  disk (`crates/fotella-app/src/metadata.rs`).
- **The UI names intent; the app does the work.** `fotella-ui` defines traits such as `LibrarySurface` and
  `OutputSurface`, and `fotella-app` implements them, so the UI holds no store and no spool.
- **Untrusted input is isolated.** RAW decode runs in a separate process under a timeout and a memory ceiling.
- **Licence scope is enforced.** The LGPL RAW engine links only into `fotella-raw-worker` behind an off-by-default
  feature (`deny.toml`, `docs/licence-gates.md`).

## Where to read next

`book/src/architecture.md`, `docs/2026-10-17-legacy-ui-layout-spec.md` for the interface layout, and the contracts
under `docs/2026-11-*` for import, edit journal and print.
