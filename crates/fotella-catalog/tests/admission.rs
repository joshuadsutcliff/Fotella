//! Content-aware admission: `admit`, `watch_admits`, the scanner and the
//! index's media facts agree on what is media and what this build can do.

use std::path::{Path, PathBuf};

use fotella_catalog::{
    admit, staging_name, watch_admits, CatalogIndex, MediaFacts, ScannedPhoto, Scanner, ShootId,
};
use fotella_image::{DecodeCapability as Cap, MediaKind as Kind};

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tempdir() -> TempDir {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "fotella-admission-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&path).unwrap();
    TempDir(path)
}

const JPEG: &[u8] = b"\xff\xd8\xff\xe0\0\x10JFIF\0 padding padding padding";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR padding";
const TIFF: &[u8] = b"II*\0\x10\0\0\0CR\x02\0 padding padding";
const TEXT: &[u8] = b"just some notes, not a picture\n";

fn webp() -> Vec<u8> {
    b"RIFF\x10\0\0\0WEBPVP8 padding".to_vec()
}

fn ftyp(brand: &[u8; 4]) -> Vec<u8> {
    let mut v = 16u32.to_be_bytes().to_vec();
    v.extend_from_slice(b"ftyp");
    v.extend_from_slice(brand);
    v.extend_from_slice(&[0, 0, 0, 0]);
    v
}

fn put(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}

fn scan_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = Scanner::with_defaults()
        .scan(dir)
        .unwrap()
        .iter()
        .map(|p| p.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn scanned(dir: &Path, name: &str) -> ScannedPhoto {
    Scanner::with_defaults()
        .scan(dir)
        .unwrap()
        .into_iter()
        .find(|p| p.path.file_name().unwrap().to_string_lossy() == name)
        .unwrap_or_else(|| panic!("{name} not scanned"))
}

/// Scan `dir`, index it, and return the facts for `name`.
fn facts(dir: &Path, name: &str) -> MediaFacts {
    let mut idx = CatalogIndex::open_in_memory().unwrap();
    idx.upsert_all(&Scanner::with_defaults().scan(dir).unwrap())
        .unwrap();
    idx.media_facts(dir.join(name)).unwrap().unwrap()
}

#[test]
fn extensionless_jpeg_admitted_as_jpeg() {
    let d = tempdir();
    let p = put(&d.0, "IMG_0001", JPEG);
    let a = admit(&p).unwrap();
    assert_eq!((a.kind, a.extension.as_str()), (Kind::Still, "jpg"));
    assert_eq!(a.capability, Cap::RecognisedUnsupported);
    let s = scanned(&d.0, "IMG_0001");
    assert_eq!(s.extension, "jpg");
    assert_eq!(s.media_kind(), Some(Kind::Still));
    let f = facts(&d.0, "IMG_0001");
    assert_eq!(f.media_kind.as_deref(), Some("still"));
    assert_eq!(
        f.decode_capability.as_deref(),
        Some("recognised-unsupported")
    );
    assert!(f.undecodable_reason.unwrap().contains("absent"));
}

#[test]
fn wrong_extension_png_holding_jpeg_admitted_as_jpeg() {
    let d = tempdir();
    let png = put(&d.0, "a.png", JPEG);
    let a = admit(&png).unwrap();
    assert_eq!((a.kind, a.extension.as_str()), (Kind::Still, "jpg"));
    assert_eq!(a.capability, Cap::Contract);
    assert_eq!(scanned(&d.0, "a.png").extension, "jpg");
    let f = facts(&d.0, "a.png");
    assert_eq!(f.decode_capability.as_deref(), Some("contract"));
    assert_eq!(f.undecodable_reason, None);

    let dat = put(&d.0, "b.dat", JPEG);
    let a = admit(&dat).unwrap();
    assert_eq!((a.kind, a.extension.as_str()), (Kind::Still, "jpg"));
    assert_eq!(a.capability, Cap::RecognisedUnsupported);
    let f = facts(&d.0, "b.dat");
    assert_eq!(
        f.decode_capability.as_deref(),
        Some("recognised-unsupported")
    );
    assert!(f.undecodable_reason.is_some());
}

#[test]
fn upper_case_extension_admitted() {
    // The defect LightCraft paid for: a case-sensitive extension match hid
    // every IMG_0001.JPG a camera wrote. Names keep their case on disk; the
    // admitted extension is lower-cased.
    let d = tempdir();
    let j = put(&d.0, "IMG_0001.JPG", JPEG);
    let c = put(&d.0, "IMG_0002.CR2", TIFF);
    let p = put(&d.0, "b.PNG", PNG);
    for (path, kind, ext) in [
        (&j, Kind::Still, "jpg"),
        (&c, Kind::Raw, "cr2"),
        (&p, Kind::Still, "png"),
    ] {
        let a = admit(path).unwrap();
        assert_eq!((a.kind, a.extension.as_str()), (kind, ext), "{path:?}");
    }
    assert_eq!(scan_names(&d.0), ["IMG_0001.JPG", "IMG_0002.CR2", "b.PNG"]);
    assert_eq!(scanned(&d.0, "IMG_0001.JPG").extension, "jpg");
    assert_eq!(
        facts(&d.0, "IMG_0001.JPG").decode_capability.as_deref(),
        Some("contract")
    );
}

#[test]
fn video_admitted_as_video() {
    let d = tempdir();
    for name in ["clip.mp4", "CLIP2.MOV"] {
        let p = put(&d.0, name, b"not inspected");
        let a = admit(&p).unwrap();
        assert_eq!(a.kind, Kind::Video, "{name}");
        assert_eq!(a.capability, Cap::VideoUndecoded, "{name}");
        let f = facts(&d.0, name);
        assert_eq!(f.media_kind.as_deref(), Some("video"));
        assert_eq!(f.decode_capability.as_deref(), Some("video-undecoded"));
        assert!(f.undecodable_reason.is_some());
    }
    assert_eq!(admit(&d.0.join("CLIP2.MOV")).unwrap().extension, "mov");
}

#[test]
fn text_file_refused() {
    let d = tempdir();
    let t = put(&d.0, "notes.txt", TEXT);
    let e = put(&d.0, "README", TEXT);
    assert_eq!(admit(&t), None);
    assert_eq!(admit(&e), None);
    assert!(scan_names(&d.0).is_empty());
}

#[test]
fn staging_file_holding_jpeg_is_refused() {
    let d = tempdir();
    let name = staging_name(ShootId::from_bytes([7; 8]), 3);
    let p = put(&d.0, &name, JPEG);
    assert_eq!(admit(&p), None);
    assert_eq!(watch_admits(&p), None);
    assert!(scan_names(&d.0).is_empty());
}

#[test]
fn tiff_based_raw_stays_raw() {
    let d = tempdir();
    for name in ["a.cr2", "b.nef", "c.dng"] {
        let a = admit(&put(&d.0, name, TIFF)).unwrap();
        assert_eq!(a.kind, Kind::Raw, "{name}");
        assert_eq!(a.capability, Cap::RawWorker, "{name}");
        assert_eq!(a.extension, &name[2..], "{name}");
    }
    let t = admit(&put(&d.0, "d.tif", TIFF)).unwrap();
    assert_eq!((t.kind, t.extension.as_str()), (Kind::Still, "tif"));
}

#[test]
fn canon_thm_holding_jpeg_is_refused() {
    let d = tempdir();
    let upper = put(&d.0, "IMG_0001.THM", JPEG);
    let lower = put(&d.0, "IMG_0002.thm", JPEG);
    put(&d.0, "IMG_0001.CR2", TIFF);
    for p in [&upper, &lower] {
        assert_eq!(admit(p), None, "{p:?}");
        assert_eq!(watch_admits(p), None, "{p:?}");
    }
    assert_eq!(scan_names(&d.0), ["IMG_0001.CR2"]);
    assert!(admit(&d.0.join("IMG_0001.CR2")).is_some());
}

#[test]
fn correctly_named_jpeg_family_keeps_its_extension() {
    let d = tempdir();
    let heif = ftyp(b"mif1");
    for (name, bytes, ext) in [
        ("a.jpeg", JPEG.to_vec(), "jpeg"),
        ("b.jpe", JPEG.to_vec(), "jpe"),
        ("c.jfif", JPEG.to_vec(), "jfif"),
        ("d.tiff", TIFF.to_vec(), "tiff"),
        ("e.heif", heif, "heif"),
    ] {
        let a = admit(&put(&d.0, name, &bytes)).unwrap();
        assert_eq!(a.extension, ext, "{name}");
    }
}

#[test]
fn one_case_per_added_extension() {
    let d = tempdir();
    let junk = b"no magic here, name only".to_vec();
    let mut cases: Vec<(String, Vec<u8>, Kind, Cap)> = Vec::new();
    for e in [
        "psb", "exr", "hdr", "pfm", "pnm", "pbm", "pgm", "ppm", "pam", "pcx", "ico",
    ] {
        cases.push((
            e.into(),
            junk.clone(),
            Kind::Still,
            Cap::RecognisedUnsupported,
        ));
    }
    cases.push((
        "heic".into(),
        ftyp(b"heic"),
        Kind::Still,
        Cap::RecognisedUnsupported,
    ));
    cases.push((
        "heif".into(),
        ftyp(b"mif1"),
        Kind::Still,
        Cap::RecognisedUnsupported,
    ));
    cases.push((
        "avif".into(),
        ftyp(b"avif"),
        Kind::Still,
        Cap::RecognisedUnsupported,
    ));
    cases.push((
        "jxl".into(),
        b"\xff\x0a padding".to_vec(),
        Kind::Still,
        Cap::RecognisedUnsupported,
    ));
    cases.push((
        "qoi".into(),
        b"qoif padding".to_vec(),
        Kind::Still,
        Cap::RecognisedUnsupported,
    ));
    cases.push(("webp".into(), webp(), Kind::Still, Cap::Contract));
    cases.push(("jfif".into(), JPEG.to_vec(), Kind::Still, Cap::Contract));
    cases.push(("crw".into(), junk.clone(), Kind::Raw, Cap::RawWorker));
    cases.push((
        "mos".into(),
        junk.clone(),
        Kind::Raw,
        Cap::RecognisedUnsupported,
    ));
    for e in ["3gp", "m2ts", "mpeg", "mpg", "mts", "wmv"] {
        cases.push((e.into(), junk.clone(), Kind::Video, Cap::VideoUndecoded));
    }
    for (ext, bytes, kind, cap) in cases {
        let p = put(&d.0, &format!("sample.{ext}"), &bytes);
        let a = admit(&p).unwrap_or_else(|| panic!("{ext} refused"));
        assert_eq!((a.kind, a.capability), (kind, cap), "{ext}");
        assert_eq!(a.extension, ext, "{ext}");
    }
}

#[cfg(unix)]
#[test]
fn unreadable_files_do_not_abort_a_scan() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempdir();
    let txt = put(&d.0, "locked.txt", TEXT);
    let jpg = put(&d.0, "locked.jpg", JPEG);
    for p in [&txt, &jpg] {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o000)).unwrap();
    }
    let restore = || {
        for p in [&txt, &jpg] {
            let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o644));
        }
    };
    if std::fs::File::open(&txt).is_ok() {
        restore();
        return; // running as root: permissions do not bind
    }
    let result = Scanner::with_defaults().scan(&d.0);
    let admitted_txt = admit(&txt);
    let admitted_jpg = admit(&jpg);
    restore();
    let names: Vec<String> = result
        .expect("an unreadable file must not abort the scan")
        .iter()
        .map(|p| p.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["locked.jpg"]);
    assert_eq!(admitted_txt, None);
    assert_eq!(admitted_jpg.unwrap().extension, "jpg");
}

#[test]
fn watcher_uses_same_admission() {
    let d = tempdir();
    let p = put(&d.0, "IMG_9", JPEG);
    assert!(watch_admits(&p).is_some());
    assert_eq!(watch_admits(&p), admit(&p));
    let tmp = put(&d.0, ".fotella.ini.1-1.tmp", JPEG);
    assert_eq!(watch_admits(&tmp), None);
    let dir = d.0.join("x.jpg");
    std::fs::create_dir(&dir).unwrap();
    assert_eq!(admit(&dir), None);
    assert_eq!(watch_admits(&dir), None);
}

#[test]
fn decoder_gate_pins_the_split() {
    // Pinned carry-forward (fotella-image decode.rs:87): decode_file gates on
    // the on-disk extension before it reads bytes, so an extensionless JPEG
    // cannot decode today even though the catalog admits it. This assertion
    // should flip when fotella-image reads the detected kind. Header-only
    // bytes prove it because the gate fires before the read.
    let d = tempdir();
    let p = put(&d.0, "IMG_0001", JPEG);
    match fotella_image::decode_file(&p) {
        Err(fotella_image::ImageError::UnsupportedExtension { .. }) => {}
        other => panic!("expected UnsupportedExtension, got {other:?}"),
    }
}

#[test]
fn committed_cr3_fixture_is_raw() {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../fotella-image/tests/fixtures/raw/canon-eos-r5-mark-ii-7884.cr3");
    let a = admit(&p).unwrap();
    assert_eq!((a.kind, a.extension.as_str()), (Kind::Raw, "cr3"));
}
