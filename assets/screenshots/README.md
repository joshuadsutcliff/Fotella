> **Out of date, 2026-11-07.** These four images were captured on 2026-11-02 at head 4219a08. The albums, timeline, slideshow, compare, print and collage modules did not exist in that commit, and the interface has changed. The repository front page no longer shows them. The retake is planned in `docs/wiki/Screenshot-Plan.md`. This file records how the 2026-11-02 set was made.

# Screenshots

## Rules

Every capture follows `docs/wiki/Screenshot-Plan.md`: sample library only, the licence line from `PROVENANCE.txt`, and a post-capture personal-content check recorded here.

Screenshots of the running Fotella desktop app, for the project README.

- Date: 2026-11-02
- Build: debug (`target/debug/fotella`, built 2026-11-02 10:13; no source file under `crates/` is newer than the binary). Repository HEAD 4219a08 (as given for this capture; not re-checked with git when the images were made).
- Platform: macOS, Apple M4, display 2560x1440 at scale 1 (the app logs `scale_milli=1000`), so the 1440x900 point window is 1440x900 pixels. No downscaling was needed.
- Regenerate with `bash scripts/capture-screenshots.sh`.
- The commands below were run with absolute paths into this repository; they are shown relative to the repository root.

## How they were captured

Every image was written by the app itself, through its `--edit-script` `screenshot=<file.png>` step. The step saves the frame the app's window has just rendered (window content only), and the app logs `EDIT screenshot path=... pixels=1440x900 scale=1 window=1440x900`. Because only the app's own surface is saved, no desktop, wallpaper, other window, notification or menu-bar item can appear. The native macOS title bar is not part of the image.

Window title (from source, `crates/fotella-app/src/main.rs:286` and `crates/fotella-ui/src/gallery.rs:2174`, not visible in the images): `fotella: /tmp/fotella-samples (<library count>)`.

All UI state was reached with the app's script steps; no sidecar was written by hand and no synthetic clicks or keystrokes were sent. Index, thumbnail cache, settings and prefs were under `/tmp`, never the user's cache or preferences.

## library.png

- View: the library. Left panel with Folders (3): Colour Studies (5), Patterns (6), Landscapes (6), then Albums, People, Places. Thumbnail grid at the default size with all three folder sections. Status bar: `Colour Studies > 01-colour-wheel.jpg`, `(1 of 17)`, `exports keep metadata`.
- State: script mode opens on the first photo, so `back` returns to the library; `wait=4000` lets the thumbnails load.
- Launch and capture command (one command; the screenshot step is the capture):

```
target/debug/fotella /tmp/fotella-samples --index /tmp/fotella-shot-library.sqlite --thumbs /tmp/fotella-capture/state-library/thumbs --settings /tmp/fotella-capture/state-library/settings.json --prefs /tmp/fotella-capture/state-library/prefs.json --window 1440x900 --edit-script back,library,wait=4000,screenshot=assets/screenshots/library.png,wait=1000
```

## edit.png

- View: the Edit screen on `Landscapes/05-alpine-lake.jpg` with the B&W effect applied. Effects tab open in the sidebar showing the effect tiles, "B&W is applied", Undo enabled; filmstrip of the Landscapes folder at the top; histogram panel; status bar `Landscapes > 05-alpine-lake.jpg`, `(16 of 17)`, `Saved saturation 0`.
- State: `open=15` opens the photo (the log confirms `photo=05-alpine-lake.jpg`), `tab=effects` switches tab, `effect=bw` applies B&W (log: `EDIT effect name="B&W" open=true status="Saved saturation 0"`). The app saved the edit as data in `/tmp/fotella-samples/Landscapes/.fotella.ini` (`saturation=0`), and rendered it.
- Launch and capture command:

```
target/debug/fotella /tmp/fotella-samples --index /tmp/fotella-shot-edit.sqlite --thumbs /tmp/fotella-capture/state-edit/thumbs --settings /tmp/fotella-capture/state-edit/settings.json --prefs /tmp/fotella-capture/state-edit/prefs.json --window 1440x900 --edit-script open=15,edit,tab=effects,effect=bw,edit,library,wait=3000,screenshot=assets/screenshots/edit.png,wait=1000
```

## edit-sepia.png

- View: the Edit screen on `Landscapes/02-sunset-hills.jpg` with the Sepia effect applied at full strength. Effects tab open with the Sepia slider at 1.00, Reset and Undo enabled; filmstrip of the Landscapes folder at the top; histogram panel; status bar `Landscapes > 02-sunset-hills.jpg`, `(13 of 17)`, `Saved sepia 1`.
- State: `open=12` opens the photo (log: `EDIT edit screen=edit tab=effects photo=02-sunset-hills.jpg`), `tab=effects`, `effect=sepia` opens the Sepia slider (log: `EDIT effect name="Sepia" open=true status=""`, at 0.00 it changes nothing), `sepia=1` sets the amount (log: `EDIT sepia status="Saved sepia 1"`). The app saved the edit as data in `/tmp/fotella-samples/Landscapes/.fotella.ini` and rendered it. A follow-up run undid it (log: `EDIT undo status="Undid sepia"`): `target/debug/fotella /tmp/fotella-samples --index /tmp/fotella-shot-undo.sqlite --thumbs /tmp/fotella-capture/state-undo/thumbs --settings /tmp/fotella-capture/state-undo/settings.json --prefs /tmp/fotella-capture/state-undo/prefs.json --window 1440x900 --edit-script open=12,undo,edit,wait=500`.
- Launch and capture command:

```
target/debug/fotella /tmp/fotella-samples --index /tmp/fotella-shot-sepia2.sqlite --thumbs /tmp/fotella-capture/state-sepia2/thumbs --settings /tmp/fotella-capture/state-sepia2/settings.json --prefs /tmp/fotella-capture/state-sepia2/prefs.json --window 1440x900 --edit-script open=12,edit,tab=effects,effect=sepia,sepia=1,edit,wait=3000,screenshot=assets/screenshots/edit-sepia.png,wait=1000
```

## file-menu.png

- View: the library with the File menu open, showing the menu items including the checked "Keep Metadata on Export", Export Picture to Folder, Export Album (17).
- State: the B&W edit from edit.png was first undone in a separate run, so every thumbnail shows the unedited sample: `target/debug/fotella /tmp/fotella-samples --index /tmp/fotella-shot-small.sqlite --thumbs /tmp/fotella-capture/state-small/thumbs --settings /tmp/fotella-capture/state-small/settings.json --prefs target/screenshot-prefs-small.json --window 1440x900 --edit-script open=15,undo,edit,back,library,wait=4000,screenshot=<discarded>.png,wait=1000` (log: `EDIT undo status="Undid saturation"`). `scripts/capture-screenshots.sh` deletes the sidecars instead. Then `back`, `wait=4000`, `menu=file` (log: `EDIT menu open=file`).
- Launch and capture command:

```
target/debug/fotella /tmp/fotella-samples --index /tmp/fotella-shot-menu.sqlite --thumbs /tmp/fotella-capture/state-menu/thumbs --settings /tmp/fotella-capture/state-menu/settings.json --prefs /tmp/fotella-capture/state-menu/prefs.json --window 1440x900 --edit-script back,library,wait=4000,menu=file,wait=500,screenshot=assets/screenshots/file-menu.png,wait=1000
```

## Not captured: small-thumbnail grid

A grid at a different thumbnail size could not be produced. Scripted runs do not restore the saved session (`session_of` in `crates/fotella-ui/src/gallery.rs` returns none for a scripted run), so a pre-seeded `thumbnail_size` of 64 is ignored, and the script has no zoom step. It needs a real click on View > Small Thumbnails and an OS window capture (`screencapture -x -o -l <window id>`).

## Sample images

Every image shown comes from `scripts/make-sample-photos.py`, run into `/tmp/fotella-samples`. Every pixel is procedurally generated. There is no third-party or personal material: no photographs, downloads, faces or text. Provenance is listed in `/tmp/fotella-samples/PROVENANCE.txt`.

Sample files visible in each screenshot:

- library.png: Colour Studies `01-colour-wheel.jpg`, `02-swatch-chart.jpg`, `03-grey-ramp.png`, `04-hue-lightness.jpg`, `05-bands-portrait.tif`; Patterns `01-stripes.jpg`, `02-checks.png`, `03-rings.jpg`, `04-diagonal-bands.tif`, `05-squares.jpg`, `06-sunburst-portrait.jpg`; Landscapes `01-dawn-hills.jpg`, `02-sunset-hills.jpg`, `03-dusk-hills.jpg`, `04-night-moon.tif`, `05-alpine-lake.jpg`, `06-lake-sunset-portrait.jpg` (the Landscapes row is cut off at the bottom). Selection tray: `01-colour-wheel.jpg`.
- edit.png: `Landscapes/05-alpine-lake.jpg` (main image, effect tiles and tray); filmstrip `03-dusk-hills.jpg`, `04-night-moon.tif`, `05-alpine-lake.jpg`, `06-lake-sunset-portrait.jpg`.
- edit-sepia.png: `Landscapes/02-sunset-hills.jpg` (main image, effect tiles and tray); filmstrip `01-dawn-hills.jpg`, `02-sunset-hills.jpg`, `03-dusk-hills.jpg`, `04-night-moon.tif`.
- file-menu.png: the same files as library.png, partly covered by the menu.

[claude-code 2026-11-02]
