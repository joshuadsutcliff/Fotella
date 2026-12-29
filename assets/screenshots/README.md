# Screenshots

Screenshots of the running Fotella desktop app, for the project README and the wiki. Core library, edit, and new dual-appearance views were refreshed on 2026-12-29 from the synthetic sample library (`/tmp/fotella-samples`, 1440x900). Every image comes from the generated sample library rather than personal photos.

## 2026-12-29 refresh (dual appearance + WCAG / HIG revamp)

- Refreshed at `1440x900`: `library.png`, `theme-dark.png`, `file-menu.png`, `edit.png`, `edit-sepia.png`.
- Added at `1440x900`: `darkroom-dark.png` (opt-in Darkroom Gallery library), `darkroom-edit.png` (opt-in Darkroom Gallery Edit workspace), and `settings.png` (searchable Settings with live Appearance style toggle).
- Personal-content check (2026-12-29): every refreshed and added PNG was inspected directly. Sample library only, no username, home path, hostname, or personal photos.

## Rules

Every capture follows `docs/wiki/Screenshot-Plan.md`: sample library only, the licence line from `PROVENANCE.txt`, and a post-capture personal-content check recorded here.

## The 2026-11-23 set

- Date: 2026-11-23.
- Repository head: `03ae347` (`git rev-parse --short HEAD`). The commit that adds these updated images is later.
- Build: the installed Fotella 1.1.0 release binary, `/Applications/Fotella.app/Contents/MacOS/fotella` (`fotella --version` prints `fotella 1.1.0`).
- Window: 1440x900. Every PNG is 1440x900 pixels. The two GIFs are 720x450.
- Isolated state: index, thumbnail cache, settings, and prefs under `/tmp/fotella-capture/state-<view>/` rather than the user's cache or preferences.
- Sample library: `python3 scripts/make-sample-photos.py /tmp/fotella-samples` (17 images). Licence line from `PROVENANCE.txt`: "distributed under the repository licence (MIT OR Apache-2.0)."
- Only path visible in any image: `/private/tmp/fotella-samples/Landscapes/fotella-collage.pdf` in `collage.png`.
- Platform coverage: only macOS images exist. Windows and Linux screenshots remain open (see `docs/wiki/Screenshot-Plan.md`).

### Method

Scripted views used the app's `--edit-script` `screenshot=<file.png>` step. Interactive views used `cliclick` to send the click or keystroke, and `screencapture -l` (one window by ID) to save the image. The GIFs came from `screencapture -v` video of the app window.

Every scripted launch followed this template, with `<view>` naming the state directory and `<steps>` naming the script steps:

```
/Applications/Fotella.app/Contents/MacOS/fotella /tmp/fotella-samples --index /tmp/fotella-capture/state-<view>/idx.sqlite --thumbs /tmp/fotella-capture/state-<view>/thumbs --settings /tmp/fotella-capture/state-<view>/settings.json --prefs /tmp/fotella-capture/state-<view>/prefs.json --window 1440x900 --edit-script <steps>,screenshot=<repo>/assets/screenshots/<name>.png,wait=1000
```

### Per file

Notation: `B` is `/Applications/Fotella.app/Contents/MacOS/fotella`, and `$st` is the state directory `/tmp/fotella-capture/state-<view>`. Every scripted run used `$B /tmp/fotella-samples --index $st/idx.sqlite --thumbs $st/thumbs --settings $st/settings.json --prefs $st/prefs.json --window 1440x900 --edit-script "<steps>,screenshot=<file>,wait=1000"`. Interactive captures and GIFs add the extra steps listed in the Steps column.

The window origin was (531,150) with a 32 pt title bar, so content point (x,y) is screen (531+x, 182+y). The click coordinates below depend on that origin.

| File | What it shows | Steps |
|---|---|---|
| `library.png` | Library view in the light theme. Folder rail lists `Folders (3)` (`Colour Studies (5)`, `Patterns (6)`, `Landscapes (6)`), `Albums (0)`, `People (0)`, and `Places (0)`. Status bar reads `(1 of 17)` and `Library scan finished: 17 photos \| exports keep metadata`. | `back,library,wait=4000` |
| `theme-dark.png` | The same library view in the Dark theme. | Same steps as `library.png`, with prefs.json `{"presentation":{"theme":"dark"}}` |
| `timeline.png` | Timeline panel over the library showing one bucket: `2026-11 17 photos`. | Interactive. System Events `keystroke "5" using command down`, then window capture (`screencapture -l <windowid> -o -x`) |
| `file-menu.png` | Library with the File menu open. Shows `New Album...`, `Add Folder to Library...`, `Import From...`, `Import Picasa Library...`, `File Types...`, `Export Picture to Folder...`, `Export Album (17)`, checked `Keep Metadata on Export`, `Print...`, `Print Contact Sheet...`, `E-Mail...`, and `Exit`. | `back,library,wait=4000,menu=file,wait=500` |
| `edit.png` | Edit view on `Landscapes > 02-sunset-hills.jpg`, Tuning tab: `Fill Light 0.35`, `Shadows +0.25`, `Color Temperature +0.20`, Neutral Color Picker, `Reset All`, `Undo`, `Redo`, histogram, status bar `(13 of 17)`. | `open=12,edit,tab=tuning,filllight=0.35,shadows=0.25,colortemperature=0.2,sharpen=0.8,edit,wait=3000` |
| `edit-sepia.png` | Edit view on `Landscapes > 02-sunset-hills.jpg` with Sepia applied. Shows the 12 effect tiles in `Tabs 1-3`, `Sepia is applied`, RGB histogram, and `Saved sepia 1` in the status bar `(13 of 17)`. | `open=12,edit,tab=effects,effect=sepia,sepia=1,edit,wait=3000` |
| `compare.png` | Edit view in Compare (`AB`) on `Landscapes > 05-alpine-lake.jpg`, with `Before` in colour on the left and `After` in black and white on the right. `B&W is applied`, status bar `(16 of 17)`. | Interactive. Launch with a long wait, bring the app frontmost with System Events, `cliclick c:1391,223` (AB button), then `cliclick m:1100,700` to clear the tooltip, capture with `screencapture -l <windowid> -o -x` |
| `collage.png` | `Picture collage from 4 photos` dialog with Mode (`grid`, `mosaic`, `frame_mosaic`, `contact_sheet`), Paper, DPI (`150`, `300`, `600`), Spacing, path `/private/tmp/fotella-samples/Landscapes/fotella-collage.pdf`, `Export`, `Close`, and `Selection, 4 held` in the tray. | `open=11,hold,open=12,hold,open=13,hold,open=14,hold,back,library,wait=3000,menu=create,wait=16000`, then `cliclick c:865,238`, then window capture |
| `macos-trash-undo.png` | Library with the Edit menu open showing enabled `Undo Delete (1 photo)`, disabled `Revert Last Batch Rename`, and `Mark to Strip Metadata`. Status reads `16 photos, 16 thumbnails ready, 0 failed` and `Moved 1 photo to the Trash; Edit > Undo Delete puts them back \| exports keep metadata`. | `open=9,back,library,wait=3000,wait=50000,menu=edit,wait=1500`, System Events `key code 117` (delete), `cliclick c:1095,655` (Move to Trash), then the Edit menu shows Undo Delete |
| `effect-apply.gif` | 720x450, 84 frames. Edit view on `02-sunset-hills.jpg`. Applies Sepia, then Glow, then Film Grain. | `screencapture -x -v -V 7 -R 531,182,1440,900 out.mov` while the script `open=12,edit,tab=effects,wait=1500,effect=sepia,sepia=1,wait=1500,effect=glow,glow=0.7:1,wait=1500,filmgrain=0.5,wait=3000` runs, then ffmpeg palettegen/paletteuse at 15 fps, 720 wide |
| `compare-toggle.gif` | 720x450, 81 frames. Edit view on `05-alpine-lake.jpg` with B&W applied. Presses `Hold Before` twice, which shows the colour Before view each time. | Same recording method as `effect-apply.gif`. `cliclick dd:1466,223` and `du:1466,223` hold Hold Before twice |

### Personal-content check

Every PNG was read in full on 2026-11-23, and 3 to 5 frames of each GIF were read. None shows a username, hostname, home path, printer name, email address, desktop, or other window.

| File | Opened and checked | Result |
|---|---|---|
| `library.png` | 2026-11-23 | sample content only, no username, no home path, no hostname |
| `theme-dark.png` | 2026-11-23 | sample content only, no username, no home path, no hostname |
| `timeline.png` | 2026-11-23 | sample content only, no username, no home path, no hostname |
| `file-menu.png` | 2026-11-23 | sample content only, no username, no home path, no hostname |
| `edit.png` | 2026-11-23 | sample content only, no username, no home path, no hostname |
| `edit-sepia.png` | 2026-11-23 | sample content only, no username, no home path, no hostname |
| `compare.png` | 2026-11-23 | sample content only, no username, no home path, no hostname |
| `collage.png` | 2026-11-23 | sample content only, no username, no home path, no hostname (shows only `/private/tmp/fotella-samples/Landscapes/fotella-collage.pdf`) |
| `macos-trash-undo.png` | 2026-11-23 | sample content only, no username, no home path, no hostname |
| `effect-apply.gif` | 2026-11-23 | sample content only, no username, no home path, no hostname |
| `compare-toggle.gif` | 2026-11-23 | sample content only, no username, no home path, no hostname |

## Not captured: small-thumbnail grid

A grid at a smaller thumbnail size still requires a manual capture. Scripted runs ignore the saved session (`session_of` in `crates/fotella-ui/src/gallery.rs` returns none for a scripted run), so a pre-seeded `thumbnail_size` is ignored and `--edit-script` has no zoom step.

## Sample images

Every image shown comes from `scripts/make-sample-photos.py`, run into `/tmp/fotella-samples`. Every pixel is procedurally generated, with no photographs, downloads, faces, or external text. Provenance is listed in `/tmp/fotella-samples/PROVENANCE.txt`.
