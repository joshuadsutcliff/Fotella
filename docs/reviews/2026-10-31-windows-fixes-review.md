# Windows portability fixes review, 2026-10-31

## Review verdict

**Qualified pass.** Both findings are closed in source. The queue requests a Windows write-through move, and the RAW worker test no longer depends on a specific Windows abort code. Windows runtime verification of these changes and crash-durability proof remain outstanding. [codex 2026-10-31]

## 1. Behaviour preservation on macOS and Linux

The queue writes and syncs its temporary file, renames it, then syncs the parent directory on Unix at `crates/fotella-agent/src/proposal.rs:245-272` and `:324-328`. The Unix `statvfs` path remains at `crates/fotella-core/src/memory.rs:645-659`. The Windows branches are target-gated.

The panic-log test matches the compiler-provided path at `crates/fotella-core/tests/panic_log.rs:51-54`. The RAW worker retains the Unix SIGABRT assertion at `crates/fotella-image/tests/raw_worker.rs:283-287`. The gallery and failed-launch tests retain their platform-specific expectations at `crates/fotella-ui/src/gallery.rs:9822-9830` and `crates/fotella-ui/src/gallery/desk.rs:312-321`.

## 2. Target-gated dependencies

The agent pins `windows-sys 0.61.2` under its Windows target at `crates/fotella-agent/Cargo.toml:18-19`; its lockfile dependency entry is at `Cargo.lock:1687-1701`. The core crate has its own Windows target dependency at `crates/fotella-core/Cargo.toml:27-31` and lock entry at `Cargo.lock:1751-1759`. The package was already present in `Cargo.lock`. Workspace resolver 2 is selected at `Cargo.toml:1-2`; see the [Cargo resolver reference](https://doc.rust-lang.org/cargo/reference/resolver.html#feature-resolver-version-2).

## 3. Platform seams

| Seam | Windows | Unix |
|---|---|---|
| Queue replacement, `crates/fotella-agent/src/proposal.rs:261-272` | Write-through move with replacement | `fs::rename`, followed by parent directory fsync |
| Free disk space, `crates/fotella-core/src/memory.rs:645-677` | Windows disk-space API | `statvfs` |
| Abort probe, `crates/fotella-image/tests/raw_worker.rs:280-294` | Assert non-success | Assert SIGABRT |
| Gallery delete, `crates/fotella-ui/src/gallery.rs:9822-9830` | Assert disabled state | macOS asserts the Trash message; Linux asserts disabled state |
| Failed launch, `crates/fotella-ui/src/gallery/desk.rs:312-321` | Run `cmd /c exit 1` | Run `/usr/bin/false` |

## 4. Proposal queue access-denied and durability finding

**Finding closed in source.** The original Windows directory open caused the hosted access-denied failure. A subsequent no-op avoided that error without requesting rename durability. The current code syncs the temporary file and calls `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH` at `crates/fotella-agent/src/proposal.rs:253-264` and `:276-320`. Errors propagate as `ProposalIo` for the destination. [codex 2026-10-31]

The existing parent is canonicalized before joining both file names and encoding them for Windows. Missing file names produce `InvalidInput`. Rust documents that [Windows canonicalization uses extended-length syntax](https://doc.rust-lang.org/std/fs/fn.canonicalize.html); [MoveFileExW](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-movefileexw) documents its path limit, replacement flag, and write-through behavior. Microsoft says the call waits until the move reaches disk and specifically describes a flush guarantee for copy-and-delete moves. This queue uses a same-directory move. These documents do not prove survival under every crash, power loss, filesystem, or storage device.

The historical Windows round-two log records `durable_queue_survives_reopen_and_keeps_confirmation ... ok` at `target/windows-vm/test-r2.log:43`. That run predates this write-through change. The test at `crates/fotella-agent/tests/agent_surface.rs:291-338` establishes orderly reopen persistence, not crash durability. The updated Windows branch still needs a VM or runner execution and a crash test if crash survival is to be demonstrated.

## 5. Test honesty

**Low finding closed in source.** `worker_panic_message_reaches_the_panic_log` retains the Unix SIGABRT assertion and checks non-success on Windows at `crates/fotella-image/tests/raw_worker.rs:280-294`. The observed `0xC0000409` is a comment, not a required code. Rust documents [`process::abort`](https://doc.rust-lang.org/std/process/fn.abort.html) as platform-specific on Windows. The earlier Windows round-two log records the prior test passing at `target/windows-vm/test-r2.log:906`; the revised assertion needs a Windows run. [codex 2026-10-31]

The core panic-log test retains its message, frame, abort, and stderr checks at `crates/fotella-core/tests/panic_log.rs:18-63`; the earlier Windows log records its pass at `target/windows-vm/test-r2.log:365`.

## Evidence limits

- `cargo test -p fotella-agent --locked` exited 0: 8 `agent_surface` tests and 1 `stdio_transport` test passed.
- `cargo test -p fotella-core --locked` exited 0: 20 library tests and 1 `panic_log` test passed.
- `cargo test -p fotella-image --locked` exited 101: 118 library tests, 2 worker binary tests, and 8 display tests passed before `cpu_transform_patch_set_matches_monitor_profile` failed because ColorSync found no main display. The failure stopped later test binaries.
- `cargo test -p fotella-image --test raw_worker worker_panic_message_reaches_the_panic_log --locked` passed 1 test, with 10 filtered out, on macOS.
- `cargo build --workspace --all-targets --locked` exited 0 on macOS. The earlier lane report records a macOS run at `docs/reviews/2026-10-31-windows-vm-leg.md:146-158`.
- `cargo fmt -p fotella-agent --check` and `cargo check -p fotella-agent --locked` exited 0 on macOS. The check does not compile the Windows branch.
- `cargo check -p fotella-agent --target x86_64-pc-windows-msvc --locked` stopped in the `libsqlite3-sys` build script because the cross compiler could not find `stdlib.h`, before compiling `fotella-agent`. The Windows changes have not been compile-checked or run here.
- Linux execution and Windows crash survival for this change remain unverified.

[codex 2026-10-31]
