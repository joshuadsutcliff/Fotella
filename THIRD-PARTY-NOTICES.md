# Third-party notices

This file records code adapted from other projects, the licence elected for
each source, the source-to-destination mapping, and behaviour that was read for
provenance without copying code. [claude-code 2026-11-01]

## Rules for anything taken from the five ArtCraft repositories

Source: inventory `Areas/Work/Projects/Fotella/Prep/2026-11-01-Source-Readings-Artcraft-and-Face-Models.md`, line 33.

- The sources are dual-licensed MIT OR Apache-2.0. Choose one per source and
  record the choice in this file.
- Under MIT, keep the copyright and permission notice with copied or adapted
  code. The sources carry no per-file SPDX headers, so the attribution lives
  here, in Fotella's own third-party notice file.
- Under Apache-2.0, ship the licence text, carry the relevant `NOTICE`
  attributions (section 4(d)) and mark modified files (section 4(b)).
- Keep a source-to-destination record even for small copied functions.
- Take nothing from `docs/brand/`. The ArtCraft name, wordmark and logos are
  excluded from the licence.

## ADAPTED CODE

| Source | Pinned commit | Source path and lines | What was taken | Destination | Licence elected |
|---|---|---|---|---|---|
| `storytold/craft-libs` | `f3b62ec61f45534392376492fc5ad33047375205` | `crates/print/src/lib.rs:306-407` (inventory row B26) | The discovery approach as it exists in the destination: listing destinations through `lpstat -e` and the default through `lpstat -d` (`platform_capability.rs:1105`), and the missing-client case with its "install the CUPS client tools (lpstat)" guidance (`:1037`, `:1057`). The source's other behaviours (`-l -p -d`, the forced `LC_ALL=C`/`LANG=C` environment, the driverless non-zero tolerance) were NOT taken. Source text read by the notice writer from an extracted copy of `crates/print/src/lib.rs` at f3b62ec; the code was written after that source's design, not transplanted line by line, and is attributed here conservatively. | `crates/fotella-core/src/platform_capability.rs:593-1254` (printing section; attribution comment at `:595-599`) | MIT |

Unlike the source, Fotella never folds a failed `lpstat -e` or `EnumPrinters`
call into an empty destination list (comment at `platform_capability.rs:597-598`).

### Licence text for the elected MIT choice

Quoted verbatim from `craft-libs` `LICENSE-MIT` (reference copy
`target/p1-round/refs/craft-libs-LICENSE-MIT`):

```
MIT License

Copyright (c) 2026 ArtCraft Team and the craft-libs contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## BEHAVIOUR REFERENCE

No code was copied from these. They are recorded for provenance: Fotella read
them to learn behaviour or a failure mode and wrote its own code.

| Source | Pinned commit | Source path and lines (inventory row) | Destination |
|---|---|---|---|
| `storytold/craft-libs` | `c5a1cbfb` | `crates/print/src/lib.rs:365-442` and `:489-571`; `windows.rs:1-11` and `:57-118` (row C20) | `crates/fotella-core/src/platform_capability.rs:593-1254` |
| `storytold/pdfcraft` | `41652972` | `crates/automation/src/printing.rs:88-103` (the failure mode avoided: an empty list for both a healthy spooler with no printers and a discovery failure) | `crates/fotella-core/src/platform_capability.rs:593-1254` |
| `storytold/lightcraft` | `5a09d075` | `apps/lightcraft/src/screen_profile.rs:9-19`, `apps/lightcraft/src/colord.rs:1-12` and `docs/display-profiles.md` (row B18) | `crates/fotella-image/src/display.rs:1093-1148` and the `wcs` module from `:1150` |
| `storytold/lightcraft` | `5a09d075` | `crates/engine/src/memory.rs:4-7`, `:25-59` and `:116-147` (row B21) | `crates/fotella-image/src/raw/isolated.rs:813-918` and `src/peak_rss.rs:51-80` |
| `storytold/effectcraft` | `720c6711` | `crates/engine/src/system/sysinfo.rs:106-161` (row D9) | `crates/fotella-image/src/raw/isolated.rs:813-918` and `src/peak_rss.rs:51-80` |

All paths and line ranges in this section are as given by the inventory
(per inventory rows B18, B21, C20, D9, not re-read in this round).

## DEPENDENCIES WITH A SIGNED-OFF NOTICE

Contract section 16 of `docs/2026-11-03-phase-3-import-journal-and-importstate-contract.md`.

| Crate | Version | Licence | Use |
|---|---|---|---|
| `rfd` | 0.17.2, default features, no `gtk3` | MIT, `Copyright (c) 2022 Bartłomiej Maryńczak`; the permission notice is the one under "Licence text for the elected MIT choice" above | The native file and folder pickers, `crates/fotella-app` |
| `notify` | 8.2.1 | `CC0-1.0`, file `LICENSE-CC0` in the crate source; a public-domain dedication with no notice obligation, recorded for provenance. CC0 section 4a grants no patent licence | The filesystem watcher, `crates/fotella-catalog` |

## TOOLS

| Tool | Version | Licence | Use |
|---|---|---|---|
| cargo-deny | 0.20.2 | MIT OR Apache-2.0 | Licence and bans policy (`deny.toml`), as recorded in the `deny.toml` header |

## PHASE 7 RELEASE ADDITIONS

Added for the 1.0 unsigned three-OS release (P7-I1). These rows record dispositions
for files that ship inside the release artifacts but were not in the earlier notice
set. Full record and gate status: `docs/releases/1.0-rights-record.md`. [kiro 2026-11-06]

### Licence elections (licence-gates gate 8)

Three dependencies offer an OR expression. The election for each, to be carried in
the generated all-crates notice bundle:

| Crate | Version | Expression (Cargo.lock) | Elected | Reason |
|---|---|---|---|---|
| `self_cell` | per `Cargo.lock:5041` | `Apache-2.0 OR GPL-2.0-only` | `Apache-2.0` | permissive election; avoids GPL |
| `r-efi` | per `Cargo.lock:4543,4549` | `MIT OR Apache-2.0 OR LGPL-2.1-or-later` | `MIT` | permissive, shortest notice |
| `bytemuck` | per `Cargo.lock:702` | `MIT OR Apache-2.0 OR Zlib` | `MIT` | permissive, shortest notice |
| `encoding_rs` | `0.8.44` | `(Apache-2.0 OR MIT) AND BSD-3-Clause` | `MIT AND BSD-3-Clause` | both sides met in generated crate notices |

### Unmodified MPL-2.0 crate dependencies (licence-gates gate 2, v1.0.1)

| Crate family | Version | Licence | Use | Obligation shipped |
|---|---|---|---|---|
| `symphonia` (`symphonia`, `symphonia-core`, `symphonia-metadata`, `symphonia-bundle-flac`, `symphonia-codec-alac`, `symphonia-codec-pcm`, `symphonia-codec-vorbis`, `symphonia-format-isomp4`, `symphonia-format-ogg`, `symphonia-format-riff`, `symphonia-utils-xiph`) | `=0.5.5` | `MPL-2.0` | Unmodified audio container and codec decoding in `crates/fotella-video` | Linked unmodified from crates.io (`https://github.com/pdeljanov/Symphonia` tag `v0.5.5`); full MPL-2.0 text and per-crate notice rows ship in `THIRD-PARTY-CRATE-NOTICES.txt` |
| `option-ext` | `0.2.0` | `MPL-2.0` | Unmodified transitive helper crate via `dirs-sys` | Linked unmodified from crates.io (`https://github.com/soc/option-ext`); full MPL-2.0 text and notice row ship in `THIRD-PARTY-CRATE-NOTICES.txt` |

### `rawler` (LGPL-2.1), isolated to `fotella-raw-worker`

| Crate | Version | Licence | Use | Obligation shipped |
|---|---|---|---|---|
| `rawler` | `=0.8.0` | `LGPL-2.1-only` (deprecated SPDX id; evaluated as LGPL-2.1-only) | RAW decode engine linked only into the `fotella-raw-worker` binary (`crates/fotella-image/Cargo.toml:41,53-57`) | `LICENSE-LGPL-2.1.txt` and `RAWLER-SOURCE-OFFER.txt` ship in every artifact. The offer names rawler `0.8.0`, the worker's source tag and the build command so a recipient can rebuild the worker against a modified rawler. The repo is PRIVATE today, so the offer cannot point at a public URL yet. The relink position for a statically linked Rust binary is counsel's beyond personal-tier use (rights record, OPEN). |

### Embedded fonts: Liberation 2.1.5

| Source | Version | Files | Licence | Obligation shipped |
|---|---|---|---|---|
| Liberation fonts | 2.1.5 | `LiberationSans-Regular.ttf`, `LiberationSans-Bold.ttf`, `LiberationMono-Regular.ttf`, `LiberationMono-Bold.ttf`, embedded via `include_bytes!` at `crates/fotella-edit/src/text.rs:44-58` from `crates/fotella-edit/assets/fonts/liberation-2.1.5/` | SIL OFL-1.1 (`LICENSE` in that directory) | `LICENSE-Liberation-OFL-1.1.txt` and the copyright lines ship in every artifact (OFL-1.1 condition 2). The Reserved Font Name requirement is preserved: the shipped faces are the unmodified originals and are not renamed. |

### `Iced-Icons.ttf` (OPEN, narrowed)

`iced_graphics-0.14.0/src/text.rs:123` embeds `Iced-Icons.ttf`; the crate ships no
licence file for it. Read 2026-11-10 at the `iced` `0.14.0` tag (`graphics/fonts/Iced-Icons.ttf`,
SHA-256 `2289860dbd2201295bf451deb155561abf4b1fb06899d6f1f81eb294bfebb7ec`): distributed by
the `iced` project under its repository MIT licence (`Copyright 2019 Héctor Ramón, Iced
contributors`), while the font's `name` table carries `Copyright (C) 2020 by original
authors @ fontello.com` ("Generated by svg2ttf from Fontello project.", `http://fontello.com`).
The per-glyph upstream licences that Fontello composed into the file are not stated in the
file or at the tag and were not traced (`docs/releases/1.0-rights-record.md:43`, OPEN, narrowed).

### Generated crate notices and the oracle tool [kiro 2026-11-06]

`packaging/licenses/THIRD-PARTY-CRATE-NOTICES.txt` lists name, version, licence
expression and repository for every non-workspace crate in the shipped dependency
closure (458 packages in the shipped closure, 2026-11-10, acceptance rule v3). It ships in every artifact. The test-only
rasteriser `pypdfium2` 5.15.0 (pdfium 159.0.8146.0, `BSD-3-Clause, Apache-2.0,
dependency licenses`) is installed on test hosts, never enters the build, and ships
in no artifact.

## AppImage runtime (Linux AppImage only)

The Linux AppImage begins with the type2-runtime (pinned: commit
`fedfad51acc2860b2916a1eef32ba4a500ff31ef`, SHA-256
`617aa77314d57c8b8e4fae9c3f0b35af7b30d5529cb69e98f64f92510ed98a46`), which statically
links the libraries below. None of this ships in the macOS, Windows or `.deb`
artifacts. Source assets, the libfuse patch note and relink steps are in
`RUNTIME-SOURCE-AND-RELINK.txt` (shipped in `usr/share/doc/fotella`). The libfuse
LGPL-2.1 text is `LICENSE-LGPL-2.1.txt`.

| Component | Version | Licence | Notes |
|---|---|---|---|
| type2-runtime | commit `fedfad51` | MIT, Copyright (c) 2004-23 probonopd | the runtime itself |
| libfuse (`lib/`) | 3.15.0 | LGPL-2.1 | built with `patches/libfuse/mount.c.diff`; source and relink: `RUNTIME-SOURCE-AND-RELINK.txt` |
| musl libc | Alpine 3.21 package | MIT | |
| squashfuse | 0.5.2 | BSD-2-Clause | |
| zstd | Alpine 3.21 package | BSD (3-clause) | |
| zlib | Alpine 3.21 package | zlib licence | |
| mimalloc | Alpine 3.21 package | MIT | not listed in the runtime LICENSE; linked per its Makefile |

The zlib and mimalloc texts below are from upstream master (the `zlib.h` header and
mimalloc `LICENSE`); the musl, zstd and squashfuse texts are from the releases or
tags named above.

### type2-runtime (MIT)

```
MIT License

Copyright (c) 2004-23 probonopd

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### musl libc (MIT)

```
Copyright (c) 2005-2020 Rich Felker, et al.

Permission is hereby granted, free of charge, to any person obtaining
a copy of this software and associated documentation files (the
"Software"), to deal in the Software without restriction, including
without limitation the rights to use, copy, modify, merge, publish,
distribute, sublicense, and/or sell copies of the Software, and to
permit persons to whom the Software is furnished to do so, subject to
the following conditions:

The above copyright notice and this permission notice shall be
included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.
IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY
CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT,
TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE
SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
```

### squashfuse (BSD-2-Clause)

```
The squashfuse distribution as a whole is copyright Dave
Vasilevsky and is subject to the copyright notice reproduced at
the bottom of this file.

The file squashfs_fs.h is copyright Phillip Lougher and, with his permission,
subject to the same license.


Copyright (c) 2012 Dave Vasilevsky <dave@vasilevsky.ca>
                   Phillip Lougher <phillip@squashfs.org.uk>
All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions
are met:
1. Redistributions of source code must retain the above copyright
   notice, this list of conditions and the following disclaimer.
2. Redistributions in binary form must reproduce the above copyright
   notice, this list of conditions and the following disclaimer in the
   documentation and/or other materials provided with the distribution.

THIS SOFTWARE IS PROVIDED BY THE AUTHOR(S) ``AS IS'' AND ANY EXPRESS OR
IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES
OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED.
IN NO EVENT SHALL THE AUTHOR(S) BE LIABLE FOR ANY DIRECT, INDIRECT,
INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT
NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF
THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

### zstd (BSD)

```
BSD License

For Zstandard software

Copyright (c) Meta Platforms, Inc. and affiliates. All rights reserved.

Redistribution and use in source and binary forms, with or without modification,
are permitted provided that the following conditions are met:

 * Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.

 * Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.

 * Neither the name Facebook, nor Meta, nor the names of its contributors may
   be used to endorse or promote products derived from this software without
   specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND
ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED
WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR
ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES
(INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES;
LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON
ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

### zlib (zlib licence)

```
Copyright (C) 1995-2026 Jean-loup Gailly and Mark Adler

This software is provided 'as-is', without any express or implied
warranty.  In no event will the authors be held liable for any damages
arising from the use of this software.

Permission is granted to anyone to use this software for any purpose,
including commercial applications, and to alter it and redistribute it
freely, subject to the following restrictions:

1. The origin of this software must not be misrepresented; you must not
   claim that you wrote the original software. If you use this software
   in a product, an acknowledgment in the product documentation would be
   appreciated but is not required.
```

### mimalloc (MIT)

```
MIT License

Copyright (c) 2018-2025 Microsoft Corporation, Daan Leijen

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
