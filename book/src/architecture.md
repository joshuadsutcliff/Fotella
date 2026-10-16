# Architecture

grainfold is a Cargo workspace of 18 crates. The split is deliberate: the core has no user interface
dependency, so the library, the decoders and the AI contracts can be tested and reused without a window.

## The crates

**Foundation**

| Crate | Responsibility | State |
|---|---|---|
| `grainfold-core` | Shared types, errors, the domain model | stub |
| `grainfold-catalog` | In-place scanner, SQLite index, `.picasa.ini` read/write | built |
| `grainfold-image` | Format detection, decode, the canonical media list | built (JPEG, PNG) |
| `grainfold-thumb` | Thumbnail generation, packed cache, worker pool | built |
| `grainfold-legacy` | Read-only Picasa `.pmp` column store reader | built |

**Presentation**

| Crate | Responsibility | State |
|---|---|---|
| `grainfold-ui` | The grid, the lightbox, the themes | built (grid, lightbox) |
| `grainfold-fen` | The re-authored dialog definitions | stub |
| `grainfold-app` | The `grainfold` binary that wires it together | built (walking skeleton) |

**Editing and output**

| Crate | Responsibility | State |
|---|---|---|
| `grainfold-edit` | The non-destructive edit model and tuning maths | stub |
| `grainfold-export` | Export, resize, print | stub |
| `grainfold-geo` | Location metadata and maps | stub |
| `grainfold-video` | Video decode and playback | stub |

**AI, optional**

| Crate | Responsibility | State |
|---|---|---|
| `grainfold-ai-core` | Jobs, manifests, provenance, budgets, index generations | built |
| `grainfold-ai-local` | Local inference backends | stub |
| `grainfold-ai-cloud` | OpenRouter, Anthropic, OpenAI, Google adapters | stub |
| `grainfold-agent` | The read-only surface for outside agents | in progress |

**Other**

| Crate | Responsibility | State |
|---|---|---|
| `grainfold-faces` | Face detection, embeddings, clustering | stub |
| `grainfold-cloud` | Cloud drive backends | stub |

## Principles

**The core has no UI.** Anything that needs a window lives in `grainfold-ui` or `grainfold-app`. This is
what lets the decoders and the AI contracts be tested headlessly.

**Decoding is crash-isolated.** A malformed image must not take down the program. Decoding happens off the
UI thread, in a worker pool, and a failure is reported per item.

**The index is a projection, not the truth.** SQLite holds a rebuildable index for fast queries. The photos
and their sidecar files are the truth. Deleting the index loses nothing but time.

**Sidecars are authoritative for edits.** An edit is a record of intent next to the picture, not a row in a
database that a future version might fail to open.
