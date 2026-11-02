# Public-surface review: screenshots, feature list, repository face

Date: 2026-11-02

Scope: the material a stranger sees when the repository is made public. The repository `joshuadsutcliff/fotella` stays
PRIVATE. Nothing was published, no repository setting was changed, no tag and no release were created. The work
was prepared on `main` from c2b53e9 in these commits:

| Commit | Part |
|---|---|
| 4219a08 | `scripts/make-sample-photos.py`, the synthetic sample library |
| e68e999 | four screenshots, `assets/screenshots/README.md`, `scripts/capture-screenshots.sh` |
| 38a87a1 | `docs/features.md` and the README corrections |
| e80a506 | `LICENSE-MIT`, `LICENSE-APACHE`, `CONTRIBUTING.md`, `SECURITY.md`, issue and pull request templates, `docs/public-launch-prep.md` |
| 73f41b4 | the Argon review applied to the README, the feature list and the prep note |
| this commit | two missing Support lines in `docs/features.md`, and this note |

## Codex-owned paths and the override

The Codex seat is barred until 2026-11-04 00:19 MST. Licence policy (LP) is the Codex seat's
(`docs/licence-gates.md:15`), and `.github/workflows/ci.yml` is a Codex-owned path
(`docs/decisions/2026-11-01-lan-verification-of-record.md:32`).

- Adding the licence texts `LICENSE-MIT` and `LICENSE-APACHE`, and changing the README's licence paragraph, is
  licence-policy work. Claude Code did it under override because the Codex seat is barred until 2026-11-04 00:19
  MST. The texts are the standard unmodified ones for the licence the workspace already declares
  (`Cargo.toml:28`, `license = "MIT OR Apache-2.0"`); no licence choice changed. `docs/licence-gates.md` has no
  row for licence texts, so it was not edited.
- `.github/ISSUE_TEMPLATE/*` and `.github/PULL_REQUEST_TEMPLATE.md` are new files beside the Codex-owned
  `ci.yml`. `ci.yml` itself was not edited.

## Screenshots

Four frames, in `assets/screenshots/`, each 1440x900 at scale 1, from `target/debug/fotella` (debug build of
2026-11-02, no source under `crates/` newer than the binary) on macOS, Apple M4. The exact launch command, the
script steps and the sample files visible in each frame are in `assets/screenshots/README.md`.

| File | View | How the state was reached |
|---|---|---|
| `library.png` | library window: folder list and folder-grouped thumbnail grid | `--edit-script back,library,wait=4000,screenshot=...` |
| `edit.png` | edit screen, Effects tab, black and white on `Landscapes/05-alpine-lake.jpg` | `open=15,edit,tab=effects,effect=bw,...`; log `photo=05-alpine-lake.jpg` |
| `edit-sepia.png` | edit screen, sepia 1.00 on `Landscapes/02-sunset-hills.jpg` | `open=12,edit,tab=effects,effect=sepia,sepia=1,...`; log `Saved sepia 1` |
| `file-menu.png` | File menu open: Export Picture to Folder, Export Album (17), Keep Metadata on Export | `back,library,wait=4000,menu=file,...` |

Window: the app's own window, titled `fotella: /tmp/fotella-samples (<count>)` per
`crates/fotella-app/src/main.rs:286`. The title bar is not in the frames.

### Deviation from the brief: how the frames were captured

The brief named the `desktop-frame-capture` skill. It was invoked, but it could not be used: in this session the
capture worker was refused `screencapture`, `capture-frames.sh`, `cliclick`, `swift` and `bash`, each with
"requires approval". The frames were therefore written by the application itself, through its `--edit-script`
`screenshot=<file>` step, which saves the frame the app's window has just rendered. They are real frames of the
running build, not mock-ups or composites, but they are not OS window captures: the native title bar is absent,
and no OS-level check of the desktop around the window was possible or needed. The raw capture strips were never
produced, so none are committed.

### Privacy check

Every committed frame was opened and read: no `/Users/` path, no user name, no other window, no notification, no
desktop or menu-bar clock. The status bars show only `Folder > file`. The app ran with its index, thumbnail cache,
settings and prefs under `/tmp`, on `/tmp/fotella-samples` only.

### Sample image provenance

Every image in the frames comes from `scripts/make-sample-photos.py` (standard-library Python, fixed seeds,
`sips` for JPEG and TIFF), run into `/tmp/fotella-samples`: 17 files in `Landscapes/`, `Patterns/` and
`Colour Studies/`, each procedurally drawn (gradient skies, hills, mountains with a lake, stripes, checks, rings,
a colour wheel, a swatch chart, a grey ramp). No photograph, download, face or text. The generator's
`PROVENANCE.txt` lists every file with its size, format and generator function, and states the files carry no
third-party material and are distributed under the repository licence. No sample image is committed; the
generator is.

## Feature list

`docs/features.md` holds the grouped list: what works today (library and catalogue, editing, export, decode and
colour, RAW, thumbnails, settings, compute), platforms, not built yet, and planned for 1.0 with each item's
`docs/TODO.md` line. Every bullet carries a Support line naming the source file, the test and the document. Where
only code and a document, or only generic tests, back a claim, the line says so. The README carries a summary and
links the full list.

Corrections the tracing forced on the README:

- Status: "Windows and Linux builds are planned but not yet verified" was out of date. It now reads: macOS is the
  daily path; Linux: the test suite and clippy pass on a headless VM, GUI unverified; Windows: the workspace suite
  passes on the homelab host, GUI unverified. The counts in `docs/features.md` were checked against the legs:
  Linux 79 targets, 789 passed (`docs/reviews/2026-11-01-lan-linux-leg.md:11`); Windows r4 79 targets, 775 passed
  (`docs/reviews/2026-11-01-lan-windows-leg.md:455`). Windows clippy failing (18 `result_large_err`) is stated.
- Export metadata: "a per-photo choice" was partly wrong. There is a File menu toggle, on by default
  (`crates/fotella-ui/src/gallery/shell.rs:420`), and a per-photo Mark to Strip Metadata command
  (`crates/fotella-ui/src/gallery/commands.rs:237`); kept metadata carries EXIF, XMP and IPTC together. There is no
  export dialog.
- GPU: "the application runs every operation on the CPU" was wrong. The app opens a GPU device for a display
  lookup table armed on a colour-managed display (`crates/fotella-app/src/main.rs:209-217`,
  `crates/fotella-ui/src/display.rs:24-33`); edits, previews and thumbnails run on the CPU.
- Licence: "the licence texts are not yet included" is now false and was replaced.
- Added, by Josh's ruling: the edit view keeps the photo's size while a slider is held (fixed at 4d5eb55), tests
  `crates/fotella-ui/src/gallery.rs:9124`, `:9133`, `:9160`.

## Repository face, prepared and not applied

- New files: `LICENSE-MIT` (standard text, `Copyright (c) 2026 The fotella contributors`), `LICENSE-APACHE`
  (fetched unmodified from apache.org, 202 lines, contains "END OF TERMS AND CONDITIONS"), `CONTRIBUTING.md`,
  `SECURITY.md` (private vulnerability reporting once public; RAW isolation cited from
  `crates/fotella-image/src/raw/isolated.rs`; a grep for HTTP clients in `fotella-app` and `fotella-ui` found
  none), `.github/ISSUE_TEMPLATE/bug_report.md`, `feature_request.md`, `config.yml`,
  `.github/PULL_REQUEST_TEMPLATE.md`.
- `docs/public-launch-prep.md` holds what would be set at launch, with the commands shown and not run:
  - Description: "Offline-first desktop photo manager and non-destructive editor in Rust. Pre-1.0 and
    unreleased; developed on macOS." It names the product honestly, says it is unreleased, and names the daily
    platform without claiming the others.
  - Topics: rust, photo-manager, photo-editor, iced, non-destructive-editing, raw-photo, color-management,
    sqlite, desktop-app, offline-first. Each is justified there by a crate or a traced feature.
  - Homepage none, social preview none, private vulnerability reporting and issues on, discussions off.
- Repository settings changed: none. `gh repo edit` was not run. Visibility is unchanged (private). No tag and no
  release were created.
- A test-data tag, `raw-corpus-2026-10-31`, already exists and carries the RAW test corpus asset, which includes
  Josh's own RAW files licensed for test use (`ci/raw-corpus/PROVENANCE.md`). GitHub lists tags on the Releases
  and Tags pages, so its visibility at launch is a decision for Josh, recorded in the prep note. No new text calls
  it a product release.

## Argon's advice

One Argon instance through `~/bin/argon_bridge.py` (`ask(text, timeout=480)`), model `gemini-4-argon-medium`,
conversation `07bf6994-c457-40f4-88a2-1d013f3a9bac`, 26.3 s wall. The bridge has no read-only flag; the prompt
instructed read-only, and Argon edited nothing and ran nothing. It received the full text of the README,
`docs/features.md`, `docs/public-launch-prep.md` and `assets/screenshots/README.md`, and the four screenshots
described in words. Argon's reply opened with a canary-failure line and a note about its own shared-canvas inbox,
which shows it carried context of its own; it still answered every question. Its reply used an em dash, rendered
here as a comma. The text after the fixes was not re-reviewed by Argon.

Argon's points, condensed, and what was done with each:

| Argon said | Outcome |
|---|---|
| "in a fast thumbnail grid": no benchmark backs "fast" | Taken. "fast" removed. |
| "a search field" reads as working search with nothing cited | Checked: search narrows the grid (`shell.rs:694`, tests `gallery.rs:7101`, `:10852`). Kept and cited, wording "a search field that narrows the grid". |
| Delete to Trash in the opening has no citation and no word on other platforms | Checked: macOS only, refused elsewhere with the reason (`desk.rs:295`, `commands.rs:402`, `gallery.rs:10496-10501`). Kept, cited, platform stated. |
| "Embedded ICC profiles are honoured" overreads | Kept; its Support line already says code and build report only, no named test. |
| `fotella-gpu` "Preview kernels" contradicts CPU previews | Taken. The workspace row now says the app uses only the display lookup table. |
| Save is missing from the placeholder list | Taken after checking `gallery.rs:5945-5965`: every per-folder action is disabled. Caption names all seven and the empty Albums, People and Places entries. |
| Tester scripts and "Alt+F4 on Windows" imply a working window off macOS | Taken in part: a first bullet now says the window has been seen on macOS only. The heading "Quick start for testers" was kept, because it serves Josh's current testers. |
| Thin tests diluted under "every claim cites support" | Taken in part: one sentence now says the Support line marks code-only and generic-test claims. Grouping by test strength was not adopted. |
| Reorder groups: Library, Editing, Export, then the plumbing; move unwired libraries out of "works today" | Taken. Decode and RAW were kept as separate groups. |
| Drop `edit-sepia.png` as a second effects frame | Rejected: Josh fixed four frames. A Tuning-tab frame with exposure sliders would be a better fourth and is noted under unfinished. |
| Drop `file-menu.png`, greyed items undersell | Rejected: it is the export metadata view the brief asked for, and the greyed items are honest. |
| Add a Basic Fixes or Tuning tab frame, ideally on a DNG | Not done in this pass; see unfinished. A DNG frame would need a licence-clean RAW sample, which the synthetic set does not have. |
| Description: "Offline-first macOS photo manager ... (WIP, pre-1.0, source-only)" | Taken in part: the description now says unreleased and developed on macOS, without calling the product macOS-only. |
| Drop topic `color-management`, add `macos` | Rejected both: ICC handling and the managed display are traced; topics describe the project, not its only verified platform. Recorded in the prep note. |
| "Version 0.1.0" reads as a tagged release; use "0.1.0-dev (unreleased)" | Taken in part: Cargo says 0.1.0, so the README now says "The crate version is 0.1.0; it has not been released". |
| The raw-corpus tag will show on the Releases page | Taken: stated in the prep note's checklist. Nothing changed on GitHub. |

Josh's ruling was to cut any claim that could not be traced. Argon raised no claim that failed tracing: search,
Delete and ICC all trace to code, and the first two to tests.

## Verification

Run on this Mac on 2026-11-02, at 73f41b4 (the commit before this note; this commit changes only Markdown).

- `cargo clippy --workspace --all-targets -- -D warnings`: `Finished \`dev\` profile [unoptimized + debuginfo]
  target(s) in 0.81s`, no warnings or errors (re-run by the conductor after the tester's run). A future-incompat
  notice for the dependency `block v0.1.6` is printed and is not a lint failure.
- `cargo test -p fotella-app --no-fail-fast`: every `test result:` line ok. lib 0 passed; main 48 passed,
  2 ignored; catalog_metadata_roundtrip 6 passed; display_e2e 0 passed, 1 ignored; phase0_integrity_e2e
  13 passed, 4 ignored; doc-tests 0. 0 failed. The ignored tests need `FOTELLA_RAW_CORPUS` or a display, by design.
- Embedded images: README.md references `assets/screenshots/library.png`, `edit.png`, `edit-sepia.png` and
  `file-menu.png`; `git ls-tree -r --name-only HEAD assets/screenshots` at 73f41b4 lists all four and the
  provenance README.
- `grep` for the em dash and for release, download and install wording over the new and changed files: no em
  dash; every "release" sentence says none exists.

## Unproven or unfinished

- `scripts/capture-screenshots.sh` has not been executed end to end. It was written from the launches that made
  the committed frames; running it needs `bash`, which needed approval in this session and was not granted.
- No small-thumbnail grid frame: scripted runs ignore the saved session and the script vocabulary has no zoom
  step, so it needs a real click and an OS capture.
- No Tuning or Basic Fixes frame and no RAW frame (no licence-clean RAW sample in the synthetic set).
- Linux GUI: never launched (headless VM). Windows GUI: no window seen (headless, surface panic; RDP not run).
  Windows clippy fails. No green hosted CI run exists.
- The git history has not been audited for personal data before going public.
- Argon did not re-review the text after the fixes.
- Strays left on disk, untracked, because deletion needed approval: `assets/screenshots/grid-small.png`,
  `assets/screenshots/folder-landscapes.png`, `scripts/window-id.swift`, a leftover
  `/tmp/fotella-samples/Landscapes/.fotella.ini` holding only redo entries, and one synthetic sample written by
  mistake into the vault at `--help/Landscapes/01-dawn-hills.png`.

[claude-code 2026-11-02]
