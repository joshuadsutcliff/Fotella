# Increment one: residual close-out (C5 counts, E3 display test)

Base `fb95f4a`. Both residuals from the final verification are closed in one commit.

## C5 count rule
- Rule: a count the user reads states the set in front of them. With no search, that is the untrashed library; with a search, `n of total` (n = shown untrashed matches, total = untrashed library), the form folder headers already use. One helper, `Gallery::library_count_line`, feeds both surfaces below.
- Window title: `fotella: <root> (<count line>)`, recomputed by iced on every update through `Gallery::window_title`, so trash, undo and search change it. `main.rs` now passes only `fotella: <root>`; the launch count is gone.
- Unselected library status (`facts_line`): the same count line, then thumbnails ready and failed.
- Folder header: unchanged, `n of total` per folder under a search.
- Select All and the selection count act on shown photos; Export Album acts on the whole untrashed library and its message states that set (`Exporting album of N`). Each surface's count matches the set its own command acts on. Title and status have no command, so they state the shown set.
- Decision: an empty `Config::title` (tests, scripted runs) stays empty instead of showing a bare count.
- Test `the_title_and_library_status_count_what_is_shown`: red on the launch-fixed title, `left: "fotella: lib"`, `right: "fotella: lib (4 photos)"`. Deliberate break (status reverted to the full library count): red, `4 photos, 0 thumbnails ready, 0 failed`. Restored: green.

## E3 display seam
- `Gallery::new` now calls `Gallery::new_on(config, &surface::displays())`; `opening_frame` takes the display list as a parameter. Production behaviour is unchanged.
- The launch test supplies a fake display at x 5000 (2560x1440) with the saved frame on it, and now also asserts the restored position `(5000, 30)`. All earlier assertions are kept, including the frame in the next save.
- Red with the host queried: `left: Some(Point { x: 830.0, y: 400.0 })`, `right: Some(Point { x: 5000.0, y: 30.0 })` (centred on this host's main display). Deliberate break (empty display list, as a display-less host returns): red, `left: None`. Restored: green.
- A display-less machine now reports this test as passing. It never asks the host for a display, so the result depends on Gallery's own placement and session code alone. `prefs::place_window` covers the real no-display path, and its own tests check it.

## Gates
- `cargo test --workspace --no-fail-fast`: 71 result groups, 661 passed, 0 failed, 5 ignored (baseline 660 plus the new C5 test), summed from every `test result:` line.
- `cargo clippy --workspace --all-targets`: no Fotella warnings; only the third-party `block v0.1.6` future-incompatibility notice.
- The `main.rs` title edit came after the workspace run; I re-ran clippy and `cargo test -p fotella-app` (36 passed, 3 ignored) after it.

## Not verified
- The live window title in a running app, and a run on a host with no display attached.

[claude-code 2026-10-27]

## C5 rule made true under full match
- Rule: with a search active, every count that is not a command's target set reads `n of total`, full match included (`4 of 4 photos`); with no search, plain `N photos`. This makes lines 6 and 9 above true; the `n == total` short-circuit is gone.
- Surfaces: `Gallery::library_count_line` (title and unselected status) and the folder header (`Gallery::header`, total = that folder's untrashed count) both go through new `Gallery::count_of`; the search banner text moved from `shell.rs` into new `Gallery::search_banner` and reads `Showing matching "q": n of total photos`. Select All, selection, Export Album and batch export counts are untouched.
- Test `gallery::tests::the_title_and_library_status_count_what_is_shown`, extended: banner under a narrowed search (`1 of 4 photos`); full match via search `png`: title `fotella: lib (4 of 4 photos)`, status starts `4 of 4 photos,`, header ends `4 of 4 photos`, banner `4 of 4 photos`; after Show All no banner, status and header `4 photos`. Existing assertions kept.
- Break: `count_of` given `&& n != total`: red, `left: "fotella: lib (4 photos)"`, `right: "fotella: lib (4 of 4 photos)"`. Restored: `git hash-object` of `gallery.rs` `e34e4bc8cb68cf96ae536610c6bd2496e96bb18a` before and after (shasum was denied by the sandbox); green.
- `cargo test --workspace --no-fail-fast`: 71 result groups, 661 passed, 0 failed, 5 ignored. `cargo clippy --workspace --all-targets`: only the `block v0.1.6` future-incompatibility notice.

[claude-code 2026-10-27]
