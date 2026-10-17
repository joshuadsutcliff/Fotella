# Picasa UI layout spec

**Revised 2026-10-17 against real screen captures.** The first version of this document was written from
Google's Picasa Getting Started Guide. That guide is a reasonable approximation and it is wrong in places. The
authority is now Picasa 3.9 itself: twenty captures of the running program at
`Areas/Work/Projects/PicasaRE/screenshots/`, taken from Picasa 3.9 under Wine on this host on 2026-10-17 and
indexed in `INDEX.md` there. Where this document and a capture disagree, the capture wins.

What the guide got wrong, recorded so nobody re-derives it: the menu bar is eight menus, not five. The toolbar
is navigation and filtering, not Slideshow, Timeline and Gift CD. The Edit screen's three tabs sit in the LEFT
sidebar, not the right, and the right side is the adjustment panel for whichever tool is open. The caption field
lives in the bottom status bar, not under the photo. Basic Fixes also contains Retouch, Text and Edit in Picnik.

The point of matching Picasa is not nostalgia. Its layout is a solved information architecture, and matching it
makes every test comparison meaningful.

## Library screen

Reading the outer frame, top to bottom.

### Menu bar

`File`  `Edit`  `View`  `Folder`  `Picture`  `Create`  `Tools`  `Help`

Right-aligned on the same row: `Sign in with Google Account`. grainfold has no service, so this is omitted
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

### Left sidebar, about 20 percent of the window

The editing controls live HERE, not on the right.

At the top, three tabs as icons with labels, in a horizontal tab row:

1. **Basic Fixes**
2. **Tuning**
3. **Effects**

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

The layout is being built ahead of the engine, so most Basic Fixes, Tuning and Effects controls have nothing
behind them. They render **disabled** with a reason on hover. A control that looks live and does nothing is worse
than a missing one: it teaches the user that the app is broken rather than unfinished, and it makes a test
ambiguous.

Wired today and therefore enabled: exposure, rotate, undo, redo, export with the metadata choice, strip marks,
album export, zoom, selection, navigation, folder filtering.

## Non-goals

- No web services, no Google account, no Picnik.
- No new image maths. Building a control is not building the engine.
- No theming beyond the existing dark surface.
