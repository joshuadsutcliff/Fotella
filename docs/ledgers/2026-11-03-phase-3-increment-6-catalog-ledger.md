# Phase 3 increment 6, catalog half ledger

Code commit `664e07f` on `main`, on top of the image merge `c6eb735`. Only `crates/fotella-catalog/**` changed.

## What landed

`admit(path)` in `scan.rs` is the one admission function. Its callers are `Scanner::scan` and `watch_admits` in `watch.rs`, which adds the watcher's name exclusions first. There is no watcher loop until P3-I4, so `watch_admits` is the watcher's admission for now. An unreadable file counts as no sniff: an unreadable `.txt` is refused without aborting the scan, and an unreadable `.jpg` stays admitted by name.

`ScannedPhoto` keeps its four fields, because `fotella-app` (`metadata.rs:927`, `import.rs:1371`) and `fotella-agent/tests/agent_surface.rs:70,298` build it by literal. The kind travels in `extension`, which now holds the extension the magic proves, and `ScannedPhoto::media_kind()` reads it. A correctly named `.jpeg` stays `jpeg`.

## Admission cases, `tests/admission.rs`, 14 tests

- **Upper-case, the defect LightCraft paid for:** `upper_case_extension_admitted` covers `.JPG`, `.CR2` and `.PNG`.
- **Regression, staging:** `staging_file_holding_jpeg_is_refused`, through `admit`, `watch_admits` and the scan.
- **Regression, TIFF-based RAW:** `tiff_based_raw_stays_raw`, `.cr2`, `.nef` and `.dng` stay RAW, and `.tif` with the same magic stays a still.
- **`.THM`:** `canon_thm_holding_jpeg_is_refused`, both cases, with the sibling `.CR2` still admitted.
- **Others:** `extensionless_jpeg_admitted_as_jpeg`, `wrong_extension_png_holding_jpeg_admitted_as_jpeg`, `video_admitted_as_video`, `text_file_refused`, `correctly_named_jpeg_family_keeps_its_extension`, `one_case_per_added_extension`, `unreadable_files_do_not_abort_a_scan`, `watcher_uses_same_admission`, `decoder_gate_pins_the_split`, `committed_cr3_fixture_is_raw`.

`scanner_indexes_photos_in_place_and_honours_exclusions` in `tests/catalog.rs` now uses real magic, with its assertions unchanged.

Mutation checks, each reverted. The worker reported: staging refusal removed fails the staging test; TIFF row removed fails the TIFF and upper-case tests; lower-casing dropped fails the upper-case, THM and video tests. Re-run by the conductor: THM refusal removed fails exactly `canon_thm_holding_jpeg_is_refused`, exit 101, and restoring gives 14 of 14.

## The `.THM` exclusion

`CANON_THUMBNAIL_EXTENSION` at `scan.rs:199` is checked before any read, with the reason in its doc comment. A Canon card writes one beside each RAW holding JPEG bytes, and it is the camera's preview, so admitting it would add a small thumbnail for every photograph.

## Where the undecodable reason is exposed

`CatalogIndex::media_facts(path)` returns `MediaFacts.undecodable_reason: Option<String>` (`index.rs:1118`), derived on read from the stored extension and the path, so the schema does not change. `undecodable_reason(disk_ext, proved_ext)` at `scan.rs:318` is the public function behind it. `fotella-ui` has no dependency on `fotella-catalog`, so `fotella-app` has to read the reason and hand it over as a string. That wiring and the rendering are not done.

## The capability split

Kind keys off the magic. Decode capability keys off the on-disk extension, because `decode_file` (`crates/fotella-image/src/decode.rs:87`) and `decode_file_governed` (`:112`) return `UnsupportedExtension` before `with_guessed_format` runs. So an extensionless or `.dat` JPEG records `still` with `recognised-unsupported` and a reason, while a `.png` holding JPEG records `contract`, since both extensions pass that gate. `decoder_gate_pins_the_split` will fail when the decoder changes, which is the signal to remove the split.

## Gate

| # | Command | Result | Exit |
|---|---|---|---:|
| 1 | `cargo test -p fotella-catalog` | 133 passed, 0 failed | 0 |
| 2 | `cargo test -p fotella-image` | 197 passed, 0 failed, 23 ignored | 0 |
| 3 | `cargo test -p fotella-app --test import_crash_resume` | 118 passed, 0 failed | 0 |
| 4 | `cargo test -p fotella-app --test catalog_metadata_roundtrip` | 22 passed, 0 failed | 0 |
| 5 | `cargo clippy --workspace --all-targets -- -D warnings` | clean | 0 |
| 6 | `cargo fmt --all -- --check` | clean | 0 |

## Commits and read-back

Taken after the code push, before this ledger's own commit. `git log --oneline -4`: `664e07f` catalog: admit by content through one shared function; `c6eb735` merge: P3-I6 image half into main; `ff6d2b6` ledgers: Phase 3 increment 2b, the crash tests and the unsurfaced refusal; `690b6a1` import: test a source replaced after a crash during erase. `git status --short`: empty. `git rev-list --left-right --count HEAD...origin/main`: `0 0`.

## Left open

Principal carry-forward: the image half closed the reservations for Canon only. Closing the rest needs more measured samples, with no new code.

| Format | Pixel cap | Refused examples |
|---|---:|---|
| Sony ARW | 24,337,152 | A7R V 60.2 MP, A1 49.8 MP |
| Nikon NEF | 25,709,376 | D850 and Z 9 at 45.4 MP |
| Panasonic RW2 | 20,550,656 | S5 II at 24.0 MP, S1R 46.7 MP |
| Pentax PEF | 24,709,120 | K-1 II 36.2 MP, 645Z 51.1 MP |
| Olympus ORF | 20,420,640 | OM-1 high-resolution 80.6 MP |

- The extension gate at `decode.rs:87` and `:112` needs changing in `fotella-image` before an extensionless JPEG can decode. `fotella_app::raw::is_raw` also routes by on-disk extension.
- A typed `kind` field on `ScannedPhoto` needs the four literal sites above edited, two of them in `fotella-app`.
- Any unknown extension holding image magic is admitted, so a stray `.tmp`, `.part`, `.bak` or `.jpg_original` holding JPEG bytes appears in the library. Only staging and `.THM` are refused by name. Not ruled on.
- `._IMG_0001.CR2` AppleDouble files from a card read on a Mac are still admitted by extension. This predates the increment and was not tested.
- `detect_kind` has no RAW signature or video brands. An extensionless CR2 is admitted as `tif`, and an extensionless video is refused. A known video extension skips the sniff, so an `.mp4` holding JPEG stays video.
- `probe_media` still keys off the on-disk extension.
- Every file in a scanned tree is now opened for up to 256 bytes. The cost on a large tree or a NAS is unmeasured.
- HEIC, HEIF, AVIF, JXL, QOI and WebP cases use synthesized headers. Only the CR3 case reads a real file.
- `cargo test --workspace` was not run; it belongs at the phase close.
