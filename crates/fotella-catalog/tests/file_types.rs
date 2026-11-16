//! Options > File Types (E17): real directories, real files with the real
//! magic bytes of each format, a real library scan and index.

use std::path::{Path, PathBuf};

use fotella_catalog::{watch_admits, AddOutcome, CatalogIndex, Library, ScanOptions, Scanner};
use fotella_core::{FileKind, FileTypes};

const JPEG: &[u8] = b"\xff\xd8\xff\xe0\0\x10JFIF\0 padding padding padding";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDRpadding padding";
const GIF: &[u8] = b"GIF89a\x01\0\x01\0\x80\0\0padding padding";
const BMP: &[u8] = b"BM\x1e\0\0\0\0\0\0\0\x1a\0\0\0padding padding";
const WEBP: &[u8] = b"RIFF\x1a\0\0\0WEBPVP8 padding padding";

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tempdir(tag: &str) -> TempDir {
    let path = std::env::temp_dir().join(format!("fotella-ft-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    TempDir(std::fs::canonicalize(&path).unwrap())
}

fn put(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}

fn walked(root: &Path, types: FileTypes) -> Vec<String> {
    let options = ScanOptions {
        file_types: types,
        ..ScanOptions::default()
    };
    let mut names: Vec<String> = Scanner::new(options)
        .scan(root)
        .unwrap()
        .iter()
        .map(|p| p.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn each_toggle_removes_exactly_its_own_files_from_a_walk() {
    let t = tempdir("walk");
    put(&t.0, "a.jpg", JPEG);
    put(&t.0, "b.png", PNG);
    put(&t.0, "c.gif", GIF);
    put(&t.0, "d.bmp", BMP);
    put(&t.0, "e.webp", WEBP);
    put(&t.0, "f.mp4", b"\0\0\0\x18ftypmp42\0\0\0\0mp42isom");
    put(&t.0, "g.mov", b"\0\0\0\x14ftypqt  \0\0\0\0qt  ");
    put(&t.0, "h.avi", b"RIFF\0\0\0\0AVI LIST");

    let all = walked(&t.0, FileTypes::default());
    assert_eq!(
        all,
        ["a.jpg", "b.png", "c.gif", "d.bmp", "e.webp", "f.mp4", "g.mov", "h.avi"]
    );

    let expect_missing = [
        (FileKind::Png, "b.png"),
        (FileKind::Gif, "c.gif"),
        (FileKind::Bmp, "d.bmp"),
        (FileKind::Webp, "e.webp"),
        (FileKind::Quicktime, "g.mov"),
    ];
    for (kind, gone) in expect_missing {
        let mut types = FileTypes::default();
        types.set(kind, false);
        let got = walked(&t.0, types);
        let want: Vec<&str> = all
            .iter()
            .map(String::as_str)
            .filter(|n| *n != gone)
            .collect();
        assert_eq!(got, want, "{kind:?} off removes only {gone}");
    }

    let mut movies_off = FileTypes::default();
    movies_off.set(FileKind::Movies, false);
    let got = walked(&t.0, movies_off);
    assert!(!got.contains(&"f.mp4".to_string()) && !got.contains(&"h.avi".to_string()));
    assert!(
        got.contains(&"g.mov".to_string()),
        "mov is QuickTime, not Movies"
    );
    assert!(got.contains(&"a.jpg".to_string()));
}

#[test]
fn a_mislabelled_file_is_governed_by_what_its_bytes_prove() {
    let t = tempdir("proved");
    // PNG bytes under a .jpg name: the proved type is png.
    put(&t.0, "really-a-png.jpg", PNG);
    let mut types = FileTypes::default();
    types.set(FileKind::Png, false);
    assert!(walked(&t.0, types).is_empty());
    assert_eq!(walked(&t.0, FileTypes::default()), ["really-a-png.jpg"]);
}

#[test]
fn turning_png_off_and_rescanning_drops_the_row_and_leaves_the_file_and_sidecar() {
    let t = tempdir("rescan");
    let lib_dir = tempdir("rescan-db");
    let photos = t.0.join("photos");
    std::fs::create_dir_all(&photos).unwrap();
    let jpg = put(&photos, "keep.jpg", JPEG);
    let png = put(&photos, "hide.png", PNG);
    let sidecar = put(&photos, ".picasa.ini", b"[hide.png]\nstar=yes\n");

    let db = lib_dir.0.join("catalog.db");
    let mut lib = Library::beside(&db).unwrap();
    let mut index = CatalogIndex::open(&db).unwrap();
    match lib.add_root(&photos, &mut index).unwrap() {
        AddOutcome::Added(_) => {}
        other => panic!("expected Added, got {other:?}"),
    }

    let scan = |lib: &mut Library, index: &mut CatalogIndex, types: FileTypes| {
        let options = ScanOptions {
            file_types: types,
            ..ScanOptions::library_default()
        };
        lib.scan_blocking(index, options, |_| {}).unwrap();
    };

    scan(&mut lib, &mut index, FileTypes::default());
    assert_eq!(index.count().unwrap(), 2);
    assert!(index.photo(&png).unwrap().is_some());

    let before = std::fs::read(&png).unwrap();
    let sidecar_before = std::fs::read(&sidecar).unwrap();
    let mut off = FileTypes::default();
    off.set(FileKind::Png, false);
    scan(&mut lib, &mut index, off);
    assert_eq!(index.count().unwrap(), 1, "the PNG row is gone");
    assert!(index.photo(&png).unwrap().is_none());
    assert!(index.photo(&jpg).unwrap().is_some());
    assert_eq!(
        std::fs::read(&png).unwrap(),
        before,
        "the file is untouched"
    );
    assert_eq!(std::fs::read(&sidecar).unwrap(), sidecar_before);

    scan(&mut lib, &mut index, FileTypes::default());
    assert_eq!(
        index.count().unwrap(),
        2,
        "turning it back on restores the row"
    );
    assert!(index.photo(&png).unwrap().is_some());
}

/// The one test that changes the process-wide choice. It is alone in this
/// binary's global state use, and it restores the default before it ends.
#[test]
fn the_watcher_and_library_default_follow_the_active_choice() {
    let t = tempdir("active");
    let png = put(&t.0, "w.png", PNG);
    let jpg = put(&t.0, "w.jpg", JPEG);

    assert!(watch_admits(&png).is_some());
    let mut off = FileTypes::default();
    off.set(FileKind::Png, false);
    fotella_core::set_active_file_types(off);
    let admits_png = watch_admits(&png).is_some();
    let admits_jpg = watch_admits(&jpg).is_some();
    let library_default = ScanOptions::library_default().file_types;
    fotella_core::set_active_file_types(FileTypes::default());

    assert!(!admits_png, "the watcher ignores a PNG while PNG is off");
    assert!(admits_jpg);
    assert_eq!(library_default, off);
    assert!(watch_admits(&png).is_some(), "and admits it again once on");
}
