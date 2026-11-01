# Legacy UI layout spec

**Revised 2026-10-17 against real screen captures.** The first version of this document was written from
Google's legacy app's Getting Started Guide. That guide is a reasonable approximation and it is wrong in places. The
authority is now the legacy photo manager 3.9 itself: twenty captures of the running program at
the screenshots in the reverse-engineering dossier in the vault, taken from the legacy photo manager 3.9 under Wine on this host on 2026-10-17 and
indexed in `INDEX.md` there. Where this document and a capture disagree, the capture wins.

What the guide got wrong, recorded so nobody re-derives it: the menu bar is eight menus, not five. The toolbar
is navigation and filtering, not Slideshow, Timeline and Gift CD. The Edit screen's five tabs sit in the LEFT
sidebar, not the right, and the right side is the adjustment panel for whichever tool is open. The caption field
lives in the bottom status bar, not under the photo. Basic Fixes also contains Retouch, Text and Edit in Picnik.

The point of matching the legacy photo manager is not nostalgia. Its layout is a solved information architecture, and matching it
makes every test comparison meaningful.

The accepted desktop quality-of-life set and modern additions are recorded in [the 2026-10-26 spec](2026-10-26-desktop-quality-of-life-spec.md). This document remains the legacy photo manager 3.9 parity authority.

## Scale, alignment and sizing

Josh, 2026-10-17: "Look at the scale, alignment, and overall sizing of the legacy UI... Make sure they're
user-friendly and dynamic in scale, based on resolution and window sizing."

Measured from the captures at 2560 by 1440, which is the reference geometry. These are observations, not
guesses, and every one of them is a ratio rather than a fixed pixel count so it can scale.

**Corrected 2026-10-17.** The first version of this table was wrong twice, and both errors came from measuring
the wrong thing. The "menu bar plus toolbar" figure of 105 px was the height of the `library-toolbar.png` crop,
which begins at the top of the SCREEN and therefore includes the macOS menu bar and the window title bar. The
The legacy photo manager bands themselves are 19 px of menu bar and 39 px of toolbar, 58 in total. And the bottom band is 115 px
in total, not 115 px of facts strip: a thin facts strip of about 18 px over a tray row of about 95 px. Credit to
the implementing agent for catching both against the capture.

| Element | Measured at 2560x1440 | Ratio | Scaling rule |
|---|---|---|---|
| Left rail width | 245 px | 9.6 percent of width | max of 9.6 percent and 16.5 times body type, clamp 180 to 360 px |
| Menu bar height | 19 px | 1.35 percent of height | clamp 18 to 30 px |
| Toolbar height | 39 px | 3.1 percent of height | clamp 38 to 60 px |
| Folder header height | about 123 px | 8.7 percent of height | clamp 96 to 160 px, floored so its four lines fit |
| Bottom band, facts strip | about 18 px | 1.2 percent of height | clamp 18 to 26 px |
| Bottom band, tray row | about 95 px | 6.6 percent of height | clamp 72 to 124 px |
| Edit sidebar width | 282 px | 11 percent of width | clamp 240 to 420 px |
| Shared gutter | | 0.47 percent of width | clamp 8 to 16 px |
| Main canvas width | 2315 px | 90.4 percent of width | 100 percent minus the rail |

The menu bar and toolbar clamp floors were lowered to 18 px and 38 px so the clamp admits the measured 19 px
and 39 px heights at the reference. The measurement wins over the earlier 22 px and 40 px floors, which had
excluded the very numbers they were meant to bound.

Body type runs in four steps, 12 / 13 / 14 px at the three reference sizes and 16 px at 4K. Icons follow the
step at 16 / 16 / 20, and 24 at 4K.

Rules that follow from those numbers, and that a fixed layout gets wrong:

1. **One scale factor, computed once per resize.** Derive it from the shorter window dimension against the
   2560x1440 reference, then clamp it so the interface never collapses on a small window or turns cartoonish on
   a 6K display. Every band, row height, glyph and padding multiplies that factor. No element carries an
   independent magic number.
2. **Ratios before pixels.** A band is a share of the window, clamped, not a constant. The rail's 9.6 percent and
   the two bottom rows' 6.6 and 8.0 percent are the starting points.
3. **Typography scales with the factor, in steps.** Three or four discrete sizes, not continuous, so text stays
   crisp. Body, secondary, header, and the folder title.
4. **Alignment is a shared grid.** Left edges of the rail rows, the folder title, the first thumbnail column and
   the facts strip text all sit on one gutter. Vertical rhythm comes from one row unit.
5. **Nothing truncates silently.** Where a label does not fit, it ellipsises with the full text on hover.
6. **Test at three sizes, not one.** A small laptop window, the 2560x1440 reference, and a large display. A layout
   that only looks right at the capture size has not been made dynamic.

## Palette

Josh, 2026-10-17: "The palette should match the legacy photo manager."

The captures show a pale grey interface, not a dark one: a light grey canvas, white or very light grey panels, a
blue selection highlight, a muted blue strip, and green primary action buttons (Share). Sample the exact values
from the captures rather than approximating from this paragraph, and record the sampled hex values in the theme
module so they can be checked.

This supersedes the earlier dark-surface non-goal. A dark theme may return later as a user option; legacy parity
comes first.

## Button presentation

Josh, 2026-10-17: "Buttons should be icons by default, with text togglable in toolbar settings menu."

- Icons by default, matching the captures.
- A **toolbar settings menu** toggles text labels on and off, applied live.
- The same menu carries the filename-caption toggle.
- Both preferences persist across restarts.

## Library screen

Reading the outer frame, top to bottom.

### Menu bar

`File`  `Edit`  `View`  `Folder`  `Picture`  `Create`  `Tools`  `Help`

Right-aligned on the same row: `Sign in with Google Account`. fotella has no service, so this is omitted
rather than stubbed.

Per capture `library-toolbar.png`. Menu contents, from the menu captures:

- **File**: New Album, add and import commands, editor commands, save commands, disk actions, print and mail
  actions, Exit.
- **Edit**: Cut, Copy, Paste, effect copy and paste, text copy and paste, selection commands.
- **View**: Library View, thumbnail sizes, Edit View, properties, metadata categories, slideshow, timeline,
  search options, hidden pictures, colour management, display mode, thumbnail caption, folder view.
- **Folder**: folder and album commands.
- **Picture**: per-picture commands.
- **Create**: creation commands.
- **Tools**: Folder Manager, upload, people, viewer, screensaver, backup, batch, date, name tag, geotag,
  experimental, button configuration, Options.
- **Help**: help, shortcuts, forums, release notes, legal, update, About.

Anything without an engine is rendered **disabled**.

### Toolbar row

Per capture `library-toolbar.png`, left to right:

1. `Import` - dropdown
2. `Back` - dropdown
3. `Forward` - dropdown
4. `View` - dropdown
5. A large gap, then the `Filters` group
6. `Filters` star button, and up / down buttons
7. A horizontal slider
8. Search: magnifier button, then the search text field

There is no Slideshow, Timeline or Gift CD button in this row. The guide described an older arrangement.

### Left rail

Per capture `library-left-panel.png`. About 9 percent of the window width, full height, pale grey.

Header: `Folders (N)`, N being the count. Beneath it, the folders that contain photos, each with its own count,
sorted by date. Captures show a flat list of fourteen folders totalling 101 photos.

The guide's later collections (Albums, People, Places) follow beneath.

### Main canvas

A scrolling thumbnail canvas. Per captures `library-full.png` and `library-folder-header.png`:

Each folder gets a header row: folder icon, then the title in bold, then the date, then the folder's actions
(`Play`, `Slideshow`, `Star`, `Print`, `Share`), then a description prompt, then `Sync to Web`. Thumbnails
follow beneath in a uniform grid.

The palette is pale grey with a blue selection highlight, a muted blue strip, and green primary action buttons.
Selected thumbnails carry a blue outline.

### Bottom status bar

Per capture `library-photo-tray.png`. Full width, one row:

- Left: a small thumbnail of the selected photo, and the word `Selection`.
- Then the file path, as `Folder > filename.jpg`.
- Then the photo's date, its pixel dimensions, and its file size.
- Then a positional counter, `(1 of 24)`.
- Then a `Make a caption!` text field.
- Right: a view toggle, a zoom slider with minus and plus, then the icons for tag people, add location,
  favourite, and image info.

The guide's Photo Tray with Hold and Clear is not in this row in 3.9. That belongs to the older arrangement.

## Edit screen

Reached by double-clicking a thumbnail. It is a screen, with a way back, not a modal.

Per captures `edit-basic-fixes.png`, `edit-tuning.png`, `edit-effects.png`, `edit-filmstrip.png` and
`edit-caption.png`.

### Top navigation

Left: `Back to Library` with a left arrow, then the `Library` and `Import` tabs.
Right: a small icon, a green `Play` button, left and right navigation arrows, and four small preview thumbnails
showing states of the current photo.

### Left sidebar, about 11 percent of the window

The editing controls live HERE, not on the right. The measurement table above is the authority: 282 px at
the 2560 by 1440 reference, 11 percent of the width, clamped 240 to 420 px. An earlier "about 20 percent"
here was wrong against that table; the table wins.

At the top, five tabs as icons with labels, in a horizontal tab row. Three carry content; the last two are
The legacy photo manager's further effects pages and render disabled until their engines exist:

1. **Basic Fixes**
2. **Tuning**
3. **Effects**
4. **Effects 2**, drawn disabled
5. **Effects 3**, drawn disabled

Five, not three: the captures and the Edit screen implementation both show five icon tabs, so five wins over
the earlier count of three.

Below the tab row, the open tab's content. Undo and Redo sit at the bottom of the tab. At the very bottom of the
sidebar is a histogram box with camera information, showing `No EXIF data available.` when there is none.

**Basic Fixes**, in capture order: Crop, Straighten, Redeye, I'm Feeling Lucky, Auto Contrast, Auto Color,
Retouch, Text, Edit in Picnik, Fill Light (a slider), then Undo and Redo.

**Tuning**: Fill Light, Highlights, Shadows, Color Temperature, and the neutral colour picker.

**Effects**: a three-column grid of twelve named effect tiles, each showing a preview of the current photo with
the effect applied and the name beneath. In capture order: Sharpen, Sepia, B&W, Warmify, Film Grain, Tint,
Saturation, Soft Focus, Glow, Filtered B&W, Focal B&W, Graduated Tint.

### Centre

The photo, on a flat grey field, with a thin border and a title bar above it naming the photo.

### Right side

Empty grey until a tool is chosen; then it holds that tool's adjustment controls.

### Bottom

The same status bar as the Library, with the `Make a caption!` field in it.

## Honesty rule

Controls with an engine are enabled; controls whose engine is not yet built render **disabled** with a reason on
hover. A control that looks live and does nothing is worse
than a missing one: it teaches the user that the app is broken rather than unfinished, and it makes a test
ambiguous.

Wired today and therefore enabled: exposure, rotate, undo, redo, export with the metadata choice, strip marks,
album export, zoom, selection, navigation, and folder filtering. On the Edit screen, Crop and Straighten are live
interactive tools. Fill Light, Highlights, Shadows, Color Temperature, and the neutral colour picker drive real
ops. All twelve Effects tiles have real ops: Sharpen, Sepia, B&W, Warmify, Film Grain, Tint, Saturation, Soft
Focus, Glow, Filtered B&W, Focal B&W, and Graduated Tint. The earlier list incorrectly marked these edit controls
as unbuilt. The script's printed control report lists Crop and Straighten as unavailable while the interface
shows them enabled; correct the script output while preserving the rule that incomplete controls render disabled
with a reason.

## Non-goals

- No web services, no Google account, no Picnik.
- No new image maths. Building a control is not building the engine.
- The light legacy palette is the default and remains the parity reference. An option to follow system appearance is approved and scheduled after the first increment.
