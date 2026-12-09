# Library and Albums

Open a folder with `fotella <folder>` or `File > Add Folder to Library...`. Fotella scans the folder where it is and
indexes it in SQLite. Nothing is copied. A folder watcher updates the library when files change on disk. The index is a
cache that can be rebuilt, and the `.fotella.ini` sidecars hold the source of truth. Evidence:
[docs/features.md](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/features.md#library-and-catalogue).

## The window

![The library: folder rail with Colour Studies, Patterns and Landscapes, and the folder-grouped thumbnail grid](../../assets/screenshots/library.png)

The window has a menu bar, a toolbar with a **Date Filter** range slider and a search field, a folder rail beside a
folder-grouped thumbnail grid, and a status bar. The folder rail switches between **Tree View (`Cmd+Shift+T`)** and
**Flat List (`Cmd+Shift+L`)** and can sort folders. Thumbnails are made on worker threads into a packed cache and have
five caption modes: `None`, `Filename`, `Caption`, `Resolution` and `Tags`. Thumbnails, folder headers and rail rows
have right-click menus.

## What you can do

| Action | Where | Notes |
|---|---|---|
| Search file names, captions, keywords and album titles | Toolbar search field (`Cmd+F`) | Filters the grid as you type |
| Filter by capture date range | Toolbar **Date Filter** range slider | Uses each photo's capture date, including a date you set in Fotella |
| Switch rail view and folder sort | View menu: Tree View (`Cmd+Shift+T`), Flat List (`Cmd+Shift+L`), folder sorting | |
| Change thumbnail captions | View menu caption mode | 5 modes: `None`, `Filename`, `Caption`, `Resolution`, `Tags` |
| Rename or move photos | Rename (`F2`, `File > Rename...`), Picture > Batch Rename..., Edit > Revert Last Batch Rename, File > Move to New Folder... | Updates the index and sidecars |
| Star or hide a photo | Picture menu: Star, Hide | Stored in `.fotella.ini` |
| Filter to starred, hidden or duplicate photos | View menu (`Show Starred Only`, `Show Hidden Photos`) and the Filters row (`Duplicate`) | The duplicate filter needs an open index |
| Create or manage virtual albums | `File > New Album...` (`Cmd+N`), toolbar add-to-album button | Create, delete and orphan-token recovery |
| Import Picasa metadata | `File > Import Picasa Library...` | See [Picasa Import](Picasa-Import.md) |
| Browse by capture month | `View > Timeline` (`Cmd+5`) | See [Timeline](Timeline.md) |
| Play a slideshow | `View > Slideshow` (`Cmd+4`), or Play on a folder header | |
| See and change a photo's facts | `Picture > Picture Properties...`, `Tools > Adjust Date and Time...` | The date is stored in the sidecar. EXIF is not rewritten. |
| Show in the file manager, open in another editor | `File > Locate on Disk` (`Cmd+Enter`), `File > Open File(s) in an Editor` (`Cmd+Shift+O`) | |
| Cut, Copy and Paste photos | Edit menu | Fotella's own clipboard moves or duplicates files |
| Delete, with Undo | `File > Delete from Disk` (`Delete`) | macOS and Linux: system Trash, with Edit > Undo Delete. Windows: an Undo Delete copy plus a copy in the Recycle Bin. |
| Open one photo without the library | `fotella <photo>` | Opens the folder with the chromeless viewer over the photo |

![The Timeline panel over the library, with one entry: 2026-11, 17 photos](../../assets/screenshots/timeline.png)

![The Edit menu with Undo Delete (1 photo) after a photo was moved to the Trash](../../assets/screenshots/macos-trash-undo.png)

`Help > Keyboard Shortcuts` lists the bound shortcuts. The same list is on [Keyboard Shortcuts](Keyboard-Shortcuts.md).

## Albums are virtual

An album is a grouping, not a folder. Membership is stored in each photo's folder sidecar under an `albums` key, and
an album's title and description are stored in `fotella-albums.ini` beside the catalog database. Photos do not move
when you add them to an album.

## Not available in 1.1.0

The People and Places entries in the folder rail and the View menu are drawn disabled, and there is no cloud drive
view. See [Known Limits](Known-Limits.md) and [Roadmap](Roadmap.md).
