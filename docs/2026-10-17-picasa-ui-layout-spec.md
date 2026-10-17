# Picasa UI layout spec

The authority for grainfold's interface. Derived from Google's own Picasa Getting Started Guide
(`picasa_user_guide.pdf`, 13 pages, fetched 2026-10-17) plus the feature surface recovered in the REA report
(`Areas/Work/Projects/PicasaRE/2026-10-15-Picasa-RE-and-Rust-Scope.md`, section on the library).

The point of matching Picasa is not nostalgia. Its layout is a solved information architecture: where the
folders are, where the tray is, where the tabs are. Users who knew Picasa should be able to use grainfold
without being taught, and a layout that matches the reference makes every test comparison meaningful.

## Window composition

Top to bottom, four bands. Everything below the bands is one of two screens, Library or Edit.

    +--------------------------------------------------------------+
    | menu bar: File  Edit  View  Tools  Help                       |
    +--------------------------------------------------------------+
    | toolbar: Import Slideshow Timeline Gift CD     [search    ]   |
    +---------------+----------------------------------------------+
    | folder list   |  lightbox (thumbnail grid, folder headers)     |
    | (collections) |                                                |
    |               |                                     [zoom - +] |
    +---------------+----------------------------------------------+
    | photo tray    |  Add to  Print  Email  Collage  BlogThis      |
    | Hold  Clear   |  Order  Export     Star  Rotate L  Rotate R   |
    +--------------------------------------------------------------+

### 1. Menu bar

`File`, `Edit`, `View`, `Tools`, `Help`. Drawn in-window, not native, so all three target platforms behave the
same. Minimum items that must work:

- File: New Album, Delete from Disk, Exit
- Edit: Undo, Redo
- View: Folder View, thumbnail size presets, Full Screen
- Tools: Folder Manager, Options
- Help: About

An item with no engine behind it is rendered disabled. It is never rendered enabled and then do nothing.

### 2. Toolbar

Left group, in this order: `Import`, `Slideshow`, `Timeline`, `Gift CD`. Right group: a search field, and
beside it the search helpers the guide describes: `Starred`, `Movies`, a date slider, `Uploaded`.

Search matches EXIF and camera data, keywords, album names, and captions, per the guide.

### 3. Folder list (left panel)

Width 220 pt, resizable, scrollable. Four collapsible collections, each with a header showing a count:

- **Folders**: the directories that actually contain photos, sorted by date, named as on disk.
- **Albums**: virtual groupings that exist only in grainfold, per the guide's distinction.
- **People**: named faces, once recognition exists.
- **Places**: geographic groupings.

Selecting a folder or album filters the lightbox. Selecting a collection header expands or collapses it.

### 4. Lightbox (main area)

A thumbnail grid grouped under folder or album headers, each header carrying the folder name, date and photo
count, per the guide. Persist the existing virtualised grid: only visible rows are built. The thumbnail size
slider sits at the bottom right of the lightbox.

Double-clicking a thumbnail opens the Edit screen. Arrow keys move the selection; the existing behaviour stays.

### 5. Photo tray and output bar (bottom)

The guide's model: a selection collects into the tray, and the output buttons act on the tray.

- Tray, bottom left, showing the held photos as small thumbnails.
- `Hold` keeps the current selection in the tray while more is selected. `Clear` empties it.
- Output buttons, right of the tray: `Add to`, `Print`, `Email`, `Collage`, `BlogThis!`, `Order`, `Export`.
- Selection actions: `Star`, `Rotate Left`, `Rotate Right`.

grainfold has no web services, so `Email`, `Collage`, `BlogThis!` and `Order` are present and disabled. They are
part of the layout and part of the visual comparison; they are not implemented and must not pretend to be.

`Export` and the rotate buttons are wired, since the engine exists.

## Edit screen

Replaces the body when a photo is opened. Not a modal: it is a screen, with a way back to the Library.

    +--------------------------------------------------------------+
    |  <  filmstrip of thumbnails for this album               >    |
    +--------------------------------------------+-----------------+
    |                                            | Basic Fixes     |
    |              the photo                     | Tuning          |
    |                                            | Effects         |
    |                                            |                 |
    |                                            | (tab content)   |
    +--------------------------------------------+-----------------+
    | caption bar: [show/hide] Make a caption!            [trash]   |
    +--------------------------------------------------------------+

- **Filmstrip** top, with arrows either side to move through the album, per the guide.
- **Right panel** 280 pt, with three tabs exactly as named in the guide.
- **Caption bar** under the photo: the show/hide control on the left, the caption text, the delete control right.
  Per the guide, captions are stored in the photo's metadata so they travel with the file.
- **Undo** and **Redo** controls, which the engine already supports and persist across restarts.

### Tab contents, in the guide's order

**Basic Fixes:** Crop, Straighten, Red Eye, I'm Feeling Lucky, Auto Contrast, Auto Color, Fill Light.

**Tuning:** Fill Light, Highlights, Shadows, Color Temperature sliders, plus the neutral colour dropper. The
guide also notes a one-click button beside the three lighting sliders.

**Effects:** Sharpen, Sepia, B&W, Warmify, Film Grain, Tint, Saturation, Soft Focus, Glow, Filtered B&W,
Focal B&W, Graduated Tint. Twelve, per the guide.

## Honesty rule

This is the constraint that matters most on this build.

The layout is being built ahead of the engine. Most Basic Fixes, Tuning and Effects controls have no
implementation yet. They are rendered **disabled**, with a reason on hover. A control that looks live and does
nothing is worse than an absent control, because it teaches the user that the app is broken rather than
incomplete, and it makes a test result ambiguous.

Wired today, and therefore enabled: exposure, rotate, undo, redo, export with metadata choice, strip marks,
album export, zoom, selection and navigation.

## Non-goals this round

- No theming work beyond keeping the existing dark surface.
- No web services.
- No new image maths. Building the controls is not building the engine.
