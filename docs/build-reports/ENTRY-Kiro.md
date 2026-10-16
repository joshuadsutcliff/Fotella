AGENT: Kiro CLI
CRATES: grainfold-catalog, grainfold-image, grainfold-thumb
STATUS: done

## Commands and results (all from grainfold workspace root)

cargo build --workspace
-> Finished dev profile. Exit 0. One pre-existing transitive note only:
   "block v0.1.6 ... rejected by a future version of Rust". Not from these
   crates and not introduced by this work.

cargo test -p grainfold-catalog -p grainfold-image -p grainfold-thumb
-> catalog tests/catalog.rs: 13 passed, 0 failed
-> image unittests:          13 passed, 0 failed
-> thumb unittests:          13 passed, 0 failed
-> thumb tests/pipeline.rs:   3 passed, 0 failed
-> doctest grainfold_thumb:   1 passed, 0 failed
   Every suite: 0 failed.

cargo clippy -p grainfold-catalog -p grainfold-image -p grainfold-thumb --all-targets -- -D warnings
-> Finished. Exit 0. No warnings. (First run tripped clippy::type_complexity on
   the fixture map fn type; fixed with a CoordMap type alias in both test files,
   re-ran clean.)

## TASK 1 — prune safety (grainfold-catalog/src/index.rs, error.rs)

prune_missing now takes the catalog roots: `prune_missing(&mut self, roots: &[impl AsRef<Path>])`.
Definition of "unavailable", stated in the doc comment: a root whose path does
not exist or is not a directory (tested with Path::is_dir, which follows
symlinks, so an unmounted mount point fails). Why: Path::exists cannot tell "file
deleted" from "volume unmounted"; both read absent, so the old code would delete
every row under an offline drive. On an unavailable root it returns
CatalogError::RootUnavailable and deletes nothing (error, not empty result, so
the caller must notice). An unreadable-but-present file under an available root
is still kept.

prune_to_paths now rejects an empty keep set with CatalogError::EmptyKeepSet and
deletes nothing. Chosen as an error, not a no-op: an empty set almost always
means a failed or interrupted scan, not a genuinely emptied library, and a no-op
would silently hide that a reconcile did nothing. A caller that truly wants an
empty index should drop and rebuild it explicitly. Justification is in the doc
comment.

Only callers of these methods are the catalog tests (grep across the workspace:
no grainfold-app or other crate calls them yet), so the signature change broke
nothing outside the test file. grainfold-app untouched.

Tests (crates/grainfold-catalog/tests/catalog.rs), all passing:
- prune_missing_drops_vanished_files_only: happy path, root available, one
  vanished file dropped, the other kept.
- prune_missing_refuses_when_a_root_is_unavailable: NEW. Indexes two files, then
  (1) renames the root away (mimics an unmount) and asserts RootUnavailable with
  count still 2, and (2) points the root at a plain file and asserts
  RootUnavailable with count still 2. Index intact in both.
- prune_to_paths_reconciles_index_to_the_scanned_set: happy path.
- prune_to_paths_refuses_an_empty_keep_set: NEW. Asserts EmptyKeepSet and count
  unchanged. (The old test that asserted an empty set CLEARS the index was
  removed; that behaviour was the bug.)

## TASK 2 — EXIF orientation in the library layer

No new dependency. grainfold-image and grainfold-thumb already pin
image = "=0.25.10" (default-features off, features ["jpeg","png"]). That version
exposes ImageDecoder::orientation(), ImageDecoder::exif_metadata(),
Orientation::from_exif / to_exif / from_exif_chunk, and
DynamicImage::apply_orientation. The JPEG decoder (codecs/jpeg/decoder.rs) and
PNG decoder (codecs/png.rs) both override orientation()/exif_metadata(), verified
by reading the vendored source. So kamadak-exif was not needed; recorded why:
reusing the already-pinned image crate keeps one decode path and one version in
the graph.

grainfold-image/src/decode.rs: decode_bytes now decodes through
reader.into_decoder(), reads decoder.orientation(), builds the DynamicImage with
from_decoder, calls apply_orientation, then converts to RGBA8. The old
reader.decode() path did NOT apply orientation, which was the bug.
DecodedImage gained a `pub orientation: u8` field (EXIF value 1..=8, where 1 also
covers untagged/invalid). Returned pixels and width/height are now in display
order. decode_file is unchanged (it calls decode_bytes).

grainfold-thumb: generate() -> grainfold_image::decode_file -> thumbnail_from_rgba,
so thumbnails inherit the orientation fix with no code change in the thumb crate.

Orientation matrix tests (the spec). Eight asymmetric, non-square fixtures
(2x3 for image, 3x5 for thumb) built in-memory, one per EXIF value 1..=8. Fixture
bytes are produced by a hand-written display->stored coordinate map plus a
hand-built little-endian TIFF EXIF chunk (tag 0x112) injected via
PngEncoder::set_exif_metadata. The map is written from the EXIF definition, NOT
from the crate's apply_orientation, so the fixtures are an independent oracle,
not a tautology.
- grainfold-image: orientation_tag_is_read_and_reported (echoes 1..=8) and
  all_eight_orientations_decode_to_the_same_display_image (whole-image equality
  plus the top-left corner assertion, dims forced display-order).
- grainfold-thumb: thumbnails_are_correctly_oriented_for_all_eight_values
  (box_edge 16 > image so no scaling, exact pixels; decodes the thumb PNG back
  and asserts whole image and the corner).

Proof the failing test is the spec: I temporarily commented out
apply_orientation. Result: both matrix tests FAILED at orientation 2 ("pixels
not in display order", left/right buffers transposed), image 1 passed 1 failed,
thumb 0 passed 1 failed. I restored the fix and both pass again. Captured output
is in my session log.

## What I could not determine / out of scope
- JPEG orientation was exercised only indirectly (the matrix fixtures are PNG
  with an eXIf chunk, which is what the PNG encoder can write in-memory without a
  checked-in blob). The image crate's JPEG decoder reads orientation through the
  same Orientation::from_exif_chunk path and its own unit test covers a real
  JPEG, but grainfold's own suite does not yet assert on a JPEG fixture. A
  checked-in JPEG-with-orientation fixture would close that gap.
- I did not touch grainfold-app/src/decode.rs, as instructed. It still has its
  own orientation helper; it is now redundant and can be removed in a later round
  to make the app use grainfold_image::decode_file directly.

## What the next agent needs
- The library is now the single place orientation is applied. When grainfold-app
  is allowed to change, delete its decode.rs helper and call
  grainfold_image::decode_file / grainfold_thumb::generate, which already return
  display-order pixels.
- prune_missing's new signature requires the caller to pass the configured
  catalog roots. Wire the real library roots in when the rescan path is built.
- Tree is left dirty and uncommitted as instructed. Changed files:
  crates/grainfold-catalog/src/index.rs, crates/grainfold-catalog/src/error.rs,
  crates/grainfold-catalog/tests/catalog.rs,
  crates/grainfold-image/src/decode.rs,
  crates/grainfold-thumb/tests/pipeline.rs.
