# Export and Metadata

Export writes a new file from the edited photo. The original and its sidecar are not touched. Evidence:
[docs/features.md](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/features.md#export-and-desktop-actions).

## Formats and dialogs

- **Export Picture to Folder (`File > Export Picture to Folder...`):** exports the open or selected photo as JPEG or
  PNG, with resize, JPEG quality, an optional watermark, and the metadata policy below.
- **Save As and Save a Copy (`File` menu):** write an edited copy of the photo open on the Edit screen. File > Save
  is disabled, because edits save to the sidecar as you make them and saving over the original is not offered.
- **Export Album (`File > Export Album`):** writes every photo in the library or album in one pass and reports each
  file. A failure on one photo does not stop the rest. The `--album-check` option exports the album twice without a
  window and fails if an export was ever indexed or exported again as a photo.
- **HTML page (`Folder > Export as HTML Page...`):** writes a new folder with `index.html`, a page per photo, a style
  sheet, images and thumbnails. You pick a title, an image size and a template (a thumbnail grid or a slideshow). The
  photos are the ones in the selection tray, or every photo the grid shows when the tray is empty.
- **Poster (`Create > Make a Poster...`):** splits one photo, with its edits, into 2x2, 3x3 or 4x4 JPEG tiles beside
  the photo. Nothing existing is replaced.

![The File menu with Save As, Save a Copy, Export Picture to Folder, Export Album (17) and Keep Metadata on Export checked](../../assets/screenshots/file-menu.png)

## Colour

Exported files embed an output ICC profile that describes the pixels written (test
`export_profile_describes_transformed_pixels` in `crates/fotella-export/src/lib.rs`). An untagged input is treated as
sRGB.

## Metadata

- `File > Keep Metadata on Export` is on by default. Kept metadata carries EXIF, XMP and IPTC together.
- `Edit > Mark to Strip Metadata` (`M`) overrides the toggle for one photo. A stripped export keeps the output profile
  and leaves out EXIF, XMP and IPTC.

## Desktop actions

- **E-Mail (`Cmd+E`, or the Email button in the bottom tray):** hands the selected photos to `Mail.app` on macOS or
  `xdg-email` on Linux. On Windows it opens an Explorer folder with the files.
- **Set as Desktop (`Create > Set as Desktop`):** makes the selected photo your desktop wallpaper on macOS and Linux
  GNOME.

Fotella has no web services. Upload and online album commands are drawn disabled.

Related pages: [Print and Collage](Print-and-Collage.md), [Files Fotella Writes](Files-Fotella-Writes.md).
