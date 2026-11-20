# Export and Metadata

Export writes a new file from the edited photo. The original and its sidecar are not touched. Evidence:
[docs/features.md](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/features.md#export-and-desktop-actions).

## Formats and dialogs

- **Export Picture to Folder dialog (`File > Export Picture to Folder...`):** Exports the open or selected photo with
  format choice (JPEG or PNG), resize dimensions, JPEG quality, optional watermark, and metadata policy.
- **Save As / Save a Copy:** Writes an edited copy of the active photo.
- **Export Album:** `File > Export Album` writes every photo in the library or album in one pass and reports each file.
  A failure on one photo does not stop the rest. The `--album-check` option exports the album twice without a window and
  fails if an export was ever indexed or exported again as a photo.
- **HTML Web Gallery (`Create > Web Page...`):** Generates a static HTML gallery from selected photos.
- **Poster (`Create > Make a Poster...`):** Generates poster output from selected photos.

## Colour

Exported files embed an output ICC profile that describes the pixels written (test
`crates/fotella-export/src/lib.rs:2668`, `export_profile_describes_transformed_pixels`). An untagged input is treated
as sRGB.

## Metadata

![The File menu, with Keep Metadata on Export checked, Export Picture to Folder and Export Album (17)](https://github.com/joshuadsutcliff/Fotella/blob/main/assets/screenshots/file-menu.png?raw=true)

- `File > Keep Metadata on Export` is on by default. Kept metadata carries EXIF, XMP, and IPTC together.
- `Edit > Mark to Strip Metadata` overrides the toggle for one photo. A stripped export keeps the output profile and
  omits EXIF, XMP, and IPTC.

## Desktop actions

- **E-Mail handoff:** `Cmd+E` and the bottom-tray Email button hand off selected exported photos to `Mail.app` on macOS,
  `xdg-email` on Linux, or an Explorer folder handoff on Windows.
- **Set as Desktop wallpaper:** Sets the selected photo as the desktop wallpaper on macOS and Linux GNOME.
- **Screenshot capture:** Global and menu screenshot capture (`Cmd+Option+Shift+S`, `Tools > Take Screenshot`) on
  macOS.
