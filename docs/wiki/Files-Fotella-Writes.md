# Files Fotella Writes

Fotella keeps most of its working data out of your photo folders. In a photo folder it writes a root marker, a sidecar
with its lock and transient save files, and the export output you ask for. This page lists the places it writes.

## Inside a photo folder

| File | Written when | Holds | Source |
|---|---|---|---|
| `.fotella.ini` | You edit a photo, or set a star, caption, keyword, hidden mark, album membership, or capture-date override | Per-photo edit records and metadata, as a lossless INI. Unknown keys and sections ride through byte for byte. Each save reads the current store, applies one record change, publishes durably, and leaves every other file untouched. | `crates/fotella-app/src/sidecar.rs` |
| `.fotella.ini.lock` | The first save of `.fotella.ini` | The advisory lock for the sidecar. It stays after the first write. | `crates/fotella-app/src/sidecar.rs` (`LOCK_SUFFIX`) |
| `.fotella.ini.<host>.<pid>-<n>.tmp` | Any save of `.fotella.ini` | A transient save file, normally renamed over `.fotella.ini`. It can survive a crash, and a later save cleans it up. | `crates/fotella-app/src/sidecar.rs` |
| `fotella-exports/` | You export a picture or an album to the default folder | The export output folder. It holds a `.fotella-exports` marker. | `crates/fotella-export/src/lib.rs` |
| `.fotella-root` | You open a folder or add it to the library | A two-line marker, `fotella-root v1` and a token, that identifies a library root | `crates/fotella-catalog/src/library.rs` |

Other exports go where their dialog says. Poster tiles are written beside the photo, and an HTML page is written to the
folder you pick ([Export and Metadata](Export-and-Metadata.md)).

Fotella reads `.picasa.ini` as a one-way source (File > Import Picasa Library... and metadata and filter seeding) and
never opens that file for writing ([Picasa Import](Picasa-Import.md)).

## In the user cache folder

The folder is `$XDG_CACHE_HOME/fotella` if set, otherwise `%LOCALAPPDATA%\fotella` on Windows,
`~/Library/Caches/fotella` on macOS, and `~/.cache/fotella` elsewhere (`crates/fotella-app/src/main.rs`).

| File | Holds |
|---|---|
| `library.sqlite` | The index. It is a cache that can be rebuilt. The sidecars hold the source of truth. |
| `thumbs-*` | The packed thumbnail cache. |
| `fotella-albums.ini` | Album titles and descriptions, beside the catalog database. |
| `output-journal.fojl` | The print and collage job journal. |
| `presentation.ini.migrated` | An older `presentation.ini` after it was read once and moved into the settings file. Only present if an older build wrote one. |

## In the user config folder

Settings are one `settings.json` that holds performance (decode threads, thumbnail memory budget, compute backend),
presentation (button labels, file-name captions, theme, reduce motion, File Types filter, Setup Wizard state), and
session (window, folder and view for the next launch). On Windows it is under `%APPDATA%\Fotella` and on macOS under
`~/Library/Application Support/Fotella`. On Linux it is `$XDG_CONFIG_HOME/fotella/settings.json`, or
`~/.config/fotella/settings.json` when that is unset.

Two more files sit beside it:

- `theme.toml`, your own colours. Fotella reads it and never writes it ([Themes](Themes.md)).
- `update-state.json`, the time of the last update check, so the launch check runs once a day
  (`crates/fotella-ui/src/update.rs`, `STATE_FILE`).

## In the machine state folder

Machine-local state holds the instance lock, the move journal and the Delete journal for Undo Delete. On Windows it is
`%LOCALAPPDATA%\Fotella\state`, on macOS `~/Library/Application Support/Fotella`, and on Linux
`${XDG_STATE_HOME:-~/.local/state}/fotella` (`crates/fotella-core/src/state.rs`). On Windows the Undo Delete copy of a
deleted photo is kept under `%LOCALAPPDATA%\Fotella` (`crates/fotella-ui/src/gallery/desk.rs`).

## In the system temp folder

An update download goes into a new private folder named `fotella-update-dl-*` in the system temp folder. Fotella
checks the download's signature there before it installs it (`crates/fotella-update/src/apply.rs`,
`DOWNLOAD_DIR_PREFIX`).

`--index`, `--thumbs`, `--settings` and `--prefs` override these locations ([Command Line](Command-Line.md)).

## Commands that move, rename or remove an original

Editing never does. These commands do, only when you run them:

- **Delete from Disk** on macOS and Linux moves the photo to the system Trash and writes a journal for Undo Delete. On
  Windows it keeps an Undo Delete copy and sends a copy to the Recycle Bin.
- **Rename (`F2`, `File > Rename...`)** and **Batch Rename** (with **Revert Last Batch Rename**) rename the file and
  update the sidecar and index keys.
- **Move to New Folder** and **Cut, then Paste** move a photo into the target folder. **Copy, then Paste** duplicates
  it.
- **Import** copies from a source into a library folder through a crash-recovery journal. The optional erase removes
  sources only after a verified copy ([Importing Photos](Importing-Photos.md)).

## Network

The update check is the only network use. It reads the signed update feed once a day at launch, and when you choose
Help > Check for Updates. You can switch the launch check off ([Updates](Updates.md)). E-Mail hands photos to your
local mail client.
