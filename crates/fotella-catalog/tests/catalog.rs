//! Integration tests for `fotella-catalog`.
//!
//! The centrepiece is the lossless `.picasa.ini` round-trip. This file tests
//! against a FIXTURE RECONSTRUCTED from the format strings REA recovered from
//! the binary, and it is kept because it carries keys, comments, blank lines and
//! odd spacing that a real sidecar from a short session does not contain.
//!
//! Real Picasa-written sidecars now also exist and are tested in
//! `tests/picasa_real.rs`. That gap was real and closed on 2026-10-16: the RE
//! phase's Wine run was stopped before its first-folder scan wrote anything
//! (dossier section 3, "Picasa's first-run scan followed Wine's default drive
//! links ... Codex stopped it"), and a confirming scan found none on disk:
//!   find /tmp/codex-picasa-run-20261015/wine11-prefix -iname '.picasa.ini'
//!   -> (no output)
//! The reason was later established: `.picasa.ini` is written on a dirty-object
//! flush, not on a scan, and the earlier run ended in `taskkill`, which skipped
//! the flush. The fixture below is still reconstructed from the exact format strings REA
//! recovered from Picasa3.exe at offsets 0x8a77e8..0x8a78bc
//! (`[encoding] utf8=1`, `[Picasa] name= description= location= category=
//! date=%f`, `crop=rect64(%s)`, `star=yes`, `caption=`, `keywords=`,
//! `filters=`, `rotate(%d)`, `redeye=1;`, `IIDLIST_%s=%s`). It is deliberately
//! loaded with keys the parser does NOT model, plus comments, blank lines, odd
//! spacing and a face `rect64`, which is what proves the writer is lossless
//! rather than merely re-emitting the keys it understands.
//!
//! # Caption caveat (corrected 2026-10-17)
//!
//! The `caption=%s` format string exists in the binary, but recovering a
//! format string is not proof that Picasa writes that key to the sidecar for a
//! given file type. For a JPEG, Picasa does NOT persist the caption as a
//! sidecar `caption=` line: it embeds the caption *inside the image* as XMP
//! (`dc:description`) and IPTC (`Caption-Abstract`), and writes a
//! `backuphash=` entry to the sidecar pointing at the pre-edit backup instead.
//! The real Picasa-written JPEG fixtures in `tests/picasa_real.rs` bear this
//! out: `picasa_written_after_caption.ini` carries `star=yes` and
//! `backuphash=12061` and NO `caption=` key after a caption was added. The
//! `caption=Alfama rooftops` line in the reconstructed fixture below is
//! therefore a synthetic stress key for exercising the lossless writer, not a
//! faithful model of what Picasa writes to a JPEG's sidecar. The fixture is
//! kept as-is on purpose: whether or not a real JPEG sidecar would carry the
//! key, the writer must round-trip it byte for byte, which is the property
//! under test here.

use fotella_catalog::{CatalogIndex, PicasaIni, ScanOptions, Scanner};
use std::fs;
use std::io::Write;

/// A realistic Picasa sidecar, CRLF line endings as Picasa writes under Windows.
/// Contains modelled keys AND keys this crate has no accessor for:
///   - `redo`, `moddate`, `backuphash` (real Picasa keys we do not model)
///   - `IIDLIST_...` album membership (modelled only as opaque)
///   - `fotella_future_key` (a key a later version might add)
///   - `thirdparty.tool.marker` (something another tool wrote)
///
/// If any of these survive a parse+write unchanged, unknown-key fidelity holds.
///
/// NOTE on `caption=Alfama rooftops` below: this is a synthetic stress key, not
/// a faithful model of real JPEG behaviour. Picasa does not write `caption=` to
/// a JPEG's sidecar; it embeds the caption in the image as XMP/IPTC and writes
/// `backuphash=` to the sidecar instead (see the file-level caption caveat and
/// the real fixtures in `tests/picasa_real.rs`). The line is kept so the
/// lossless writer is exercised against a `caption=` key regardless.
const PICASA_INI: &str = "\
[encoding]\r\n\
utf8=1\r\n\
\r\n\
; hand-added comment that must survive\r\n\
[Picasa]\r\n\
name=Summer Trip\r\n\
description=\r\n\
location=Lisbon\r\n\
category=\r\n\
date=44563.000000\r\n\
P2category=0\r\n\
\r\n\
[IMG_0001.JPG]\r\n\
star=yes\r\n\
caption=Alfama rooftops\r\n\
keywords=travel,portugal,sunset\r\n\
crop=rect64(3a8b1c40e2f09d55)\r\n\
rotate=rotate(1)\r\n\
redeye=1;\r\n\
filters=enhance=1;crop=1;\r\n\
faces=rect64(1234ffff0000aaaa),a1b2c3d4e5f60718\r\n\
backuphash=5f2e1a\r\n\
moddate=44563.512000\r\n\
IIDLIST_abc=1\r\n\
fotella_future_key=we_do_not_model_this_yet\r\n\
thirdparty.tool.marker={weird:value=with=equals}\r\n\
\r\n\
[IMG_0002.CR2]\r\n\
star=no\r\n\
redo=;\r\n";

#[test]
fn picasa_ini_round_trips_byte_for_byte_with_unknown_keys() {
    let doc = PicasaIni::parse(PICASA_INI);
    let out = doc.to_string_lossless();
    assert_eq!(
        out, PICASA_INI,
        "lossless writer must reproduce the input exactly, unknown keys included"
    );
}

#[test]
fn unknown_keys_are_individually_preserved() {
    let doc = PicasaIni::parse(PICASA_INI);
    let img1 = doc.section("IMG_0001.JPG").expect("section present");

    // Keys the crate has no typed accessor for are still readable and intact.
    assert_eq!(
        img1.get("fotella_future_key"),
        Some("we_do_not_model_this_yet")
    );
    assert_eq!(
        img1.get("thirdparty.tool.marker"),
        Some("{weird:value=with=equals}")
    );
    assert_eq!(img1.get("backuphash"), Some("5f2e1a"));
    assert_eq!(img1.get("IIDLIST_abc"), Some("1"));

    // Modelled keys read correctly too.
    assert_eq!(img1.get("star"), Some("yes"));
    assert_eq!(img1.get("caption"), Some("Alfama rooftops"));
    assert_eq!(img1.get("crop"), Some("rect64(3a8b1c40e2f09d55)"));

    // A value containing '=' is not truncated at the first '='.
    assert_eq!(doc.section("IMG_0002.CR2").unwrap().get("redo"), Some(";"));
}

#[test]
fn surgical_edit_preserves_all_other_bytes() {
    let mut doc = PicasaIni::parse(PICASA_INI);
    // Change exactly one modelled value and prove nothing else moved.
    doc.set("IMG_0001.JPG", "star", "no");
    let out = doc.to_string_lossless();

    // The edited line changed...
    assert!(out.contains("star=no\r\n"));
    // ...the previous value is gone...
    assert!(!out.contains("star=yes\r\n"));
    // ...and every unknown key is still exactly where it was.
    assert!(out.contains("fotella_future_key=we_do_not_model_this_yet\r\n"));
    assert!(out.contains("thirdparty.tool.marker={weird:value=with=equals}\r\n"));
    assert!(out.contains("; hand-added comment that must survive\r\n"));
    assert!(out.contains("faces=rect64(1234ffff0000aaaa),a1b2c3d4e5f60718\r\n"));

    // The only textual difference from the original is the one value.
    let diffs: Vec<_> = out
        .lines()
        .zip(PICASA_INI.lines())
        .filter(|(a, b)| a != b)
        .collect();
    assert_eq!(diffs.len(), 1, "exactly one line should differ: {diffs:?}");
}

#[test]
fn adding_a_new_key_appends_without_disturbing_unknowns() {
    let mut doc = PicasaIni::parse(PICASA_INI);
    doc.set("IMG_0001.JPG", "colorlabel", "red");
    let out = doc.to_string_lossless();
    assert!(out.contains("colorlabel=red"));
    // Unknown keys that were already in that section are untouched.
    assert!(out.contains("fotella_future_key=we_do_not_model_this_yet"));
    // Re-parsing the written doc still sees everything.
    let doc2 = PicasaIni::parse(&out);
    let s = doc2.section("IMG_0001.JPG").unwrap();
    assert_eq!(s.get("colorlabel"), Some("red"));
    assert_eq!(
        s.get("fotella_future_key"),
        Some("we_do_not_model_this_yet")
    );
}

#[test]
fn lf_only_file_round_trips_as_lf() {
    let lf = "[Picasa]\nname=x\nunknown=keep\n";
    let doc = PicasaIni::parse(lf);
    assert_eq!(doc.to_string_lossless(), lf);
}

#[test]
fn empty_document_can_be_built_from_scratch() {
    let mut doc = PicasaIni::default();
    doc.set("Picasa", "name", "New Album");
    let out = doc.to_string_lossless();
    assert_eq!(out, "[Picasa]\r\nname=New Album\r\n");
}

#[test]
fn scanner_indexes_photos_in_place_and_honours_exclusions() {
    let dir = tempdir();
    let root = dir.path();

    // Lay out a small tree: two photos, one non-photo, one excluded dir.
    write_file(&root.join("a.jpg"), b"not really a jpeg");
    write_file(&root.join("notes.txt"), b"ignore me");
    fs::create_dir(root.join("sub")).unwrap();
    write_file(&root.join("sub/b.PNG"), b"png bytes");
    // A Picasa scratch dir that must be pruned.
    fs::create_dir(root.join("#db3")).unwrap();
    write_file(
        &root.join("#db3/imagedata_token.pmp"),
        b"should not be indexed",
    );
    // A hidden sidecar file sits in the tree but is not a photo.
    write_file(&root.join(".picasa.ini"), PICASA_INI.as_bytes());

    let scanner = Scanner::new(ScanOptions::default());
    let mut found = scanner.scan(root).unwrap();
    found.sort_by(|a, b| a.path.cmp(&b.path));

    let names: Vec<String> = found
        .iter()
        .map(|p| p.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names,
        vec!["a.jpg", "b.PNG"],
        "only photos, excluded dir pruned"
    );

    // Sizes come through so the index has real stat.
    assert!(found.iter().all(|p| p.size > 0));
}

#[test]
fn index_is_rebuildable_and_upserts_not_duplicates() {
    let dir = tempdir();
    write_file(&dir.path().join("x.jpg"), b"aaa");
    write_file(&dir.path().join("y.jpeg"), b"bbbbb");

    let scanner = Scanner::with_defaults();
    let photos = scanner.scan(dir.path()).unwrap();

    let mut idx = CatalogIndex::open_in_memory().unwrap();
    let n = idx.upsert_all(&photos).unwrap();
    assert_eq!(n, 2);
    assert_eq!(idx.count().unwrap(), 2);

    // Re-scanning and re-upserting the same tree does not duplicate rows:
    // the index is a rebuildable projection of the scan, keyed on path.
    idx.upsert_all(&photos).unwrap();
    assert_eq!(idx.count().unwrap(), 2, "upsert must be idempotent on path");

    let paths = idx.all_paths().unwrap();
    assert_eq!(paths.len(), 2);
}

#[test]
fn delete_by_path_forgets_one_row_and_is_idempotent() {
    let dir = tempdir();
    write_file(&dir.path().join("x.jpg"), b"aaa");
    write_file(&dir.path().join("y.jpeg"), b"bbbbb");
    let photos = Scanner::with_defaults().scan(dir.path()).unwrap();
    let mut idx = CatalogIndex::open_in_memory().unwrap();
    idx.upsert_all(&photos).unwrap();
    assert_eq!(idx.count().unwrap(), 2);

    let x = dir.path().join("x.jpg");
    assert_eq!(idx.delete_by_path(&x).unwrap(), 1, "existing row removed");
    assert_eq!(idx.count().unwrap(), 1);
    // Deleting again removes nothing; the index never touched the file.
    assert_eq!(idx.delete_by_path(&x).unwrap(), 0, "already gone");
    assert_eq!(idx.count().unwrap(), 1);
    assert!(
        x.exists(),
        "delete_by_path must never touch the photo on disk"
    );
}

#[test]
fn prune_missing_drops_vanished_files_only() {
    let dir = tempdir();
    let keep = dir.path().join("keep.jpg");
    let gone = dir.path().join("gone.jpg");
    write_file(&keep, b"aaa");
    write_file(&gone, b"bbb");
    let photos = Scanner::with_defaults().scan(dir.path()).unwrap();
    let mut idx = CatalogIndex::open_in_memory().unwrap();
    idx.upsert_all(&photos).unwrap();
    assert_eq!(idx.count().unwrap(), 2);

    // A file disappears between scans. Before prune, the stale row survives.
    // The root is still available, so prune is allowed to run.
    fs::remove_file(&gone).unwrap();
    let dropped = idx.prune_missing(&[dir.path()]).unwrap();
    assert_eq!(dropped, vec![gone.to_string_lossy().into_owned()]);
    assert_eq!(
        idx.count().unwrap(),
        1,
        "index converges to what is on disk"
    );
    assert_eq!(
        idx.all_paths().unwrap(),
        vec![keep.to_string_lossy().into_owned()],
        "only the vanished file was dropped"
    );
    // Re-running prune with nothing missing is a no-op.
    assert!(idx.prune_missing(&[dir.path()]).unwrap().is_empty());
    assert_eq!(idx.count().unwrap(), 1);
}

#[test]
fn prune_missing_refuses_when_a_root_is_unavailable() {
    // Two photos indexed under a root that is then taken away, standing in for
    // an unmounted external volume. Every indexed path now reads as absent, so
    // an unguarded prune would delete the whole index. The root guard must
    // refuse instead and leave every row intact.
    let dir = tempdir();
    let a = dir.path().join("a.jpg");
    let b = dir.path().join("b.jpg");
    write_file(&a, b"aaa");
    write_file(&b, b"bbb");
    let photos = Scanner::with_defaults().scan(dir.path()).unwrap();
    let mut idx = CatalogIndex::open_in_memory().unwrap();
    idx.upsert_all(&photos).unwrap();
    assert_eq!(idx.count().unwrap(), 2);

    // Case 1: the root is renamed/moved away (it no longer exists at the path).
    let renamed = dir.path().with_extension("moved-away");
    fs::rename(dir.path(), &renamed).unwrap();
    assert!(
        !dir.path().exists(),
        "root path is gone, mimicking an unmount"
    );
    let err = idx.prune_missing(&[dir.path()]).unwrap_err();
    assert!(
        matches!(err, fotella_catalog::CatalogError::RootUnavailable { .. }),
        "an unavailable root must be refused, got {err:?}"
    );
    assert_eq!(
        idx.count().unwrap(),
        2,
        "nothing may be deleted when a root is unavailable"
    );

    // Case 2: the root path exists but is a file, not a directory. Still
    // unavailable, still refused.
    let file_root = renamed.join("a.jpg");
    assert!(file_root.is_file());
    let err = idx.prune_missing(&[&file_root]).unwrap_err();
    assert!(
        matches!(err, fotella_catalog::CatalogError::RootUnavailable { .. }),
        "a non-directory root must be refused, got {err:?}"
    );
    assert_eq!(idx.count().unwrap(), 2, "index still intact");

    fs::remove_dir_all(&renamed).ok();
}

#[test]
fn prune_to_paths_reconciles_index_to_the_scanned_set() {
    let dir = tempdir();
    write_file(&dir.path().join("a.jpg"), b"aaa");
    write_file(&dir.path().join("b.jpg"), b"bbb");
    write_file(&dir.path().join("c.jpg"), b"ccc");
    let photos = Scanner::with_defaults().scan(dir.path()).unwrap();
    let mut idx = CatalogIndex::open_in_memory().unwrap();
    idx.upsert_all(&photos).unwrap();
    assert_eq!(idx.count().unwrap(), 3);

    // Simulate a later scan that saw only a.jpg and c.jpg (b was removed).
    let keep = vec![
        dir.path().join("a.jpg").to_string_lossy().into_owned(),
        dir.path().join("c.jpg").to_string_lossy().into_owned(),
    ];
    let mut dropped = idx.prune_to_paths(&keep).unwrap();
    dropped.sort();
    assert_eq!(
        dropped,
        vec![dir.path().join("b.jpg").to_string_lossy().into_owned()]
    );
    assert_eq!(idx.count().unwrap(), 2);

    // Reconciling to the same set again drops nothing.
    assert!(idx.prune_to_paths(&keep).unwrap().is_empty());
}

#[test]
fn prune_to_paths_refuses_an_empty_keep_set() {
    // An empty keep set means the scan produced nothing, which is a failed or
    // interrupted scan far more often than a library that was genuinely emptied.
    // Honouring it would wipe the index, so it must be refused and the index
    // left intact.
    let dir = tempdir();
    write_file(&dir.path().join("a.jpg"), b"aaa");
    write_file(&dir.path().join("b.jpg"), b"bbb");
    let photos = Scanner::with_defaults().scan(dir.path()).unwrap();
    let mut idx = CatalogIndex::open_in_memory().unwrap();
    idx.upsert_all(&photos).unwrap();
    assert_eq!(idx.count().unwrap(), 2);

    let err = idx.prune_to_paths(Vec::<String>::new()).unwrap_err();
    assert!(
        matches!(err, fotella_catalog::CatalogError::EmptyKeepSet),
        "an empty keep set must be refused, got {err:?}"
    );
    assert_eq!(
        idx.count().unwrap(),
        2,
        "an empty keep set must leave the index untouched"
    );
}

// ---- minimal tempdir helper (no external dev-dependency) ----

struct TempDir {
    path: std::path::PathBuf,
}
impl TempDir {
    fn path(&self) -> &std::path::Path {
        &self.path
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}
fn tempdir() -> TempDir {
    // A per-process atomic counter plus the nanosecond clock. The clock alone
    // collides when two tests call this in parallel on a fast machine (observed
    // on an Apple M4: two threads read the same nanosecond and shared a dir),
    // which cross-contaminated the scan tests. The counter makes each name
    // unique regardless of clock resolution.
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let mut base = std::env::temp_dir();
    let unique = format!(
        "fotella-catalog-test-{}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    base.push(unique);
    fs::create_dir_all(&base).unwrap();
    TempDir { path: base }
}
fn write_file(path: &std::path::Path, bytes: &[u8]) {
    let mut f = fs::File::create(path).unwrap();
    f.write_all(bytes).unwrap();
}

// ---- Line endings: CRLF default, preserve detected endings (round-5) ----

/// A document built from scratch (parsed from empty, then given a section) is
/// CRLF and begins directly with its first section header, with no leading
/// blank line. CRLF is the format's canonical writer and a created sidecar
/// must be indistinguishable from one Picasa wrote.
#[test]
fn a_document_built_from_scratch_is_crlf_with_no_leading_blank_line() {
    let mut ini = PicasaIni::parse("");
    ini.set("encoding", "utf8", "1");
    let out = ini.to_string_lossless();
    assert_eq!(
        out, "[encoding]\r\nutf8=1\r\n",
        "CRLF, no leading blank line"
    );
    assert!(
        !out.starts_with('\r') && !out.starts_with('\n'),
        "no leading blank line"
    );
    assert!(out.contains("\r\n"), "new content is CRLF");
}

/// Parsing an empty string yields a CRLF document (zero-byte input is "no
/// ending detected" and defaults to CRLF, not LF).
#[test]
fn parsing_an_empty_string_yields_crlf() {
    let mut ini = PicasaIni::parse("");
    ini.set("Picasa", "name", "Album");
    assert!(
        ini.to_string_lossless().contains("name=Album\r\n"),
        "empty parse defaults to CRLF"
    );
}

/// Zero-newline input (a single line with no terminator) is also "no ending
/// detected" and defaults to CRLF on write.
#[test]
fn zero_newline_input_defaults_to_crlf() {
    let mut ini = PicasaIni::parse("[Picasa]");
    ini.set("Picasa", "name", "Album");
    let out = ini.to_string_lossless();
    assert!(
        out.contains("[Picasa]\r\nname=Album"),
        "zero-newline input writes new content CRLF"
    );
}

/// An existing LF-only file still round-trips as LF: a detected ending is
/// preserved whenever the input contains at least one newline.
#[test]
fn an_existing_lf_file_round_trips_as_lf() {
    let lf = "[encoding]\nutf8=1\n[IMG.JPG]\nstar=yes\n";
    let ini = PicasaIni::parse(lf);
    assert_eq!(
        ini.to_string_lossless(),
        lf,
        "LF file round-trips byte-exact as LF"
    );
    // And a new key added to it inherits the file's LF ending.
    let mut ini2 = PicasaIni::parse(lf);
    ini2.set("IMG.JPG", "caption", "hi");
    let out = ini2.to_string_lossless();
    assert!(
        out.contains("caption=hi\n"),
        "added key uses the file's LF ending"
    );
    assert!(!out.contains("\r\n"), "no CRLF leaks into an LF file");
}

/// An existing CRLF file is preserved byte-exact.
#[test]
fn an_existing_crlf_file_is_preserved() {
    let crlf = "[encoding]\r\nutf8=1\r\n[IMG.JPG]\r\nstar=yes\r\n";
    let ini = PicasaIni::parse(crlf);
    assert_eq!(
        ini.to_string_lossless(),
        crlf,
        "CRLF file round-trips byte-exact"
    );
}

/// remove_section_if_empty drops an empty section header while leaving a
/// section that still has keys, and every other section, untouched.
#[test]
fn remove_section_if_empty_drops_only_truly_empty_sections() {
    let text = "[Picasa]\r\nname=Album\r\n[fotella.edit:IMG.JPG]\r\n[other]\r\nk=v\r\n";
    let mut ini = PicasaIni::parse(text);
    // The fotella.edit section has a header but no entries: it is removable.
    assert!(
        ini.remove_section_if_empty("fotella.edit:IMG.JPG"),
        "empty section removed"
    );
    let out = ini.to_string_lossless();
    assert!(!out.contains("[fotella.edit:IMG.JPG]"), "empty header gone");
    assert!(out.contains("[Picasa]"), "Picasa section kept");
    assert!(out.contains("name=Album"), "Picasa key kept");
    assert!(out.contains("[other]"), "other section kept");
    assert!(out.contains("k=v"), "other key kept");

    // A section that still holds a key is never removed.
    assert!(
        !ini.remove_section_if_empty("Picasa"),
        "section with a key is not removed"
    );
    assert!(ini.to_string_lossless().contains("name=Album"));
    // An absent section is a no-op.
    assert!(
        !ini.remove_section_if_empty("nope"),
        "absent section is a no-op"
    );
}

// ---- Export directory detection and scan pruning (round-6) ----
//
// The defect: exports landed beside their originals, so the next scan indexed
// them as new photos, and a second export re-exported the first export's
// outputs (`beach-fotella-fotella.jpg`). The fix identifies the export
// directory by a MARKER FILE, never by name, so a scan skips a real export
// directory but still scans a user's own folder that merely shares the name.
//
// Contract (fixed by the coordinator, not to be changed here):
//   directory name : fotella-exports
//   marker file    : .fotella-exports
//   marker 1st line: fotella-exports v1
//
// Failure behaviour chosen in fotella-catalog: FAIL OPEN. A missing,
// unreadable, non-UTF-8, empty or mismatched marker makes is_export_directory
// return false, so the directory is scanned. Hiding a user's real photos (which
// failing closed would do) is worse than re-scanning one directory with a
// damaged marker.

use fotella_catalog::is_export_directory;

/// The exact marker contents the export writer produces (contract).
const EXPORT_MARKER: &[u8] = b"fotella-exports v1\n";

fn make_export_dir(parent: &std::path::Path) -> std::path::PathBuf {
    let dir = parent.join("fotella-exports");
    fs::create_dir_all(&dir).unwrap();
    write_file(&dir.join(".fotella-exports"), EXPORT_MARKER);
    dir
}

/// A marked export directory is detected and its contents are skipped by a scan.
#[test]
fn marked_export_directory_is_skipped_by_scan() {
    let dir = tempdir();
    let root = dir.path();

    // A real library photo at the root.
    write_file(&root.join("original.jpg"), b"camera bytes");

    // A marked export directory holding a previous export's output.
    let exports = make_export_dir(root);
    write_file(&exports.join("original-fotella.jpg"), b"exported bytes");

    assert!(
        is_export_directory(&exports),
        "marker present: is an export dir"
    );

    let photos = Scanner::with_defaults().scan(root).unwrap();
    let names: Vec<String> = photos
        .iter()
        .map(|p| p.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names,
        vec!["original.jpg"],
        "export output must not be indexed"
    );
}

/// Opening an export directory itself as the library root indexes nothing:
/// the root entry is subject to the same marker prune as any other directory.
#[test]
fn scanning_a_marked_export_directory_as_the_root_indexes_nothing() {
    let dir = tempdir();
    let exports = make_export_dir(dir.path());
    write_file(&exports.join("original-fotella.jpg"), b"exported bytes");

    let photos = Scanner::with_defaults().scan(&exports).unwrap();
    assert!(photos.is_empty(), "scanned {photos:?}");
}

/// A directory with the same NAME but no marker is a user's ordinary folder and
/// must still be scanned; its photos are indexed.
#[test]
fn same_name_without_marker_is_still_scanned() {
    let dir = tempdir();
    let root = dir.path();

    // A user's own folder that merely shares the name, with NO marker.
    let lookalike = root.join("fotella-exports");
    fs::create_dir_all(&lookalike).unwrap();
    write_file(
        &lookalike.join("holiday.jpg"),
        b"a real photo the user put here",
    );

    assert!(
        !is_export_directory(&lookalike),
        "name alone, no marker: NOT an export dir"
    );

    let photos = Scanner::with_defaults().scan(root).unwrap();
    let names: Vec<String> = photos
        .iter()
        .map(|p| p.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names,
        vec!["holiday.jpg"],
        "unmarked lookalike must be scanned"
    );
}

/// The marker is detected at a NESTED depth, not only at the scan root, so an
/// album buried several levels down still has its export directory pruned.
#[test]
fn marker_is_detected_at_nested_depth() {
    let dir = tempdir();
    let root = dir.path();

    // library/2026/beach/<photos> plus a nested export directory.
    let album = root.join("library").join("2026").join("beach");
    fs::create_dir_all(&album).unwrap();
    write_file(&album.join("beach.jpg"), b"original");

    let exports = make_export_dir(&album);
    write_file(&exports.join("beach-fotella.jpg"), b"first export");
    // Simulate what the OLD bug produced, to prove it is never re-indexed.
    write_file(&exports.join("beach-fotella-fotella.jpg"), b"double export");

    assert!(is_export_directory(&exports), "nested marker is detected");

    let photos = Scanner::with_defaults().scan(root).unwrap();
    let names: Vec<String> = photos
        .iter()
        .map(|p| p.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names,
        vec!["beach.jpg"],
        "nested export dir pruned, only original indexed"
    );
}

/// A malformed, empty, or wrong-content marker FAILS OPEN: the directory is not
/// treated as an export directory, so it is scanned and its photos indexed.
/// This is the deliberate choice to never hide a user's photos.
#[test]
fn malformed_or_wrong_marker_fails_open_and_is_scanned() {
    let dir = tempdir();
    let root = dir.path();

    // Case 1: a file exists but its first line is wrong.
    let wrong = root.join("wrong-marker");
    fs::create_dir_all(&wrong).unwrap();
    write_file(&wrong.join(".fotella-exports"), b"not the marker\n");
    write_file(&wrong.join("w.jpg"), b"photo under wrong marker");
    assert!(!is_export_directory(&wrong), "wrong first line fails open");

    // Case 2: an empty marker file.
    let empty = root.join("empty-marker");
    fs::create_dir_all(&empty).unwrap();
    write_file(&empty.join(".fotella-exports"), b"");
    write_file(&empty.join("e.jpg"), b"photo under empty marker");
    assert!(!is_export_directory(&empty), "empty marker fails open");

    // Case 3: no marker at all.
    let none = root.join("no-marker");
    fs::create_dir_all(&none).unwrap();
    write_file(&none.join("n.jpg"), b"photo with no marker");
    assert!(!is_export_directory(&none), "absent marker fails open");

    let photos = Scanner::with_defaults().scan(root).unwrap();
    let mut names: Vec<String> = photos
        .iter()
        .map(|p| p.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec!["e.jpg", "n.jpg", "w.jpg"],
        "every failing-open directory is scanned; no photo is hidden"
    );
}

/// A CRLF-terminated marker (as a Windows writer might produce) is still
/// detected: only the first line is compared and a trailing CR is tolerated.
#[test]
fn crlf_terminated_marker_is_detected() {
    let dir = tempdir();
    let exports = dir.path().join("fotella-exports");
    fs::create_dir_all(&exports).unwrap();
    write_file(&exports.join(".fotella-exports"), b"fotella-exports v1\r\n");
    assert!(is_export_directory(&exports), "CRLF marker is detected");
}

/// An export directory written before the rename carries the old marker name and
/// the old first line. Detection must still recognise it, or every export made by
/// an older build becomes visible to the scan and the duplicate-export bug returns.
#[test]
fn legacy_grainfold_marker_is_detected() {
    let dir = tempdir();
    let exports = dir.path().join("grainfold-exports");
    fs::create_dir_all(&exports).unwrap();
    write_file(
        &exports.join(".grainfold-exports"),
        b"grainfold-exports v1\n",
    );
    assert!(
        is_export_directory(&exports),
        "pre-rename export directories stay excluded from the scan"
    );
}

/// The two markers are independent: a folder holding a legacy-named file with the
/// CURRENT first line is not an export directory, so a coincidental filename does
/// not hide a user's photos.
#[test]
fn legacy_name_with_current_content_is_not_detected() {
    let dir = tempdir();
    let folder = dir.path().join("some-folder");
    fs::create_dir_all(&folder).unwrap();
    write_file(&folder.join(".grainfold-exports"), b"fotella-exports v1\n");
    assert!(
        !is_export_directory(&folder),
        "content must match the name it sits under"
    );
}
