# Phase 4 increment 2 ledger

Started from `73a753b`. Authority: `docs/2026-11-04-phase-4-edit-journal-and-render-contract.md`, amended at `7d8b79d` by the departures ruling, `Areas/Work/Projects/Fotella/Prep/2026-11-05-P4-I2-Departures-Ruling-Kiro.md` in the vault. The file carries the dispatch's date. The last part crossed local midnight and closed on 2026-11-06.

## What landed, per contract row
- **Section 5, Q10:** `Vec<OpKind>` undo and redo returns, multi-kind status text, the six `gallery.rs` deref consumers moved to `kinds()`, and history offered only when a V3 journal has steps.
- **Section 6, section 8:** `Candidate::V3`, the V3 crop frame at `render_job` and its status line. Tools on V3: sliders, Effects amounts and Apply tiles, undo, redo, Reset, crop, Straighten, Text, Red-eye. Stored shapes are learned into the controls.
- **Q8, Q9, Q14, Q19:** Reset through `live_candidate`, crop resync, the Harness with `flush_render`, and `open_lightbox`'s refusal naming the journal.
- **Q15, Q16:** library undo, redo and rotate speak and write nothing on a refused photo. Text and Red-eye evidence on V3 forced no production fix.
- **Section 7, Q17:** Option B and the promotion half. An empty RAW opens as an empty V3 in `load_record` and `raw_record`. A flagged, empty V1 RAW does not promote.

## Parts and commits
| Part | Commit | Content |
|---|---|---|
| Amendment | `73a753b` | P4-I1 departures in the contract |
| 1 | `ef34d44` | First commit: the rows above through Q19 |
| 2 | `da7ef3b` | Q15 and Q16 |
| Amendment | `7d8b79d` | The ruling's nine items, verbatim |
| 3 | `bb00d60` | Option B, Q17's promotion half, staleness fix, `p4_i2_part3.rs` |

**Seats.** The contract assigns this increment to the Codex seat. That seat is walled, so the Claude lane carried it as an authorised override. Kiro wrote the ruling. In Part 3 the conductor ran the gates and commits, and wrote this ledger. A Sonnet worker wrote both fixes and the `phase0_integrity_e2e.rs` move, and a Haiku worker added one semicolon `cargo fmt` asked for.

## Departures and their rulings
- Stand as built, contract moved: item 1, V3 Effects amounts and Apply tiles on with shapes and colours off; item 4, the multi-kind lightbox failure uses `land`'s Retry wording; item 6, the `Ok(V1)` arm's fixed sentence; item 7, flagged V2 or V3 names the journal; item 8, the second Harness batch.
- Item 2: Auto Contrast and Auto Color stay off on V3 and V2, and `kept_pixels` goes to P4-I9's known-gaps ledger. Item 3: the first Harness batch stands, and P4-I4 owns a drag-driven crop test for the `apply_crop` exception.
- Item 5: library undo, redo and rotate are offered and refuse when fired, and "off" means "writes nothing".
- Item 9: reverse staleness is a defect, fixed here.

Part 3 departures, not covered by the ruling:
- `phase0_integrity_e2e.rs` assumed a RAW opens as V2, so its RAW helpers moved to V3 at the same strength. The three `row_0_4_*_reopen_v2_*` names are now stale, and renaming them is left to a later commit.
- The workspace gate never finished as one command. See Verification.

## The staleness defect
`library_refusal` returned early when `picked` held `Ok`, before any fresh read, so undo, redo or rotate could write a stale V1 stack through the V1 writer. On `7d8b79d`, four tests failed on all three verbs, on status and on bytes. A flagged V3 lost its real history: the malformed entry was swept. On a plain V3, the V1 writer rewrote the edit section and journal while `render_version=3` survived. The record is now read on every call, a V1 `picked` is trusted only once the fresh record is V1, and the fresh flag wins.

**Consequence.** Library rotate now refuses on an unedited RAW, with `Rotate is off for render version 3. Nothing was changed`, and writes no sidecar. That closes section 7's "A route around Option B". Section 17 lists that route as unowned and should note the closure; `docs/` outside this ledger was frozen for this part, so the contract still says otherwise.

## Verification (macOS only), all on `bb00d60`'s bytes
The gates ran before the commit. All four blob hashes were taken on the tree and match `HEAD:` after it. Test-first evidence: `p4_i2_part3.rs` ran 4 passed, 9 failed, exit 101, on `7d8b79d`.
- `--test p4_i2_part3`: 13 passed, exit 0. `--test p4_i2_first_commit`: 18, exit 0. `--test p4_i2_part2`: 17, exit 0.
- `cargo test -p fotella-app`: 10 result lines, 289 passed, 0 failed, 16 ignored, exit 0. `cargo test -p fotella-ui`: 3 lines, 226 passed, 0 failed, exit 0.
- `cargo clippy -p fotella-ui -p fotella-app --all-targets -- -D warnings`: exit 0. `cargo fmt --all -- --check`: exit 1 on the worker's missing semicolon, exit 0 after, and every gate above reran on that final tree.
- **Workspace, not one command.** `cargo test --workspace --no-fail-fast` was stopped at the 2-hour limit during `tiff_family`, at 63 result lines, 1125 passed, 0 failed, 40 ignored. The unreached binaries ran as separate commands, each exit 0: five named `--test` targets (21), three lib targets (245), `fotella-legacy` lib (6), and `--doc` (5, 19 lines). The union is 91 result lines, 1402 passed, 0 failed, 40 ignored, which equals Part 2's 1389 plus these 13 tests.
- **Option B's checks.** `load_record` on a RAW name with no sidecar and no RAW route: empty V3, passes. Unedited RAW export: before, on `7d8b79d`, `len=1403846 fnv1a64=0f95de1981ee0c6d`; after, the same values, equal to the saved-empty-V2 control.

The harness stopped three commands at its limits: a 20-minute gate chain, a 2-hour gate chain and the workspace run. Only the workspace run's completed lines are counted, and the other two gates ran again. No space or IO failure occurred; free space was 38 GiB, 91 percent used.

## Left open
- **Option B's thumbnail half** belongs to P4-I3, and `P4-I2b` still deletes the deref and its two tests.
- **Corpus rows:** the DNG and RAF RAW rows need `FOTELLA_RAW_CORPUS` and were not run, so their move to V3 is unexercised. Only CR2 ran.
- **Read, not tested:** `is_empty` counts ops only, so a clean V1 RAW with empty ops and a non-empty journal or redo section still promotes, and its history would not survive a V3 save. A flagged, empty RAW exports through `raw_record` as an empty V3, untested.
- **Ruling falsifiers not added here.** Item 1's undo, redo and discard shape case; item 2's Auto tile Harness case; item 4's two-kind refused-save case and item 6's mutation. A search of the two earlier P4-I2 test files found no `AutoContrast`, `were not kept` or `Retry or Discard` text, so items 2 and 4 are open as far as that search reaches. Item 8's caller count runs at P4-I9.
- **Part 3 had no mutation pass.** Its evidence is the test-first failure above. The planning advisor call returned an overload error in Parts 1 and 2 and in this lane, so those plans went unreviewed before building.
- **Unproven from Parts 1 and 2:** no test observes a thumbnail drained, and flagged export is untested. V2 and V3 lightbox export stays off. no menu was clicked; tests assert `history_offered` and `rotate_offered`. Stage `mouse_area` wiring was read, not run. Text pixels ran with the host's font, and the stage comparison has no resample case.
- Same-format conflict: a V1 file changed to different V1 content after `focus` still writes the stale stack, handed to the Synch transport layer by the ruling. Linux and Windows did not run this increment.
- Housekeeping for the conductor: `stash@{0}` from Part 1 and the mutation scratch tree remain.

**Commits.** Code `bb00d60`; this ledger is the commit after it.
