Vendored AppImage runtime (type2-runtime), x86_64
=================================================

File:      runtime-x86_64
SHA-256:   617aa77314d57c8b8e4fae9c3f0b35af7b30d5529cb69e98f64f92510ed98a46
Size:      944632 bytes
Pin file:  runtime-x86_64.sha256 (two lines: the sha256sum line and "size <bytes>")

Provenance
  Repository: https://github.com/AppImage/type2-runtime
  Commit:     fedfad51acc2860b2916a1eef32ba4a500ff31ef (also embedded in the
              binary as a string)
  Release:    "continuous", asset runtime-x86_64, fetched 2026-11-08

Why it is vendored
  The "continuous" release is a mutable tag: its asset is replaced on every
  upstream build. appimagetool fetches the latest runtime unless it is given
  --runtime-file. To make every Fotella AppImage carry the same, reviewed
  runtime, build-appimage.sh checks this file against the pin and passes it to
  appimagetool with --runtime-file, then checks that the first 944632 bytes of
  the built AppImage hash to the same pin.

Licences
  The runtime is MIT (Copyright (c) 2004-23 probonopd) and statically links
  libfuse (LGPL-2.1), squashfuse, musl, zstd, zlib and mimalloc. The notices,
  the corresponding source assets and the relink steps ship with every
  AppImage in usr/share/doc/fotella/RUNTIME-SOURCE-AND-RELINK.txt. The
  source assets are produced by packaging/linux/stage-runtime-source.sh.
