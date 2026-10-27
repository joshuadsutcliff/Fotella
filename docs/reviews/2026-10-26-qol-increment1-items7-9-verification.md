# Independent verification: QoL increment one, items 7 to 9

Reviewed `a576504` against `docs/2026-10-26-desktop-quality-of-life-spec.md` and `docs/reviews/2026-10-26-qol-increment1-items7-9.md`.

- **A9 PARTIAL:** Thumbnail, folder-header and rail messages open table-driven menus. Folder Rename and Delete are disabled, but their reasons say photos, so both misdescribe the folder operation and violate the presentation rule. See `crates/fotella-ui/src/gallery/commands.rs` and `crates/fotella-ui/src/gallery/shell.rs`.
- **B1 FAIL:** Ranges, Clear Selection and Select All work in the tested states, but filtering out the focus can make downstream actions target the hidden photo instead of the remaining shown selection. See `crates/fotella-ui/src/gallery.rs`.
- **B4 PASS at message/state level:** Home, End and page keys select the tested destinations and request a reveal. The visibility test reads predicted `visible.top`, so actual scrolling and visibility remain unverified. See `crates/fotella-ui/src/gallery.rs` and `crates/fotella-ui/src/grid.rs`.

## Independent checks

- Select All: the exact named key test passed; a temporary test picked the actual Edit and thumbnail-context menu entries and selected all six photos through both routes. The Picture menu has no Select All entry; the builder's photo menu is the thumbnail context menu.
- Search defect: select 1 through 4, then search `1`. A temporary assertion expecting `[1]` failed with `left: [4]`, `right: [1]`. Another temporary test confirmed tray, Hold and Mark Strip target 4 and Enter opens 4. Export uses that tray. The old single-focus behavior predates this commit; the builder's claim that search prunes hidden photos from the multi-selection's downstream targets is false.
- Invert Selection is unbound, disabled, and has the true reason that inversion is unbuilt. Library Rotate, Undo and Redo are disabled for several selected photos; their message handlers also refuse those library operations. The Edit screen acts on its one open photo.
- The builder's A9 landing claim misses the two misleading folder reasons; its B1 landing and search-pruning claims miss the wrong-target path. The enabled controls checked have the paths above; the wrong target is an incomplete supported path. No other newly enabled no-op was found by the code sweep.
- The commit changes five UI source files and its report. The diff changes none of items 10 to 14, deferred E6/A8/C6/E10/B7, theme files, `Cargo.toml`, or `Cargo.lock`.

## Test evidence

- All eight builder-named tests passed individually by exact test name; `cargo test -p fotella-ui --lib` passed 129/129. A temporary route and hidden-target test passed, then was removed.
- A9 plant: change header start `>=` to `>`; `grid::tests::header_at_finds_the_band_under_a_point_and_nothing_on_rows` failed: `left: None`, `right: Some(0)`. Restored, same exact test passed.
- B1 plant: exclude the range's final entry; `gallery::tests::shift_click_selects_a_range` failed: `left: [4]`, `right: [1, 2, 3, 4]`. Restored, same exact test passed.
- B4 plant: set minimum page rows to 3; `gallery::tests::home_end_and_page_keys_move_by_their_stated_amount` failed: `left: 3`, `right: 2`. Restored, same exact test passed. Each plant used `cargo test -p fotella-ui --lib <exact test name> -- --exact`.
- SHA-256 before and after: `crates/fotella-ui/src/grid.rs` = `7e0d7e2d90017a6eb843ca319f25e6df1f833313270de46aee69c5143744c006`; `crates/fotella-ui/src/gallery.rs` = `1020b917c4d0aca9032ba01781a430e3d2f777ebbd2a878b9b3928d70b56d8c2`.
- `git status --short` before and after restoration showed exactly `?? AGENTS.md`, `?? CLAUDE.md`, `?? co-load-check.sh`. This report is the sole subsequent untracked file. No test-created increment 7 temporary directory remained.
- `cargo test --workspace --no-fail-fast`, no environment override: sandboxed run 625 passed, 15 failed, 5 ignored across 71 result groups; macOS denied `sysctl kern.clockrate`, Metal access or a display. The unsandboxed rerun passed 640, failed 0, ignored 5 across 71 groups, exit 0.
- `cargo clippy --workspace --all-targets`, no environment override: exit 0, no Fotella warnings; the dependency `block v0.1.6` has a future-incompatibility notice.

Pointer-capable verification remains: right-click hit testing and menu placement for all three targets, click-away and menu traversal, Shift delivery and selection outlines, plus actual post-key scrolling and visibility. No application or pointer proof was attempted.

[codex 2026-10-26]
