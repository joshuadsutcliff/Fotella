# Licence gates register

Gates 1 to 15 from the source-reading inventory
(`Areas/Work/Projects/Fotella/Prep/2026-11-01-Source-Readings-Artcraft-and-Face-Models.md`,
section "Licence gates and traps for release review", lines 235-252), plus gate
16 (patents), which is release review and not a licence gate. [claude-code 2026-11-01]

Conventions. "Per inventory line N, not re-read" means the fact comes from the
inventory and was not checked against the source repository this session.
"Unverified" means nothing read this session settles it; the settling step is
named. Crate presence below is graph membership in `Cargo.lock`, not proof of
what ships in a binary.

Owners.
- LP = licence-policy owner (Codex seat; Claude under override 2026-11-01, Codex barred until 2026-11-04 00:19 MST).
- JC = Josh or counsel.
- Phase packages: 5, 6A, 6B, 7.

## Cargo.lock presence (read 2026-11-01, `/Users/josh/Github/fotella/Cargo.lock`)

| Crate name searched | Result | Lockfile line |
|---|---|---|
| `symphonia*` | absent | none |
| `hayro*` | absent | none |
| `heic*` | absent | none |
| `self_cell` | found, version 1.3.0 | 4882 |
| `r-efi` | found, two entries | 4411 and 4417 |
| `encoding_rs` | absent | none |
| `bytemuck` | found (also `bytemuck_derive` at 698) | 689 |
| `clipboard-win` | found | 824 |
| `winprint` | absent | none |
| `epaint*` | found (`epaint` at 1384, `epaint_default_fonts` at 1410) | 1384, 1410 |
| `hypher` | absent | none |
| `libfacedetection*` | absent | none |

Verify (under 30 s): `grep -n -E 'name = "(symphonia|hayro|heic|self_cell|r-efi|encoding_rs|bytemuck|clipboard-win|winprint|epaint|hypher|libfacedetection)' Cargo.lock`.

Version and licence of `self_cell` (1.3.0) at line 4883 was read; the versions
of `r-efi`, `bytemuck` and `clipboard-win` were not read, so the inventory's
version numbers for them are not confirmed against the lockfile.

## Register

### Gate 1. GPL hyphenation data reachable through feature unification
- What it is: craft-libs defines `slovak-gpl = ["hyphen", "hypher/slovak"]`, GPL-2.0-or-later data (hyph-sk.tex). hypher's own default features enable `slovak`, and Cargo unifies features, so any dependency taking hypher with defaults embeds the GPL data. Per inventory line 237 (citing craft-libs `crates/text/Cargo.toml:144`, `NOTICE:28-36`), not re-read; the craft-libs read was denied this session.
- What settles it: a release gate that fails if `hypher/slovak` is enabled in Fotella's own closure.
- Owner: LP.
- Status: mechanism in place this round. `deny.toml` `[bans]` and `[[bans.features]]` (crate `hypher`, deny `slovak`, lines 82-92); `scripts/platform-ci-acceptance.sh` checks `licence-bans` and `hyphenation-gpl` (function `hyphenation_verdict`, lines 173-186). Proven 2026-11-01 with cargo-deny 0.20.2 against this deny.toml: a scratch crate taking hypher 0.1.8 with default features fails `check bans` with `error[feature-banned]: feature 'slovak' for crate 'hypher = 0.1.8' is explicitly denied` (path `hypher feature 'full'` to `slovak`), and the same crate with `default-features = false` reports `bans ok`. On Fotella itself `check bans` reports `bans ok`, and `cargo tree --workspace -e features -i hypher --target all` exits non-zero with "did not match any packages", which `hyphenation_verdict` reads as PASS; on the default-features probe the same tree prints `hypher feature "slovak"`, which it reads as FAIL. `cargo deny check licenses` alone cannot carry this gate, because hypher's crate licence is MIT OR Apache-2.0. Hosted CI does not run either check yet (`.github/workflows/ci.yml` calls neither cargo-deny nor the acceptance script).
- Bites today: no. hypher is absent from `Cargo.lock` (table above). Other enabled languages ship their pattern notices (inventory line 237).

### Gate 2. MPL-2.0 audio library (Symphonia)
- What it is: `symphonia` 0.5.5 and its sub-crates (`symphonia-core`, `symphonia-metadata`, `symphonia-bundle-flac`, `symphonia-codec-alac`, `symphonia-codec-pcm`, `symphonia-codec-vorbis`, `symphonia-format-isomp4`, `symphonia-format-ogg`, `symphonia-format-riff`, `symphonia-utils-xiph`) plus `option-ext` 0.2.0 are MPL-2.0, linked as unmodified crates from crates.io in `fotella-video`.
- What settles it: unmodified crate use is compatible with MPL-2.0 section 3.3; recorded in `THIRD-PARTY-NOTICES.md` and `packaging/licenses/THIRD-PARTY-CRATE-NOTICES.txt`.
- Owner: Phase 6B / v1.0.1.
- Status: settled in v1.0.1 (unmodified crates.io dependencies only; no modified MPL-2.0 files).
- Bites today: yes, covered by unmodified MPL-2.0 notice in `THIRD-PARTY-NOTICES.md`.

### Gate 3. Adobe CMap data against LightCraft's own policy
- What it is: Hayro `embed-cmaps` carries Adobe predefined CMaps under BSD-3-Clause; LightCraft bans any Adobe asset. Per inventory line 239, not re-read.
- What settles it: Fotella's own ruling before taking the CMaps; preferably do not link `embed-cmaps`.
- Owner: LP, with JC for the ruling.
- Status: open, no adoption.
- Bites today: no. `hayro` is absent from `Cargo.lock`.

### Gate 4. Model weights that must never be bundled
- What it is: SAM 3 (Meta SAM License), RawNIND denoise (GPL-3.0), RetinaFace R50, SCRFD and insightface ArcFace or `buffalo_l` (non-commercial research only). Per inventory line 240, not re-read.
- What settles it: never ship, mirror or offer these; Phase 5 uses opt-in digest-pinned downloads of cleared weights only.
- Owner: Phase 5.
- Status: open, rule in force; `fotella-faces` is an empty stub per inventory line 268, not re-read.
- Bites today: no weights found in the lockfile; a lockfile cannot show weights, so this is unverified. What would settle it: an artifact inspection of each release build.

### Gate 5. Bundled fonts and PDF substitute fonts
- What it is: Inter (OFL), `epaint_default_fonts` under any egui build, Hayro's 14 Foxit standard-14 PFB substitutes (BSD-3-Clause), optional `craft-fonts` (OFL-1.1). Per inventory line 241, not re-read.
- What settles it: take no egui code into the shipped app; if a font ships, its copyright and OFL text travel with it and reserved names are respected; avoid the Hayro renderer unless arbitrary PDF reading is needed.
- Owner: LP; Phase 7 for the shipped notice bundle.
- Status: open.
- Bites today: partly. `epaint` (line 1384) and `epaint_default_fonts` (line 1410) are in the lockfile. The inventory (line 233, not re-read) says eframe and egui are `[dev-dependencies]` of `fotella-ui` only and never enter the shipped graph; this was not re-verified. What would settle it: `cargo tree -p fotella-app -e normal -i epaint_default_fonts --target all`.

### Gate 6. Apache-2.0-only code
- What it is: LightCraft `crates/segment` has no MIT option. Per inventory line 242, not re-read.
- What settles it: Apache obligations (licence, NOTICE, change marks) if any of it is taken.
- Owner: LP.
- Status: nothing taken; `THIRD-PARTY-NOTICES.md` lists no Apache-elected source.
- Bites today: no.

### Gate 7. Derived colour data
- What it is: rawtoaces-derived spectral table (Apache-2.0, CC-BY-4.0), craft-libs FOGRA39 data, CC0 ICC profiles, Moby hyphenation list, Hayro's CGATS001Compat profile (CC0-1.0). Per inventory line 243, not re-read.
- What settles it: attribution in Fotella's notices if any is copied; provenance kept.
- Owner: LP.
- Status: nothing taken.
- Bites today: no.

### Gate 8. OR-choice and AND-expression licences
- What it is: `self_cell` 1.3.0 (Apache-2.0 OR GPL-2.0-only), `r-efi` 5.3.0 and 6.0.0 (MIT OR Apache-2.0 OR LGPL-2.1-or-later), `encoding_rs` 0.8.42 ((Apache-2.0 OR MIT) AND BSD-3-Clause), `bytemuck` 1.25.2 (Zlib OR Apache-2.0 OR MIT). Per inventory line 244, not re-read.
- What settles it: elect Apache-2.0 for `self_cell` and MIT for `r-efi`, and record the election; for `encoding_rs` both sides must be met.
- Owner: LP.
- Status: elections not yet recorded in `THIRD-PARTY-NOTICES.md` (open).
- Bites today: yes for `self_cell` (found, 1.3.0, line 4882), `r-efi` (found, lines 4411 and 4417) and `bytemuck` (found, line 689). Not for `encoding_rs` (absent). The `deny.toml` allow list contains MIT, Apache-2.0 and Zlib, which satisfy those OR expressions; this was read, not run.

### Gate 9. BSL-1.0 clipboard crates
- What it is: `clipboard-win` 5.4.1 and `error-code` 3.4.0 come with the egui/arboard clipboard stack. Per inventory line 245, not re-read.
- What settles it: irrelevant unless egui code is taken.
- Owner: LP.
- Status: open, low.
- Bites today: `clipboard-win` is found at line 824. `deny.toml` allows BSL-1.0 (read at `deny.toml:70`).

### Gate 10. Windows print dependencies
- What it is: `winprint` 0.2.1 (BSD-3-Clause declared, PDFium-downloading default feature disabled), `craft-winprint-gdi` 0.1.0, `winsafe` 0.0.29; exact licence texts unread; build graph includes `reqwest`, Sigstore crates and `webpki-root-certs` (CDLA-Permissive-2.0). Per inventory line 246, not re-read.
- What settles it: read both LICENSE files at the pinned revs (`winprint` `5f80b9ba`, `craft-winprint-gdi` `417ac3c4`); inspect the artifact to prove no PDFium binary ships (inventory line 294).
- Owner: Phase 6A.
- Status: unverified.
- Bites today: no. `winprint` is absent from `Cargo.lock`.

### Gate 11. CUPS in Flatpak
- What it is: PdfCraft's Flatpak bundles static `libcups` and `lp`, `lpoptions`, `lpstat` from CUPS 2.4.20; the archive LICENSE and NOTICE were not in the checkout. Per inventory line 247, not re-read.
- What settles it: for a Fotella 1.0.1 Flatpak, read the pinned archive texts and verify they land in `/app/share/licenses/cups` (inventory line 295).
- Owner: Phase 7.
- Status: unverified; no Flatpak.
- Bites today: no.

### Gate 12. HEIF
- What it is: `heic-rs =0.1.4` has an unverified licence; LightCraft's heif crate describes "libheif-matching colour conversion" and libheif is LGPL. Per inventory line 248, not re-read.
- What settles it: read `crates/heif/src` provenance before taking anything; list it in Phase 7's LGPL review (inventory line 296).
- Owner: Phase 7.
- Status: unverified.
- Bites today: no. `heic*` is absent from `Cargo.lock`.

### Gate 13. libfacedetection compiled-in weights
- What it is: BSD-3-Clause with notice reproduction required, but compiled in with `include_bytes!`, a bundled payload that the Phase 5 rule bars without an exception. Per inventory line 249, not re-read.
- What settles it: an exception from Josh, or not using it.
- Owner: JC (the bundled-payload exception); Phase 5 for the rule.
- Status: open, no adoption.
- Bites today: no. `libfacedetection*` is absent from `Cargo.lock`.

### Gate 14. Company identity and trademarks
- What it is: ArtCraft name, wordmark and logos; Learning Machines LLC and `ai.storyteller.*` ids in packaging. Per inventory line 250, not re-read.
- What settles it: replace all before any packaging script is adapted; run an identity lint (B-P10).
- Owner: Phase 7.
- Status: open; `THIRD-PARTY-NOTICES.md` states the take-nothing-from-`docs/brand/` rule.
- Bites today: no packaging adapted per `THIRD-PARTY-NOTICES.md` (the only adapted-code row is a print discovery function).

### Gate 15. Unaudited dependency closures
- What it is: no lane resolved a full transitive graph of the source repositories; none of them runs `cargo-deny`. Per inventory line 251, not re-read.
- What settles it: Fotella's own `cargo deny check licenses` on whatever closure it takes (inventory line 251); `deny.toml` is that gate.
- Owner: LP.
- Status: gate exists in `deny.toml`; the unchecked licences listed at inventory lines 292-293 stay unverified until a closure is taken. On 2026-11-01 Fotella took `blake3 1.8.7` into `crates/fotella-catalog/Cargo.toml` with `default-features = false, features = ["pure"]`, the PhotoCraft precedent (inventory row A13, line 81; the speed effect of `pure` is unmeasured). Read from the published crates: blake3 1.8.7 `CC0-1.0 OR Apache-2.0 OR Apache-2.0 WITH LLVM-exception` (crates.io `version.license` and the extracted `Cargo.toml:29`), constant_time_eq 0.4.2 `CC0-1.0 OR MIT-0 OR Apache-2.0` and cpufeatures 0.3.1 `MIT OR Apache-2.0` (crates.io `version.license`), so those three are no longer unverified. `cargo deny --locked check bans licenses` reported `bans ok, licenses ok` with them in `Cargo.lock`. `exacl 0.13.0`, `winsafe 0.0.29` and `chrono` stay unverified because Fotella does not take them. [claude-code 2026-11-01]
- Bites today: only for what is already in `Cargo.lock`; the conductor's `cargo deny --locked check licenses` run is the proof.

### Gate 16. Patents (release review, not licence)
- What it is: FilmCraft decodes H.264, HEVC, MPEG-2, AC-3, E-AC-3, AAC-LC and MP3 and encodes H.264; its only patent text is an ADR note on OS decoders; EffectCraft ships a clean-room HEVC encoder with no patent statement. Per inventory line 252, not re-read.
- What settles it: a 6B patent position before any codec adoption.
- Owner: Phase 6B.
- Status: open, not a licence gate.
- Bites today: no codec adopted.

## Question needing a ruling (not a numbered gate)

WIDER FACE (inventory line 282, not re-read): RetinaFace, YuNet, libfacedetection and SCRFD were all trained on WIDER FACE, whose site states "Creative Common License (cc by-nc-nd)". Whether a model trained on that data carries the dataset's terms needs one ruling covering all four. Owner: JC. Status: open.
