# Phase 4 close ledger

Opened 2026-11-07 from `3c03adf` for P4-I3 onward; P4-I0 to P4-I2b are carried from their own records. Authority: `docs/2026-11-04-phase-4-edit-journal-and-render-contract.md`, section 16 (increment split) and section 18 (known-gaps ledger). Earlier increment ledgers: `docs/ledgers/2026-11-04-phase-4-increment-1-ledger.md` and `docs/ledgers/2026-11-05-phase-4-increment-2-ledger.md`. A claim without an in-repo ledger, contract or `git log` source is marked unverified.

## Status
| Id | Status | Commit | Gate |
|---|---|---|---|
| P4-I0 | closed | `8dc4268` freeze; `b9ebc06` (I0b), `450304f` (I0c), `407374b` (I0d) revisions | Doc only, no cargo command. Row-by-row review, three rounds, adjudicated at I0d (contract section 17) |
| P4-I1 | closed | `2beebd5`, `cc6f0ff`; departures `73a753b`; ledgers `5a5a640`, `e3ddcaf`, `78cf11b` | `cargo test --workspace --no-fail-fast`: 88 result lines, 1346 passed, 0 failed, 40 ignored, exit 0; clippy and fmt exit 0; macOS only (I1 ledger, Verification) |
| P4-I2 | closed | `ef34d44`, `da7ef3b`, `7d8b79d` (departures ruling), `bb00d60`; ledgers `74fdbfc`, `d25d6c7` | `-p fotella-app` 289 passed, `-p fotella-ui` 226 passed, clippy and fmt exit 0; macOS only (I2 ledger, Verification) |
| P4-I2b | closed | `d43c1ca` | Workspace compile with tests: 91 result lines, 1400 passed, 0 failed, 40 ignored, exit 0, per the commit message |
| P4-I3 | closed | `3c03adf` thumbnail cache contract and Option B's thumbnail half | Gate not recorded in repo, unverified |
| P4-I4 | closed | `c5d62a3` viewport model, zoom, pan, hover unprojection, Effects 2 and 3 removal | Gate not recorded in repo, unverified |
| P4-I5 | closed | `0d4d699` compare A/B and A/A on one viewport, hold before/after | Gate not recorded in repo, unverified |
| P4-I6 | closed | `35dbd0f` Lucky, Reset All, paste adjustments and text, text handles, crop presets, straighten grid | Gate not recorded in repo, unverified |
| P4-I7 part A | closed | `90806e2` slideshow with reduced-motion crossfade, and single view | Gate not recorded in repo, unverified. Headless proof in `crates/fotella-app/tests/p4_i7.rs` (commit message) |
| P4-I7 part B | closed | `facb402` timeline, single-file viewer and Small Pictures | Gate not recorded in repo, unverified |
| P4-I8 | closed | `9538072` theme token engine, four presets, OS switching, reduced motion | Gate not recorded in repo, unverified |
| P4-I8b | closed | `e348edc` TOML theme customisation over the token engine | Gate not recorded in repo, unverified |
| P4-I9 | closed | `fde8f80` (e2e, `StageOracle` and its resample case), `b1ea45a` (two clippy 1.95 fixes), `b6f0ba2` (gate record) | `cargo test -p fotella-app --test editor_viewer_e2e` 5 passed and clippy exit 0 on each of three hosts at `b1ea45a` (contract section 18) |

## The I9 three-OS gate
All three legs ran at `b1ea45a`: `-p fotella-app --test editor_viewer_e2e` (5 passed, 0 failed) and `cargo clippy -p fotella-ui -p fotella-app --all-targets -- -D warnings` (exit 0). Source: contract section 18.
- `macos-build-host`: macOS, local shell with the console GUI session logged in, stable toolchain (clippy 0.1.99).
- `plex`: Ubuntu 24.04, ssh, non-interactive, no graphical session, `cargo +1.95`.
- `sigmagamehostvm`: Windows Server 2022, ssh, session 0, non-interactive, `cargo +1.95`.

The first run at `fde8f80` failed clippy on both LAN hosts, and clippy 0.1.99 had not flagged either lint. `nonminimal-bool` in `crates/fotella-ui/src/gallery.rs` `view_resized` (code from `c5d62a3`), and `not_unsafe_ptr_arg_deref` in `crates/fotella-print/src/spool/windows.rs` `delete` (code from `1fbf076`). Both were fixed at `b1ea45a`. The blame attributions are the close brief's; the lint names and locations are from contract section 18 and the `b1ea45a` message, and blame itself was not re-run here.

## Phase 4 closed
**Phase 4 closed on 2026-11-07 at `b6f0ba2`.** P4-I0 to P4-I9, including P4-I2b and P4-I8b, are closed. Closure means the headless gates above, not a window: see the limits below.

## Carry-forward
Known limits, each recorded in contract section 18 unless noted.
- **Auto Contrast and Auto Color stay unavailable on V3 and V2.** `kept_pixels` reads `lb.stack` only. Ruled a deferred gap at P4-I2 (departures ruling, item 2) and recorded in the section 18 ledger. A V3 arm is a new increment if wanted in 1.0.
- **Auto Tuning was never built.** `auto_color` and `auto_levels` (`crates/fotella-edit/src/op.rs`) are the only estimators, and the contract names no operation kinds for it. The stub stays off with its reason, "No automatic tuning analysis yet", at `crates/fotella-ui/src/gallery/edit_screen.rs:68` (line read on this tree, 2026-11-07).
- **The `pastable` narrowing on V2 and V3** (`crates/fotella-ui/src/gallery/batch.rs:53-63`, read on this tree) narrows the contract's section 10 sentence. Section 18 records the narrowing, but section 10 itself does not move to match. It is one UI edit to change, or one contract edit to ratify; the planner rules which.
- **No window or GPU has shown any of P4-I4 to P4-I8b.** Every pixel and state check is headless. The manual check list (ten items) is carried in contract section 18 and owes a live pass on every item.
- **Toolchain skew.** `macos-build-host` runs stable clippy (0.1.99) and the LAN hosts run 1.95, so a lint can pass on `macos-build-host` and fail on the LAN hosts, as happened at `fde8f80`. Worth pinning, or installing clippy for 1.95 on `macos-build-host`. Whether either is done is unverified.
- **Gates for P4-I3 to P4-I8b are not recorded in the repo.** Their commit messages carry none, and neither does an increment ledger. Their test counts are unverified here.
- **Phase 5 and the video work are not opened.**
- **Phase 7:** the release harness skeleton, packaging and rights work landed earlier (`813fbcf`, `c79a7e1`, `cea6b8d`). Its artifact builds and candidate run have not.
