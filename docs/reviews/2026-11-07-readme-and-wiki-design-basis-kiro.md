# README and Wiki design basis (Kiro)

Date: 2026-11-07. Head: 149c946. Author: Kiro lane. A parallel note by the Argon seat is planned at
`docs/reviews/2026-11-07-readme-and-wiki-design-basis-argon.md`; see "Argon" at the end.

Every reference below was fetched on 2026-11-07 from the raw file named in the "Read" column. Only the first part
of several long READMEs was returned (the fetch tool truncates near 4 KB), so each "Took" entry rests on what was
visible in that part, and nothing is attributed to a section I did not see.

## References

| Repository | URL | Read | Took | Did not take |
|---|---|---|---|---|
| immich-app/immich | https://github.com/immich-app/immich | `README.md` (whole) | A GitHub alert block near the top (`[!WARNING]`, `[!NOTE]`) for the one thing a reader must not miss; a short "Links" list that points to documentation. | The Mobile/Web Yes/No feature matrix (Fotella has one client); demo credentials; translations; repository-activity images. |
| photoprism/photoprism | https://github.com/photoprism/photoprism | `README.md` (first 4 KB) | One-sentence identity, then a screenshot directly under it, then a short feature overview; documentation and licence as badges. | The public demo link (no demo exists); the privacy and mission language; social badges. |
| darktable-org/darktable | https://github.com/darktable-org/darktable | `README.md` (first 4 KB) | A plain sentence that says what the project is not ("not a free Lightroom replacement"), carried into the Wiki Home as the same stance; a "Supported platforms" section that states platform caveats in prose; documentation delegated by link. | The long table of contents (Fotella's page is short); hardware requirements (no measured basis). |
| RawTherapee/RawTherapee | https://github.com/RawTherapee/RawTherapee | `README.md` (whole) | A "Target Audience" statement and a statement of what is out of scope (DAM, printing) as the model for the Wiki Home's "Who it is for"; a Links block. | The compilation section that defers to an external wiki. |
| sharkdp/bat | https://github.com/sharkdp/bat | `README.md` (first 4 KB) | A centred title block with a row of in-page anchors (Key Features, How To Use, Installation) as the nav row; usage shown as commands. | Per-feature screenshots hosted on third-party image sites; the syntax-highlighting feature gallery. |
| BurntSushi/ripgrep | https://github.com/BurntSushi/ripgrep | `README.md` (first 4 KB) | A "Documentation quick links" list; the dual-licence line; one screenshot after the intro. | The benchmark tables. Fotella has no benchmark backed at this head, and the brief forbids one. |
| starship/starship | https://github.com/starship/starship | `README.md` (first 4 KB) | A centred badge row plus a short nav row (Website, Installation, Configuration). Badges that are static and true only. | The CI, crates.io and packaging badges: CI is manual-only with no green run, and nothing is published. Language flags; social badges. |
| zed-industries/zed | https://github.com/zed-industries/zed | `README.md` (whole) | A short front page that defers building to per-OS documents and carries a Licensing section. | The download section; sponsorship and hiring text. |
| helix-editor/helix | https://github.com/helix-editor/helix | `README.md` (whole); wiki `Home.md` | A Documentation badge, a screenshot, a four-item feature list, and README links into the Wiki for FAQ and Troubleshooting. The Wiki Home that is only an index of official links. | The packaging-status badge (no packages). |
| rustdesk/rustdesk | https://github.com/rustdesk/rustdesk | `README.md` (first 4 KB) | A prominent FAQ link and a Download link near the top. For Fotella the download slot becomes an explicit "nothing to download" notice. | Store badges; the Sciter instructions. |
| mpv-player/mpv wiki | https://github.com/mpv-player/mpv/wiki | Wiki Home | A Home that is a short curated index: manual, FAQ, downloads, extensions, contributing. | Extension catalogues. |
| ArchiveBox/ArchiveBox wiki | https://github.com/ArchiveBox/ArchiveBox/wiki | `_Sidebar.md` (whole, from `raw.githubusercontent.com/wiki/ArchiveBox/ArchiveBox/_Sidebar.md`) | The sidebar shape: grouped headings (Getting Started, Usage, Reference, Guides, Maintenance, More Info) over flat lists of page links, with Quickstart first and Changelog and Roadmap last. Fotella's groups are Getting Started, Using Fotella, Reference, Project. | Emoji bullets; donation and merch badges; the guide pages Fotella has no equivalent for. |
| neovim/neovim wiki | https://github.com/neovim/neovim/wiki | `Home.md` (raw) | Confirms the Home-as-index pattern with About, For Users and For Developers groups that defer to a documentation site. | No further use. |

Not usable as evidence: digiKam (not fetched; no claim rests on it), and the yt-dlp wiki Home (two lines, read, no
structure to take).

## The rule I applied

The front page answers "what is this, can I run it, is it safe, where is the rest" in under two minutes of reading.
Everything longer moves to the Wiki. The claim ledger stays in `docs/features.md` so that a statement has one home.
The rule is written out in `docs/wiki-publishing.md`.

Order of the new `README.md` and why:

1. Title, status badges, nav row: the bat/starship pattern, with only badges that are true.
2. One paragraph on what it is, before anything about status, so the notice that follows has a subject.
3. **Status** alert directly after: the brief makes "no download exists" the one fact the page must not lose.
4. Screenshots: above the feature table as in photoprism and helix. `library.png` and `edit.png` stay, under a
   caption that dates them to 4219a08 and calls them out of date (adopted from Argon's ruling R2 after the first
   draft showed placeholders only). The other planned images are listed as still to be captured.
5. What it does today: a short table (the immich feature table, reduced to area and state).
6. Build, run, platforms (darktable-style candour), guarantees, documentation, licence.

## Verdict on the previous front page (150 lines, at 149c946)

| Item | Verdict |
|---|---|
| Opening paragraph: "never moves or copies the originals except when you delete one" | **Factually wrong.** Cut then Paste moves files (`clipboard.rs:84`), and Guided Import copies and can erase a source after a verified copy (`library_ui.rs:612`, `:628`). Rewritten as an explicit list of commands that move or remove an original. |
| "shows the library in a thumbnail grid" | Incomplete. Kept, with the rest of what is wired. |
| Status paragraph | Correct and kept. Moved under a visible alert and tightened. |
| Screenshots: four images | **Stale.** Captured at 4219a08 on 2026-11-02; the album, timeline, slideshow and compare modules and the print and collage views are absent from that commit (`git ls-tree 4219a08`). Two kept with a dated out-of-date caption, two dropped from the page; retake planned in `docs/wiki/Screenshot-Plan.md`. |
| "No dark or OLED theme" and the 1.0 item "follow system appearance" | **Wrong.** Four palettes plus Follow system are in Settings (`theme.rs:48-97`, `settings_panel.rs:120-143`). Found by Argon, confirmed by me. |
| "User-selectable CPU or GPU execution is planned"; "GPU device opened only for a display lookup table, armed on a colour-managed display" | **Misleading.** The Automatic, CPU and GPU choice and a per-node report exist (`settings_panel.rs:170-222`). Preview nodes still run on the CPU (`gallery.rs:6770-6786`), and the display table is not armed because `COMPOSITOR_OBSERVATIONS` is empty (`crates/fotella-image/src/display.rs:351`). Found by Argon, confirmed by me. |
| "per-folder buttons ... and the empty Albums, People and Places entries are placeholders" | **Partly wrong.** Play is live. Albums are wired (`albums.rs`). People and Places are still disabled. The folder-level Star, Collage, Movie, Save, Share and Sync to Web are still disabled (`gallery.rs:9328`). |
| "What works today" list | Kept in substance, moved to the ledger and the Wiki. Added: stars, captions, keywords, albums, timeline, slideshow, compare, import, print, collage. |
| "What it does not do yet": "No albums, stars, keywords or quick tags" | **Wrong** for albums, stars, keywords. Quick tags stay unbuilt. |
| Same list: "No device import" | **Wrong.** Guided Import reads mounted DCIM volumes. Direct PTP and MTP are unsupported. |
| Same list: "no collages or printing" | **Wrong.** Both are wired; the spool path is unverified. |
| Building and running | Kept and shortened. Scripts re-read against `scripts/build-app.sh`; I did not run a build, because Phase 7 is building from the same tree. |
| "Index, thumbnail cache and settings ... never inside the photo folder" | Incomplete. A `.fotella-root` marker is also written in a library root (`library.rs:30`). |
| Workspace layout table | Moved to the Wiki Architecture page. `fotella-print` was missing and is added. |
| Documentation, Licence, Contributing, Security | Kept; the LGPL isolation paragraph kept verbatim in substance. |

Corrections made to other documents so the front page does not contradict them: `docs/features.md` (new Library
section, Compare, corrected "Not built yet", stale screenshot references, a correction note on "Planned for 1.0",
a verification note), `assets/screenshots/README.md` (out-of-date banner), `book/src/status.md` (out-of-date banner).

Not corrected, and flagged: `docs/TODO.md` was last changed on 2026-11-01 and lists stars, albums, import and
captions as open items that are now wired. Other `book/src/` pages were not read for this lane.

## Argon

Argon's note landed while I was writing. I read it whole, then checked each of its findings against the code before
folding it in.

Folded in, each confirmed at 149c946:

- F1 and R3: the themes and Follow system. I had repeated the stale "no dark theme" line from `docs/features.md`.
  Fixed in `README.md`, `docs/features.md`, `docs/wiki/FAQ.md`, `Editing.md` and `Roadmap.md`.
- F6 and R4: the CPU/GPU choice exists, the preview runs on the CPU, and the display table is not armed. Fixed in
  `README.md`, `docs/features.md`, `Editing.md`, `Architecture.md` and `Roadmap.md`. Argon cites
  `main.rs:353-355` for the empty observation table; the constant is at `crates/fotella-image/src/display.rs:351`.
- R6: Cmd+O, Cmd+M and Cmd+P are `bound: false` (`commands.rs`, header comment: an unbound key prints beside the
  menu item and does nothing). Removed from the Wiki.
- R7: search covers caption, keywords, file name and album title (`metadata.rs:112`). Fixed.
- R8, first half: the Tuning tab has no Exposure slider. Stated as fact.
- R2: keep `library.png` and `edit.png` on the front page under a dated caption. Adopted.
- R9: the two linked files exist now (`docs/wiki/Screenshot-Plan.md`, `docs/wiki-publishing.md`).
- R5 and F7: `docs/features.md` updated. F7 items for the Settings panel (reduce motion) and themes are in a new
  Appearance section.
- Argon's idea of a theme screenshot and a Compare screenshot: adopted into the plan as `theme-dark.png` and
  `compare.png`.

Where I disagree, and why:

- **Cmd+F is bound.** Argon lists it as unbound. `row(Cmd::FocusSearch, "Search", &[cmd("f")], true, "View")` is at
  `commands.rs:254`. I kept Cmd+F in the Wiki.
- **`presentation.ini` is not the live file.** Argon's R8 says `PresentationPrefs::save` writes `presentation.ini`.
  `crates/fotella-ui/src/prefs.rs:58-130` shows presentation, performance and session all live in one
  `settings.json`, and `presentation.ini` is read once and renamed `presentation.ini.migrated`
  (`prefs.rs:92-96`). The Wiki Files page now says that.
- **Window size.** Argon specifies 1200x780. I kept 1440x900 because the committed set, the capture script and
  `assets/screenshots/README.md` use it, and one size across the set is what matters.
- **Six-image set.** Argon's set has no `edit.png` or `file-menu.png` and adds a Guided Import image. I kept
  `edit.png` (scripted, reliable) and `file-menu.png` (scripted, shows Import From and the metadata toggle) and left
  Guided Import out: it needs a mounted DCIM volume the sample library does not provide.
- **Method.** Argon's note says its external benchmark came from `[web-search summary]`; mine rests on raw files I
  fetched. Where the two differ on what a project's README contains, I used what I read.
- **Argon's F2 detail I did not re-verify:** the toolbar Starred filter button (`shell.rs:988-993`) and Select
  Starred (`shell.rs:735`). I saw Select Starred in the Edit menu code and kept it out of the claims list.
