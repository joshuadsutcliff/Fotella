# Building and running

## Requirements

Rust, stable toolchain. The workspace pins the channel in `rust-toolchain.toml`. No system libraries are
required: SQLite is statically linked.

## Build

```sh
source ~/.cargo/env
cd ~/Github/grainfold
cargo build --workspace
```

## Test

```sh
cargo test --workspace
```

Add `cargo clippy --workspace -- -D warnings` before considering a change finished.

## Run

```sh
./target/debug/grainfold <folder>
```

The first run scans the folder and writes an index to the cache directory, not into your photos. A second
run over the same folder is fast, because the index and the thumbnail cache both already hold the answers.

Useful flags:

| Flag | Effect |
|---|---|
| `--index <path>` | Put the index somewhere specific |
| `--smoke` | Script the first screen, the lightbox and the full thumbnail pass, then exit |

## The benchmarks

The interface benchmark and the thumbnail benchmark are kept in the repository, because the claims in this
book are only worth as much as the ability to re-run them.

```sh
cargo build --release -p grainfold-ui --example iced_grid
./target/release/examples/iced_grid --bench --custom

cargo run --release -p grainfold-thumb --example bench
```

## The book

This book is built with mdBook.

```sh
mdbook serve book
```
