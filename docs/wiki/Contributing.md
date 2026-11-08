# Contributing

The rules are in
[CONTRIBUTING.md](https://github.com/joshuadsutcliff/Fotella/blob/main/CONTRIBUTING.md). In short:

- Read the [ratified design and build plan](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/2026-10-15-Ratified-Design-and-Build-Plan.md)
  and [docs/TODO.md](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/TODO.md) first, and link the TODO item
  your change addresses. A change that contradicts the plan needs a discussion first.
- Build with [`scripts/build-app.sh`](Getting-Started.md).
- Before a pull request, run `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace --no-fail-fast` and `cargo fmt`.
- Report security problems privately, as
  [SECURITY.md](https://github.com/joshuadsutcliff/Fotella/blob/main/SECURITY.md) describes.

Screenshots for the front page follow the [Screenshot Plan](Screenshot-Plan.md).
