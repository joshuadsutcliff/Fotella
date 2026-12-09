# Importing Photos

`File > Import From...`, `Cmd+M`, and the toolbar **Import** button open Guided Import when a library is open (the
normal case for `fotella <folder>`).

## What it supports

Guided Import reads the DCIM folder of a mounted volume: a card reader, or a camera that mounts as a drive. Cameras and
phones that the system exposes as mounted PTP or MTP folders (for example through GVFS on Linux) are found and imported
through the same DCIM path. Fotella has no USB protocol stack of its own.

## What it does

- Copies a shoot from the source into a folder of your library through a crash-recovery journal. Every intent is
  saved before the first byte is copied, and an interrupted import recovers from the journal on the next open
  (`crates/fotella-app/src/import.rs`, contract
  [docs/2026-11-03-phase-3-import-journal-and-importstate-contract.md](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/2026-11-03-phase-3-import-journal-and-importstate-contract.md)).
- Computes a content hash for each candidate and can skip photos already in the library (`Detect duplicates while
  importing`).
- Lets you pick single photos, set dated destination subfolder rules, and cancel while it runs.
- Offers to erase the source only after a verified copy, and only when the shoot is eligible (`Import`, `Import, then
  offer erase`, and `Erase verified sources`).

## Picasa library import

`File > Import Picasa Library...` copies Picasa metadata into Fotella's own data, with a preview, Apply and undo.
Fotella never writes `.picasa.ini`. See [Picasa Import](Picasa-Import.md).

## Add a single file

`File > Add File to Library...` (`Cmd+O`) adds one photo to the library.

Related pages: [Library and Albums](Library-and-Albums.md), [RAW Support](RAW-Support.md),
[Files Fotella Writes](Files-Fotella-Writes.md).
