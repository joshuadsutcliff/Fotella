# Files Fotella Writes

Fotella keeps its working data out of your photo folders, with these exceptions: a root marker, a sidecar and its transient save file, and the
export folder and files you ask for. This page lists every place it writes, from the source at this head.

## Inside a photo folder

| File | Written when | Holds | Source |
|---|---|---|---|
| `.fotella.ini` | You edit a photo, or set a star, caption, keyword, hidden mark, album membership or capture-date override | Per-photo edit records and metadata, as a lossless INI. Unknown keys and sections ride through byte for byte. Each save reads the current store, applies one record change, publishes durably, and leaves every other file untouched. | `crates/fotella-app/src/sidecar.rs:37`; test `crates/fotella-app/src/edits.rs:1053` |
| `fotella-exports/` | You export a picture or an album | The export output folder. It holds a `.fotella-exports` marker. | `crates/fotella-export/src/lib.rs:47,407` |
| `.fotella.ini.<pid>-<n>.tmp` | Any save of `.fotella.ini` | A transient save file, normally renamed over `.fotella.ini`. It can survive a crash. | `crates/fotella-app/src/sidecar.rs:110,163` |
| `.fotella-root` | You open a folder or add it to the library | A two-line marker, `fotella-root v1` and a token, that identifies a library root | `crates/fotella-catalog/src/library.rs:30` |

Fotella reads a legacy photo manager's per-folder INI as a courtesy source and only reads it; it never opens that
file for write (`crates/fotella-app/src/metadata.rs`).

## In the user cache directory

The directory is `$XDG_CACHE_HOME/fotella` if set, otherwise `%LOCALAPPDATA%\fotella` on Windows,
`~/Library/Caches/fotella` on macOS and `~/.cache/fotella` elsewhere (`crates/fotella-app/src/main.rs:846`).

| File | Holds |
|---|---|
| `library.sqlite` | The index. A rebuildable cache; the sidecars hold the source of truth. |
| `thumbs-*` | The packed thumbnail cache. |
| `fotella-albums.ini` | Album titles and descriptions (beside the catalog database). |
| `output-journal.fojl` | The print and collage job journal. |
| `presentation.ini.migrated` | An older `presentation.ini` after it was read once and migrated into the settings file (`crates/fotella-ui/src/prefs.rs:92-96`). Only present if an older build wrote one. |

Settings are one `settings.json` that holds three groups: performance (decode threads, thumbnail memory budget,
compute backend), presentation (button labels, file-name captions, theme, reduce motion) and session (window,
folder and view for the next launch) (`crates/fotella-ui/src/prefs.rs:58-130`). On Windows it is under
`%APPDATA%\Fotella` and on macOS under `~/Library/Application Support/Fotella`
(`crates/fotella-core/src/performance.rs:330`). On Linux it is `$XDG_CONFIG_HOME/fotella/settings.json`, or `~/.config/fotella/settings.json` when that is unset (`crates/fotella-core/src/performance.rs:345-355`). `theme.toml` sits beside it.

`--index`, `--thumbs`, `--settings` and `--prefs` override these locations. Screenshot runs use them to stay under
`/tmp`.

## Commands that move or remove an original

Editing never does. These commands do, only when you run them:

- **Delete** moves the photo to the system Trash and Undo puts it back. macOS only
  (`crates/fotella-ui/src/gallery/desk.rs:90`).
- **Cut, then Paste** moves a photo into the selected photo's folder (`crates/fotella-ui/src/gallery/clipboard.rs:84`).
  Copy then Paste duplicates it.
- **Import** copies from a source into a library folder. The optional erase removes sources only after a verified
  copy ([Importing Photos](Importing-Photos.md)).

## Network

None of the above leaves the machine. See the [FAQ](FAQ.md) for the scope of the network search.
