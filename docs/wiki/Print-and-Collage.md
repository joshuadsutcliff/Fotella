# Print and Collage

`File > Print...` (`Cmd+P`), `File > Print Contact Sheet...` and `Create > Picture Collage...` are available when a
library is open. Output jobs run in the background and are listed under `Tools > Output Jobs...`.

## Targets

The output layer has three targets (`OutputTarget` in `crates/fotella-print/src/lib.rs`): a PDF file, a raster file
(JPEG or PNG), and a print spool. The first two write a file. The spool sends the job to a system printer through CUPS
on macOS and Linux (`crates/fotella-print/src/spool/unix.rs`) or GDI on Windows (`spool/windows.rs`). Printing was
verified with PDF output and virtual print queues, not with physical printers.

## Paper and layout

Paper sizes are Letter, Legal, Tabloid, A4, A3, 4x6, 5x7, 8x10 and custom sizes (`PaperSize` in
`crates/fotella-print/src/layout.rs`). Page templates are single, multi-up and contact sheet
(`File > Print Contact Sheet...`). Collage modes are grid, mosaic, frame mosaic and contact sheet (`CollageMode` in
`crates/fotella-print/src/collage.rs`).

![The Picture Collage dialog for four held photos: mode, paper, DPI, spacing and output path, with Export and Close](../../assets/screenshots/collage.png)

## Safety

A job records its intent in a journal before the spooler is called. An intent with no recorded outcome comes back as
`unknown` on the next open, and a retry needs your confirmation in the dialog, so Fotella does not resend a page by
itself (`crates/fotella-app/src/output_worker.rs`, contract
[docs/2026-11-06-phase-6a-print-contract.md](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/2026-11-06-phase-6a-print-contract.md)).

## Related exports

`Create > Make a Poster...` and `Folder > Export as HTML Page...` are on [Export and Metadata](Export-and-Metadata.md).
