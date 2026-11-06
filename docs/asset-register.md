# Asset register

Created 2026-11-06 at P6A-I0. This is the one register for files that `cargo-deny` cannot see: fonts, test tools, codec binaries, models and data. Crates stay in `deny.toml`. Rule source: Kiro's licence ruling, section 4 (vault, `Areas/Work/Projects/Fotella/Prep/2026-11-05-Licence-Allowance-Ruling-Kiro.md`).

**Classes.** A permissive, notice only. B weak or file-level copyleft, or permissive with extra notice terms (OFL-1.1 included). C needs Josh. D refused. A class A or B file is admitted by the lane that adds it. A class C or D file is not.

**Where later rows go.** The increment that adds an asset appends its row to the table below in the same commit as the file. Phase 5 rows (model weights, gazetteer, face corpus manifest) and Phase 6B rows (codec binaries, fixtures) join this file in their own increments. Nothing creates a second register.

**Scope at creation.** The rows cover the assets 6A uses. `LiberationMono-Regular.ttf` and `LiberationMono-Bold.ttf` in the same directory predate this register and have no row yet; Phase 7's notices work adds them with the same licence and class.

## Rows
| Path | Source and pinned revision | SHA-256 | Licence | Licence text location | Class | In shipped artifact |
|---|---|---|---|---|---|---|
| `crates/fotella-edit/assets/fonts/liberation-2.1.5/LiberationSans-Regular.ttf` (410,712 bytes) | Liberation Fonts 2.1.5, official `liberation-fonts-ttf-2.1.5.tar.gz` (SHA-256 `7191c669bf38899f73a2094ed00f7b800553364f90e2637010a69c0e268f25d0`), fetched 2026-10-20 | `76d04c18ea243f426b7de1f3ad208e927008f961dc5945e5aad352d0dfde8ee8` | OFL-1.1 | `crates/fotella-edit/assets/fonts/liberation-2.1.5/LICENSE` | B | yes |
| `crates/fotella-edit/assets/fonts/liberation-2.1.5/LiberationSans-Bold.ttf` (414,456 bytes) | same archive and revision | `788abee4c806d660e8aee46689dd8540cd4bb98da03dcc9d171ce3efd99a9173` | OFL-1.1 | same | B | yes |
| pypdfium2 5.15.0 wheel, macOS arm64 (oracle) | PyPI `pypdfium2` 5.15.0, pdfium 159.0.8146.0 | `2671c87cea5c80200e082f07029cb42ba320157d0878b84fb37f8f75c92e5e93` | `BSD-3-Clause, Apache-2.0, dependency licenses` (wheel `METADATA`) | inside the wheel; the wheel is not in the repository | A | no, host-installed test tool |
| pypdfium2 5.15.0 wheel, Linux x86_64 (oracle) | same | `837520be94ab80285a5ac0db3ba7d1a331b1c811b69246f273b1c18a1923aea5` | same | same | A | no, host-installed test tool |
| pypdfium2 5.15.0 wheel, Windows x64 (oracle) | same | `eaa06c2e059ae0bd520acd67259a2ee29e15fc1751a566f4e2ac29ec345646f7` | same | same | A | no, host-installed test tool |
| codec binaries | P6A ships none. P6B adds its own rows, each with an exact version and a licence read, before the candidate enters a comparison | not applicable | not applicable | not applicable | not applicable | no |

## Font conditions
- Copyright lines, from `LICENSE:1-4`: "Digitized data copyright (c) 2010 Google Corporation with Reserved Font Arimo, Tinos and Cousine." and "Copyright (c) 2012 Red Hat, Inc. with Reserved Font Name Liberation."
- Reserved Font Name: the file ships unmodified and unsubsetted, so the name restriction (OFL section 3) never applies. A subset or edit makes a Modified Version and needs a new row and a new name.
- Both digests equal `UPSTREAM.md` in the same directory and equal the spike's read of the files. Check: `shasum -a 256 crates/fotella-edit/assets/fonts/liberation-2.1.5/LiberationSans-{Regular,Bold}.ttf`.
- Coverage: 2327 code points per face (fontTools, spike). CJK, Arabic and emoji captions are outside 1.0 scope.

## Oracle notes
- The oracle never enters the build (plan KR-18). Receipts record the installed version. The Linux and Windows hosts unpacked the wheels with these digests. The macOS row is PyPI's wheel for that version, and `uv` installed the macOS copy, so the digest of the file `uv` fetched was not read.
- The wheel licence reads `dependency licenses`, which names bundled third-party terms inside the wheel. Review them before the oracle moves from a test tool to anything that ships.
- Class A for the oracle row is the conductor's reading of the BSD-3-Clause and Apache-2.0 terms. The row stays not shipped.
