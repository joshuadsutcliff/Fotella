# Importing Photos

File > Import From... opens Guided Import. Its Cmd+M accelerator is printed in the menu but unbound, so only the
menu item runs it. It is available when a persisted library is open, which is the normal case
for `fotella <folder>`.

The Import button on the toolbar is drawn disabled and says there is no import engine; it is out of date. Use File > Import From... instead.

## What it supports

Guided Import supports mounted-volume DCIM folders: a card reader or a camera that mounts as a drive. Direct PTP and
MTP connections are reported as unsupported in 1.0 (the panel says so:
`crates/fotella-ui/src/gallery/shell.rs:321`).

## What it does

- Copies a shoot from the source into a folder of your library through a journal. Every intent is durable before
  the first byte is copied, and a crash is recovered from the journal on the next open
  (`crates/fotella-app/src/import.rs`, contract
  [docs/2026-11-03-phase-3-import-journal-and-importstate-contract.md](https://github.com/joshuadsutcliff/Fotella/blob/main/docs/2026-11-03-phase-3-import-journal-and-importstate-contract.md)).
- Records a content hash for each copied file. Skipping photos already in the library is not wired yet.
- Offers to erase the source only when the copy is verified and the shoot is eligible. The panel has two buttons,
  Import and Import, then offer erase, and a separate Erase verified sources step
  (`crates/fotella-app/src/library_ui.rs:612`, `:628`). If erase is not offered, the panel states why.

## Add a single file

File > Add File to Library... (the Cmd+O accelerator is unbound) adds one photo path to the library (`pick_add_file`,
`crates/fotella-app/src/library_ui.rs:552`).

## Verified at this head

I read the source and the panel text. I did not run an import against a real card for this page; the import engine
has its own tests in `crates/fotella-app`, and a hardware card read is unverified.
