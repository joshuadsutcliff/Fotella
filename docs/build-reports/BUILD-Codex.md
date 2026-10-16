AGENT: Codex
CRATES: grainfold-ai-core
STATUS: done

# Delivered

`grainfold-ai-core` now provides the runtime-free contract for Grainfold AI:

- Serializable AI jobs, lifecycle states, model manifests, model artifacts, provider descriptors, discovered capability specifications, and typed inputs and results.
- A provider-neutral async trait built only on `std::future`. This crate contains no provider implementation, model runtime, or network client.
- Derived-record provenance with asset revision, model identity, weight digest, preprocessing and prompt versions, bounded confidence, runtime and processor details, duration, timestamp, and review disposition.
- Explicit cache validation. Asset, model, weight, preprocessing, and prompt changes each return a typed invalidation reason.
- Request and monthly budget accounting in integer micro-USD. Reservations count against the monthly ceiling before work starts, cancellation releases them, and settlement exposes actual usage and overruns.
- Immutable index generations behind `ArcSwap`. Readers pin a complete generation without locking; writers are serialized and generation numbers must increase.

# Dependencies

Pinned in `crates/grainfold-ai-core/Cargo.toml`:

- `arc-swap = 1.9.2` for atomic snapshot replacement and lock-free reads.
- `serde = 1.0.229` and `serde_json = 1.0.154` for stable manifest, job, result, and provenance wire forms.
- `thiserror = 2.0.21` for typed public errors. This version also satisfies the UI crate's resolved dependency range.

I installed the missing standard toolchain components with `rustup component add rustfmt` and `rustup component add clippy`. Both completed successfully.

# Verification

`source ~/.cargo/env && cargo test -p grainfold-ai-core --all-targets`

Result: PASS. Five tests passed, zero failed, in 0.02 seconds after the final dependency update. The atomicity test ran four concurrent readers through 200 generation swaps, checking all 2,048 values in every pinned snapshot and requiring at least 1,000 reads per reader. The digest test changed `digest-a` to `digest-b` and received `WeightDigestChanged`.

`source ~/.cargo/env && cargo clippy -p grainfold-ai-core --all-targets -- -D warnings`

Result: PASS in 2.59 seconds with zero warnings.

`source ~/.cargo/env && cargo fmt --package grainfold-ai-core -- --check`

Result: PASS.

`source ~/.cargo/env && cargo build -p grainfold-ai-core`

Result: PASS in 0.06 seconds on the warm build.

`source ~/.cargo/env && cargo build --workspace`

First result: FAIL in `grainfold-ui` because its declared `bench` module did not yet exist. I made no change outside my crate. Retry result after the UI writer added the file: PASS in 2.16 seconds. Cargo reported one future-incompatibility warning for transitive `block 0.1.6`; no Grainfold crate failed or warned.

`rg -n "reqwest|hyper|TcpStream|UdpSocket|std::net|https?://" crates/grainfold-ai-core`

Result: no matches.

# Handoff

Runtime adapters should implement `CapabilityProvider`, publish a discovered `ProviderDescriptor`, reserve estimated spend before execution, and construct `JobCompletion` so capability, asset revision, model identity, and digest are checked together. Stored AI values should use `DerivedRecord<T>` and call `validity_against` before reuse. Embedding rebuilds should construct the complete next `IndexGeneration` off to the side, then call `AtomicIndex::swap` once.

Nothing within the assigned foundation remains unresolved. Runtime throughput, model accuracy, and provider behavior remain outside this build round because no runtime or network integration was requested.
