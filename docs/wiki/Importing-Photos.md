# Importing Photos

`File > Import From...`, `Cmd+M`, and the toolbar **Import** button open Guided Import when a persisted library is
open (the normal case for `fotella <folder>`).

## What it supports

Guided Import supports mounted-volume DCIM folders: a card reader or a camera that mounts as a drive. Direct PTP and
MTP connections from cameras and phones are planned for [1.0.1](Roadmap.md).

## What it does

- Copies a shoot from the source into a folder of your library through a durable crash-recovery journal. Every intent is
  durable before the first byte is copied, and an interrupted import recovers from the journal on the next open
  (`crates/fotella-app/src/import.rs`, contract
  [docs/2026-11-03-phase-3-import-journal-and-importstate-contract.md](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/2026-11-03-phase-3-import-journal-and-importstate-contract.md)).
- Computes a content hash for each candidate and supports content-based duplicate detection (`Detect duplicates while
  importing`) to skip photos already in the library.
- Supports per-photo selection, dated destination subfolder rules, and cancellable progress.
- Offers to erase the source only after a verified copy and only when the shoot is eligible (`Import`, `Import, then
  offer erase`, and `Erase verified sources`).

## Picasa library import

Fotella reads `.picasa.ini` files as a one-way courtesy source for metadata and filter seeding, and offers
`File > Import Picasa Library...` with preview, apply, and undo. Fotella never writes `.picasa.ini`.

## Add a single file

`File > Add File to Library...` (`Cmd+O`) adds one photo path to the library.
