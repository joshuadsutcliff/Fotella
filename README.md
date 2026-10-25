# fotella

A native, offline-first photo manager in Rust. Indexes folders in place, keeps edits non-destructive in
sidecars, and puts a fast virtualised thumbnail grid in front of the library. Mirrors the interface and
workflow of Picasa and modernises it: dark and OLED themes, a float colour-managed RAW pipeline, a built-in
video player, local face recognition, cloud drives, and an optional AI layer that is off by default.

Design: see the vault, `Areas/Work/Projects/Fotella/Design/`.

## Status

Scaffold only. No subsystem is implemented yet.

## Building

Build with `scripts/build-app.sh` (add `--release` for a release build). It builds the `fotella`
executable and the separate `fotella-raw-worker`, which alone links the LGPL rawler engine, places them
side by side, and fails unless both exist. A plain `cargo build -p fotella-app` is an app-only developer
build without RAW support; it says so at startup.
