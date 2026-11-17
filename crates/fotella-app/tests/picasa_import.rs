//! WI-17 acceptance, step 28 remainder: File > Import Picasa Library...
//! The preview matches the apply, a second run changes nothing, and Undo
//! Picasa Import removes exactly the fields and memberships that import
//! wrote. Every run uses a generated `db3` fixture, because no real Picasa 3
//! database exists on any host (plan WI-17, final ruling).

use std::path::{Path, PathBuf};

use fotella_app::metadata::SidecarMetadata;
use fotella_app::picasa;
use fotella_catalog::{CatalogIndex, DurableMetadata, Scanner};
use fotella_legacy::library::{
    PICASA_NO_PARENT, PICASA_STAR_FLAG, THUMBINDEX_GAP, THUMBINDEX_MAGIC,
};
use fotella_legacy::{PmpTypeTag, PMP_HEADER_FIELD_08_DEFAULT, PMP_MAGIC};
use fotella_ui::metadata::MetadataStore;

const NONE: u32 = PICASA_NO_PARENT;

fn scratch(tag: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("picasa-import-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("photos")).unwrap();
    std::fs::create_dir_all(dir.join("db3")).unwrap();
    dir
}

fn encode(tag: PmpTypeTag, count: usize, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for word in [
        PMP_MAGIC,
        tag.as_raw(),
        PMP_HEADER_FIELD_08_DEFAULT,
        tag.as_raw(),
        count as u32,
    ] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out.extend_from_slice(payload);
    out
}

fn strings(tag: PmpTypeTag, values: &[&str]) -> Vec<u8> {
    let mut payload = Vec::new();
    for v in values {
        payload.extend_from_slice(v.as_bytes());
        payload.push(0);
    }
    encode(tag, values.len(), &payload)
}

fn words(values: &[u32]) -> Vec<u8> {
    let payload: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    encode(PmpTypeTag::U32, values.len(), &payload)
}

fn longs(values: &[u64]) -> Vec<u8> {
    let payload: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    encode(PmpTypeTag::U64, values.len(), &payload)
}

/// The library: `a.jpg` starred, captioned, two keywords, in Summer, one face
/// tag. `b.jpg` captioned, in Birds. `c.jpg` with nothing. `gone.jpg` is not
/// on disk.
fn write_db3(dir: &Path) {
    let folder = dir.join("photos").to_string_lossy().into_owned();
    let db3 = dir.join("db3");
    // Names and parents in thumbindex.db, the layout the one real run of the
    // legacy app showed.
    let mut index = THUMBINDEX_MAGIC.to_le_bytes().to_vec();
    let rows: [(&str, u32); 5] = [
        (&folder, NONE),
        ("a.jpg", 0),
        ("b.jpg", 0),
        ("c.jpg", 0),
        ("gone.jpg", 0),
    ];
    index.extend_from_slice(&(rows.len() as u32).to_le_bytes());
    for (name, parent) in rows {
        index.extend_from_slice(name.as_bytes());
        index.push(0);
        index.extend_from_slice(&[0; THUMBINDEX_GAP]);
        index.extend_from_slice(&parent.to_le_bytes());
    }
    let files: [(&str, Vec<u8>); 8] = [
        ("thumbindex.db", index),
        (
            "imagedata_fileflags.pmp",
            words(&[0, PICASA_STAR_FLAG, 0, 0, PICASA_STAR_FLAG]),
        ),
        (
            "imagedata_caption.pmp",
            strings(PmpTypeTag::String, &["", "Pier", "Gull"]),
        ),
        (
            "imagedata_tags.pmp",
            strings(PmpTypeTag::PooledString, &["", "sea,boat"]),
        ),
        ("imagedata_aliasparents.pmp", words(&[NONE, 0, 1, NONE, 0])),
        ("imagedata_facerect.pmp", longs(&[0, 0xabcd, 0, 0, 0x1])),
        (
            "albumdata_name.pmp",
            strings(PmpTypeTag::String, &["Summer", "Birds"]),
        ),
        (
            "albumdata_token.pmp",
            strings(PmpTypeTag::String, &["]album:01", "]album:02"]),
        ),
    ];
    for (name, bytes) in files {
        std::fs::write(db3.join(name), bytes).unwrap();
    }
}

fn photo(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join("photos").join(name);
    std::fs::write(&p, format!("bytes of {name}")).unwrap();
    p
}

/// The fixture: three photos, the db3 folder, an index, an album book with
/// Birds already in it, and `b.jpg` already captioned in Fotella.
fn fixture(tag: &str) -> (PathBuf, SidecarMetadata, [PathBuf; 3]) {
    let dir = scratch(tag);
    let photos = [
        photo(&dir, "a.jpg"),
        photo(&dir, "b.jpg"),
        photo(&dir, "c.jpg"),
    ];
    write_db3(&dir);
    let mut index = CatalogIndex::open(dir.join("index.db")).unwrap();
    let scanned = Scanner::with_defaults().scan(dir.join("photos")).unwrap();
    index.upsert_all(&scanned).unwrap();
    let store = SidecarMetadata::production(index).with_album_book(dir.join("albums.ini"));
    store.create_album("Birds", "").unwrap();
    store
        .write(
            &photos[1],
            &DurableMetadata {
                caption: Some("Mine".into()),
                ..DurableMetadata::default()
            },
        )
        .unwrap();
    (dir, store, photos)
}

fn token(store: &SidecarMetadata, title: &str) -> Option<String> {
    store
        .albums()
        .unwrap()
        .into_iter()
        .find(|a| a.title == title)
        .map(|a| a.token)
}

fn db3_hashes(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out: Vec<(String, Vec<u8>)> = std::fs::read_dir(dir.join("db3"))
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            (
                e.file_name().to_string_lossy().into_owned(),
                std::fs::read(e.path()).unwrap(),
            )
        })
        .collect();
    out.sort();
    out
}

#[test]
fn pmp_import_preview_matches_apply() {
    let (dir, store, [a, b, c]) = fixture("preview");
    let db3 = dir.join("db3");
    let log = dir.join(picasa::PICASA_IMPORT_LOG);
    let before = db3_hashes(&dir);

    let preview = picasa::preview(&store, &db3).unwrap();
    assert_eq!(preview.matched, 3);
    assert_eq!(preview.unmatched, 1);
    assert_eq!(preview.stars, 1);
    assert_eq!(preview.captions, 1, "b.jpg keeps its Fotella caption");
    assert_eq!(preview.keywords, 1);
    assert_eq!(preview.memberships, 2);
    assert_eq!(preview.albums, ["Birds", "Summer"]);
    assert_eq!(preview.new_albums, 1, "Birds exists already");
    assert_eq!(preview.kept, 1);
    assert_eq!(preview.face_tags, 2);
    assert!(preview
        .lines()
        .iter()
        .any(|l| l == "2 face tags not imported"));
    assert!(!log.exists(), "a preview writes nothing");
    assert_eq!(store.read(&a).unwrap(), DurableMetadata::default());

    let applied = picasa::apply(&store, &db3, &log).unwrap();
    assert_eq!(applied, preview);

    let summer = token(&store, "Summer").expect("Summer created");
    let birds = token(&store, "Birds").unwrap();
    let ra = store.read(&a).unwrap();
    assert_eq!(ra.star, Some(true));
    assert_eq!(ra.caption.as_deref(), Some("Pier"));
    assert_eq!(
        ra.keywords,
        Some(vec!["sea".to_string(), "boat".to_string()])
    );
    assert_eq!(ra.albums, Some(vec![summer]));
    let rb = store.read(&b).unwrap();
    assert_eq!(rb.caption.as_deref(), Some("Mine"));
    assert_eq!(rb.albums, Some(vec![birds]));
    assert_eq!(store.read(&c).unwrap(), DurableMetadata::default());
    assert_eq!(db3_hashes(&dir), before, "the db3 folder is never written");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pmp_import_is_idempotent() {
    let (dir, store, photos) = fixture("twice");
    let db3 = dir.join("db3");
    let log = dir.join(picasa::PICASA_IMPORT_LOG);
    let first = picasa::apply(&store, &db3, &log).unwrap();
    assert_eq!(first.writes(), 5);
    let sidecar = std::fs::read(dir.join("photos").join(".fotella.ini")).unwrap();
    let book = std::fs::read(dir.join("albums.ini")).unwrap();
    let log_bytes = std::fs::read(&log).unwrap();

    let second = picasa::apply(&store, &db3, &log).unwrap();
    assert_eq!(second.writes(), 0, "{second:?}");
    assert_eq!(second.new_albums, 0);
    assert_eq!(
        second.kept, 4,
        "star, caption, keywords of a.jpg and b.jpg's caption"
    );
    assert_eq!(
        std::fs::read(dir.join("photos").join(".fotella.ini")).unwrap(),
        sidecar
    );
    assert_eq!(std::fs::read(dir.join("albums.ini")).unwrap(), book);
    assert_eq!(std::fs::read(&log).unwrap(), log_bytes, "no second block");
    assert_eq!(picasa::preview(&store, &db3).unwrap().writes(), 0);
    assert_eq!(store.albums().unwrap().len(), 2);
    drop(photos);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pmp_import_undo_removes_only_its_fields() {
    let (dir, store, [a, b, c]) = fixture("undo");
    let db3 = dir.join("db3");
    let log = dir.join(picasa::PICASA_IMPORT_LOG);
    assert!(!picasa::has_import(&log));
    picasa::apply(&store, &db3, &log).unwrap();
    assert!(picasa::has_import(&log));
    let birds = token(&store, "Birds").unwrap();

    // After the import the user edits a.jpg's caption and stars c.jpg.
    store
        .write(
            &a,
            &DurableMetadata {
                caption: Some("Edited".into()),
                ..DurableMetadata::default()
            },
        )
        .unwrap();
    store
        .write(
            &c,
            &DurableMetadata {
                star: Some(true),
                ..DurableMetadata::default()
            },
        )
        .unwrap();

    let undone = picasa::undo_last(&store, &log).unwrap();
    assert_eq!(
        undone.removed, 4,
        "a.jpg star and keywords, two memberships"
    );
    assert_eq!(undone.kept, 1, "a.jpg's edited caption");
    assert_eq!(undone.albums_removed, 1, "Summer, which the import created");

    let ra = store.read(&a).unwrap();
    assert_eq!(ra.star, None);
    assert_eq!(ra.keywords, None);
    assert_eq!(ra.caption.as_deref(), Some("Edited"));
    assert!(ra.albums.unwrap_or_default().is_empty());
    let rb = store.read(&b).unwrap();
    assert_eq!(rb.caption.as_deref(), Some("Mine"));
    assert!(rb.albums.unwrap_or_default().is_empty());
    assert_eq!(store.read(&c).unwrap().star, Some(true));
    assert_eq!(token(&store, "Summer"), None);
    assert_eq!(
        token(&store, "Birds"),
        Some(birds),
        "Birds was not the import's"
    );

    assert!(!picasa::has_import(&log));
    assert!(
        picasa::undo_last(&store, &log).is_err(),
        "one undo per import"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pmp_import_log_folder_is_created_when_missing() {
    let (dir, store, _photos) = fixture("logdir");
    let db3 = dir.join("db3");
    let log = dir
        .join("state")
        .join("fotella")
        .join(picasa::PICASA_IMPORT_LOG);
    picasa::apply(&store, &db3, &log).unwrap();
    assert!(picasa::has_import(&log));
    let _ = std::fs::remove_dir_all(&dir);
}
