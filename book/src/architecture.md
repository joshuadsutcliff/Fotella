# Architecture

fotella is a Cargo workspace of 18 crates. The split is deliberate: the core has no user interface
dependency, so the library, the decoders and the AI contracts can be tested and reused without a window.

## The crates

**Foundation**

| Crate | Responsibility | State |
|---|---|---|
| `fotella-core` | Shared types, errors, the domain model | stub |
| `fotella-catalog` | In-place scanner, SQLite index, legacy sidecar read/write | built |
| `fotella-image` | Format detection, decode, the canonical media list | built (JPEG, PNG) |
| `fotella-thumb` | Thumbnail generation, packed cache, worker pool | built |
| `fotella-legacy` | Read-only legacy `.pmp` column store reader | built |

**Presentation**

| Crate | Responsibility | State |
|---|---|---|
| `fotella-ui` | The grid, the lightbox, the themes | built (grid, lightbox) |
| `fotella-fen` | The re-authored dialog definitions | stub |
| `fotella-app` | The `fotella` binary that wires it together | built (walking skeleton) |

**Editing and output**

| Crate | Responsibility | State |
|---|---|---|
| `fotella-edit` | The non-destructive edit model and tuning maths | stub |
| `fotella-export` | Export, resize, print | stub |
| `fotella-geo` | Location metadata and maps | stub |
| `fotella-video` | Video decode and playback | stub |

**AI, optional**

| Crate | Responsibility | State |
|---|---|---|
| `fotella-ai-core` | Jobs, manifests, provenance, budgets, index generations | built |
| `fotella-ai-local` | Local inference backends | stub |
| `fotella-ai-cloud` | OpenRouter, Anthropic, OpenAI, Google adapters | stub |
| `fotella-agent` | The read-only surface for outside agents | in progress |

**Other**

| Crate | Responsibility | State |
|---|---|---|
| `fotella-faces` | Face detection, embeddings, clustering | stub |
| `fotella-cloud` | Cloud drive backends | stub |

## Principles

**The core has no UI.** Anything that needs a window lives in `fotella-ui` or `fotella-app`. This is
what lets the decoders and the AI contracts be tested headlessly.

**Decoding is crash-isolated.** A malformed image must not take down the program. Decoding happens off the
UI thread, in a worker pool, and a failure is reported per item.

**The index is a projection, not the truth.** SQLite holds a rebuildable index for fast queries. The photos
and their sidecar files are the truth. Deleting the index loses nothing but time.

**Sidecars are authoritative for edits.** An edit is a record of intent next to the picture, not a row in a
database that a future version might fail to open.
