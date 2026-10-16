# The AI layer

`grainfold-ai-core`, and later `grainfold-ai-local`, `grainfold-ai-cloud`, `grainfold-agent`

## The rule

**AI is additive.** With every model disabled and every network connection refused, grainfold is still a
complete photo manager. This is not a preference, it is the architectural constraint the rest of the layer
is designed around.

The consequence: AI output is never library truth. It is a derived value, cached, attributed, and
expendable. If the cache is deleted, or a model is replaced, or the network is unplugged, nothing about your
photos or your edits changes.

What exists today is the contract. No model runs, and nothing makes a network call.

## What is built

**Jobs.** Work is a serialisable job with a lifecycle, so a long analysis can be queued, interrupted and
resumed, and so the same job description can run against a local model or a remote provider.

**Provenance on every derived value.** Each AI result records the asset revision it was computed from, the
model identity and the digest of its weights, the preprocessing version, the prompt version, the bounded
confidence, which runtime and processor were used, how long it took, and what the user has since decided
about it.

That record is what makes the results trustworthy. It means a cached value can be checked for validity
before it is reused, and invalidated precisely. Change the image and the result is stale. Change the
weights and every result from the old model is stale. Change the prompt and the same. The tests prove each
of those invalidation paths independently.

**Budgets.** Spending is accounted in integer micro-dollars, so there is no floating point drift in a
number that governs someone's bill. A reservation counts against the monthly ceiling **before** work
starts, cancellation releases it, and settlement reports the real usage and any overrun.

**Atomic index generations.** An embedding index is published behind an atomic swap. Readers pin a complete
generation and never lock. A rebuild is constructed entirely off to the side and swapped in one step, so
search never sees a half-built index. The test runs four concurrent readers through 200 generations and
checks every value in every pinned snapshot.

## The privacy defaults

Decided, not left open: cloud AI is off by default; consent is per category of data; request and monthly
budgets are enforced; credentials live in the macOS keychain; usage is visible to the user; and no fallback
provider is used that the user has not allowed. Local models run first.

## What is not done

- No inference runtime, no model, and no network client. `grainfold-ai-local`, `grainfold-ai-cloud` and the
  face pipeline are stubs.
- The read-only agent surface is in progress, with the rule that agents may read and propose but never act.
- Whether any local model is good enough for automatic tagging on ordinary hardware is an open question
  that only building it will answer.
