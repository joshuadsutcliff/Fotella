# Library and Albums

Open a folder with `fotella <folder>` or `File > Add Folder to Library`. The folder is scanned where it lies and
indexed in SQLite; nothing is copied. A live filesystem folder watcher (`watcher_wiring`) updates the library when
files change on disk. The index is a rebuildable cache and the `.fotella.ini` sidecars hold the source of truth.
Evidence: [docs/features.md](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/features.md#library-and-catalogue).

## The window

![The library: folder rail with Colour Studies, Patterns and Landscapes, and the folder-grouped thumbnail grid](https://github.com/joshuadsutcliff/Fotella/blob/main/assets/screenshots/library.png?raw=true)

A menu bar, a toolbar (with a **Date Filter** range slider over effective capture dates and **Import** button), a folder
rail beside a folder-grouped thumbnail grid, and a status bar. The folder rail switches between **Tree View
(`Cmd+Shift+T`)** and **Flat List (`Cmd+Shift+L`)** with folder sorting. Thumbnails are generated on worker threads into
a packed cache keyed by path, modification time, and size, and support 5 caption modes (`None`, `Filename`, `Caption`,
`Resolution`, `Tags`). Right-click menus exist for thumbnails, folder headers, and rail rows.

## What you can do

| Action | Where | Notes |
|---|---|---|
| Search file names, captions, keywords, and album titles | Toolbar search field (`Cmd+F`) | Filters the grid live |
| Filter by capture date range | Toolbar **Date Filter** range slider | Filters over effective capture dates |
| Switch rail view and folder sort | View menu: Tree View (`Cmd+Shift+T`), Flat List (`Cmd+Shift+L`), folder sorting | Preserves folder hierarchy or flat list |
| Change thumbnail captions | Toolbar/View caption mode selector | 5 modes: `None`, `Filename`, `Caption`, `Resolution`, `Tags` |
| Rename or move photos | Inline rename (`F2`, `File > Rename...`), Batch Rename, Revert Last Batch Rename, Move to New Folder | Updates index and sidecars |
| Star or hide a photo | Picture menu: Star, Hide | Stored in `.fotella.ini` |
| Filter to starred, hidden, or duplicate photos | View menu (`Show Starred Only`, `Show Hidden Photos`) and Filters column (`Duplicate` chip) | Duplicate chip disabled when no index is open |
| Create or manage virtual albums | `File > New Album` (`Cmd+N`), toolbar add-to-album button | Create, delete, and orphan-token recovery |
| Import Picasa library metadata | `File > Import Picasa Library...` (preview, apply, undo) | Plus one-way `.picasa.ini` courtesy metadata/filter seeding |
| Browse by capture month | `View > Timeline` (`Cmd+5`) | Newest month first, undated last |
| Play a slideshow | `View > Slideshow` (`Cmd+4`), or Play on a folder header | Full-screen or windowed |
| See and adjust a photo's facts | `Picture > Picture Properties`; `Tools > Adjust Date and Time` | Sidecar capture-date override (EXIF untouched) |
| Reveal in file manager, open externally | File menu | Opens Finder / Explorer / file manager |
| Cut, Copy, and Paste photos | Edit menu (`crates/fotella-ui/src/gallery/clipboard.rs`) | Fotella's own clipboard moves or duplicates files |
| Delete to system Trash, with Undo | `File > Delete` | **macOS and Linux** (home Trash) with durable journaled Undo Delete; Windows refuses Delete without unlinking in 1.0.0 |
| Open one photo without the library | `fotella <photo>` (`crates/fotella-app/src/main.rs`) | Opens folder with chromeless viewer over the photo |

![The timeline over the sample library, with one capture-month bucket, 2026-11, holding 17 photos (every sample file carries its generation date)](https://github.com/joshuadsutcliff/Fotella/blob/main/assets/screenshots/timeline.png?raw=true)

![Edit menu showing Undo Delete (1 photo) after moving a photo to Trash](https://github.com/joshuadsutcliff/Fotella/blob/main/assets/screenshots/macos-trash-undo.png?raw=true)

`Help > Keyboard Shortcuts` lists the bound shortcuts (`Cmd+O`, `Cmd+P`, `Cmd+M`, `Cmd+E`, `Cmd+Shift+T`, `Cmd+Shift+L`,
`Cmd+Shift+H`, `Cmd+Shift+V`, `F2`, and more). Round 5 `S07b` automated input tests ran on macOS, Windows, and Linux
(`ad8216e`).

## Albums are virtual

An album is a grouping, not a folder. Membership is stored in each photo's folder sidecar under an `albums` key, and
an album's title and description are stored in `fotella-albums.ini` beside the catalog database, with create, delete,
and orphan-token recovery. Photos do not move when you add them to an album.

## Planned for 1.0.1

Keyboard ratings, colour labels and flags, People (face recognition), Places (GPS maps), Cloud drives, and Windows
Delete to Recycle Bin parity are planned for [1.0.1](Roadmap.md). Stars work today through menus and toolbar controls.
