# Screenshots

Screenshots of the running Fotella desktop app, for the project README and the wiki. The current set was captured on 2026-11-07. Every image is drawn from the generated sample library, never from personal photos.

## Rules

Every capture follows `docs/wiki/Screenshot-Plan.md`: sample library only, the licence line from `PROVENANCE.txt`, and a post-capture personal-content check recorded here.

## The 2026-11-07 set

- Date: 2026-11-07.
- Repository head: 6d8a7f3 (`git rev-parse --short HEAD`). The commit that contains these images is later.
- Build: debug, `target/debug/fotella` (`fotella 1.0.0`, built 2026-11-07 13:32; no file under `crates/` is newer than the binary).
- Host: `sigmamini`, macOS, Apple M4, display 2560x1440 at scale 1 (the app logs `scale_milli=1000`). Every image is 1440x900 pixels and none was resized.
- Sample library: `python3 scripts/make-sample-photos.py /tmp/fotella-samples`. Licence line from its `PROVENANCE.txt`: "distributed under the repository licence (MIT OR Apache-2.0)."
- Isolated state: index, thumbnail cache, settings and prefs under `/tmp/fotella-capture/state-<view>/`, never the user's cache or preferences.
- Only path visible in any image: `/private/tmp/fotella-samples/...` in `collage.png`.
- Only macOS images exist. There are no Windows or Linux screenshots yet (see `docs/wiki/Screenshot-Plan.md`).

### Method

Every image was written by the app itself, through its `--edit-script` `screenshot=<file.png>` step. The step saves the frame the app's window has just rendered (window content only), so no `screencapture` was used and no title bar, desktop, wallpaper, other window, notification or menu-bar item can appear.

Four images (`library.png`, `edit.png`, `edit-sepia.png`, `file-menu.png`) came from `FOTELLA_SKIP_BUILD=1 bash scripts/capture-screenshots.sh`. The others needed an input the script vocabulary lacks (a click or a shortcut). For those, the edit script staged the view and then waited (`wait=12000` or `wait=15000`), and during the wait `cliclick` sent only the final click or keystroke. The app's own screenshot step then saved the frame. The window origin used for click coordinates was read with System Events (title bar 32 pt).

Every launch had this form, with `<view>` the state directory and `<steps>` from the list below:

```
target/debug/fotella /tmp/fotella-samples --index /tmp/fotella-capture/state-<view>/idx.sqlite --thumbs /tmp/fotella-capture/state-<view>/thumbs --settings /tmp/fotella-capture/state-<view>/settings.json --prefs /tmp/fotella-capture/state-<view>/prefs.json --window 1440x900 --edit-script <steps>,screenshot=<repo>/assets/screenshots/<name>.png,wait=1000
```

### Script fix made during the pass

`scripts/capture-screenshots.sh` ran end to end and exited 0, but `sips -Z 2000` enlarged the 1x 1440x900 frames to 2000x1250. It now resizes only when the width exceeds 2000.

### Per image

| File | Steps | How | What it shows |
|---|---|---|---|
| `library.png` | `back,library,wait=4000` | Script | The library: folder rail Folders (3) Colour Studies (5), Patterns (6), Landscapes (6), then Albums, People, Places; folder-grouped grid with all three sections; status bar `(1 of 17)`, "Library scan finished: 17 photos", "exports keep metadata". Classic Light theme. |
| `edit.png` | `open=15,edit,tab=effects,effect=bw,edit,wait=3000` | Script | The Edit screen on `Landscapes/05-alpine-lake.jpg` in black and white: Effects tab tiles, "B&W is applied", Undo enabled, histogram, filmstrip, status `(16 of 17)`. Log: `photo=05-alpine-lake.jpg`, `status="Saved saturation 0"`. |
| `edit-sepia.png` | `open=12,edit,tab=effects,effect=sepia,sepia=1,edit,wait=3000` | Script | The Edit screen on `Landscapes/02-sunset-hills.jpg` with Sepia at 1.00 and the slider shown. Log: `status="Saved sepia 1"`. Not used on the front page. |
| `file-menu.png` | `back,library,wait=4000,menu=file,wait=500` | Script | The library with the in-app File menu open: New Album, Add Folder to Library, Add File to Library, Import From..., Export Picture to Folder..., Export Album (17), checked Keep Metadata on Export, Delete from Disk, Print..., Exit. Log: `EDIT menu open=file`. |
| `theme-dark.png` | `back,library,wait=4000` | Standalone launch with `/tmp/fotella-capture/state-dark/prefs.json` = `{"presentation":{"theme":"dark"}}` | The library in the Dark theme. Mean background luminance: rail 34.0 and grid gaps 48.3, against 232.0 and 246.1 in `library.png`. |
| `compare.png` | `open=15,edit,tab=effects,effect=bw,edit,wait=15000` | Script plus `cliclick c:1418,223` during the wait (the "A B" button) | The Edit screen in Compare (AB): the Before pane in colour and the After pane in black and white side by side, A B pressed, histogram and filmstrip visible. |
| `timeline.png` | `back,library,wait=4000,wait=12000` | Script plus `cliclick kd:cmd t:5 ku:cmd` (Cmd+5) during the wait | The timeline overlay over the library with one bucket, "2026-11 17 photos". There is no undated bucket: every sample carries its generation date. |
| `collage.png` | `open=11,hold,open=12,hold,open=13,hold,open=14,hold,back,library,wait=3000,menu=create,wait=15000` | Script plus `cliclick c:893,234` during the wait (Create > Picture Collage...) | The "Picture collage from 4 photos" settings panel: Mode (grid, mosaic, frame_mosaic, contact_sheet), Paper, DPI (150/300/600), Spacing, output path `/private/tmp/fotella-samples/Landscapes/fotella-collage.pdf`, Export and Close. The tray shows "Selection, 4 held" (log: `EDIT hold tray=[01-dawn-hills.jpg, 02-sunset-hills.jpg, 03-dusk-hills.jpg, 04-night-moon.tif]`). Export was not pressed and no PDF was written: it is the settings panel, not a rendered collage. |
| `macos-trash-undo.png` | `open=9,back,library,wait=3000,wait=12000,menu=edit,wait=1500` | Script plus `cliclick kp:fwd-delete` then `cliclick c:1123,655` ("Move to Trash") during the wait | The library after deleting `Patterns/05-squares.jpg`: the in-app Edit menu open with "Undo Delete (1 photo)" enabled, status bar "Moved 1 photo to the Trash; Edit > Undo Delete puts them back", Patterns now 5 photos, "16 photos" in the status. macOS only. Log: `EDIT menu open=edit`. |

The Print dialog was never opened: the host has a real printer (log `print_spool ... destinations=1`), and the dialog lists printer names.

### Leftover

The deleted sample `05-squares.jpg` remains in the macOS Trash of the capture account. It is a generated sample; the samples were regenerated deterministically afterwards.

### Personal-content check

Done 2026-11-07 by the capture worker (Claude Opus worker) and again by the conductor (Claude Opus 5.5), who opened every PNG. Result for each of the nine: no user name, hostname, home path, printer name, email, other window, desktop, menu-bar extra, notification or title bar visible.

| File | Opened and checked | Result |
|---|---|---|
| `library.png` | 2026-11-07, worker and conductor | Clean |
| `edit.png` | 2026-11-07, worker and conductor | Clean |
| `edit-sepia.png` | 2026-11-07, worker and conductor | Clean |
| `file-menu.png` | 2026-11-07, worker and conductor | Clean |
| `theme-dark.png` | 2026-11-07, worker and conductor | Clean |
| `compare.png` | 2026-11-07, worker and conductor | Clean |
| `timeline.png` | 2026-11-07, worker and conductor | Clean |
| `collage.png` | 2026-11-07, worker and conductor | Clean; only path is the neutral `/private/tmp/fotella-samples/...` |
| `macos-trash-undo.png` | 2026-11-07, worker and conductor | Clean |

Metadata: after a stdlib-Python strip of the tEXt, iTXt, zTXt, eXIf and tIME chunks, all nine PNGs contain only IHDR, IDAT and IEND. `exiftool` is not installed and nothing was installed.

## Not captured: small-thumbnail grid

A grid at a different thumbnail size could not be produced. Scripted runs do not restore the saved session (`session_of` in `crates/fotella-ui/src/gallery.rs` returns none for a scripted run), so a pre-seeded `thumbnail_size` of 64 is ignored, and the script has no zoom step. It needs a real click on View > Small Thumbnails.

## Sample images

Every image shown comes from `scripts/make-sample-photos.py`, run into `/tmp/fotella-samples`. Every pixel is procedurally generated. There is no third-party or personal material: no photographs, downloads, faces or text. Provenance is listed in `/tmp/fotella-samples/PROVENANCE.txt`.

[claude-code 2026-11-07]
