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
//! Stars, captions, keywords and hidden are also covered through the app's
//! own `SidecarMetadata` store, and the capture date (derive, adjust, clear,
//! sort) through the same store's `MetadataStore` seam (the last two tests).
//!
//! Increment 6 adds, all through the app's own stores: the two-writer
//! conflict report, undo to an empty stack interleaved with metadata writes,
//! cache rebuild from the sidecars, sidecar and index disagreement, partial
//! folder-move recovery (one case per `MoveStep`), the duplicate groups, and
//! an injected failed save. The interrupted-migration and future-schema cases
//! stay direct on `CatalogIndex::open` because they happen before a store
//! exists. Still deferred: the albums and virtual albums surfaces beyond what
//! is covered above, and the Properties and EXIF surfaces.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use fotella_app::edits::SidecarEdits;
use fotella_app::metadata::{MoveStep, SidecarMetadata};
use fotella_app::sidecar::{publish, read_optional, FaultHook, Stage, FOTELLA_SIDECAR};
use fotella_catalog::{
    capture_date_from_unix, CatalogError, CatalogIndex, DurableMetadata, HiddenFilter, LosslessIni,
    PhotoRow, Provenance, Query, Scanner, SortKey, Step, SCHEMA_VERSION, SEEDABLE_KEYS,
};
use fotella_edit::{
    edit_section, move_records, read_metadata, seed_metadata_from_legacy, write_metadata,
    EditStack, MetadataRead, Op,
};
use fotella_ui::edit::EditStore;
use fotella_ui::metadata::{CaptureSource, MetaField, MetaFilter, MetadataStore, SearchQuery};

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
    let d = std::env::temp_dir().join(format!("fotella-p2-{}-{name}-{nanos}", std::process::id()));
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
    assert_eq!(
        now,
        LEGACY.as_bytes(),
        "the legacy INI must stay byte-identical"
    );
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

/// WI-08: the lock files the sidecar and album writers keep beside their file.
fn is_lock_file(name: &str) -> bool {
    name == ".fotella.ini.lock" || name == "fotella-albums.ini.lock"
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
    )
    .unwrap();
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
        write_metadata(&mut ini, "a.jpg", edit).unwrap();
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
        std::fs::metadata(&wal)
            .map(|m| m.len() == 0)
            .unwrap_or(true),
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
    assert_eq!(
        std::fs::read(&fx.db).unwrap(),
        bytes,
        "refused file is untouched"
    );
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
    )
    .unwrap();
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
    )
    .unwrap();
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
        )
        .unwrap();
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

/// A change that writes exactly one field.
fn only(f: impl FnOnce(&mut DurableMetadata)) -> DurableMetadata {
    let mut m = DurableMetadata::default();
    f(&mut m);
    m
}

#[test]
fn stars_captions_keywords_hidden_through_the_app_store() {
    let fx = Fixture::new("app-store");
    let dir = fx.photos.clone();
    let a = write_file(&dir, "a.jpg", b"photo a bytes");
    let b = write_file(&dir, "b.jpg", b"photo b bytes");
    let c = write_file(&dir, "c.jpg", b"photo c bytes");
    write_file(&dir, LEGACY_FILE, LEGACY.as_bytes());
    let all = vec![a.clone(), b.clone(), c.clone()];
    let sidecar = dir.join(FOTELLA_SIDECAR);

    // 1. Courtesy seed of a.jpg through the store.
    let mut index = CatalogIndex::open(&fx.db).unwrap();
    scan_into(&mut index, &dir);
    let store = SidecarMetadata::new(index, Some(LEGACY_FILE.to_string()));
    let report = store.project_all(&all).unwrap();
    assert_eq!(report.projected, 3);
    assert_eq!(report.seeded_folders, 1);
    assert!(report.refused.is_empty());
    let row = store.photo(&a).unwrap().unwrap();
    assert_eq!(row.star, Some(true));
    assert_eq!(row.caption.as_deref(), Some("Harbour at dusk"));
    assert_eq!(row.keywords, vec!["boat", "sea"]);
    assert_eq!(row.hidden, Some(true));
    assert_legacy_untouched(&dir);

    // 2. Restart: seeding is once, the sidecar is not rewritten.
    let index = store.into_index();
    drop(index);
    let index = CatalogIndex::open(&fx.db).unwrap();
    let store = SidecarMetadata::new(index, Some(LEGACY_FILE.to_string()));
    let before = std::fs::read(&sidecar).unwrap();
    let report = store.project_all(&all).unwrap();
    assert_eq!(report.seeded_folders, 0);
    assert_eq!(std::fs::read(&sidecar).unwrap(), before);
    let row = store.photo(&a).unwrap().unwrap();
    assert_eq!(row.star, Some(true));
    assert_eq!(row.caption.as_deref(), Some("Harbour at dusk"));
    assert_eq!(row.keywords, vec!["boat", "sea"]);
    assert_eq!(row.hidden, Some(true));

    // 3. One write per key, the legacy INI checked after every one.
    store.write(&b, &only(|m| m.star = Some(true))).unwrap();
    assert_legacy_untouched(&dir);
    assert_eq!(store.read(&b).unwrap().star, Some(true));
    assert_eq!(store.photo(&b).unwrap().unwrap().star, Some(true));

    store.write(&a, &only(|m| m.star = Some(false))).unwrap();
    assert_legacy_untouched(&dir);
    assert_eq!(store.read(&a).unwrap().star, Some(false));
    assert_eq!(store.photo(&a).unwrap().unwrap().star, Some(false));

    let tide = "Low tide\nover the pier";
    store
        .write(&a, &only(|m| m.caption = Some(tide.to_string())))
        .unwrap();
    assert_legacy_untouched(&dir);
    assert_eq!(store.read(&a).unwrap().caption.as_deref(), Some(tide));
    assert_eq!(
        store.photo(&a).unwrap().unwrap().caption.as_deref(),
        Some(tide)
    );

    store
        .write(&b, &only(|m| m.caption = Some("to be cleared".to_string())))
        .unwrap();
    store
        .write(&b, &only(|m| m.caption = Some(String::new())))
        .unwrap();
    assert_legacy_untouched(&dir);
    assert_eq!(store.read(&b).unwrap().caption.as_deref(), Some(""));
    assert_eq!(
        store.photo(&b).unwrap().unwrap().caption.as_deref(),
        Some("")
    );

    let words = vec!["gull".to_string(), "pier".to_string()];
    store
        .write(&a, &only(|m| m.keywords = Some(words.clone())))
        .unwrap();
    assert_legacy_untouched(&dir);
    assert_eq!(store.read(&a).unwrap().keywords, Some(words.clone()));
    assert_eq!(store.photo(&a).unwrap().unwrap().keywords, words);

    store.write(&a, &only(|m| m.hidden = Some(false))).unwrap();
    assert_legacy_untouched(&dir);
    assert_eq!(store.read(&a).unwrap().hidden, Some(false));
    assert_eq!(store.photo(&a).unwrap().unwrap().hidden, Some(false));

    store.write(&c, &only(|m| m.hidden = Some(true))).unwrap();
    assert_legacy_untouched(&dir);
    assert_eq!(store.read(&c).unwrap().hidden, Some(true));
    assert_eq!(store.photo(&c).unwrap().unwrap().hidden, Some(true));

    // 4. Search.
    let q = Query {
        text: Some("TIDE".to_string()),
        hidden: HiddenFilter::Include,
        ..Query::default()
    };
    assert_eq!(names(&store.query(&q).unwrap()), vec!["a.jpg"]);
    let q = Query {
        keyword: Some("PIER".to_string()),
        ..Query::default()
    };
    assert_eq!(names(&store.query(&q).unwrap()), vec!["a.jpg"]);

    // 5. Star and hidden filters.
    let q = Query {
        starred_only: true,
        hidden: HiddenFilter::Include,
        ..Query::default()
    };
    assert_eq!(names(&store.query(&q).unwrap()), vec!["b.jpg"]);
    let q = Query {
        hidden: HiddenFilter::Only,
        ..Query::default()
    };
    assert_eq!(names(&store.query(&q).unwrap()), vec!["c.jpg"]);
    assert_eq!(
        names(&store.query(&Query::default()).unwrap()),
        vec!["a.jpg", "b.jpg"]
    );
    let q = Query {
        hidden: HiddenFilter::Include,
        ..Query::default()
    };
    assert_eq!(
        names(&store.query(&q).unwrap()),
        vec!["a.jpg", "b.jpg", "c.jpg"]
    );

    // 6. Reopen: identical without reprojecting, and again after it.
    let rows: Vec<Option<PhotoRow>> = all.iter().map(|p| store.photo(p).unwrap()).collect();
    let metas: Vec<DurableMetadata> = all.iter().map(|p| store.read(p).unwrap()).collect();
    drop(store);
    let index = CatalogIndex::open(&fx.db).unwrap();
    let store = SidecarMetadata::new(index, Some(LEGACY_FILE.to_string()));
    let reopened: Vec<Option<PhotoRow>> = all.iter().map(|p| store.photo(p).unwrap()).collect();
    assert_eq!(reopened, rows);
    let report = store.project_all(&all).unwrap();
    assert_eq!(report.seeded_folders, 0);
    let reprojected: Vec<Option<PhotoRow>> = all.iter().map(|p| store.photo(p).unwrap()).collect();
    assert_eq!(reprojected, rows);
    let again: Vec<DurableMetadata> = all.iter().map(|p| store.read(p).unwrap()).collect();
    assert_eq!(again, metas);
    assert_legacy_untouched(&dir);
    assert_eq!(
        // WI-08: the sidecar lock file persists by design.
        listing(&dir)
            .into_iter()
            .filter(|n| !is_lock_file(n))
            .collect::<Vec<_>>(),
        vec![".fotella.ini", ".legacy.ini", "a.jpg", "b.jpg", "c.jpg"]
    );
    drop(store);
    fx.cleanup();
}

/// The row's capture value and source for `p`.
fn capture_row(store: &SidecarMetadata, p: &Path) -> (Option<String>, Option<String>) {
    let row = store.photo(p).unwrap().unwrap();
    (row.capture_date, row.capture_date_source)
}

fn some2(v: &str, s: &str) -> (Option<String>, Option<String>) {
    (Some(v.to_string()), Some(s.to_string()))
}

#[test]
fn adjust_date_through_the_app_store() {
    let fx = Fixture::new("adjust-date");
    let dir = fx.photos.clone();
    let e =
        fotella_app::fixtures::write_photo_taken(&dir, "e.jpg", b"2019:05:05 10:00:00").unwrap();
    let m = write_file(&dir, "m.jpg", b"photo m bytes, no EXIF");
    // 2020-01-01T00:00:00 UTC: after e's EXIF date, before e's override.
    let known: i64 = 1_577_836_800;
    std::fs::File::options()
        .write(true)
        .open(&m)
        .unwrap()
        .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(known as u64))
        .unwrap();
    let m_date = capture_date_from_unix(known).unwrap();
    assert_eq!(m_date, "2020-01-01T00:00:00");
    write_file(&dir, LEGACY_FILE, LEGACY.as_bytes());
    let all = vec![e.clone(), m.clone()];
    let sidecar = dir.join(FOTELLA_SIDECAR);
    let open = || {
        let mut index = CatalogIndex::open(&fx.db).unwrap();
        scan_into(&mut index, &dir);
        let store = SidecarMetadata::new(index, Some(LEGACY_FILE.to_string()));
        assert_eq!(store.project_all(&all).unwrap().projected, 2);
        store
    };
    let has_key = |name: &str| {
        load_sidecar(&dir)
            .section(&format!("fotella.meta:{name}"))
            .and_then(|s| s.get("capture_date").map(str::to_owned))
    };

    // a. Derived dates and their sources; load agrees with the row.
    let store = open();
    assert_eq!(
        capture_row(&store, &e),
        some2("2019-05-05T10:00:00", "exif")
    );
    assert_eq!(capture_row(&store, &m), some2(&m_date, "mtime"));
    let c = MetadataStore::load(&store, &e).unwrap().capture.unwrap();
    assert_eq!(
        (c.value.as_str(), c.source),
        ("2019-05-05T10:00:00", CaptureSource::Exif)
    );
    let c = MetadataStore::load(&store, &m).unwrap().capture.unwrap();
    assert_eq!(
        (c.value.as_str(), c.source),
        (m_date.as_str(), CaptureSource::Mtime)
    );
    assert_legacy_untouched(&dir);
    // e. EXIF order: e (2019) before m (2020).
    assert_eq!(store.capture_order().unwrap(), vec![e.clone(), m.clone()]);

    // b. The override beats EXIF.
    let c = store.set_capture_date(&e, "2021-07-04 18:30").unwrap();
    assert_eq!(
        (c.value.as_str(), c.source),
        ("2021-07-04T18:30:00", CaptureSource::Fotella)
    );
    assert_legacy_untouched(&dir);
    assert_eq!(
        capture_row(&store, &e),
        some2("2021-07-04T18:30:00", "fotella")
    );
    assert_eq!(has_key("e.jpg").as_deref(), Some("2021-07-04T18:30:00"));
    assert!(String::from_utf8(std::fs::read(&sidecar).unwrap())
        .unwrap()
        .contains("capture_date=2021-07-04T18:30:00"));

    // c. An impossible date is refused with zero writes.
    let before = std::fs::read(&sidecar).unwrap();
    let row = store.photo(&e).unwrap();
    let err = store.set_capture_date(&e, "2021-02-30").unwrap_err();
    assert!(err.contains("2021-02-30") && err.contains("e.jpg"), "{err}");
    assert_eq!(std::fs::read(&sidecar).unwrap(), before);
    assert_eq!(store.photo(&e).unwrap(), row);
    assert_legacy_untouched(&dir);

    // d. Restart: the override survives a fresh projection.
    drop(store.into_index());
    let store = open();
    assert_eq!(
        capture_row(&store, &e),
        some2("2021-07-04T18:30:00", "fotella")
    );
    assert_eq!(capture_row(&store, &m), some2(&m_date, "mtime"));
    assert_legacy_untouched(&dir);

    // e. Override order: m (2020) before e (2021).
    assert_eq!(store.capture_order().unwrap(), vec![m.clone(), e.clone()]);

    // f. Clear removes the key and the date reverts to EXIF.
    let meta = MetadataStore::clear(&store, &e, MetaField::CaptureDate).unwrap();
    let c = meta.capture.unwrap();
    assert_eq!(
        (c.value.as_str(), c.source),
        ("2019-05-05T10:00:00", CaptureSource::Exif)
    );
    assert_legacy_untouched(&dir);
    assert_eq!(has_key("e.jpg"), None);
    assert!(!String::from_utf8(std::fs::read(&sidecar).unwrap())
        .unwrap()
        .contains("capture_date="));
    assert_eq!(
        capture_row(&store, &e),
        some2("2019-05-05T10:00:00", "exif")
    );
    assert_eq!(store.capture_order().unwrap(), vec![e.clone(), m.clone()]);

    let c = store.set_capture_date(&m, "2018-01-01").unwrap();
    assert_eq!(
        (c.value.as_str(), c.source),
        ("2018-01-01T00:00:00", CaptureSource::Fotella)
    );
    assert_legacy_untouched(&dir);
    let meta = MetadataStore::clear(&store, &m, MetaField::CaptureDate).unwrap();
    let c = meta.capture.unwrap();
    assert_eq!(
        (c.value.as_str(), c.source),
        (m_date.as_str(), CaptureSource::Mtime)
    );
    assert_legacy_untouched(&dir);
    assert_eq!(capture_row(&store, &m), some2(&m_date, "mtime"));
    assert_eq!(has_key("m.jpg"), None);

    // g. Clearing an absent override writes nothing.
    let before = std::fs::read(&sidecar).unwrap();
    let meta = MetadataStore::clear(&store, &e, MetaField::CaptureDate).unwrap();
    assert_eq!(meta.capture.unwrap().source, CaptureSource::Exif);
    assert_eq!(std::fs::read(&sidecar).unwrap(), before);
    assert_legacy_untouched(&dir);

    drop(store);
    fx.cleanup();
}

/// The album book file kept beside the index database.
fn book_path(fx: &Fixture) -> PathBuf {
    fx.db.with_file_name("fotella-albums.ini")
}

/// Open the store over the fixture's index, scanned and projected for `dirs`.
fn open_album_store(fx: &Fixture, dirs: &[&Path], all: &[PathBuf]) -> SidecarMetadata {
    let mut index = CatalogIndex::open(&fx.db).unwrap();
    for dir in dirs {
        scan_into(&mut index, dir);
    }
    let store =
        SidecarMetadata::new(index, Some(LEGACY_FILE.to_string())).with_album_book(book_path(fx));
    store.project_all(all).unwrap();
    store
}

fn found(store: &SidecarMetadata, text: &str, album: Option<&str>) -> Vec<PathBuf> {
    let mut paths = store
        .search(&SearchQuery {
            text: text.to_string(),
            album: album.map(str::to_string),
            filter: MetaFilter {
                starred_only: false,
                show_hidden: true,
            },
        })
        .unwrap()
        .unwrap();
    paths.sort();
    paths
}

#[test]
fn album_title_survives_restart() {
    let fx = Fixture::new("album-title");
    let dir = fx.photos.clone();
    let a = write_file(&dir, "a.jpg", b"photo a bytes");
    write_file(&dir, LEGACY_FILE, LEGACY.as_bytes());
    let all = vec![a.clone()];
    let book = book_path(&fx);

    let store = open_album_store(&fx, &[&dir], &all);
    let made = store
        .create_album("  Lisbon, 2019  ", "Two\nweeks")
        .unwrap();
    assert_eq!(made.title, "Lisbon, 2019");
    assert_eq!(made.members, 0);
    assert!(made.token.starts_with("fa-"));
    assert!(store.albums().unwrap().contains(&made));

    drop(store.into_index());
    let store = open_album_store(&fx, &[&dir], &all);
    let listed: Vec<_> = store
        .albums()
        .unwrap()
        .into_iter()
        .filter(|i| i.token == made.token)
        .collect();
    assert_eq!(listed, vec![made.clone()]);

    let renamed = store
        .describe_album(&made.token, "Lisbon trip", "June")
        .unwrap();
    assert_eq!(renamed.token, made.token);
    drop(store.into_index());
    let store = open_album_store(&fx, &[&dir], &all);
    let listed = store.albums().unwrap();
    let got = listed.iter().find(|i| i.token == made.token).unwrap();
    assert_eq!(
        (got.title.as_str(), got.description.as_str()),
        ("Lisbon trip", "June")
    );

    // An empty title writes nothing, and an unknown token is refused.
    let before = std::fs::read(&book).unwrap();
    let sidecar_before = std::fs::read(dir.join(FOTELLA_SIDECAR)).ok();
    assert!(store.describe_album(&made.token, "  ", "x").is_err());
    assert!(store.create_album("", "x").is_err());
    let e = store
        .describe_album("fa-nosuchalbum0000", "T", "")
        .unwrap_err();
    assert!(e.contains("no such album fa-nosuchalbum0000"), "{e}");
    assert_eq!(std::fs::read(&book).unwrap(), before);
    assert_eq!(
        std::fs::read(dir.join(FOTELLA_SIDECAR)).ok(),
        sidecar_before
    );
    assert_legacy_untouched(&dir);

    drop(store);
    fx.cleanup();
}

#[test]
fn album_membership_survives_a_move() {
    let fx = Fixture::new("album-move");
    let dir = fx.photos.clone();
    let a = write_file(&dir, "a.jpg", b"photo a bytes");
    let b = write_file(&dir, "b.jpg", b"photo b bytes");
    write_file(&dir, LEGACY_FILE, LEGACY.as_bytes());
    let all = vec![a.clone(), b.clone()];

    let store = open_album_store(&fx, &[&dir], &all);
    let album = store.create_album("Moves", "").unwrap();
    store.add_to_album(&b, &album.token).unwrap();
    // Adding again writes nothing.
    let sidecar = dir.join(FOTELLA_SIDECAR);
    let before = std::fs::read(&sidecar).unwrap();
    store.add_to_album(&b, &album.token).unwrap();
    assert_eq!(std::fs::read(&sidecar).unwrap(), before);
    assert!(store.add_to_album(&b, "fa-nosuchalbum0000").is_err());
    assert_eq!(found(&store, "", Some(&album.token)), vec![b.clone()]);
    assert_legacy_untouched(&dir);

    // Move b.jpg through the store: file, records and index row together.
    let moved = dir.join("moved");
    std::fs::create_dir_all(&moved).unwrap();
    let new_b = store.move_photo(&b, &moved).unwrap();
    assert_eq!(new_b, moved.join("b.jpg"));
    assert!(!b.exists());
    assert_eq!(found(&store, "", Some(&album.token)), vec![new_b.clone()]);
    drop(store.into_index());

    let all = vec![a.clone(), new_b.clone()];
    let store = open_album_store(&fx, &[&dir, &moved], &all);
    assert_eq!(found(&store, "", Some(&album.token)), vec![new_b.clone()]);
    let listed = store.albums().unwrap();
    let got = listed.iter().find(|i| i.token == album.token).unwrap();
    assert_eq!(got.members, 1);
    assert_legacy_untouched(&dir);

    // Removing empties the list, as an emptied keyword list does.
    store.remove_from_album(&new_b, &album.token).unwrap();
    assert!(found(&store, "", Some(&album.token)).is_empty());
    let listed = store.albums().unwrap();
    assert_eq!(
        listed
            .iter()
            .find(|i| i.token == album.token)
            .unwrap()
            .members,
        0
    );
    assert_legacy_untouched(&dir);

    drop(store);
    fx.cleanup();
}

/// Everything the move tests set on `b.jpg`: star, caption, keywords, hidden,
/// a capture date override, an album, and an edit section in the sidecar.
fn decorate_b(store: &SidecarMetadata, dir: &Path, b: &Path) -> String {
    let mut m = store.load(b).unwrap();
    m.star = true;
    store.save(b, MetaField::Star, &m).unwrap();
    m.caption = "Quay at noon".to_string();
    store.save(b, MetaField::Caption, &m).unwrap();
    m.keywords = vec!["boat".to_string(), "sea".to_string()];
    store.save(b, MetaField::Keywords, &m).unwrap();
    m.hidden = true;
    store.save(b, MetaField::Hidden, &m).unwrap();
    store.set_capture_date(b, "2019-05-06 07:08").unwrap();
    let album = store.create_album("Carried", "").unwrap();
    store.add_to_album(b, &album.token).unwrap();
    // Setup, not the operation under test: an edit section for b.jpg.
    let mut ini = load_sidecar(dir);
    ini.set(&edit_section("b.jpg"), "exposure", "0.5");
    ini.set("fotella.undo:b.jpg", "step1", "x");
    save_sidecar(dir, &ini);
    album.token
}

fn bytes_of(p: &Path) -> Option<Vec<u8>> {
    std::fs::read(p).ok()
}

#[test]
fn move_through_the_app_store_keeps_every_value() {
    let fx = Fixture::new("move-keeps");
    let dir = fx.photos.clone();
    let moved = dir.join("moved");
    std::fs::create_dir_all(&moved).unwrap();
    let a = write_file(&dir, "a.jpg", b"photo a bytes");
    let b = write_file(&dir, "b.jpg", b"photo b bytes");
    write_file(&dir, LEGACY_FILE, LEGACY.as_bytes());
    write_file(&moved, LEGACY_FILE, LEGACY.as_bytes());
    let all = vec![a.clone(), b.clone()];

    let store = open_album_store(&fx, &[&dir, &moved], &all);
    let token = decorate_b(&store, &dir, &b);
    let before = store.load(&b).unwrap();
    assert!(before.star && before.hidden);
    let cap = before.capture.clone().unwrap();
    assert_eq!(
        (cap.value.as_str(), cap.source),
        ("2019-05-06T07:08:00", CaptureSource::Fotella)
    );
    let members_before = store
        .albums()
        .unwrap()
        .iter()
        .find(|i| i.token == token)
        .unwrap()
        .members;
    assert_eq!(found(&store, "Quay", None), vec![b.clone()]);
    let a_section_before = load_sidecar(&dir)
        .section("fotella.meta:a.jpg")
        .map(|s| format!("{:?}", s.entries()));
    let id_before = store.photo(&b).unwrap().unwrap().id;

    let new_b = store.move_photo(&b, &moved).unwrap();
    assert_eq!(new_b, moved.join("b.jpg"));
    assert!(!b.exists() && new_b.exists());
    assert_eq!(std::fs::read(&new_b).unwrap(), b"photo b bytes");
    assert_eq!(store.load(&new_b).unwrap(), before);
    let cap = store.load(&new_b).unwrap().capture.unwrap();
    assert_eq!(
        (cap.value.as_str(), cap.source),
        ("2019-05-06T07:08:00", CaptureSource::Fotella)
    );
    assert_eq!(found(&store, "", Some(&token)), vec![new_b.clone()]);
    assert_eq!(found(&store, "Quay", None), vec![new_b.clone()]);
    let members_after = store
        .albums()
        .unwrap()
        .iter()
        .find(|i| i.token == token)
        .unwrap()
        .members;
    assert_eq!(members_after, members_before);

    let dst = load_sidecar(&moved);
    assert!(dst.section("fotella.meta:b.jpg").is_some());
    assert!(dst.section("fotella.edit:b.jpg").is_some());
    assert!(dst.section("fotella.undo:b.jpg").is_some());
    let src = load_sidecar(&dir);
    for kind in ["meta", "edit", "undo", "redo"] {
        assert!(src.section(&format!("fotella.{kind}:b.jpg")).is_none());
    }
    assert_eq!(
        src.section("fotella.meta:a.jpg")
            .map(|s| format!("{:?}", s.entries())),
        a_section_before
    );
    assert_legacy_untouched(&dir);
    assert_legacy_untouched(&moved);

    // Same row id through a fresh read of the index.
    let index = store.into_index();
    assert_eq!(index.id_for(&new_b).unwrap(), Some(id_before));
    assert_eq!(index.id_for(&b).unwrap(), None);
    drop(index);

    // Reopen over both folders.
    let all = vec![a.clone(), new_b.clone()];
    let store = open_album_store(&fx, &[&dir, &moved], &all);
    assert_eq!(store.load(&new_b).unwrap(), before);
    assert_eq!(found(&store, "", Some(&token)), vec![new_b.clone()]);
    assert_legacy_untouched(&dir);
    assert_legacy_untouched(&moved);
    drop(store);
    fx.cleanup();
}

#[test]
fn move_into_an_occupied_destination_changes_nothing() {
    let fx = Fixture::new("move-refused");
    let dir = fx.photos.clone();
    let moved = dir.join("moved");
    std::fs::create_dir_all(&moved).unwrap();
    let a = write_file(&dir, "a.jpg", b"photo a bytes");
    let b = write_file(&dir, "b.jpg", b"photo b bytes");
    write_file(&dir, LEGACY_FILE, LEGACY.as_bytes());
    let all = vec![a.clone(), b.clone()];
    let store = open_album_store(&fx, &[&dir, &moved], &all);
    decorate_b(&store, &dir, &b);
    let new_b = moved.join("b.jpg");

    let src_sidecar = dir.join(FOTELLA_SIDECAR);
    let dst_sidecar = moved.join(FOTELLA_SIDECAR);
    let snap = |store: &SidecarMetadata| {
        (
            bytes_of(&b),
            bytes_of(&new_b),
            bytes_of(&src_sidecar),
            bytes_of(&dst_sidecar),
            store.photo(&b).unwrap().map(|r| r.id),
            store.photo(&new_b).unwrap().map(|r| r.id),
        )
    };

    // (1) A file already sits at the destination.
    write_file(&moved, "b.jpg", b"squatter");
    let before = snap(&store);
    assert!(store.move_photo(&b, &moved).is_err());
    assert_eq!(snap(&store), before);
    assert!(before.4.is_some() && before.5.is_none());
    std::fs::remove_file(&new_b).unwrap();

    // (2) The destination sidecar already holds b.jpg's meta section.
    let mut ini = load_sidecar(&moved);
    ini.set("fotella.meta:b.jpg", "star", "yes");
    save_sidecar(&moved, &ini);
    let before = snap(&store);
    assert!(before.1.is_none() && before.3.is_some());
    let err = store.move_photo(&b, &moved).unwrap_err();
    assert!(err.contains("b.jpg"), "{err}");
    assert_eq!(snap(&store), before);

    // (3) Moving into the photo's own folder.
    let before = snap(&store);
    let err = store.move_photo(&b, &dir).unwrap_err();
    assert!(err.contains("already in"), "{err}");
    assert_eq!(snap(&store), before);
    assert_legacy_untouched(&dir);

    drop(store);
    fx.cleanup();
}

#[test]
fn copy_through_the_app_store_carries_metadata_not_history() {
    let fx = Fixture::new("copy-carries");
    let dir = fx.photos.clone();
    let other = fx.root.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let a = write_file(&dir, "a.jpg", b"photo a bytes");
    let b = write_file(&dir, "b.jpg", b"photo b bytes");
    write_file(&dir, LEGACY_FILE, LEGACY.as_bytes());
    write_file(&other, LEGACY_FILE, LEGACY.as_bytes());
    let all = vec![a.clone(), b.clone()];
    let store = open_album_store(&fx, &[&dir, &other], &all);
    let token = decorate_b(&store, &dir, &b);
    let before = store.load(&b).unwrap();
    let src_bytes = bytes_of(&dir.join(FOTELLA_SIDECAR));
    let src_id = store.photo(&b).unwrap().unwrap().id;

    let copy = store.copy_photo(&b, &other).unwrap();
    assert_eq!(copy, other.join("b.jpg"));
    assert_eq!(std::fs::read(&copy).unwrap(), b"photo b bytes");
    let got = store.load(&copy).unwrap();
    assert_eq!(
        (got.star, &got.caption, &got.keywords, got.hidden),
        (
            before.star,
            &before.caption,
            &before.keywords,
            before.hidden
        )
    );
    assert!(store.read(&copy).unwrap().albums.unwrap().contains(&token));
    assert_eq!(store.load(&b).unwrap(), before);
    assert_eq!(bytes_of(&dir.join(FOTELLA_SIDECAR)), src_bytes);
    assert!(b.exists());
    let copy_id = store.photo(&copy).unwrap().unwrap().id;
    assert_ne!(copy_id, src_id);
    assert_eq!(store.photo(&b).unwrap().unwrap().id, src_id);

    let dst = load_sidecar(&other);
    assert!(dst.section("fotella.meta:b.jpg").is_some());
    assert!(dst.section("fotella.edit:b.jpg").is_some());
    assert!(dst.section("fotella.undo:b.jpg").is_none());
    assert!(dst.section("fotella.redo:b.jpg").is_none());
    assert_legacy_untouched(&dir);
    assert_legacy_untouched(&other);

    // A second copy onto the same name is refused.
    assert!(store.copy_photo(&b, &other).is_err());

    drop(store);
    fx.cleanup();
}

#[test]
fn search_by_caption_keyword_file_name_and_album() {
    let fx = Fixture::new("album-search");
    let dir = fx.photos.clone();
    let a = write_file(&dir, "a.jpg", b"photo a bytes");
    let b = write_file(&dir, "b.jpg", b"photo b bytes");
    let c = write_file(&dir, "c.jpg", b"photo c bytes");
    let d = write_file(&dir, "d.jpg", b"photo d bytes");
    write_file(&dir, LEGACY_FILE, LEGACY.as_bytes());
    let all = vec![a.clone(), b.clone(), c.clone(), d.clone()];

    let store = open_album_store(&fx, &[&dir], &all);
    let meta = |f: fn(&mut fotella_ui::metadata::PhotoMeta)| {
        let mut m = fotella_ui::metadata::PhotoMeta::default();
        f(&mut m);
        m
    };
    store
        .save(
            &b,
            MetaField::Caption,
            &meta(|m| m.caption = "Sunset over the pier".to_string()),
        )
        .unwrap();
    store
        .save(
            &c,
            MetaField::Keywords,
            &meta(|m| m.keywords = vec!["lighthouse".to_string()]),
        )
        .unwrap();
    let album = store.create_album("Lisbon holiday", "").unwrap();
    store.add_to_album(&d, &album.token).unwrap();

    assert_eq!(found(&store, "pier", None), vec![b.clone()]);
    assert_eq!(found(&store, "LIGHTHOUSE", None), vec![c.clone()]);
    assert_eq!(found(&store, "lisbon", None), vec![d.clone()]);
    assert_eq!(found(&store, "c.jp", None), vec![c.clone()]);
    assert_eq!(found(&store, "", Some(&album.token)), vec![d.clone()]);
    assert_eq!(
        found(&store, "pier", Some(&album.token)),
        Vec::<PathBuf>::new()
    );

    // The legacy album name "Trip" is never a title: a.jpg is only linked to
    // it through the legacy [.album:tok1] section.
    assert_eq!(
        store.read(&a).unwrap().albums.as_deref(),
        Some(&["tok1".to_string()][..])
    );
    assert_eq!(found(&store, "Trip", None), Vec::<PathBuf>::new());
    assert!(store.albums().unwrap().iter().all(|i| i.title != "Trip"));
    assert_legacy_untouched(&dir);

    drop(store);
    fx.cleanup();
}

// ---------------------------------------------------------------------------
// Increment 6: recovery, conflicts, duplicates, rebuild, faults.
// ---------------------------------------------------------------------------

/// Every indexed row, hidden included, in the default order.
fn all_rows(store: &SidecarMetadata) -> Vec<PhotoRow> {
    store
        .query(&Query {
            hidden: HiddenFilter::Include,
            ..Query::default()
        })
        .unwrap()
}

/// Rows with the working id cleared, for comparing across a rebuild.
fn rows_without_ids(store: &SidecarMetadata) -> Vec<PhotoRow> {
    all_rows(store)
        .into_iter()
        .map(|mut r| {
            r.id = 0;
            r
        })
        .collect()
}

fn caption_hits(store: &SidecarMetadata, text: &str) -> Vec<String> {
    names(
        &store
            .query(&Query {
                text: Some(text.to_string()),
                hidden: HiddenFilter::Include,
                ..Query::default()
            })
            .unwrap(),
    )
}

fn save_caption(store: &SidecarMetadata, p: &Path, caption: &str) {
    let mut m = store.load(p).unwrap();
    m.caption = caption.to_string();
    store.save(p, MetaField::Caption, &m).unwrap();
}

#[test]
fn legacy_writer_after_cutover_is_a_conflict() {
    let fx = Fixture::new("legacy-conflict");
    let dir = fx.photos.clone();
    let a = write_file(&dir, "a.jpg", b"photo a bytes");
    let b = write_file(&dir, "b.jpg", b"photo b bytes");
    write_file(&dir, LEGACY_FILE, LEGACY.as_bytes());
    let all = vec![a.clone(), b.clone()];
    let store = open_album_store(&fx, &[&dir], &all);

    // Seeded from the legacy INI, then changed in Fotella through the store.
    assert_eq!(store.load(&a).unwrap().caption, "Harbour at dusk");
    save_caption(&store, &a, "Mine");
    assert!(store.conflicts(&all).unwrap().is_empty());

    // The legacy app rewrites its own value after the cutover.
    let rewritten = LEGACY.replace("Harbour at dusk", "Rewritten by the legacy app");
    assert_ne!(rewritten, LEGACY);
    std::fs::write(dir.join(LEGACY_FILE), &rewritten).unwrap();
    let legacy_snapshot = std::fs::read(dir.join(LEGACY_FILE)).unwrap();

    let read = read_metadata(&load_sidecar(&dir), load_legacy(&dir).as_ref(), "a.jpg").unwrap();
    let caption = read
        .provenance
        .iter()
        .find(|(k, _)| *k == "caption")
        .unwrap();
    assert_eq!(caption.1, Provenance::Conflict);
    assert_eq!(store.conflicts(&all).unwrap(), vec![a.clone()]);
    // The Fotella value stays authoritative.
    assert_eq!(store.load(&a).unwrap().caption, "Mine");
    assert_eq!(store.read(&a).unwrap().caption.as_deref(), Some("Mine"));

    // More store activity never writes the legacy file or resolves the conflict.
    let mut m = store.load(&a).unwrap();
    m.star = false;
    store.save(&a, MetaField::Star, &m).unwrap();
    store.project_all(&all).unwrap();
    assert_eq!(store.conflicts(&all).unwrap(), vec![a.clone()]);
    assert_eq!(store.load(&a).unwrap().caption, "Mine");
    assert_eq!(
        std::fs::read(dir.join(LEGACY_FILE)).unwrap(),
        legacy_snapshot,
        "the store must not write the legacy INI"
    );
    drop(store);
    fx.cleanup();
}

#[test]
fn undo_to_empty_interleaved_with_metadata() {
    let fx = Fixture::new("undo-interleave");
    let dir = fx.photos.clone();
    let a = write_file(&dir, "a.jpg", b"photo a bytes");
    write_file(&dir, LEGACY_FILE, LEGACY.as_bytes());
    let all = vec![a.clone()];
    let store = open_album_store(&fx, &[&dir], &all);
    let edits = SidecarEdits::with_governor(
        fotella_core::PerformanceSettings::default()
            .memory_governor()
            .unwrap(),
    );

    let mut stack = EditStack::new();
    stack.set(Op::Exposure(0.5)).unwrap();
    edits.save(&a, &stack).unwrap();
    assert!(load_sidecar(&dir).section(&edit_section("a.jpg")).is_some());
    save_caption(&store, &a, "between edits");
    let mut m = store.load(&a).unwrap();
    m.keywords = vec!["pier".to_string()];
    store.save(&a, MetaField::Keywords, &m).unwrap();
    let with_meta = store.load(&a).unwrap();
    assert_legacy_untouched(&dir);

    // Undo the one edit: the stack is empty again.
    let mut stack = edits.load(&a).unwrap();
    assert!(stack.undo().unwrap().is_some());
    assert!(stack.is_empty());
    edits.save(&a, &stack).unwrap();
    let ini = load_sidecar(&dir);
    assert!(
        ini.section(&edit_section("a.jpg"))
            .is_none_or(|s| s.entries().is_empty()),
        "the edit section is gone or empty after undo to empty"
    );
    assert!(edits.load(&a).unwrap().is_empty());
    assert_eq!(store.load(&a).unwrap(), with_meta, "metadata survives undo");
    assert_legacy_untouched(&dir);

    // A metadata write after the undo keeps both sides right.
    let mut m = store.load(&a).unwrap();
    m.star = true;
    store.save(&a, MetaField::Star, &m).unwrap();
    let after = store.load(&a).unwrap();
    assert!(after.star);
    assert_eq!(after.caption, "between edits");
    assert_eq!(after.keywords, vec!["pier".to_string()]);
    assert!(edits.load(&a).unwrap().is_empty());
    assert!(!store.photo(&a).unwrap().unwrap().has_edits);
    assert_legacy_untouched(&dir);
    drop(store);
    fx.cleanup();
}

#[test]
fn cache_rebuild_from_sidecars_through_the_store() {
    let fx = Fixture::new("cache-rebuild");
    let dir = fx.photos.clone();
    let a = write_file(&dir, "a.jpg", b"photo a bytes");
    let b = write_file(&dir, "b.jpg", b"photo b bytes");
    write_file(&dir, LEGACY_FILE, LEGACY.as_bytes());
    let all = vec![a.clone(), b.clone()];

    let store = open_album_store(&fx, &[&dir], &all);
    let mut m = store.load(&a).unwrap();
    m.star = true;
    store.save(&a, MetaField::Star, &m).unwrap();
    m.keywords = vec!["boat".to_string(), "quay".to_string()];
    store.save(&a, MetaField::Keywords, &m).unwrap();
    store.set_capture_date(&a, "2018-03-04 05:06").unwrap();
    save_caption(&store, &b, "Second photo");
    let mut m = store.load(&b).unwrap();
    m.hidden = true;
    store.save(&b, MetaField::Hidden, &m).unwrap();
    let loads = (store.load(&a).unwrap(), store.load(&b).unwrap());
    let rows = rows_without_ids(&store);
    assert_eq!(rows.len(), 2);
    drop(store);

    // The cache is deleted outright, with any journal files beside it.
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut f = fx.db.clone().into_os_string();
        f.push(suffix);
        let _ = std::fs::remove_file(PathBuf::from(f));
    }
    assert!(!fx.db.exists());

    let store = open_album_store(&fx, &[&dir], &all);
    assert_eq!(rows_without_ids(&store), rows);
    assert_eq!((store.load(&a).unwrap(), store.load(&b).unwrap()), loads);
    assert_eq!(caption_hits(&store, "Second"), vec!["b.jpg".to_string()]);
    assert_legacy_untouched(&dir);
    drop(store);
    fx.cleanup();
}

#[test]
fn sidecar_and_index_disagreement_resolves_to_the_sidecar() {
    let fx = Fixture::new("store-disagree");
    let dir = fx.photos.clone();
    let a = write_file(&dir, "a.jpg", b"photo a bytes");
    write_file(&dir, LEGACY_FILE, LEGACY.as_bytes());
    let all = vec![a.clone()];
    let store = open_album_store(&fx, &[&dir], &all);
    save_caption(&store, &a, "before the edit");
    assert_eq!(caption_hits(&store, "before"), vec!["a.jpg".to_string()]);

    // Something else changes the sidecar behind the store.
    let mut ini = load_sidecar(&dir);
    write_metadata(
        &mut ini,
        "a.jpg",
        &DurableMetadata {
            caption: Some("after the edit".to_string()),
            ..DurableMetadata::default()
        },
    )
    .unwrap();
    save_sidecar(&dir, &ini);

    // Reads go to the sidecar; the index is stale until reprojected.
    assert_eq!(store.load(&a).unwrap().caption, "after the edit");
    assert_eq!(caption_hits(&store, "before"), vec!["a.jpg".to_string()]);
    assert!(caption_hits(&store, "after").is_empty());

    let report = store.project_all(&all).unwrap();
    assert_eq!(report.projected, 1);
    assert!(report.refused.is_empty());
    assert!(caption_hits(&store, "before").is_empty());
    assert_eq!(caption_hits(&store, "after"), vec!["a.jpg".to_string()]);
    assert_eq!(
        store.photo(&a).unwrap().unwrap().caption.as_deref(),
        Some("after the edit")
    );
    drop(store);
    fx.cleanup();
}

/// Everything a recovery test compares between two calls: both sidecars, both
/// legacy files, the photo at each path, and every index row.
fn tree_snapshot(
    store: &SidecarMetadata,
    dirs: &[&Path],
    photos: &[&Path],
) -> (Vec<Option<Vec<u8>>>, Vec<PhotoRow>) {
    let mut bytes = Vec::new();
    for dir in dirs {
        bytes.push(bytes_of(&dir.join(FOTELLA_SIDECAR)));
        bytes.push(bytes_of(&dir.join(LEGACY_FILE)));
        bytes.push(Some(listing(dir).join("|").into_bytes()));
    }
    for p in photos {
        bytes.push(bytes_of(p));
    }
    (bytes, all_rows(store))
}

#[test]
fn partial_folder_move_recovery() {
    let cases = [
        (MoveStep::File, "step 1 (image file)"),
        (MoveStep::DestSidecar, "step 2 (destination sidecar)"),
        (MoveStep::SrcSidecar, "step 3 (source sidecar)"),
        // The reprojection follows the row move: stopping here leaves the row
        // at the new path but not yet reprojected.
        (MoveStep::IndexRow, "step 4 (index row)"),
    ];
    for (stop, label) in cases {
        let fx = Fixture::new(&format!("partial-move-{stop:?}"));
        let dir = fx.photos.clone();
        let moved = dir.join("moved");
        std::fs::create_dir_all(&moved).unwrap();
        let a = write_file(&dir, "a.jpg", b"photo a bytes");
        let b = write_file(&dir, "b.jpg", b"photo b bytes");
        write_file(&dir, LEGACY_FILE, LEGACY.as_bytes());
        write_file(&moved, LEGACY_FILE, LEGACY.as_bytes());
        let all = vec![a.clone(), b.clone()];

        let hook: Arc<fotella_app::metadata::MoveHook> = Arc::new(move |s: MoveStep| {
            if s == stop {
                Err("injected".into())
            } else {
                Ok(())
            }
        });
        let store = open_album_store(&fx, &[&dir, &moved], &all).with_move_fault(hook);
        let token = decorate_b(&store, &dir, &b);
        let before = store.load(&b).unwrap();
        let id_before = store.photo(&b).unwrap().unwrap().id;
        let a_section_before = load_sidecar(&dir)
            .section("fotella.meta:a.jpg")
            .map(|s| format!("{:?}", s.entries()));
        let src_before = load_sidecar(&dir);

        let err = store.move_photo(&b, &moved).unwrap_err();
        assert!(
            err.contains(&format!("move stopped after {label}: injected")),
            "{stop:?}: {err}"
        );
        // The move really did stop part way.
        let new_b = moved.join("b.jpg");
        assert!(new_b.exists() && !b.exists(), "{stop:?}: file moved");
        let src_has = load_sidecar(&dir).section("fotella.meta:b.jpg").is_some();
        let dst_has = load_sidecar(&moved).section("fotella.meta:b.jpg").is_some();
        let row_at_new = store.photo(&new_b).unwrap().is_some();
        match stop {
            MoveStep::File => assert!(src_has && !dst_has && !row_at_new),
            MoveStep::DestSidecar => assert!(src_has && dst_has && !row_at_new),
            MoveStep::SrcSidecar => assert!(!src_has && dst_has && !row_at_new),
            MoveStep::IndexRow => assert!(!src_has && dst_has && row_at_new),
        }
        assert_legacy_untouched(&dir);
        assert_legacy_untouched(&moved);

        let recovered = store.recover_move(&b, &moved).unwrap();
        assert_eq!(recovered, new_b, "{stop:?}");
        assert!(new_b.exists() && !b.exists());
        assert_eq!(std::fs::read(&new_b).unwrap(), b"photo b bytes");
        let dst = load_sidecar(&moved);
        for kind in ["meta", "edit", "undo"] {
            assert!(
                dst.section(&format!("fotella.{kind}:b.jpg")).is_some(),
                "{stop:?}: destination {kind} section"
            );
        }
        let src = load_sidecar(&dir);
        for kind in ["meta", "edit", "undo", "redo"] {
            assert!(
                src.section(&format!("fotella.{kind}:b.jpg")).is_none(),
                "{stop:?}: source {kind} section"
            );
        }
        assert_eq!(
            src.section("fotella.meta:a.jpg")
                .map(|s| format!("{:?}", s.entries())),
            a_section_before
        );
        assert!(src_before.section("fotella.meta:b.jpg").is_some());
        assert_eq!(store.photo(&new_b).unwrap().unwrap().id, id_before);
        assert!(store.photo(&b).unwrap().is_none());
        assert_eq!(store.load(&new_b).unwrap(), before, "{stop:?}");
        assert_eq!(found(&store, "", Some(&token)), vec![new_b.clone()]);
        assert_legacy_untouched(&dir);
        assert_legacy_untouched(&moved);

        // A second call changes no byte and no row.
        let snap = tree_snapshot(&store, &[&dir, &moved], &[&b, &new_b]);
        assert_eq!(store.recover_move(&b, &moved).unwrap(), new_b);
        assert_eq!(
            tree_snapshot(&store, &[&dir, &moved], &[&b, &new_b]),
            snap,
            "{stop:?}: second recovery changed something"
        );
        drop(store);
        fx.cleanup();
    }
}

#[test]
fn recovery_refuses_what_it_cannot_do_safely() {
    let fx = Fixture::new("recover-refuses");
    let dir = fx.photos.clone();
    let moved = dir.join("moved");
    std::fs::create_dir_all(&moved).unwrap();
    let a = write_file(&dir, "a.jpg", b"photo a bytes");
    let b = write_file(&dir, "b.jpg", b"photo b bytes");
    write_file(&dir, LEGACY_FILE, LEGACY.as_bytes());
    let all = vec![a.clone(), b.clone()];
    let store = open_album_store(&fx, &[&dir, &moved], &all);
    decorate_b(&store, &dir, &b);

    // The move never started: refused, nothing changed.
    // WI-08: the sidecar lock file persists by design; drop its name from
    // the folder listings a snapshot carries before comparing.
    let unlocked = |(bytes, rows): (Vec<Option<Vec<u8>>>, Vec<PhotoRow>)| {
        let bytes = bytes
            .into_iter()
            .map(|b| {
                b.map(|b| match String::from_utf8(b) {
                    Ok(s) if s.split('|').any(is_lock_file) => s
                        .split('|')
                        .filter(|n| !is_lock_file(n))
                        .collect::<Vec<_>>()
                        .join("|")
                        .into_bytes(),
                    Ok(s) => s.into_bytes(),
                    Err(e) => e.into_bytes(),
                })
            })
            .collect::<Vec<_>>();
        (bytes, rows)
    };
    let snap = unlocked(tree_snapshot(&store, &[&dir, &moved], &[&b]));
    let err = store.recover_move(&b, &moved).unwrap_err();
    assert!(err.contains("has not started"), "{err}");
    assert_eq!(
        unlocked(tree_snapshot(&store, &[&dir, &moved], &[&b])),
        snap
    );

    // The file is at neither path.
    let gone = dir.join("gone.jpg");
    let err = store.recover_move(&gone, &moved).unwrap_err();
    assert!(err.contains("neither"), "{err}");

    // Differing records on both sides are never merged.
    let hook: Arc<fotella_app::metadata::MoveHook> = Arc::new(|s: MoveStep| {
        if s == MoveStep::File {
            Err("injected".into())
        } else {
            Ok(())
        }
    });
    let store = store.with_move_fault(hook);
    store.move_photo(&b, &moved).unwrap_err();
    let mut dst = load_sidecar(&moved);
    dst.set("fotella.meta:b.jpg", "caption", "someone else");
    save_sidecar(&moved, &dst);
    let snap = unlocked(tree_snapshot(
        &store,
        &[&dir, &moved],
        &[&b, &moved.join("b.jpg")],
    ));
    let err = store.recover_move(&b, &moved).unwrap_err();
    assert!(err.contains("never merged"), "{err}");
    assert_eq!(
        unlocked(tree_snapshot(
            &store,
            &[&dir, &moved],
            &[&b, &moved.join("b.jpg")]
        )),
        snap
    );
    assert_legacy_untouched(&dir);
    drop(store);
    fx.cleanup();
}

#[test]
fn duplicates_group_equal_bytes_with_distinct_identities() {
    let fx = Fixture::new("store-duplicates");
    let dir = fx.photos.clone();
    let a = write_file(&dir, "a.jpg", b"identical payload");
    let b = write_file(&dir, "b.jpg", b"identical payload");
    let c = write_file(&dir, "c.jpg", b"a different payload");
    let mut index = CatalogIndex::open(&fx.db).unwrap();
    scan_into(&mut index, &dir);
    assert_eq!(index.hash_pending(10).unwrap(), 3);
    let store = SidecarMetadata::new(index, Some(LEGACY_FILE.to_string()));
    let all = vec![a.clone(), b.clone(), c.clone()];
    store.project_all(&all).unwrap();
    save_caption(&store, &a, "first");
    save_caption(&store, &b, "second");

    let groups = store.duplicates().unwrap().unwrap();
    assert_eq!(groups, vec![vec![a.clone(), b.clone()]]);
    let (ra, rb) = (
        store.photo(&a).unwrap().unwrap(),
        store.photo(&b).unwrap().unwrap(),
    );
    assert_ne!(ra.id, rb.id);
    assert_eq!(ra.content_hash, rb.content_hash);
    assert_eq!(store.load(&a).unwrap().caption, "first");
    assert_eq!(store.load(&b).unwrap().caption, "second");
    assert_eq!(store.load(&c).unwrap().caption, "");
    drop(store);
    fx.cleanup();
}

#[test]
fn injected_failed_save_preserves_source_and_unrelated_sections() {
    let fx = Fixture::new("failed-save");
    let dir = fx.photos.clone();
    let a = write_file(&dir, "a.jpg", b"photo a bytes");
    let b = write_file(&dir, "b.jpg", b"photo b bytes");
    write_file(&dir, LEGACY_FILE, LEGACY.as_bytes());
    let all = vec![a.clone(), b.clone()];

    let armed = Arc::new(AtomicBool::new(false));
    let flag = armed.clone();
    let hook: Arc<FaultHook> = Arc::new(move |s: Stage| {
        if flag.load(Ordering::SeqCst) && s == Stage::Staged {
            Err("injected".to_string())
        } else {
            Ok(())
        }
    });
    let mut index = CatalogIndex::open(&fx.db).unwrap();
    scan_into(&mut index, &dir);
    let store = SidecarMetadata::new(index, Some(LEGACY_FILE.to_string())).with_fault(hook);
    store.project_all(&all).unwrap();
    save_caption(&store, &a, "kept");
    save_caption(&store, &b, "unrelated");
    let sidecar_before = std::fs::read(dir.join(FOTELLA_SIDECAR)).unwrap();
    let photos_before = (std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap());
    let loads_before = (store.load(&a).unwrap(), store.load(&b).unwrap());
    let rows_before = all_rows(&store);

    armed.store(true, Ordering::SeqCst);
    let mut m = store.load(&a).unwrap();
    m.caption = "lost".to_string();
    let err = store.save(&a, MetaField::Caption, &m).unwrap_err();
    assert!(err.contains("stopped at Staged: injected"), "{err}");
    assert_eq!(
        std::fs::read(dir.join(FOTELLA_SIDECAR)).unwrap(),
        sidecar_before,
        "nothing is published at Staged"
    );
    assert_eq!(
        (std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap()),
        photos_before
    );
    assert_eq!(
        (store.load(&a).unwrap(), store.load(&b).unwrap()),
        loads_before
    );
    assert_eq!(all_rows(&store), rows_before, "the index was not touched");
    assert_legacy_untouched(&dir);

    // Once the fault clears, the same save goes through and b is untouched.
    armed.store(false, Ordering::SeqCst);
    store.save(&a, MetaField::Caption, &m).unwrap();
    assert_eq!(store.load(&a).unwrap().caption, "lost");
    assert_eq!(store.load(&b).unwrap(), loads_before.1);
    drop(store);
    fx.cleanup();
}
