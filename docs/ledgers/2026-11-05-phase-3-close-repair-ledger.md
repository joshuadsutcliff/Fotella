# Phase 3 close repair ledger

Started from `058bf64`. The cross-platform leg of the Phase 3 close failed on Windows: acceptance 143 passed, 4 failed, and the extra catalog run 256 passed, 3 failed. The fix is `63439f4`. It changes the application test file `import_crash_resume.rs`, which belongs to the Codex seat. Codex is not carrying this repair, so Claude changed that file under the seat override in the repair brief.

## Defects

| | What failed on Windows | Cause | Fix | Kind |
|---|---|---|---|---|
| 1 | `torn_tail_after_every_append_recovers`, `torn_published_is_adopted` | `ImportJournal::append` called `set_len` on an `.append(true)` handle. Rust opens that with `FILE_APPEND_DATA` alone, and Windows refuses the truncate. | `repair_torn` truncates on its own `.write(true)` handle, then the data write opens an append handle. | Production |
| 2 | `erase_after_a_device_identity_change_still_refuses_different_bytes`, `erase_after_a_device_identity_change_uses_the_content_check` | The helper flushed a `.read(true)` handle, which Windows refuses, so the cases never reached their assertions there. | The helper opens `.write(true)`. | Test |
| 3 | `torn_tail_reported_then_repaired_on_first_append` | Same as defect 1, at catalog level. | Same as defect 1. | Production |
| 4 | `rebase_matches_on_components_and_rolls_back_on_a_collision`, `a_per_row_rebase_inside_its_own_tree_deletes_nothing` | The cases seeded hand-written `/` paths, and `join` correctly added a backslash on Windows, giving `/n\x.jpg` where the lookup asked for `/n/x.jpg`. | The cases build their paths with a `native` helper. `rebased()` behaves as before and now documents the rule. | Test |

Defect 1 was a real Windows bug: a user with a torn journal could not resume an import. The repair also covers the torn-header branch, whose second `set_len` had the same fault.

The driver marked all four diagnoses unconfirmed. These runs confirm them: each failing case passes on Windows with only the change above. The original errors did not pin defect 1 to a line; the two `set_len` calls were the only ones in production code, and both moved.

## The rule for defect 4

A stored path is the platform's native text for the real path, and rows match on that text exactly. Nothing normalises separators.

The tests were the wrong side. Every production source of a stored path yields native text: the walk, `add_file` after `canonicalize`, and the import destination. Rewriting a rebased row to `/` would make it miss the row a scan stores for the same file on Windows, which would hide a real inconsistency rather than remove one. The rule is written on `rebased()` in `index.rs`.

## Regression cases

- **Defects 1 and 3:** the three failing cases are the regression, so none is duplicated. Two new unit tests in `journal.rs` cover what they do not: `repair_cuts_a_torn_tail_and_the_next_append_lands_after_it` checks the bytes, and `repair_rewrites_a_torn_header_whole` covers the header branch, which had no test on any platform.
- **Defect 2:** the two failing cases are the regression.
- **Defect 4:** the two failing cases are the regression. The new `a_rebased_row_is_the_row_a_later_scan_finds` pins the rule on real directories: the rebased text equals what a walk of the new root produces, and a later scan keeps the row and adds none.

## Verification

macOS, on the final tree, in order: `cargo test -p fotella-app --test import_crash_resume` 148 passed, 0 failed, exit 0; `cargo test -p fotella-catalog --no-fail-fast` 276 passed, 0 failed, exit 0; `cargo clippy --workspace --all-targets -- -D warnings` exit 0; `cargo fmt --all -- --check` exit 0.

Hosts: snapshot `63439f4` by `git archive`, tar SHA-256 `b473c0a41434bd046ab10e600d43c4d4dda8b52d5729abe2518ace0badb35026`, manifest 567 rows matching `git ls-tree`, checked on each host before building. Rust 1.95.0 pinned. Linux ran under `nice -n 19`.

| | Linux (`josh@192.0.2.10`) | Windows (`josh@100.76.137.28`) |
|---|---|---|
| Integrity | 567 of 567 | 567 of 567 |
| Acceptance | 148 passed, 0 failed, exit 0 | 147 passed, 0 failed, exit 0 |
| Catalog, summed over 9 result lines | 276 passed, 0 failed, exit 0 | 262 passed, 0 failed, exit 0 |
| Clippy, added beyond the brief | exit 0 | exit 0 |

The acceptance result lines:

```text
Linux:   test result: ok. 148 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 29.83s
Windows: test result: ok. 147 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 32.69s
```

Logs: `~/fotella-ci/p3repair-63439f4/logs/` on Linux and `C:\fotella-ci\logs\p3repair-63439f4\` on Windows. The counts differ between hosts because the `cfg(unix)` permission tests are compiled out on Windows. The catalog figures are the earlier 273 and 259 plus the three new cases.

## Left open

- The whole workspace suite has not run on either host. These runs cover the acceptance test, the catalog test and clippy.
- Still unproven from the close run: a real Windows watcher overflow, a real camera on the direct-device path, and the corpus-gated RAW tests on either host.
- The Linux run reused the `target` directory of `p3close-058bf64`, because that host is at 94% disk. That run's logs were not touched. The Windows `p3close-058bf64` snapshot and logs are also untouched, and the Windows run built in its own `target`, which is still on the host.

[claude 2026-11-05]
