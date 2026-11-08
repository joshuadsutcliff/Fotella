# Screenshot Plan

Written 2026-11-07 for whoever captures the 1.0 front-page images after Phase 7 closes (macOS first, then per platform). It is meant to run without
the author.

## Why a plan

The four images in `assets/screenshots/` (`library.png`, `edit.png`, `edit-sepia.png`, `file-menu.png`) were first
captured on 2026-11-02 at repository head 4219a08, before the album, timeline, slideshow and compare modules and the
print and collage views existed (checked with `git ls-tree 4219a08`). The macOS set was retaken on 2026-11-07 at head
6d8a7f3 and now covers those views. The Windows and Linux sets are not captured.

## Rules for every image

- Source material is only the procedural output of `scripts/make-sample-photos.py`: standard-library Python, no
  downloads, no fonts, no faces, no people, and no text drawn inside the sample photographs (interface text is fine).
  Its licence is the repository's MIT OR Apache-2.0, recorded in the `PROVENANCE.txt` it writes. Copy that line into
  `assets/screenshots/README.md` for each capture set. Any image from another source needs its licence read and
  recorded before use; none is planned.
- Never Josh's photographs, never a personal library, never a personal folder name. The sample library sits at a
  neutral path only: `/tmp/fotella-samples` or `C:\fotella-samples`. It is not under a home directory, because the
  Folder Manager and library-roots views show full paths (`crates/fotella-ui/src/gallery/shell.rs:248,338`) and the
  window title shows the root path (`crates/fotella-app/src/main.rs:443`).
- Isolated state under `/tmp` or `C:\fotella-capture` via `--index`, `--thumbs`, `--settings` and `--prefs`. Never the
  user's real cache, settings or album list.
- Do not capture the Print dialog on a host with real printers installed (it lists printer names). Show the PDF
  target.
- Window 1440x900 logical on every OS. Record the pixel size per image. A 2x display writes 2880x1800 pixels;
  downscale to 2000 pixels on the long edge (`sips -Z 2000` on macOS) and keep one size for the whole set.
- PNG, in `assets/screenshots/`, named exactly as in the tables below. The window content is the frame the app
  rendered; the native title bar is not part of a scripted capture.
- Post-capture check, per image, before commit: open it and look. Confirm no user name, hostname, home path, printer
  name, email, other window, desktop, menu-bar extra or notification is visible. Confirm the title bar is excluded or
  shows only the neutral sample path. Inspect the PNG's metadata (`exiftool <file>` or a `python3 -c` listing of the
  PNG text chunks) and strip any text chunk with `exiftool -all= -overwrite_original <file>`. Record the check as
  done, with the date and the person or agent, in `assets/screenshots/README.md`.
- The timeline image may show a single month because the sample files carry their generation date. That is
  unverified and acceptable. Do not fake dates.
- After capture, update `assets/screenshots/README.md` with the date, `git rev-parse --short HEAD`, the build
  profile, the display and the exact commands run.

## Setup

```sh
cd /path/to/Fotella
git status --short                       # must be clean before you start
scripts/build-app.sh                     # builds fotella and fotella-raw-worker
python3 scripts/make-sample-photos.py /tmp/fotella-samples
target/debug/fotella --version           # expect: fotella 1.0.0
```

The sample library holds Colour Studies (5), Patterns (6) and Landscapes (6): 17 images. In the gallery's order the
entries run Colour Studies 0-4, Patterns 5-10, Landscapes 11-16. Confirm with the `photo=` text in each run's log;
the capture script checks it.

## The image list

| File | Must show | Method |
|---|---|---|
| `library.png` | The library: folder rail with Colour Studies, Patterns, Landscapes and an Albums header; the folder-grouped grid at the default size with all three sections; the status bar. Hero image. | Scripted |
| `edit.png` | The Edit screen on `Landscapes/05-alpine-lake.jpg` with B&W applied: Effects tab open, "B&W is applied", Undo enabled, histogram, folder filmstrip, status bar. | Scripted |
| `compare.png` | The Edit screen in Compare (AB): Before and After panes side by side on an edited photo, histogram and filmstrip visible. | Manual |
| `theme-dark.png` | The library in the Dark theme (or Pro grey), same window size as `library.png`. | Scripted with a seeded settings file; see below |
| `timeline.png` | The timeline overlay: photos grouped by capture month, with the undated bucket at the end. | Manual |
| `collage.png` | The collage workspace fed from a photo tray of at least four sample photos. | Manual |
| `file-menu.png` | The library with the File menu open, showing the checked Keep Metadata on Export, Import From..., Export Picture to Folder and Export Album (17). | Scripted |

`edit-sepia.png` stays in the repository but is not on the front page: it adds nothing `edit.png` does not. A Guided
Import image is left out because it needs a mounted volume with a DCIM folder, which the sample library does not
provide.

## Hosts and per-platform showcases

Each operating system gets its own showcase, captured on a host of that operating system. The image list above is the
macOS set. `scripts/capture-screenshots.sh` is macOS-only because it calls `sips` under `set -e`, so on Linux and
Windows run the launches directly. No row below has been run on its host unless the State column says so.

### macOS

Host: `sigmamini` (Apple silicon, live WindowServer).

| File | OS | Host | Feature shown | Sample library | Capture command | State |
|---|---|---|---|---|---|---|
| `library.png` | macOS | `sigmamini` | Library, folder rail and grid | `/tmp/fotella-samples` | `FOTELLA_SKIP_BUILD=1 bash scripts/capture-screenshots.sh` | Captured 2026-11-07 on sigmamini (script) |
| `edit.png` | macOS | `sigmamini` | Edit screen with B&W applied | `/tmp/fotella-samples` | `FOTELLA_SKIP_BUILD=1 bash scripts/capture-screenshots.sh` | Captured 2026-11-07 on sigmamini (script) |
| `compare.png` | macOS | `sigmamini` | Before and After compare | `/tmp/fotella-samples` | Manual recipe (Manual images) | Captured 2026-11-07 on sigmamini. The edit script staged B&W and waited; `cliclick` clicked the A B button; the app's `screenshot=` step saved the frame |
| `theme-dark.png` | macOS | `sigmamini` | Library in the Dark theme | `/tmp/fotella-samples` | `FOTELLA_SKIP_BUILD=1 bash scripts/capture-screenshots.sh`, or the seeded `--prefs` launch above | Captured 2026-11-07 on sigmamini (standalone launch with seeded prefs `{"presentation":{"theme":"dark"}}`) |
| `timeline.png` | macOS | `sigmamini` | Capture-month timeline | `/tmp/fotella-samples` | Manual recipe (Manual images) | Captured 2026-11-07 on sigmamini. The script waited; `cliclick` sent Cmd+5; the app's `screenshot=` step saved the frame. One bucket (2026-11, 17 photos), no undated bucket |
| `collage.png` | macOS | `sigmamini` | Collage workspace | `/tmp/fotella-samples` | Manual recipe (Manual images) | Captured 2026-11-07 on sigmamini. Four photos held with `hold`; `cliclick` clicked Create > Picture Collage...; shows the settings panel, Export not pressed, no PDF written |
| `file-menu.png` | macOS | `sigmamini` | File menu open | `/tmp/fotella-samples` | `FOTELLA_SKIP_BUILD=1 bash scripts/capture-screenshots.sh` | Captured 2026-11-07 on sigmamini (script, `menu=file`) |
| `macos-trash-undo.png` | macOS | `sigmamini` | Delete moves a sample photo to the system Trash and Edit > Undo is offered (Trash with Undo exists only on macOS, `crates/fotella-ui/src/gallery/desk.rs:94-103`) | `/tmp/fotella-samples` | Manual recipe (Manual images), then Delete and open the Edit menu | Captured 2026-11-07 on sigmamini. `cliclick` pressed forward-delete and clicked Move to Trash on `Patterns/05-squares.jpg`; the Edit menu was then opened by script |

### Windows

Host: `sigmagamehostvm` (Windows Server 2022 VM, software display adapter), inside a signed-in remote desktop session,
as on 2026-11-02 (`docs/reviews/2026-11-01-lan-windows-leg.md:650`). An ssh-only run has no desktop and panics at
surface setup, so it cannot capture. Generate the sample library on any host with
`python3 scripts/make-sample-photos.py` and copy it to `C:\fotella-samples`. That is a neutral path, never under
`C:\Users\<name>`. On Windows the script keeps PNG, because it needs macOS `sips` for JPEG and TIFF.

| File | OS | Host | Feature shown | Sample library | Capture command | State |
|---|---|---|---|---|---|---|
| `windows-library.png` | Windows | `sigmagamehostvm` | Library on the sample set; proves the window renders on Windows | `C:\fotella-samples` | `target\debug\fotella.exe C:\fotella-samples --index C:\fotella-capture\idx.sqlite --thumbs C:\fotella-capture\thumbs --settings C:\fotella-capture\settings.json --prefs C:\fotella-capture\prefs.json --window 1440x900 --edit-script back,library,wait=4000,screenshot=C:\fotella-capture\windows-library.png,wait=1000` | Unverified, not run; needs an operator signed in to the session |
| `windows-edit.png` | Windows | `sigmagamehostvm` | Edit screen, B&W applied | `C:\fotella-samples` | Same launch with `--edit-script open=15,edit,tab=effects,effect=bw,edit,library,wait=3000,screenshot=C:\fotella-capture\windows-edit.png,wait=1000` (item numbers differ if the PNG set differs; check the log) | Unverified, not run; needs an operator signed in to the session |
| `windows-performance.png` | Windows | `sigmagamehostvm` | Settings Performance panel with the Automatic, CPU and GPU choice and the per-node report; on this VM it honestly shows the software adapter and CPU nodes | `C:\fotella-samples` | Same launch with edit-script step `perf` (`--edit-script perf,wait=1000,screenshot=C:\fotella-capture\windows-performance.png,wait=1000`) | Unverified, not run; the `perf` step is unverified |

### Linux

Host: `sigmaGAMING` booted into CachyOS (KDE Plasma, bare metal, real monitor and NVIDIA GPU). The Fotella toolchain
state there is unverified (Rust 1.95 or newer is needed). Print and collage write PDF on every OS. The sample library
is PNG on Linux, for the same reason as on Windows.

| File | OS | Host | Feature shown | Sample library | Capture command | State |
|---|---|---|---|---|---|---|
| `linux-library.png` | Linux | `sigmaGAMING` | Library on the sample set | `/tmp/fotella-samples` | `target/debug/fotella /tmp/fotella-samples --index /tmp/fotella-capture/idx.sqlite --thumbs /tmp/fotella-capture/thumbs --settings /tmp/fotella-capture/settings.json --prefs /tmp/fotella-capture/prefs.json --window 1440x900 --edit-script back,library,wait=4000,screenshot=assets/screenshots/linux-library.png,wait=1000` | Unverified, not run |
| `linux-theme-dark.png` | Linux | `sigmaGAMING` | Library in the Dark theme | `/tmp/fotella-samples` | The same launch with a seeded `--prefs` file (see theme-dark.png) and `screenshot=assets/screenshots/linux-theme-dark.png` | Unverified, not run |
| `linux-collage.png` | Linux | `sigmaGAMING` | Collage workspace writing a PDF | `/tmp/fotella-samples` | Same launch without an edit script, then the manual collage steps | Unverified, not run |

### Linux on plex

A credible Linux capture is not possible on `plex` today. It is blocked, not failed: `DISPLAY` is unset, `xvfb-run` is
absent, there is no Vulkan loader and no software Vulkan driver, and non-interactive sudo is refused, so nothing can be
installed (`ci/lan-logs/2026-11-06/host-probes.txt:33-40`). The grant is open as J4 in
`docs/releases/1.0-release-ledger.md`.

If J4 is granted, Xvfb plus a software Vulkan driver (lavapipe) would let the app's own `screenshot=` step write the
frame it rendered, because that step uses the renderer, not the OS. That would prove the interface draws and lays out
on Linux under software Vulkan. It would not prove a real compositor or desktop, Wayland or X11 integration, HiDPI
scaling, a hardware GPU, window decorations, or anything about keyboard, pointer or input method. Under ruling 24 a
virtual display is allowed for automated window checks and never for input-method evidence.

Any image made that way is labelled "virtual display, software Vulkan, plex" in its caption and in
`assets/screenshots/README.md`, and is not used as the front-page Linux image while the `sigmaGAMING` capture is
possible. Whether `screenshot=` works under Xvfb at all is unverified.

Update (2026-11-08, earlier finding, superseded later the same day): lavapipe was not a usable route, because on `plex`
the app exited with code 101 on a wgpu shader validation error under `llvmpipe`, so a Linux capture seemed to need a
hardware Vulkan GPU driver.

Superseded 2026-11-08: the app now detects a software adapter at startup, switches to its tiny-skia CPU renderer, launches
and runs the smoke checks on `plex` (see "Linux runtime libraries" in `docs/wiki/Status-and-Platforms.md`). So a
virtual-display capture is possible again. The Linux gate is still FAIL (S04 needs host libraries, S07a is a product gap),
the passes used a private `LD_LIBRARY_PATH` prefix, and the tiny-skia frames were not pixel-checked, so such an image
still needs the "virtual display, software renderer, plex" caption and is not proof of a real desktop.

## Scripted images

Run the capture script, which drives each view with the app's `--edit-script` and saves the frame the app just
rendered:

```sh
FOTELLA_SKIP_BUILD=1 bash scripts/capture-screenshots.sh
```

Known caveat: the script ran end to end on 2026-11-07 on macOS at 1x (exit 0) after a fix that makes the resize step
downscale only when the width exceeds 2000. If it fails on another host, run the launches in
`assets/screenshots/README.md`, with `--window 1440x900` and
`--edit-script ...,screenshot=assets/screenshots/<name>.png,wait=1000`.

Per image, the run is good when:

1. The log shows `EDIT done` and one `EDIT screenshot path=... pixels=1440x900` line.
2. For `edit.png`, the log shows `photo=05-alpine-lake.jpg` and `status="Saved saturation 0"`.
3. You open the PNG and see what the table says, and nothing else: no desktop, no menu-bar item, no other window.

The script deletes `.fotella.ini` from the sample folders before and after each run. A `.fotella-root` marker stays
in `/tmp/fotella-samples`; it does no harm.

### theme-dark.png

The default theme is Classic Light. The theme is read from the `--prefs` file, not the `--settings` file
(`crates/fotella-app/src/main.rs:368`, `crates/fotella-ui/src/gallery.rs:3403-3407`). Seed a prefs file that selects
Dark, then run the same launch as `library.png` against it. The file is JSON with a `presentation` group
(`crates/fotella-core/src/performance.rs:130-143`); the theme value is snake case (`dark`, `pro`, `oled`).

```sh
mkdir -p /tmp/fotella-capture/state-dark
printf '{"presentation":{"theme":"dark"}}\n' > /tmp/fotella-capture/state-dark/prefs.json
target/debug/fotella /tmp/fotella-samples \
  --index /tmp/fotella-capture/state-dark/idx.sqlite \
  --thumbs /tmp/fotella-capture/state-dark/thumbs \
  --settings /tmp/fotella-capture/state-dark/settings.json \
  --prefs /tmp/fotella-capture/state-dark/prefs.json \
  --window 1440x900 \
  --edit-script back,library,wait=4000,screenshot=assets/screenshots/theme-dark.png,wait=1000
```

This is **unverified**: not run. If the window opens light, set Dark by hand in the Settings panel (gear menu >
Performance...) and capture again. Confirm the image is Dark and not Classic Light.

## Manual images

The script has no step for the timeline, compare or the collage workspace (the `collage=` step writes an output file; it does not open the workspace view) (`EditStep::parse_script` in
`crates/fotella-ui/src/edit.rs`). These three need a person or a driver with Accessibility permission. The commands
below are **not verified**; the author did not run them.

```sh
# 1. Launch with isolated state, in the background.
mkdir -p /tmp/fotella-capture/state-manual
target/debug/fotella /tmp/fotella-samples \
  --index /tmp/fotella-capture/state-manual/idx.sqlite \
  --thumbs /tmp/fotella-capture/state-manual/thumbs \
  --settings /tmp/fotella-capture/state-manual/settings.json \
  --prefs /tmp/fotella-capture/state-manual/prefs.json \
  --window 1440x900 &
PID=$!
sleep 6

# 2. Bring it to the front and read its window rectangle (needs Accessibility permission).
osascript -e "tell application \"System Events\" to set frontmost of (first process whose unix id is $PID) to true"
osascript -e "tell application \"System Events\" to tell (first process whose unix id is $PID) to get {position, size} of window 1"

# 3. Drive the view with cliclick (installed at /opt/homebrew/bin/cliclick on the capture host).
#    Timeline is Cmd+5, a bound shortcut (commands.rs).
cliclick kd:cmd t:5 ku:cmd
sleep 2

# 4. Capture the rectangle printed in step 2 as x,y,width,height.
screencapture -x -R<x>,<y>,<width>,<height> assets/screenshots/timeline.png

# 5. Quit.
kill $PID
```

This region capture includes the title bar, unlike the scripted images. Crop the title bar off in Preview, or use a
window-id capture (`screencapture -x -o -l<windowid>`) if you can get the id. Record which you did in
`assets/screenshots/README.md`.

For `compare.png`: open `Landscapes/05-alpine-lake.jpg` (double-click), apply B&W on the Effects tab, close any open
tool, then choose Compare (AB) in the Edit screen. For `collage.png`: in the library hold or select four to six
photos, then Create > Picture Collage... and leave the workspace open. These two have no keyboard route this plan
can name, so a person drives them.

A follow-up that would make all of them reproducible without a person: add `view=timeline`, `view=compare` and
`view=collage` steps to the edit script. That is a change under `crates/` and was outside the lane that wrote this
plan.

## After capture

1. Check each PNG's size: `sips -g pixelWidth -g pixelHeight assets/screenshots/<name>.png`.
2. In `README.md`, replace the "These two images are out of date" note, the two existing images and the "Still to be
   captured" line with:

```markdown
![The library: folder rail and folder-grouped thumbnail grid](assets/screenshots/library.png)

| Edit | Compare | Dark theme |
|---|---|---|
| ![B&W applied on the Edit screen](assets/screenshots/edit.png) | ![Before and After](assets/screenshots/compare.png) | ![The library in the Dark theme](assets/screenshots/theme-dark.png) |

| Timeline | Collage | File menu |
|---|---|---|
| ![Capture-month timeline](assets/screenshots/timeline.png) | ![The collage workspace](assets/screenshots/collage.png) | ![The File menu](assets/screenshots/file-menu.png) |
```

3. Keep the sentence that says every image is drawn from a generated sample library. Once the Windows and Linux images
   exist, and only then, add a third row for them to the README block:

```markdown
| Windows | Linux | Linux, Dark theme |
|---|---|---|
| ![Library on Windows](assets/screenshots/windows-library.png) | ![Library on Linux](assets/screenshots/linux-library.png) | ![Dark theme on Linux](assets/screenshots/linux-theme-dark.png) |
```

4. Record the post-capture personal-content check for each image in `assets/screenshots/README.md`.
5. Commit the PNGs, `assets/screenshots/README.md` and `README.md` together.
