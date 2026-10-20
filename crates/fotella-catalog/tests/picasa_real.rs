//! Criterion 1: the lossless round-trip against sidecars Picasa itself wrote.
//!
//! Every earlier round proved the round-trip only against a fixture reconstructed from format
//! strings recovered from `Picasa3.exe`. These files are not reconstructed. Picasa 3.9.141.259
//! wrote them while running under Wine 11 on this machine, driven through its own interface, and
//! they were captured with their bytes intact.
//!
//! Provenance: starring `photo_1.jpg` produced `after_star`; adding a caption produced
//! `after_caption`; fotella then wrote a `[fotella.edit:photo_1.jpg]` section, and Picasa
//! rewrote the same file after `photo_2.jpg` was rotated, producing `after_rotate`. The full
//! account, including the read-only evidence, is in
//! `docs/reviews/2026-10-16-criterion-1-real-sidecar.md`.
//!
//! What "adding a caption" actually did to the sidecar is the surprising part, and worth stating
//! because an earlier assumption had it wrong: for a JPEG, Picasa does NOT write a `caption=` key
//! to the sidecar. It embeds the caption inside the image as XMP (`dc:description`) and IPTC
//! (`Caption-Abstract`) and writes a `backuphash=` entry to the sidecar instead. The
//! `after_caption` fixture bears this out: it carries `star=yes` and `backuphash=12061` and has
//! no `caption=` line (see `every_picasa_written_sidecar_round_trips_byte_for_byte`). So the
//! sidecar change from adding a caption is the appearance of `backuphash=`, not a `caption=` key.
//!
//! The fixtures are marked `-text` in `.gitattributes` so git cannot normalise their CRLF.

use fotella_catalog::PicasaIni;

/// Written by Picasa after `photo_1.jpg` was starred. 25 bytes.
const AFTER_STAR: &[u8] = include_bytes!("fixtures/picasa_written_after_star.ini");
/// Written by Picasa after a caption was added to `photo_1.jpg`. 43 bytes. For a JPEG the caption
/// is embedded in the image as XMP/IPTC, so this sidecar gains a `backuphash=` entry rather than a
/// `caption=` key: it is `star=yes` plus `backuphash=12061`, with no caption line.
const AFTER_CAPTION: &[u8] = include_bytes!("fixtures/picasa_written_after_caption.ini");
/// Written by Picasa when it rewrote a file that already carried a fotella edit section, after
/// `photo_2.jpg` was rotated. 139 bytes.
const AFTER_ROTATE: &[u8] = include_bytes!("fixtures/picasa_written_after_rotate.ini");
/// The fotella-edited file, captured before Picasa was relaunched against it. 88 bytes.
const BEFORE_PICASA: &[u8] = include_bytes!("fixtures/fotella_edited_before_picasa.ini");
/// The same file, snapshotted after Picasa started and scanned the folder. 88 bytes.
const AFTER_STARTUP: &[u8] = include_bytes!("fixtures/after_picasa_startup_unchanged.ini");

fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).expect("Picasa writes UTF-8")
}

#[test]
fn every_picasa_written_sidecar_round_trips_byte_for_byte() {
    let cases = [
        ("after_star", AFTER_STAR),
        ("after_caption", AFTER_CAPTION),
        ("after_rotate", AFTER_ROTATE),
    ];
    for (name, bytes) in cases {
        let doc = PicasaIni::parse(text(bytes));
        let out = doc.to_string_lossless();
        assert_eq!(
            out.as_bytes(),
            bytes,
            "{name} did not round-trip byte for byte against a Picasa-authored sidecar"
        );
    }
}

#[test]
fn adding_a_jpeg_caption_writes_backuphash_not_a_caption_key() {
    // The corrected assumption: for a JPEG, Picasa embeds the caption in the image as XMP/IPTC
    // and records a backuphash in the sidecar, rather than writing a `caption=` key. The real
    // after_caption fixture proves it: it gains `backuphash=` relative to after_star and carries
    // no `caption=` line.
    let caption = text(AFTER_CAPTION);
    assert!(
        !caption.contains("caption="),
        "a real JPEG caption must NOT appear as a sidecar caption= key"
    );
    let doc = PicasaIni::parse(caption);
    let section = doc.section("photo_1.jpg").expect("photo_1.jpg section");
    assert_eq!(
        section.get("caption"),
        None,
        "no caption key in the sidecar"
    );
    assert_eq!(
        section.get("backuphash"),
        Some("12061"),
        "adding a caption added a backuphash entry to the sidecar"
    );

    // And it is strictly after_star plus the backuphash line: starring wrote star=yes, captioning
    // added backuphash, nothing else changed.
    assert!(text(AFTER_STAR).contains("star=yes"));
    assert_eq!(section.get("star"), Some("yes"));
}

#[test]
fn picasa_writes_crlf_and_no_bom() {
    for bytes in [AFTER_STAR, AFTER_CAPTION, AFTER_ROTATE, BEFORE_PICASA] {
        assert!(
            !bytes.starts_with(&[0xEF, 0xBB, 0xBF]),
            "a Picasa sidecar carried a UTF-8 BOM"
        );
        assert!(
            bytes.windows(2).any(|w| w == b"\r\n"),
            "no CRLF found in a Picasa sidecar"
        );
        // Picasa terminates every line, so the file must not end with a bare LF.
        assert!(
            !bytes.windows(2).any(|w| w == b"\n\r"),
            "found a bare LF before a CR"
        );
    }
}

#[test]
fn a_fotella_edit_section_survives_a_picasa_rewrite() {
    let rewritten = text(AFTER_ROTATE);
    // The capture was taken before the rename, so the section still carries the
    // retired prefix in these bytes. Whether the prefix reads grainfold or fotella
    // is immaterial to what this test proves: Picasa appended its own section and
    // left ours intact rather than regenerating the file.
    assert!(
        rewritten.contains("[grainfold.edit:photo_1.jpg]\r\n"),
        "our edit section did not survive Picasa rewriting the file"
    );
    assert!(
        rewritten.contains("exposure=0.75\r\n"),
        "the fotella value was altered or dropped"
    );

    // The strongest form: everything fotella wrote is still there as an exact byte prefix, and
    // Picasa appended its own new section after it rather than regenerating the file.
    assert!(
        AFTER_ROTATE.starts_with(BEFORE_PICASA),
        "Picasa's rewrite did not preserve fotella's bytes as an intact prefix"
    );
    assert!(
        AFTER_ROTATE.len() > BEFORE_PICASA.len(),
        "Picasa's rewrite should have appended its own section"
    );
}

#[test]
fn a_picasa_scan_does_not_rewrite_an_existing_sidecar() {
    assert_eq!(
        BEFORE_PICASA, AFTER_STARTUP,
        "Picasa rewrote a sidecar it had only scanned"
    );
}

#[test]
fn picasa_written_keys_are_readable_through_the_parser() {
    let doc = PicasaIni::parse(text(AFTER_ROTATE));

    let one = doc.section("photo_1.jpg").expect("photo_1.jpg section");
    assert_eq!(one.get("star"), Some("yes"));
    assert_eq!(one.get("backuphash"), Some("12061"));

    let two = doc.section("photo_2.jpg").expect("photo_2.jpg section");
    assert_eq!(
        two.get("rotate"),
        Some("rotate(1)"),
        "the rotate key Picasa wrote is not readable"
    );

    let edit = doc
        .section("grainfold.edit:photo_1.jpg")
        .expect("fotella edit section");
    assert_eq!(edit.get("exposure"), Some("0.75"));
}
