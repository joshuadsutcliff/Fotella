# Library and Albums

Open a folder with `fotella <folder>` or File > Add Folder to Library. The folder is scanned where it
lies and indexed in SQLite; nothing is copied. The index is a rebuildable cache and the sidecars hold the source of
truth. Evidence: [docs/features.md](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/features.md#library-and-catalogue).

## The window

![The library: folder rail with Colour Studies, Patterns and Landscapes, and the folder-grouped thumbnail grid](https://github.com/joshuadsutcliff/Fotella/blob/main/assets/screenshots/library.png?raw=true)

A menu bar, a toolbar, a folder rail beside a grid of thumbnails grouped by folder, and a status bar. Thumbnails are
generated on worker threads and stored in a packed cache keyed by path, modification time and size, so rescanning
unchanged files regenerates nothing. Right-click menus exist for thumbnails, folder headers and rail rows.

## What you can do

| Action | Where | Source |
|---|---|---|
| Search file names, captions, keywords and album titles | The toolbar search field; Cmd+F focuses it (a bound shortcut) | `crates/fotella-ui/src/gallery/shell.rs` (`on_input(Message::Search)`) |
| Star or hide a photo | Picture menu: Star, Hide | `crates/fotella-ui/src/gallery/meta.rs` |
| Filter to starred or hidden photos | View menu: Show Starred Only, Show Hidden Photos | `crates/fotella-ui/src/gallery/shell.rs` |
| Show only exact duplicates | The duplicate chip in the Filters column; disabled when no index is open | `crates/fotella-ui/src/gallery.rs:17096` (test) |
| Create a virtual album | File > New Album (Cmd+N); add photos with the toolbar's add-to-album button | `crates/fotella-ui/src/gallery/albums.rs`, `crates/fotella-app/src/albums.rs` |
| Browse by capture month | View > Timeline (Cmd+5) | `crates/fotella-ui/src/gallery/timeline.rs` |
| Play a slideshow | View > Slideshow (Cmd+4), or Play on a folder header | `crates/fotella-ui/src/gallery/slideshow.rs` |
| See and adjust a photo's facts | Picture > Picture Properties; Tools > Adjust Date and Time | `crates/fotella-ui/src/gallery/properties.rs` |
| Reveal in the file manager, open in an external editor | File menu | `crates/fotella-ui/src/gallery/commands.rs:427` |
| Cut, Copy and Paste photos between folders | Edit menu; the clipboard is Fotella's own, not the system clipboard | `crates/fotella-ui/src/gallery/clipboard.rs` |
| Delete to the system Trash, with Undo | File > Delete; macOS only | `crates/fotella-ui/src/gallery/desk.rs:90` |
| Open one photo without the library | `fotella <photo>` opens the folder with that photo selected and a chromeless viewer over it | `crates/fotella-app/src/main.rs:1` |

![The timeline over the sample library, with one capture-month bucket, 2026-11, holding 17 photos (every sample file carries its generation date)](https://github.com/joshuadsutcliff/Fotella/blob/main/assets/screenshots/timeline.png?raw=true)

![macOS only: Edit > Undo Delete (1 photo) is offered after a photo is moved to the Trash, and the status bar says so](https://github.com/joshuadsutcliff/Fotella/blob/main/assets/screenshots/macos-trash-undo.png?raw=true)

The shortcuts listed here are the Cmd bindings in `crates/fotella-ui/src/gallery/commands.rs`. Help > Keyboard
Shortcuts shows the bound set. What the Cmd bindings map to on Linux and Windows is unverified, because no keyboard
input has been tested in a window on either (a window opened once on Windows on 2026-11-02 and was not driven; none
has opened on Linux).

## Albums are virtual

An album is a grouping, not a folder. Membership is stored in each photo's folder sidecar under an `albums` key, and
an album's title and description are stored in one file, `fotella-albums.ini`, beside the catalog database. Photos
do not move when you add them to an album.

## Not built

Stars exist; keyboard ratings, colour labels, inline rename, sort and grouping controls, and rubber-band selection
are open (`docs/TODO.md`). People and Places are disabled in the interface because there is no face recognition and
geotags are not read.
