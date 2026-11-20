# Screenshots

Screenshots of the running Fotella desktop app, for the project README and the wiki. The current set was captured on 2026-11-20. Every image comes from the generated sample library rather than personal photos.

## Rules

Every capture follows `docs/wiki/Screenshot-Plan.md`: sample library only, the licence line from `PROVENANCE.txt`, and a post-capture personal-content check recorded here.

## The 2026-11-20 set

- Date: 2026-11-20.
- Repository head: `87a74d7` (`git rev-parse --short HEAD`). The commit that adds these updated images is later.
- Build: debug, `target/debug/fotella` (`fotella 1.0.0`, built 2026-11-20 12:19) with `target/debug/fotella-raw-worker` beside it.
- Host: `sigmamini`, macOS, Apple M4, display 2560x1440 at scale 1 (logged as `scale_milli=1000`). Every image is 1440x900 pixels and none was resized.
- Sample library: `python3 scripts/make-sample-photos.py /tmp/fotella-samples`. Licence line from `PROVENANCE.txt`: "distributed under the repository licence (MIT OR Apache-2.0)."
- Isolated state: index, thumbnail cache, settings, and prefs under `/tmp/fotella-capture/state-<view>/` rather than the user's cache or preferences.
- Only path visible in any image: `/private/tmp/fotella-samples/Landscapes/fotella-collage.pdf` in `collage.png`.
- Platform coverage: only macOS images exist. Windows and Linux screenshots remain open (see `docs/wiki/Screenshot-Plan.md`).

### Method

Every image was written by the app itself through its `--edit-script` `screenshot=<file.png>` step. That step saves only the frame the app window just rendered, so no `screencapture` ran and no title bar, desktop, wallpaper, other window, notification, or menu-bar item can appear.

Four images (`library.png`, `edit.png`, `edit-sepia.png`, `file-menu.png`) came from `FOTELLA_SKIP_BUILD=1 bash scripts/capture-screenshots.sh`. The remaining five needed seeded prefs (`theme-dark.png`) or an input outside the script vocabulary (a click or shortcut). For those interactive views, the script staged the state and waited (`wait=12000` or `wait=15000`), while `/opt/homebrew/bin/cliclick` sent the target click or keystroke once the app logged readiness. Window origin `(532, 150)` and size `(1440, 932)` came from System Events, giving a 32 pt title bar.

Every launch followed this template, with `<view>` naming the state directory and `<steps>` taken from the table below:

```
target/debug/fotella /tmp/fotella-samples --index /tmp/fotella-capture/state-<view>/idx.sqlite --thumbs /tmp/fotella-capture/state-<view>/thumbs --settings /tmp/fotella-capture/state-<view>/settings.json --prefs /tmp/fotella-capture/state-<view>/prefs.json --window 1440x900 --edit-script <steps>,screenshot=<repo>/assets/screenshots/<name>.png,wait=1000
```

### Per image

| File | Steps | How | What it shows |
|---|---|---|---|
| `library.png` | `back,library,wait=4000` | Script | Library view in Classic Light theme. Folder rail lists `Folders (3)` (`Colour Studies (5)`, `Patterns (6)`, `Landscapes (6)`), `Albums (0)`, `People (0)`, and `Places (0)`. Bottom tray shows the Share/Upload button and active Email, Print, and Export icons. Status bar reads `(1 of 17)` and `Library scan finished: 17 photos \| exports keep metadata`. |
| `edit.png` | `open=15,edit,tab=effects,effect=bw,edit,wait=3000` | Script | Edit view on `Landscapes > 05-alpine-lake.jpg` in black and white. Top icon tabs (`Basic Fixes`, `Tuning`, `Effects`) sit above sub-tabs `Tabs 1-3 \| Tab 4 \| Tab 5`, with 12 effect tiles visible, `B&W is applied`, `Undo` enabled, histogram, filmstrip, `A \| AB \| AA \| Hold Before`, active Email icon in the tray, and `Saved saturation 0` in the status bar `(16 of 17)`. |
| `edit-sepia.png` | `open=12,edit,tab=effects,effect=sepia,sepia=1,edit,wait=3000` | Script | Edit view on `Landscapes > 02-sunset-hills.jpg` with Sepia applied. Shows the 3 top icon tabs, `Tabs 1-3 \| Tab 4 \| Tab 5`, `Sepia is applied`, `Undo` enabled, RGB histogram, filmstrip, active Email icon in the tray, and `Saved sepia 1` in the status bar `(13 of 17)`. |
| `file-menu.png` | `back,library,wait=4000,menu=file,wait=500` | Script | Library with the in-app File menu open showing all 25 entries, including `New Album...`, `Add Folder to Library...`, `Import From...`, `Import Picasa Library...`, `File Types...`, `Open File(s) in an Editor`, `Move to New Folder...`, `Rename...`, `Revert`, `Export Picture to Folder...`, `Export Album (17)`, checked `Keep Metadata on Export`, `Delete from Disk`, `Print...`, `Print Contact Sheet...`, `E-Mail...`, and `Exit`. |
| `theme-dark.png` | `back,library,wait=4000` | Standalone launch with `/tmp/fotella-capture/state-dark/prefs.json` = `{"presentation":{"theme":"dark"}}` | Library view in the Dark theme with dark folder rail, grid background, and top/bottom toolbars. |
| `compare.png` | `open=15,edit,tab=effects,effect=bw,edit,wait=15000` | Script plus `cliclick c:1392,223` (`AB` button) | Edit view in Compare (`AB`) with `Before` in colour on the left and B&W on the right, `Tabs 1-3 \| Tab 4 \| Tab 5`, histogram, filmstrip, and active Email icon in the tray. |
| `timeline.png` | `back,library,wait=4000,wait=12000` | Script plus `cliclick kd:cmd t:5 ku:cmd` (`Cmd+5`) | Timeline overlay over the library showing one bucket: `2026-11 17 photos`. |
| `collage.png` | `open=11,hold,open=12,hold,open=13,hold,open=14,hold,back,library,wait=3000,menu=create,wait=15000` | Script plus `cliclick c:865,238` (`Create > Picture Collage...`) | `Picture collage from 4 photos` dialog with Mode (`grid`, `mosaic`, `frame_mosaic`, `contact_sheet`), Paper, DPI (`150`, `300`, `600`), Spacing, path `/private/tmp/fotella-samples/Landscapes/fotella-collage.pdf`, `Export`, `Close`, and `Selection, 4 held` in the tray. |
| `macos-trash-undo.png` | `open=9,back,library,wait=3000,wait=12000,menu=edit,wait=1500` | Script plus `cliclick kp:fwd-delete` and `cliclick c:1095,655` (`Move to Trash`) | Library after deleting `Patterns/05-squares.jpg`. Edit menu is open showing enabled `Undo Delete (1 photo)`, `Revert Last Batch Rename` (disabled), and `Mark to Strip Metadata`. Status reads `16 photos, 16 thumbnails ready, 0 failed` and `Moved 1 photo to the Trash; Edit > Undo Delete puts them back \| exports keep metadata`. |

The Print dialog stayed closed because the host has a real printer and the dialog lists printer names.

### Leftover

`Patterns/05-squares.jpg` from the capture run remains in the macOS Trash of the capture account. The sample library under `/tmp/fotella-samples` was regenerated afterwards so all 17 files exist on disk.

### Personal-content check

Each PNG was opened and inspected on 2026-11-20. None shows a username, hostname, home path, printer name, email address, desktop, title bar, or other window.

| File | Opened and checked | Result |
|---|---|---|
| `library.png` | 2026-11-20 | Clean |
| `edit.png` | 2026-11-20 | Clean |
| `edit-sepia.png` | 2026-11-20 | Clean |
| `file-menu.png` | 2026-11-20 | Clean |
| `theme-dark.png` | 2026-11-20 | Clean |
| `compare.png` | 2026-11-20 | Clean |
| `timeline.png` | 2026-11-20 | Clean |
| `collage.png` | 2026-11-20 | Clean, only path is `/private/tmp/fotella-samples/Landscapes/fotella-collage.pdf` |
| `macos-trash-undo.png` | 2026-11-20 | Clean |

Metadata: after running a Python `struct`/`zlib` chunk strip on all nine PNGs, each file holds only `IHDR`, `IDAT`, and `IEND`.

## Not captured: small-thumbnail grid

A grid at a smaller thumbnail size still requires a manual capture. Scripted runs ignore the saved session (`session_of` in `crates/fotella-ui/src/gallery.rs` returns none for a scripted run), so a pre-seeded `thumbnail_size` is ignored and `--edit-script` has no zoom step.

## Sample images

Every image shown comes from `scripts/make-sample-photos.py`, run into `/tmp/fotella-samples`. Every pixel is procedurally generated, with no photographs, downloads, faces, or external text. Provenance is listed in `/tmp/fotella-samples/PROVENANCE.txt`.

[agy 2026-11-20]
