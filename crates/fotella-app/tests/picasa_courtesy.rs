//! WI-17 acceptance, step 28 first part: Picasa courtesy seeding is on in
//! the production store, the file name probe order holds on a
//! case-sensitive file system, seeding fills only absent fields, and the
//! Picasa file is never written.

use std::path::{Path, PathBuf};

use fotella_app::metadata::{
    legacy_path, SidecarMetadata, PICASA_COURTESY_FILE, PICASA_OLDER_FILE,
};
use fotella_catalog::{CatalogIndex, DurableMetadata, Scanner};

const PICASA: &str = "[a.jpg]\r\nstar=yes\r\ncaption=Harbour at dusk\r\nkeywords=boat,sea\r\n";

fn scratch(tag: &str) -> PathBuf {
    let dir =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("picasa-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("photos")).unwrap();
    dir
}

fn store(dir: &Path) -> SidecarMetadata {
    let mut index = CatalogIndex::open(dir.join("index.db")).unwrap();
    let scanned = Scanner::with_defaults().scan(dir.join("photos")).unwrap();
    index.upsert_all(&scanned).unwrap();
    SidecarMetadata::production(index)
}

fn photo(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join("photos").join(name);
    std::fs::write(&p, format!("bytes of {name}")).unwrap();
    p
}

#[test]
fn legacy_name_probe_order_on_case_sensitive_fs() {
    let dir = scratch("probe");
    let photos = dir.join("photos");
    assert_eq!(legacy_path(&photos, PICASA_COURTESY_FILE), None);
    // Only the older spelling: it is read.
    std::fs::write(photos.join(PICASA_OLDER_FILE), "[x]\r\n").unwrap();
    assert_eq!(
        legacy_path(&photos, PICASA_COURTESY_FILE),
        Some(photos.join(PICASA_OLDER_FILE))
    );
    // Both: `.picasa.ini` wins.
    std::fs::write(photos.join(PICASA_COURTESY_FILE), "[y]\r\n").unwrap();
    assert_eq!(
        legacy_path(&photos, PICASA_COURTESY_FILE),
        Some(photos.join(PICASA_COURTESY_FILE))
    );
    // Neither exact name: a case-insensitive match is found. On a
    // case-insensitive file system the exact probe already finds it.
    std::fs::remove_file(photos.join(PICASA_COURTESY_FILE)).unwrap();
    std::fs::remove_file(photos.join(PICASA_OLDER_FILE)).unwrap();
    std::fs::write(photos.join("PICASA.INI"), "[z]\r\n").unwrap();
    let found = legacy_path(&photos, PICASA_COURTESY_FILE).expect("a case-insensitive match");
    assert!(
        found
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .eq_ignore_ascii_case(PICASA_OLDER_FILE),
        "{}",
        found.display()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn courtesy_seed_fills_absent_fields_only() {
    let dir = scratch("absent");
    let a = photo(&dir, "a.jpg");
    std::fs::write(dir.join("photos").join(PICASA_COURTESY_FILE), PICASA).unwrap();
    let store = store(&dir);
    // The user already captioned the photo in Fotella.
    store
        .write(
            &a,
            &DurableMetadata {
                caption: Some("Mine".into()),
                ..DurableMetadata::default()
            },
        )
        .unwrap();
    let report = store.project_all(std::slice::from_ref(&a)).unwrap();
    assert!(report.refused.is_empty(), "{:?}", report.refused);
    let row = store.photo(&a).unwrap().unwrap();
    assert_eq!(
        row.caption.as_deref(),
        Some("Mine"),
        "a Fotella field is kept"
    );
    assert_eq!(row.star, Some(true), "an absent field is seeded");
    assert_eq!(row.keywords, vec!["boat", "sea"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn courtesy_seed_never_writes_legacy_file() {
    let dir = scratch("readonly");
    let a = photo(&dir, "a.jpg");
    let legacy = dir.join("photos").join(PICASA_COURTESY_FILE);
    std::fs::write(&legacy, PICASA).unwrap();
    let before = std::fs::read(&legacy).unwrap();
    let modified = std::fs::metadata(&legacy).unwrap().modified().unwrap();
    let store = store(&dir);
    store.project_all(std::slice::from_ref(&a)).unwrap();
    store
        .write(
            &a,
            &DurableMetadata {
                star: Some(false),
                ..DurableMetadata::default()
            },
        )
        .unwrap();
    store.project_all(std::slice::from_ref(&a)).unwrap();
    assert_eq!(std::fs::read(&legacy).unwrap(), before, "byte-identical");
    assert_eq!(
        std::fs::metadata(&legacy).unwrap().modified().unwrap(),
        modified
    );
    assert_eq!(store.photo(&a).unwrap().unwrap().star, Some(false));
    let _ = std::fs::remove_dir_all(&dir);
}
