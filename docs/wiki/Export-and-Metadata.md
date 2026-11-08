# Export and Metadata

Export writes a new file from the edited photo. The original and its sidecar are not touched. Evidence:
[docs/features.md](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/features.md#export).

## Formats

JPEG or PNG (`crates/fotella-export/src/lib.rs:59`). Tests decode the written files and compare pixels
(`lib.rs:2294` for PNG, `:2576` for JPEG).

## Colour

The exported file embeds an output profile that describes the pixels written (test `lib.rs:2668`,
`export_profile_describes_transformed_pixels`). An untagged input is treated as sRGB.

## Metadata

![The File menu, with Keep Metadata on Export checked, Export Picture to Folder and Export Album (17)](https://github.com/joshuadsutcliff/Fotella/blob/main/assets/screenshots/file-menu.png?raw=true)

- File > **Keep Metadata on Export** is on by default. Kept metadata carries EXIF, XMP and IPTC together
  (test `lib.rs:2311`).
- Edit > **Mark to Strip Metadata** overrides the toggle for one photo. A stripped export keeps the output profile
  and omits EXIF, XMP and IPTC (test `lib.rs:2394`). The mark is stored durably (review
  `docs/reviews/2026-10-17-round7-icc-iptc-and-durable-strip-marks.md`).
- There is no export dialog. File > Export Picture to Folder exports the open or selected photo.

## Export Album

File > Export Album (count) writes every photo in the library in one pass and reports each file. A failure on one photo
does not stop the rest (test `crates/fotella-ui/src/edit.rs:817`). The `--album-check` option exports the whole
album twice without a window and fails if an export was ever indexed or exported again as a photo
(`crates/fotella-app/src/main.rs:1`).
