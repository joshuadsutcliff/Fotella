# Contributing to Fotella

Fotella is unreleased (version 1.0.0). There is no product release yet, and the
design and code are still moving.

## Where the design lives

- `docs/2026-10-15-Ratified-Design-and-Build-Plan.md` is the ratified design and
  build plan.
- `docs/TODO.md` is the work list. Link the item your change addresses.

Check both before proposing a change. A change that contradicts the ratified
plan needs a discussion first.

## Building

Rust 1.95 or newer is required; `rust-toolchain.toml` pins the toolchain.

```
scripts/build-app.sh
```

## Checks before a pull request

```
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --no-fail-fast
cargo fmt
```

Dependencies are checked with cargo-deny using `deny.toml` and the licence gates
in `docs/licence-gates.md`. No new dependency is added unless it passes those
gates.

## Project rules

- Sidecars are the source of truth for edits and metadata. They must stay
  lossless: nothing the user or another tool wrote into a sidecar may be dropped
  on a round trip.
- `rawler` (LGPL-2.1) stays isolated in the `fotella-raw-worker` executable
  behind the off-by-default `rawler` feature. Do not link it into the app or
  other crates.
- Never commit personal photographs. Generate sample images with
  `scripts/make-sample-photos.py`.
- Match the existing crate structure and Rust conventions. Read the relevant
  crate before writing.
- Repo documents are plain Markdown, with dates as YYYY-MM-DD.

## Licence of contributions

Fotella is licensed under MIT OR Apache-2.0 (see `LICENSE-MIT` and
`LICENSE-APACHE`).

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.
