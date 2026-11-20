# Public launch prep

These settings are PREPARED, not applied. Nothing in this document was applied,
and the repository stays private.

## Proposed GitHub description

Native, offline-first desktop photo manager and non-destructive editor in Rust for macOS, Windows, and Linux.

## Homepage

None.

## Proposed topics

- `rust`: the whole workspace is Rust.
- `photo-manager`: the catalog, library and browsing features (`fotella-catalog`).
- `photo-editor`: the edit pipeline (`fotella-edit`).
- `iced`: the GUI toolkit used by `fotella-ui`.
- `non-destructive-editing`: edits are stored in sidecars, originals are untouched.
- `raw-photo`: RAW decoding in `fotella-raw-worker` via `fotella-image`.
- `color-management`: display profile handling in `crates/fotella-image/src/display.rs`.
- `sqlite`: the catalog store.
- `desktop-app`: a native desktop application.
- `offline-first`: no network calls found in `fotella-app` or `fotella-ui` (see `SECURITY.md`).

## Social preview

None prepared. `assets/icon/fotella-master-1254.png` exists but is not a
1280x640 card.

## Features at launch

- Private vulnerability reporting: on.
- Issues: on.
- Discussions: off.

## Commands for launch day (not run)

None of these have been run.

```
gh repo edit joshuadsutcliff/fotella --description "Native, offline-first desktop photo manager and non-destructive editor in Rust for macOS, Windows, and Linux." --add-topic rust --add-topic photo-manager --add-topic photo-editor --add-topic iced --add-topic non-destructive-editing --add-topic raw-photo --add-topic color-management --add-topic sqlite --add-topic desktop-app --add-topic offline-first
```

```
gh repo edit joshuadsutcliff/fotella --visibility public --accept-visibility-change-consequences
```

```
gh api -X PUT repos/joshuadsutcliff/fotella/private-vulnerability-reporting
```

## Pre-launch checklist

- [x] Licence texts present: `LICENSE-MIT` and `LICENSE-APACHE`.
- [x] Windows clippy fixed and passing (`ACCEPTANCE: PASS` on `sigmagamehostvm` at Round 5 `ad8216e`).
- [x] Round 5 (`ad8216e` / `87a74d7`) release artifacts built and smoke-tested across macOS (`.dmg`), Windows (`.msi`), and Linux (`.deb`, `.AppImage`) with `ACCEPTANCE: PASS` and `RELEASE-SMOKE: PASS` S01-S12 on all three platforms.
- [ ] Screenshot provenance recorded: see `assets/screenshots/README.md`; confirm it is complete.
- [ ] Git history has not been audited for personal data (unproven). Audit it before going public.
- [ ] Hosted CI on push not yet green (LAN verification of record is in place; hosted CI on push is scoped for 1.0.1).
- [ ] Complete post-freeze P7-I8 ledger run, tag `v1.0.0`, and publish GitHub Release assets (including `RAWLER-SOURCE-OFFER.txt` and AppImage `type2-runtime` source assets).
- [ ] **DECISION REQUIRED BEFORE LAUNCH:** Decide the visibility of the `raw-corpus-2026-10-31` and `raw-corpus-2026-11-03`
      test-data tags. They hold the RAW test corpus, which contains Josh's own RAW
      files licensed "for test use" per `ci/raw-corpus/PROVENANCE.md`. They are test
      data, not product releases. GitHub lists every tag on the repository's Releases
      and Tags pages, so once public these tags will be visible there. Decide before
      launch whether to keep them, make the assets private elsewhere, or delete the tags;
      nothing has been changed here.

## Advice considered and not applied

- Adding a `macos` topic: not applied, because topics should describe the project rather than a single platform.
- Dropping `color-management`: not applied; ICC handling and display profile scaffolding are traced in `docs/features.md` (code and build report).

[claude-code 2026-11-02; updated agy 2026-11-20]
