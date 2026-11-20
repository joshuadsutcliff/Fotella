# Print and Collage

`File > Print...` (`Cmd+P`), `File > Print Contact Sheet...`, and `Create > Picture Collage...` are available when a
library is open and the output engine is configured (`crates/fotella-ui/src/gallery/commands.rs:379` and `:456`).
Output jobs run asynchronously and are listed under `Tools > Output Jobs`.

## Targets

The output layer defines three targets (`crates/fotella-print/src/lib.rs:30`): a PDF file, a raster file (JPEG or
PNG), and a print spool. The first two write a file. The spool submits to a system printer through CUPS on macOS and
Linux (`crates/fotella-print/src/spool/unix.rs`) or GDI on Windows (`spool/windows.rs`). System printer spooling is
verified against hold/virtual queues and PDF output, not physical printer hardware.

## Paper and layout

Letter, Legal, Tabloid, A4, A3, 4x6, 5x7, 8x10, and custom sizes (`crates/fotella-print/src/layout.rs:17`). Page
templates are single, multi-up, and contact sheet (`File > Print Contact Sheet...`). Collage modes are grid, mosaic,
frame mosaic, and contact sheet (`crates/fotella-print/src/collage.rs:33`).

![The collage settings panel for four held photos: mode, paper, DPI, spacing and output path, with Export and Close](https://github.com/joshuadsutcliff/Fotella/blob/main/assets/screenshots/collage.png?raw=true)

## Safety

Jobs journal their intent before the spooler is called. An intent with no resolved outcome returns as `unknown` on
the next open, and a retry needs the dialog's confirmation, so Fotella does not resend a page by itself
(`crates/fotella-app/src/output_worker.rs`, contract
[docs/2026-11-06-phase-6a-print-contract.md](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/2026-11-06-phase-6a-print-contract.md)).

## Related Create exports

`Create > Make a Poster...` and `Create > Web Page...` (HTML Web Gallery) also ship in v1.0.0; see
[Export and Metadata](Export-and-Metadata.md).
