# Public launch prep

These settings are PREPARED, not applied. Nothing in this document was applied,
and the repository stays private.

## Proposed GitHub description

Offline-first desktop photo manager and non-destructive editor in Rust. Pre-1.0 and unreleased; developed on macOS.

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
gh repo edit joshuadsutcliff/fotella --description "Offline-first desktop photo manager and non-destructive editor in Rust. Pre-1.0 and unreleased; developed on macOS." --add-topic rust --add-topic photo-manager --add-topic photo-editor --add-topic iced --add-topic non-destructive-editing --add-topic raw-photo --add-topic color-management --add-topic sqlite --add-topic desktop-app --add-topic offline-first
```

```
gh repo edit joshuadsutcliff/fotella --visibility public --accept-visibility-change-consequences
```

```
gh api -X PUT repos/joshuadsutcliff/fotella/private-vulnerability-reporting
```

## Pre-launch checklist

- [x] Licence texts present: `LICENSE-MIT` and `LICENSE-APACHE`.
- [ ] Screenshot provenance recorded: see `assets/screenshots/README.md`; confirm it is complete.
- [ ] Git history has not been audited for personal data (unproven). Audit it before going public.
- [ ] No green hosted CI run yet.
- [ ] Windows clippy is still failing.
- [ ] No release has been created, and none should be implied.
- [ ] Decide the visibility of the `raw-corpus-2026-10-31` and `raw-corpus-2026-11-03`
      test-data tags. They hold the RAW test corpus, which contains Josh's own RAW
      files licensed "for test use" per `ci/raw-corpus/PROVENANCE.md`. They are test
      data, not product releases. GitHub lists every tag on the repository's Releases
      and Tags pages, so once public these tags will be visible there. Decide before
      launch whether to keep them, make the assets private elsewhere, or delete the tags;
      nothing has been changed here.

## Advice considered and not applied

- Adding a `macos` topic: not applied, because topics should describe the project rather than the only verified platform.
- Dropping `color-management`: not applied; ICC handling and the managed display are traced in docs/features.md (code and build report).

[claude-code 2026-11-02]
