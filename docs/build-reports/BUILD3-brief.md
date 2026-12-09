You are one member of the four-agent council (Claude Code, Codex, Kiro CLI, Antigravity) on macos-build-host. This is build round 3. Round 2 is complete and the walking skeleton works.

WHERE THINGS ARE
- Workspace: `~/Github/fotella`, a Cargo workspace of 18 crates, edition 2021. It builds clean. `source ~/.cargo/env` first. rustc 1.99.1.
- Round 2 landed: `fotella-ui` custom grid widget and `fotella-app` end-to-end scan/index/list/grid/lightbox; `fotella-image` decode plus the canonical extension list; `fotella-thumb` packed thumbnail cache and worker pool; `fotella-catalog` in-place scanner, SQLite index, lossless legacy sidecar round-trip; `fotella-ai-core` provenance and job model; `fotella-agent` MCP server surface.
- Round 1 landed: `fotella-legacy` read-only `.pmp` column store reader. The count-encoding ambiguity is RESOLVED: the 4-byte count on disk is the raw unshifted element count.
- The ratified design is the source of truth: `Areas/Work/Projects/Fotella/Design/2026-10-15-Ratified-Design-and-Build-Plan.md` in the vault at `/Users/josh/ObsidianVaults/JSutcliff`.
- Antigravity is unavailable this round, quota exhausted for about a week. Its legacy workstream is covered.

BUILD SEQUENCE, from the ratified design section 13. Step 1, the walking skeleton, is done. This round starts step 2, catalogue correctness, and closes the integration seams round 2 left open.

YOUR ASSIGNED WORK. Stay strictly inside your own crates. One writer per file across the whole team, so do not edit a crate you were not given.

- Claude Code: CLOSE THE DECODE SEAM. In round 2 you wrote a stopgap `fotella-app/src/decode.rs` and your own handoff says to replace it with a real `fotella_ui::loader::Loader` implementation over `fotella-thumb`. Do that. The seam is `load(path, max_edge)`; thumbnail edge 256 px. Drive the grid with `ThumbCache::open(dir)` plus `ThumbPool::with_default_threads()`: on a visible-cell miss call `pool.submit_path(path, mtime, box_edge)`, poll `pool.try_recv()` each frame and insert results on the UI thread. Kiro's `fotella_thumb` lib rustdoc has the exact loop as a compiling doctest. Then measure the real-photo app with the disk cache warm and cold and report the numbers. `fotella-ui` and `fotella-app` are yours.
- Kiro CLI: CATALOGUE CORRECTNESS. Two items. First, in `fotella-catalog`, add the delete or prune API the round 2 handoff asked for, so a rescan can drop files that vanished; Claude Code currently filters stale rows by stat in the app. Second, begin `fotella-edit`: the non-destructive operation list that legacy sidecar edits round-trip into. Model the operation set the design names (rotate, crop, straighten, exposure, contrast, white balance, saturation) as data with local bounds, plus the record of what was applied and what the original values were. The design section 6 and 10 constrain this: edits are non-destructive and stay in sidecars, and the legacy sidecar writer you already own is the durability path. `fotella-catalog`, `fotella-image`, `fotella-thumb` and `fotella-edit` are yours. Do not edit `fotella-agent`.
- Codex: FINISH THE AGENT. In round 2 you delivered the MCP handler and your handoff names the two gaps: transport startup and durable proposal storage. Close both. Provide a runnable stdio transport so the server can actually be launched and spoken to, and make the proposal queue durable rather than in-memory, without adding a network client or a TLS stack. Your dirty files `src/model.rs`, `src/proposal.rs` and `tests/agent_surface.rs` are uncommitted; the coordinator will commit them after this round. Also state your position on the rust-version question you raised, workspace 1.80 against `rmcp` requiring 1.88. `fotella-agent` and `fotella-ai-core` are yours. Do not edit `fotella-catalog` or `fotella-edit`.

RULES
- Read-only on the target: never modify the legacy photo manager payload or the Wine prefix.
- Do NOT run git commit, git push, or any git write command. Leave the working tree dirty and local. The coordinator commits.
- Do not spawn subagents.
- Run `cargo build --workspace` and `cargo test` for your crates and report the actual output. A crate that does not compile is a failed deliverable. Also run `cargo clippy -p <your crates> --all-targets -- -D warnings`.
- Add dependencies as needed, but pin the ones being relied on and record why.
- Report failures and blockers plainly. A work item you could not finish is a finding, not something to paper over.
- Every claim about performance or behaviour needs the command and the number that produced it.
- No em dashes in your output.

OUTPUT
Write to /Users/josh/.hermes/cache/scratch/council-fotella-build3/BUILD3-<your-agent-name>.md and print it to stdout. Up to 900 words. First line `AGENT: <name>`. Second line `CRATES: <the crates you touched>`. Third line `STATUS: <done|partial|blocked>`. Include the exact commands you ran and their results, what compiles and what does not, what you could not determine, and what the next agent needs to know.
