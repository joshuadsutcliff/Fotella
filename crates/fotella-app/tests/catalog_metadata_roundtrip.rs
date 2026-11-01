//! Phase 2 acceptance skeleton: durable metadata round trip through the
//! sidecar and the rebuildable index (package
//! `Areas/Work/Projects/Fotella/Prep/2026-10-31-Phase-2-Work-Package.md:19`,
//! contract `target/p2i1/contract.md`).
//!
//! Taken by Claude Code on 2026-11-01 under the Codex seat override (weekly sink at 90, reset 2026-11-04 00:19 MST).
//!
//! The flow: import the courtesy legacy keys, restart, edit every field,
//! search, filter and sort, move a file with its metadata and reopen identical
//! values. After every metadata write and after the move the legacy per-folder
//! INI is asserted byte-identical. A "restart" publishes the sidecar, drops
//! the `CatalogIndex`, reopens it from its file and re-reads every sidecar
//! from disk through `LosslessIni::parse_bytes`.
//!
//! Deferred to the next increment: the two-writer conflict UI, cache rebuild,
//! partial folder-move recovery, Invert Selection, the albums and virtual
//! albums surfaces, and the Properties and EXIF surfaces.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use fotella_app::sidecar::{publish, read_optional, FOTELLA_SIDECAR};
use fotella_catalog::{
    CatalogError, CatalogIndex, DurableMetadata, HiddenFilter, LosslessIni, PhotoRow, Provenance,
    Query, Scanner, SortKey, Step, SCHEMA_VERSION, SEEDABLE_KEYS,
};
use fotella_edit::{
    move_records, read_metadata, seed_metadata_from_legacy, write_metadata, MetadataRead,
};

/// The legacy fixture's file name. A placeholder for the legacy app's own
/// per-folder INI (vault inventory
/// `Areas/Work/Projects/Fotella/Prep/2026-11-01-Source-Readings-Artcraft-and-Face-Models.md:100`).
/// Byte identity after every write means Fotella never opens it for write.
const LEGACY_FILE: &str = ".legacy.ini";

/// Legacy courtesy keys for `a.jpg`, plus a key Fotella ignores and an album
/// section it never reads.
const LEGACY: &str = "[a.jpg]\r\nstar=yes\r\ncaption=Harbour at dusk\r\nkeywords=boat,sea\r\nhidden=yes\r\nalbums=tok1\r\nfaces=ignored\r\n[.album:tok1]\r\nname=Trip\r\n";

/// A unique folder under the system temp dir: pid, test name and nanos.
fn tempdir(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let d = std::env::temp_dir().join(format!(
        "fotella-p2-{}-{name}-{nanos}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

/// A layout with the photo folder and the index file kept apart.
struct Fixture {
    root: PathBuf,
    photos: PathBuf,
    db: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let root = tempdir(name);
        let photos = root.join("photos");
        std::fs::create_dir_all(&photos).unwrap();
        let db = root.join("index.sqlite");
        Fixture { root, photos, db }
    }

    fn cleanup(self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn write_file(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}

/// Scan `dir` and upsert every photo found.
fn scan_into(index: &mut CatalogIndex, dir: &Path) {
    let scanned = Scanner::with_defaults().scan(dir).unwrap();
    index.upsert_all(&scanned).unwrap();
}

/// The folder's `.fotella.ini`, re-read from disk.
fn load_sidecar(dir: &Path) -> LosslessIni {
    let bytes = read_optional(&dir.join(FOTELLA_SIDECAR)).unwrap();
    LosslessIni::parse_bytes(bytes.as_deref()).unwrap()
}

/// The folder's legacy INI, read only, or `None` when absent.
fn load_legacy(dir: &Path) -> Option<LosslessIni> {
    read_optional(&dir.join(LEGACY_FILE))
        .unwrap()
        .map(|b| LosslessIni::parse_bytes(Some(&b)).unwrap())
}

fn save_sidecar(dir: &Path, ini: &LosslessIni) {
    publish(&dir.join(FOTELLA_SIDECAR), &ini.to_string_lossless()).unwrap();
}

/// Read `filename`'s metadata from the folder's sidecars on disk and project
/// it onto the index (derived capture and GPS `None`, no edit stack).
fn project(dir: &Path, index: &mut CatalogIndex, filename: &str) -> MetadataRead {
    let ini = load_sidecar(dir);
    let legacy = load_legacy(dir);
    let read = read_metadata(&ini, legacy.as_ref(), filename).unwrap();
    assert!(index
        .project_metadata(dir.join(filename), &read.metadata, None, None, false)
        .unwrap());
    read
}

fn assert_legacy_untouched(dir: &Path) {
    let now = std::fs::read(dir.join(LEGACY_FILE)).unwrap();
    assert_eq!(now, LEGACY.as_bytes(), "the legacy INI must stay byte-identical");
}

fn names(rows: &[PhotoRow]) -> Vec<String> {
    rows.iter()
        .map(|r| {
            Path::new(&r.path)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

fn listing(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn courtesy_import_restart_edit_search_move_reopen() {
    let fx = Fixture::new("roundtrip");
    let dir = fx.photos.clone();
    write_file(&dir, "a.jpg", b"photo a bytes");
    write_file(&dir, "b.jpg", b"photo b bytes, different");
    write_file(&dir, LEGACY_FILE, LEGACY.as_bytes());

    let mut index = CatalogIndex::open(&fx.db).unwrap();
    scan_into(&mut index, &dir);
    assert_eq!(index.count().unwrap(), 2);

    // Courtesy import: the five seedable keys, once, with `.seed` records.
    let mut ini = load_sidecar(&dir);
    let legacy = load_legacy(&dir).unwrap();
    let seeded = seed_metadata_from_legacy(&mut ini, &legacy, "a.jpg");
    assert_eq!(seeded, SEEDABLE_KEYS.to_vec());
    {
        let meta = ini.section("fotella.meta:a.jpg").unwrap();
        assert_eq!(meta.get("star.seed"), Some("yes"));
        assert_eq!(meta.get("caption.seed"), Some("Harbour at dusk"));
        assert_eq!(meta.get("keywords.seed"), Some("boat,sea"));
        assert_eq!(meta.get("hidden.seed"), Some("yes"));
        assert_eq!(meta.get("albums.seed"), Some("tok1"));
        assert_eq!(meta.get("faces"), None);
    }
    // `b.jpg` gets Fotella-authored values so filters and sorts have a peer.
    write_metadata(
        &mut ini,
        "b.jpg",
        &DurableMetadata {
            star: Some(true),
            hidden: Some(true),
            capture_date: Some("2019-05-05T10:00:00".to_string()),
            ..DurableMetadata::default()
        },
    );
    save_sidecar(&dir, &ini);
    assert_legacy_untouched(&dir);

    // Restart.
    drop(index);
    let mut index = CatalogIndex::open(&fx.db).unwrap();
    let read = project(&dir, &mut index, "a.jpg");
    project(&dir, &mut index, "b.jpg");
    assert_eq!(read.metadata.star, Some(true));
    assert_eq!(read.metadata.caption.as_deref(), Some("Harbour at dusk"));
    assert_eq!(
        read.metadata.keywords,
        Some(vec!["boat".to_string(), "sea".to_string()])
    );
    assert_eq!(read.metadata.hidden, Some(true));
    assert_eq!(read.metadata.albums, Some(vec!["tok1".to_string()]));
    assert_eq!(read.metadata.capture_date, None);
    assert_eq!(read.metadata.gps, None);
    for (key, p) in &read.provenance {
        assert_eq!(*p, Provenance::Seeded, "{key}");
    }
    let row = index.photo(dir.join("a.jpg")).unwrap().unwrap();
    assert_eq!(row.caption.as_deref(), Some("Harbour at dusk"));
    assert_eq!(row.hidden, Some(true));

    // Edit every field, one write at a time, publishing after each.
    let edits = [
        DurableMetadata {
            star: Some(false),
            ..DurableMetadata::default()
        },
        DurableMetadata {
            caption: Some("Low tide, gulls\nover the pier".to_string()),
            ..DurableMetadata::default()
        },
        DurableMetadata {
            keywords: Some(vec!["gull".to_string(), "pier".to_string()]),
            ..DurableMetadata::default()
        },
        DurableMetadata {
            hidden: Some(false),
            ..DurableMetadata::default()
        },
        DurableMetadata {
            albums: Some(vec!["tok1".to_string(), "tok2".to_string()]),
            ..DurableMetadata::default()
        },
        DurableMetadata {
            capture_date: Some("2021-07-04T18:30:00".to_string()),
            ..DurableMetadata::default()
        },
        DurableMetadata {
            gps: Some((50.5, -4.25)),
            ..DurableMetadata::default()
        },
    ];
    for edit in &edits {
        let mut ini = load_sidecar(&dir);
        write_metadata(&mut ini, "a.jpg", edit);
        save_sidecar(&dir, &ini);
        assert_legacy_untouched(&dir);
        project(&dir, &mut index, "a.jpg");
    }

    let expected = DurableMetadata {
        star: Some(false),
        caption: Some("Low tide, gulls\nover the pier".to_string()),
        keywords: Some(vec!["gull".to_string(), "pier".to_string()]),
        hidden: Some(false),
        albums: Some(vec!["tok1".to_string(), "tok2".to_string()]),
        capture_date: Some("2021-07-04T18:30:00".to_string()),
        gps: Some((50.5, -4.25)),
    };
    let read = project(&dir, &mut index, "a.jpg");
    assert_eq!(read.metadata, expected);
    for (key, p) in &read.provenance {
        assert_eq!(*p, Provenance::FotellaSinceSeed, "{key}");
    }

    // Search, filter and sort.
    let q = |q: Query| names(&index.query(&q).unwrap());
    assert_eq!(
        q(Query {
            text: Some("GULLS".to_string()),
            ..Query::default()
        }),
        ["a.jpg"]
    );
    assert_eq!(
        q(Query {
            keyword: Some("Pier".to_string()),
            ..Query::default()
        }),
        ["a.jpg"]
    );
    assert_eq!(
        q(Query {
            starred_only: true,
            hidden: HiddenFilter::Include,
            ..Query::default()
        }),
        ["b.jpg"]
    );
    assert_eq!(q(Query::default()), ["a.jpg"]);
    assert_eq!(
        q(Query {
            hidden: HiddenFilter::Only,
            ..Query::default()
        }),
        ["b.jpg"]
    );
    assert_eq!(
        q(Query {
            album: Some("tok2".to_string()),
            hidden: HiddenFilter::Include,
            ..Query::default()
        }),
        ["a.jpg"]
    );
    assert_eq!(
        q(Query {
            hidden: HiddenFilter::Include,
            sort: SortKey::CaptureDate,
            ..Query::default()
        }),
        ["b.jpg", "a.jpg"]
    );
    assert_eq!(
        q(Query {
            hidden: HiddenFilter::Include,
            sort: SortKey::FileName,
            ..Query::default()
        }),
        ["a.jpg", "b.jpg"]
    );

    // Move `a.jpg` into `moved/` with its records.
    let before = index.photo(dir.join("a.jpg")).unwrap().unwrap();
    let id = index.id_for(dir.join("a.jpg")).unwrap();
    assert!(id.is_some());
    let moved = dir.join("moved");
    std::fs::create_dir_all(&moved).unwrap();
    std::fs::rename(dir.join("a.jpg"), moved.join("a.jpg")).unwrap();
    let mut src = load_sidecar(&dir);
    let mut dst = load_sidecar(&moved);
    move_records(&mut src, &mut dst, "a.jpg", "a.jpg").unwrap();
    save_sidecar(&dir, &src);
    save_sidecar(&moved, &dst);
    assert!(index
        .move_path(dir.join("a.jpg"), moved.join("a.jpg"))
        .unwrap());
    assert_eq!(index.id_for(moved.join("a.jpg")).unwrap(), id);
    assert_eq!(index.id_for(dir.join("a.jpg")).unwrap(), None);
    assert!(load_sidecar(&dir).section("fotella.meta:a.jpg").is_none());
    assert_legacy_untouched(&dir);

    // Restart and reproject from the new folder's sidecar. Provenance is not
    // compared: the destination folder has no legacy INI.
    drop(index);
    let mut index = CatalogIndex::open(&fx.db).unwrap();
    let read = project(&moved, &mut index, "a.jpg");
    assert_eq!(read.metadata, expected);
    let mut after = index.photo(moved.join("a.jpg")).unwrap().unwrap();
    assert_eq!(Some(after.id), id);
    after.path = before.path.clone();
    assert_eq!(after, before);
    assert_legacy_untouched(&dir);

    drop(index);
    fx.cleanup();
}

#[test]
fn future_schema_refused_without_mutation() {
    // Built without rusqlite: a real index is created, closed, and its
    // `PRAGMA user_version` (big-endian u32 at offset 60 of the SQLite
    // header) patched to a version this build does not know.
    let fx = Fixture::new("future-schema");
    let index = CatalogIndex::open(&fx.db).unwrap();
    drop(index);
    let wal = fx.db.with_extension("sqlite-wal");
    assert!(
        std::fs::metadata(&wal).map(|m| m.len() == 0).unwrap_or(true),
        "a clean close checkpoints the WAL into the main file"
    );
    let mut bytes = std::fs::read(&fx.db).unwrap();
    let future = SCHEMA_VERSION + 1;
    bytes[60..64].copy_from_slice(&(future as u32).to_be_bytes());
    // Header bytes 18 and 19 are the read and write format versions; 2 means
    // WAL. Set them back to 1 (rollback journal) so the read-only probe needs
    // no `-shm` file beside it.
    bytes[18] = 1;
    bytes[19] = 1;
    std::fs::write(&fx.db, &bytes).unwrap();

    match CatalogIndex::open(&fx.db) {
        Err(CatalogError::SchemaTooNew { found, supported }) => {
            assert_eq!(found, future);
            assert_eq!(supported, SCHEMA_VERSION);
        }
        Err(e) => panic!("expected SchemaTooNew, got {e}"),
        Ok(_) => panic!("a newer schema must be refused"),
    }
    assert_eq!(std::fs::read(&fx.db).unwrap(), bytes, "refused file is untouched");
    fx.cleanup();
}

#[test]
fn interrupted_migration_leaves_previous_version() {
    let fx = Fixture::new("interrupted");
    let failing: Step = |_| {
        Err(CatalogError::SchemaUnusable {
            reason: "injected".into(),
        })
    };
    let steps = [CatalogIndex::schema_steps()[0], failing];
    match CatalogIndex::open_with_steps(&fx.db, &steps) {
        Err(CatalogError::SchemaUnusable { reason }) => assert_eq!(reason, "injected"),
        Err(e) => panic!("expected the injected failure, got {e}"),
        Ok(_) => panic!("a failing step must fail the open"),
    }
    let index = CatalogIndex::open(&fx.db).unwrap();
    assert_eq!(index.schema_version().unwrap(), SCHEMA_VERSION);
    drop(index);
    fx.cleanup();
}

#[test]
fn sidecar_wins_over_stale_index() {
    let fx = Fixture::new("sidecar-wins");
    let dir = fx.photos.clone();
    write_file(&dir, "a.jpg", b"photo a bytes");
    let mut index = CatalogIndex::open(&fx.db).unwrap();
    scan_into(&mut index, &dir);

    let mut ini = load_sidecar(&dir);
    write_metadata(
        &mut ini,
        "a.jpg",
        &DurableMetadata {
            caption: Some("old caption".to_string()),
            ..DurableMetadata::default()
        },
    );
    save_sidecar(&dir, &ini);
    project(&dir, &mut index, "a.jpg");

    let mut ini = load_sidecar(&dir);
    write_metadata(
        &mut ini,
        "a.jpg",
        &DurableMetadata {
            caption: Some("new caption".to_string()),
            ..DurableMetadata::default()
        },
    );
    save_sidecar(&dir, &ini);
    let stale = index.photo(dir.join("a.jpg")).unwrap().unwrap();
    assert_eq!(stale.caption.as_deref(), Some("old caption"));

    let read = project(&dir, &mut index, "a.jpg");
    let row = index.photo(dir.join("a.jpg")).unwrap().unwrap();
    assert_eq!(read.metadata.caption.as_deref(), Some("new caption"));
    assert_eq!(row.caption, read.metadata.caption);
    drop(index);
    fx.cleanup();
}

#[test]
fn equal_bytes_distinct_identities() {
    let fx = Fixture::new("equal-bytes");
    let dir = fx.photos.clone();
    let same = b"identical payload";
    write_file(&dir, "a.jpg", same);
    write_file(&dir, "b.jpg", same);
    let mut index = CatalogIndex::open(&fx.db).unwrap();
    scan_into(&mut index, &dir);
    assert_eq!(index.hash_pending(10).unwrap(), 2);

    let mut ini = load_sidecar(&dir);
    for (name, caption) in [("a.jpg", "first"), ("b.jpg", "second")] {
        write_metadata(
            &mut ini,
            name,
            &DurableMetadata {
                caption: Some(caption.to_string()),
                ..DurableMetadata::default()
            },
        );
    }
    save_sidecar(&dir, &ini);
    project(&dir, &mut index, "a.jpg");
    project(&dir, &mut index, "b.jpg");

    let a = index.photo(dir.join("a.jpg")).unwrap().unwrap();
    let b = index.photo(dir.join("b.jpg")).unwrap().unwrap();
    assert_ne!(a.id, b.id);
    assert!(a.content_hash.is_some());
    assert_eq!(a.content_hash, b.content_hash);
    assert_eq!(
        index.exact_duplicates().unwrap(),
        vec![vec![a.path.clone(), b.path.clone()]]
    );
    assert_eq!(a.caption.as_deref(), Some("first"));
    assert_eq!(b.caption.as_deref(), Some("second"));
    drop(index);
    fx.cleanup();
}

#[test]
fn unreadable_sidecar_is_refused_untouched() {
    let fx = Fixture::new("unreadable");
    let dir = fx.photos.clone();
    write_file(&dir, "a.jpg", b"photo a bytes");
    let bad: &[u8] = b"[fotella.meta:a.jpg]\r\ncaption=\xff\xfe\r\n";
    let path = write_file(&dir, FOTELLA_SIDECAR, bad);
    let before = listing(&dir);

    let bytes = read_optional(&path).unwrap().unwrap();
    assert!(matches!(
        LosslessIni::parse_bytes(Some(&bytes)),
        Err(CatalogError::SidecarEncoding(_))
    ));
    assert_eq!(std::fs::read(&path).unwrap(), bad);
    assert_eq!(listing(&dir), before);
    assert!(!listing(&dir).iter().any(|n| n.ends_with(".bak")));
    fx.cleanup();
}
