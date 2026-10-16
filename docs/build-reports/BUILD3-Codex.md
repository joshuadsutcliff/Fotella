AGENT: Codex
CRATES: grainfold-agent
STATUS: done

## Delivered

- Added a runnable `grainfold-agent` binary. Invocation is `cargo run -p grainfold-agent -- <catalog.sqlite3> <proposals.json>`. It opens the existing SQLite catalogue read model, opens the durable proposal queue, serves MCP over stdin/stdout, and waits for EOF. Stdout stays reserved for JSON-RPC; startup errors go to stderr.
- Added `AgentServer::with_durable_queue` and `ProposalQueue::open`. The queue is versioned JSON. Enqueue and successful confirmation write a same-directory temporary file, sync it, atomically rename it, and sync the directory. Reopening restores proposals, confirmations, and the next ID. Unknown format versions and malformed JSON fail closed.
- Added a process-level stdio integration test. It launches the compiled binary, negotiates MCP protocol `2025-11-25`, calls `tools/list`, checks the five-tool surface, closes stdin, and observes a successful child exit.
- Preserved the confirmation boundary. MCP can submit proposals but cannot confirm or apply them. `AgentServer::new` remains explicitly process-local for tests and embedded hosts; the runnable path uses durable storage.

`grainfold-ai-core` was assigned but needed no changes.

## Dependencies and docs

`rmcp` remains pinned at `=3.5.1`; I enabled only `transport-io`. Tokio is pinned at `=1.53.3`, matching the lockfile, with only `macros` and `rt` for the current-thread executable. No HTTP, network-client, or TLS feature was added.

I checked the ratified design section 9, the installed `rmcp 3.5.1` source, and the official Rust SDK README and API docs. The documented server sequence is `serve(stdio()).await?` followed by `waiting().await?`, which the binary follows.

Command: `cargo tree -p grainfold-agent -e features | rg 'reqwest|hyper|rustls|native-tls|transport-streamable-http'`

Result: exit 1 with no matches.

## Verification

Command: `source ~/.cargo/env; rustc --version`

Result: `rustc 1.99.1 (58cf8f9c3 2026-10-13)`.

Command: `source ~/.cargo/env; cargo test -p grainfold-agent -p grainfold-ai-core`

Result: pass. `grainfold-agent` ran 8 surface tests and 1 live stdio test. `grainfold-ai-core` ran 5 tests. All 14 passed; 0 failed. Doc tests passed.

Command: `source ~/.cargo/env; cargo clippy -p grainfold-agent -p grainfold-ai-core --all-targets -- -D warnings`

Result: pass, exit 0.

Command: `source ~/.cargo/env; cargo build -p grainfold-agent -p grainfold-ai-core`

Result: pass, exit 0.

Command: `source ~/.cargo/env; cargo build --workspace`

First result: failed while Claude Code's concurrent edit had removed `decode::ImageLoader` but `grainfold-app/src/main.rs:71` still referenced it. I did not edit that crate.

Final rerun result: pass in 0.14 seconds. Cargo reported the existing future-incompatibility warning for `block v0.1.6`.

Command: `cargo fmt -p grainfold-agent --check` and `git diff --check -- crates/grainfold-agent Cargo.lock`

Result: both pass.

During development, the first stdio test compile exposed unescaped JSON braces in its test harness, and strict Clippy then rejected a literal-through-format pattern. Both harness defects were corrected before the passing commands above.

## Rust version position and handoff

Raise the workspace `rust-version` from 1.80 to 1.88. The pinned `rmcp 3.5.1` manifest declares Rust 1.88 and edition 2024, while `grainfold-agent` already declares 1.88. A workspace-wide build cannot truthfully promise 1.80 while this member remains included. If 1.80 must remain a contract for the other crates, the alternative is to split the agent from that workspace contract. I did not edit the root manifest because it is outside my assigned crates.

The queue expects one server process per proposal file and has no cross-process file lock. The next host integration should choose stable catalogue and proposal paths, use `with_durable_queue`, and keep confirmation in the trusted UI. `Cargo.lock` contains the Tokio edge from this work plus concurrent `grainfold-edit` dependency changes from its owner.
