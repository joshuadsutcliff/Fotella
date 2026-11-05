# Phase 4 increment 1 ledger

Started from `6388e6f` with a preserved, uncommitted P4-I1 tree. Authority: `docs/2026-11-04-phase-4-edit-journal-and-render-contract.md`, unchanged by this increment. The file carries the dispatch's date. The run crossed local midnight and closed on 2026-11-05.

## What landed

`JournalEntry`, `set_group`, group-aware `undo` and `redo` on all three stacks, the transitional `Deref` with its `debug_assert!`, `EditError::InvalidGroup`, the grammar, the history refusal and writer backstop, and Q1 to Q5, Q7, Q10, Q12, Q13, Q17 and Q18. No other crate changed, and no new `Op`, `OpKind`, `StackRecord` or `RenderVersion` variant exists.

## Grammar as written

```
[fotella.undo:IMG_0001.JPG]
journal_version=2
0=rotate:rotate(1):~
1=straighten:2.5:~
2=@group:2
3=rotate:rotate(0):rotate(1)
4=straighten:0:2.5
```

The marker is written only while a section holds a group. In a fresh section it comes first. In an existing one it lands after the keys already there, and the reader does not care where it sits. A group-free record writes the old bytes.

## The two checks and the reader change

- **Contiguous keys:** numeric keys must be exactly `0..k`, or `Parse`. A gap, a duplicate and a missing `0` are all refused, so `1=@group:2`, `2=..`, `4=..` cannot merge key 4 into the group.
- **Marker floor:** `journal_version=0` is `UnsupportedVersion`, and a group header with no marker or with `1` is `Parse`.
- **Reader change (Q17):** a refusal in either history section returns `Ok` with the valid ops, both lists empty and `history_refusal()` naming the section and the error, on all three stacks. A flagged write leaves both sections byte-untouched, including pre-rename spellings. A Retouch in the V3 edit section refuses the record, and one in any history `op` or `previous` refuses the history only.

## Decisions beyond the contract's text

- `journal_version` must be spelled exactly `1` or `2`, so `02` is refused. The contract says "not an integer", and this is stricter.
- Keys compare by spelling, so `01` and `+1` are `Parse`, because `ini.set("1")` would not match them and the next write would make a duplicate. A digit run too long for `usize` is also refused, not ignored.
- A repeated `journal_version` in one section is `Parse`. The contract is silent.
- `set` and `set_group` on a flagged stack apply the op and record no step, the mechanism for section 3's consequence.
- `JournalEntry::from_members` is `pub(crate)`, parser only, and not in section 14.
- Q4 has no `final_crop_ops` hunk because `render_linear_diagnostic` now calls the existing `planned_float_ops`, which already orders V3 and refuses Retouch.

## Kept and rewritten

**Kept from the preserved tree: all of it, after a row-by-row read. Nothing was rewritten, because no row was missing or wrong.** Changed here: the over-long key refusal; two tests moved below their module's `use` line; one stale version note and one doc wrap; a `chunks_exact` lint fix in `v3_oracle.rs`; three new tests and one new refusal case.

## Tests

New: `journal_group.rs` (38), `v3_oracle.rs` (9), `support/non_flat.rs`, and in-file tests in `record.rs`, `render.rs` and `sidecar.rs`.

Existing assertion changed: the four `Some(fotella_edit::Applied {` comparisons in `edit.rs` now compare through `applied()`, because the return type moved (section 5).
Existing assertion changed: `round11.rs:159` now compares `kinds()`, the seventh deref consumer (section 5).

Hand-written mutants, since `cargo-mutants` is not installed. All 20 were killed, 19 on the first pass.

| Mutant | Killed by |
|---|---|
| Contiguous keys off; over-long key non-numeric; `journal_version=0` accepted; group with no marker; repeated member kind | `every_malformed_*_entry` (plus `a_gap_never_merges...` or `refusals_carry...` on three) |
| Writer backstop off; flagged stack records steps | `every_malformed_*_entry` |
| Marker never written | group round-trip and grammar tests |
| V3 history check removed; V3 `previous` unchecked; V3 edit section unchecked | `a_v3_read_refuses_retouch_at_the_right_scope` |
| Undo or redo pre-validation off | `a_group_with_one_invalid_member_changes_nothing` |
| `set_group` repeat accepted | `set_group_refuses_a_repeated_kind...` |
| Deref assertion removed | `the_deref_panics_on_a_group_in_a_debug_build` |
| Migration keeps journal; accepts Retouch; V3 `set` accepts Retouch | the matching Q1, Q2 and Q3 tests |
| V3 reference in V2 order | four `v3_oracle` tests |
| Migration keeps redo | **Survived at first.** The fixture's crop remap calls `set`, which clears redo. Killed by the new `migration_clears_both_histories_with_no_crop_to_remap` |

The first batch hit its time limit and left one mutant in `version.rs`. It was reversed and the `git diff` hash matched the one taken before the run, as it did after the later batches.

Deref probe: with the impl deleted, `cargo check --workspace --all-targets --keep-going` errors at the six `gallery.rs` sites (931, 932, 939, 940, 5150, 5157) and the two deref tests in `journal_group.rs`, and nowhere else it reached. `fotella-app` was not reached, since it depends on the UI crate that failed.

## Verification

macOS only, with exit codes:

| Gate | Result |
|---|---|
| `cargo test -p fotella-edit` | 18 result lines, 255 passed, 0 failed, 1 ignored, exit 0, on the final tree |
| `cargo clippy -p fotella-edit --all-targets -- -D warnings` | First run exit 101 on the lint above. Exit 0 on the final tree |
| `cargo test --workspace --no-fail-fast` | 88 result lines, 1346 passed, 0 failed, 40 ignored, exit 0 |
| `cargo clippy --workspace --all-targets -- -D warnings` | First run exit 101 on the same lint. Exit 0 on the final tree |
| `cargo fmt --all -- --check` | Exit 0 on the final tree |

The workspace run predates the one-line lint fix in `v3_oracle.rs` and was not repeated. That suite passed 9 of 9 in the rerun of gate 1. The commits were not gated one by one.

## Commits

`2beebd5` code and section 5's test edits. `cc6f0ff` new tests. This ledger follows.

## Left open

- Nothing reads the flag yet. Until P4-I2, tools open on a flagged V1 photo and an edit saved there has no undo step (section 3). A flagged, empty RAW still loses the flag on promotion, so a save through the store can sweep its history (Q17, Codex).
- P4-I2b deletes the deref and also the two deref tests, `the_deref_reaches_a_single_member` and `the_deref_panics_on_a_group_in_a_debug_build`, which section 5 does not list.
- Truncation at a step boundary stays undetectable, and the frontier review's item has no ruling.
- Read, not tested: a hand-duplicated section header reads as one body while `set` sees only the first, so the next read flags the history. It costs no bytes.
- `NON_FLAT_K` has run only against the lossless bound. The JPEG bound has no case yet.
- Linux and Windows did not run this increment.
