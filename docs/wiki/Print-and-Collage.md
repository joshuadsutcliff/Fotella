# Print and Collage

File > Print... (its Cmd+P accelerator is unbound) and Create > Picture Collage... are available when a library is open and the output engine is
configured (`crates/fotella-ui/src/gallery/commands.rs:379` and `:456`). Both run as output jobs, listed under
Tools > Output Jobs.

## Targets

The output layer defines three targets (`crates/fotella-print/src/lib.rs:30`): a PDF file, a raster file (JPEG or
PNG), and a print spool. The first two write a file. The spool submits to a system printer through CUPS on macOS and
Linux (`crates/fotella-print/src/spool/unix.rs`) or GDI on Windows (`spool/windows.rs`). **No spool path has been
checked against a real printer**; treat it as unverified.

## Paper and layout

Letter, Legal, Tabloid, A4, A3, 4x6, 5x7, 8x10 and custom sizes (`crates/fotella-print/src/layout.rs:17`). Page
templates are single, multi-up and contact sheet. Collage modes are grid, mosaic, frame mosaic and contact sheet
(`crates/fotella-print/src/collage.rs:33`).

![The collage settings panel for four held photos: mode, paper, DPI, spacing and output path, with Export and Close](https://github.com/joshuadsutcliff/Fotella/blob/main/assets/screenshots/collage.png?raw=true)

## Safety

Jobs journal their intent before the spooler is called. An intent with no resolved outcome returns as `unknown` on
the next open, and a retry needs the dialog's confirmation, so Fotella does not resend a page by itself
(`crates/fotella-app/src/output_worker.rs`, contract
[docs/2026-11-06-phase-6a-print-contract.md](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/2026-11-06-phase-6a-print-contract.md)).

## Not built

Poster, Gift CD and Order Prints menu items are drawn disabled. The final print layout set is an open council
decision (`docs/TODO.md:115`).
