# The feature set

Three groups. The first two are the product. The third is optional and off by default.

## 1. The legacy model, retained

These are what make fotella a continuation rather than a new program.

| Feature | State |
|---|---|
| In-place folder scanning, files never moved or imported | built |
| Exclusion list, so system and scratch folders are skipped | built |
| Non-destructive edits stored in sidecars, originals preserved | sidecar read/write built, editing not started |
| A dense virtualised thumbnail grid, smooth under zoom | built |
| Lightbox, with keyboard navigation | built |
| Five thumbnail size tiers, cached and rebuildable | built |
| Legacy library import: stars, captions, keywords, albums | reader built, migration in progress |
| Face tagging and naming | not started |
| Albums, stars, quick tags | not started |
| Timeline, people and places views | not started |
| Batch rename, timestamp offset, duplicate finder | not started |
| Collages and print layouts | not started |

## 2. The modern staples

What a photo manager is expected to have now and the legacy photo manager never did.

| Feature | State |
|---|---|
| Dark, light and OLED themes, customisable | not started |
| A float, colour-managed RAW pipeline | not started |
| Wide format support: HEIC, AVIF, JPEG XL, PSD and more | not started |
| A built-in video player with hardware decoding | not started |
| Local face recognition on the Neural Engine | not started |
| Cloud drives: Google Drive, iCloud, Synology | not started |
| Network sharing | not started |
| XMP metadata writeback | not started |

## 3. The AI layer, optional and off by default

The legacy photo manager could not have had this. It is the one genuinely new capability.

The rule that governs all of it: **AI is additive.** With every model disabled and every network
connection refused, fotella is still a complete photo manager. AI produces suggestions and reviewable
proposals. It never writes to the library on its own.

| Feature | State |
|---|---|
| The contract: jobs, provenance, budgets, model manifests | built |
| Local embeddings and semantic search | not started |
| Automatic tags and captions, written only after approval | not started |
| Culling and ranking | not started |
| Duplicate and near-duplicate detection | not started |
| Edit suggestions | not started |
| Cloud providers: OpenRouter, Anthropic, OpenAI, Google | not started |
| A read-only interface agents can use, with gated proposals | in progress |

Privacy defaults, decided rather than left open: cloud AI is off by default, consent is per category,
spending has request and monthly ceilings, credentials live in the macOS keychain, usage is visible, and
no fallback provider is used that the user has not allowed. Models run locally first.

Deliberately excluded: autonomous edits, deletion, publishing, album reorganisation, background upload,
generative fill, and cloud face recognition.
