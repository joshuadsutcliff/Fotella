# Increment one: independent final verification

Reviewed `fb95f4a` against spec rows C5, E3, F4 and the presentation rule. Verdicts describe code and state tests.

- **C5 PARTIAL:** The fake Trash test removes entries 1 and 2 of four; grid, unselected library status and Export Album then cover 2, and undo restores 4. The title still says the launch count of 4. Search can reduce the shown grid while the unselected library count remains the full untrashed library count.
- **E3 PARTIAL:** Session serialization, malformed input, off-screen placement and missing folder tests pass. The launch restore test fails here: no display is returned, so its saved size survives but position becomes `None` and the next save omits the frame. The restored Edit selection test reaches its one shown photo before this assertion; live restart remains unverified.
- **F4 PASS at state level:** The hook calls `log_path(APP)` and the UI calls the same function. Missing log disables the action with a reason; a recorded error is read and passed to reveal.
- **Pointer script PARTIAL:** The grid and empty-action coordinate fixes address the two reported points. The off-window Shift click explains why modifier delivery and subsequent End/Page keys were unproven; Shift event flags and in-window preconditions address that stimulus. These causes are consistent with code, not an independent observation of the old run.
- **Regression PARTIAL:** Seven exact-name tests for menu reasons, hidden-focus repair, navigation, external open, delete, empty actions and Shift selection passed. The full gate failed in this environment, so wider regression remains open.
- **Scope PASS by diff:** No item 15 or later, deferred E6/A8/C6/E10/B7, theme, Cargo.toml or Cargo.lock changes found. The two earlier independent reports match their recorded commit bytes.

The selection count covers the shown selected set; the delete question and confirmed command use that set. The tray is held photos plus selected photos without duplicates, and its Export uses that tray. Export Album uses all untrashed library photos. Held photos may be outside the search result.

## Tests and planted defects

Named C5, E3, F4 and pointer tests passed individually except the E3 launch test above. Each planted defect failed and the restored test passed:
- C5 count included Trash: `4 photos, 0 thumbnails ready, 0 failed`.
- E3 session save discarded state: `left: SessionSettings { window: None, fullscreen: false`.
- F4 reader chose the first error: `left: "Last recorded error (last of 2): panicked at src/a.rs:1:2: first"`.
- Pointer grid fallback: `thumb 1 at (289.4,407)`, `left: Some(4)`, `right: Some(1)`; empty point: `empty_at y 348.3 misses the button 350.30002..367.90002`.
- Forced Home verdict: `PROOF FAIL self-test home fail case: verdict True`, exit 1. Dropping the height bound: `PROOF FAIL self-test inside fail case: verdict True`, exit 1. Restored self-test: 28 passes, exit 0.
- SHA-256 before and after each plant matched: gallery `495bc56a2c38bb9e3d2a31a1a567c4059b1569422093425dbaa0763c4f414178`; prefs `c16e062d3f44da189c6103987dcab6b357ca3a559aa295f293cb7c6d7894a98b`; panic log `6a2b11a89bf84ad693a01eb55efb925f536e2f2e45fa996d3fe04140148f66c6`; pointer script `221237bdbfbb0baf2a401488b8510a4b4de75baf11fc407ebda3174b158c150c`. Status matched the starting tree after each restore.

`cargo test --workspace --no-fail-fast`, no environment override: exit 101, 71 outer result groups, 643 passed, 17 failed, 5 ignored. Two child result lines in failure output are excluded. Seven targets failed: two time-wrapper tests hit denied `sysctl`, Metal and display tests lacked devices, the real Trash test was denied, and E3 lost its frame without a display. No outer test group was skipped; five tests were ignored.
`cargo clippy --workspace --all-targets`, no environment override: exit 0; third-party `block v0.1.6` future-incompatibility notice.

The triage says 8 passes and 5 failures but lists six failed checks; its claim that the shell wrapper is mode 644 is stale: `fb95f4a` records 100755 and the file is 755. Its no-live-run statement applied to the builder's run. The supplied later runner claims all 14 checks passed; I did not witness that run. The script checks page direction and visibility, so a one-cell jump can pass; it does not check selection-outline pixels, menu traversal, command execution, external open or Trash/undo. Live window placement, fullscreen, close-save, Finder reveal, actual scrolling and pointer behavior remain unverified by me under the event-access ban.

The starting status also contained `scripts/__pycache__/`; its sole generated file and then the empty directory were removed on the conductor's instruction. The builder report and this report remain untracked with the three bootstrap files.

[codex 2026-10-27]
