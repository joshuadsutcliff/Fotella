//! Increment 10's media facts: `media_kind`, `decode_capability`,
//! `declared_colour` and `duration_ms`, each a rebuildable projection of the
//! file, never library truth.

#[path = "../../fotella-image/tests/support/tiff.rs"]
mod tiff;

use std::path::{Path, PathBuf};

use fotella_catalog::{CatalogIndex, MediaFacts, Scanner};
use fotella_image::{BuiltinProfile, Profile};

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
        "fotella-media-facts-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&path).unwrap();
    TempDir(path)
}

/// A library of one file per capability.
fn library(dir: &Path) {
    let p3 = Profile::builtin(BuiltinProfile::DisplayP3);
    let tagged = tiff::Tiff {
        icc: Some(p3.icc_bytes().to_vec()),
        ..tiff::Tiff::rgb16(4, 2, (0..24).map(|i| i * 2000).collect())
    };
    std::fs::write(dir.join("wide.tif"), tagged.encode()).unwrap();
    std::fs::write(
        dir.join("plain.tiff"),
        tiff::Tiff::rgb16(1, 1, vec![1, 2, 3]).encode(),
    )
    .unwrap();
    let mut psd = b"8BPS".to_vec();
    psd.resize(32, 0);
    std::fs::write(dir.join("layers.psd"), psd).unwrap();
    std::fs::write(dir.join("shot.dng"), b"not a real DNG").unwrap();
}

fn facts_of(index: &CatalogIndex, dir: &Path) -> Vec<(String, MediaFacts)> {
    let mut out = Vec::new();
    for name in ["layers.psd", "plain.tiff", "shot.dng", "wide.tif"] {
        let path = dir.join(name);
        out.push((name.to_owned(), index.media_facts(&path).unwrap().unwrap()));
    }
    out
}

fn build(dir: &Path) -> CatalogIndex {
    let mut index = CatalogIndex::open_in_memory().unwrap();
    let photos = Scanner::with_defaults().scan(dir).unwrap();
    index.upsert_all(&photos).unwrap();
    for p in &photos {
        index.probe_media(&p.path).unwrap().unwrap();
    }
    index
}

#[test]
fn media_facts_are_projections_that_rebuild_identically() {
    let dir = tempdir();
    library(&dir.0);
    let first = facts_of(&build(&dir.0), &dir.0);
    for (name, f) in &first {
        println!("{name}: {f:?}");
    }
    let p3 = Profile::builtin(BuiltinProfile::DisplayP3).info().clone();
    let expect = |kind: &str, cap: &str| (Some(kind.to_owned()), Some(cap.to_owned()));
    let by_name = |n: &str| &first.iter().find(|(k, _)| k == n).unwrap().1;

    let wide = by_name("wide.tif");
    assert_eq!(
        (wide.media_kind.clone(), wide.decode_capability.clone()),
        expect("still", "contract")
    );
    let declared = wide.declared_colour.as_deref().unwrap();
    assert!(
        declared.starts_with("embedded ICC: Display P3"),
        "{declared}"
    );
    assert!(
        declared.contains(&format!("{:016x}", p3.digest)),
        "{declared}"
    );
    assert_eq!(wide.duration_ms, None);

    assert_eq!(
        by_name("plain.tiff").declared_colour.as_deref(),
        Some("none declared; decode assumes sRGB")
    );

    let psd = by_name("layers.psd");
    assert_eq!(
        (psd.media_kind.clone(), psd.decode_capability.clone()),
        expect("still", "recognised-unsupported")
    );
    assert_eq!(
        psd.declared_colour.as_deref(),
        Some("not probed: PSD is recognised but not decoded: PSD stays recognised but unsupported until a tested decoder is chosen"),
    );

    let dng = by_name("shot.dng");
    assert_eq!(
        (dng.media_kind.clone(), dng.decode_capability.clone()),
        expect("raw", "raw-worker")
    );
    assert_eq!(
        dng.declared_colour.as_deref(),
        Some("camera RGB; the RAW worker reads the colour matrices at decode")
    );

    // Drop the index and rebuild it from the same files: the same facts.
    let second = facts_of(&build(&dir.0), &dir.0);
    assert_eq!(first, second, "the facts must rebuild from the files alone");
}

#[test]
fn a_changed_file_loses_its_probed_colour_until_probed_again() {
    let dir = tempdir();
    library(&dir.0);
    let index = build(&dir.0);
    let path = dir.0.join("wide.tif");
    assert!(index
        .media_facts(&path)
        .unwrap()
        .unwrap()
        .declared_colour
        .is_some());

    // Rewrite the file untagged and longer; a rescan upserts the new stat.
    std::fs::write(&path, tiff::Tiff::rgb16(9, 9, vec![7; 243]).encode()).unwrap();
    let photos = Scanner::with_defaults().scan(&dir.0).unwrap();
    let changed = photos.iter().find(|p| p.path == path).unwrap();
    index.upsert(changed).unwrap();
    assert_eq!(
        index.media_facts(&path).unwrap().unwrap().declared_colour,
        None
    );
    assert_eq!(
        index.probe_media(&path).unwrap().as_deref(),
        Some("none declared; decode assumes sRGB")
    );

    // An unchanged file keeps its probe across an upsert.
    let plain = dir.0.join("plain.tiff");
    let before = index.media_facts(&plain).unwrap().unwrap();
    index
        .upsert(photos.iter().find(|p| p.path == plain).unwrap())
        .unwrap();
    assert_eq!(index.media_facts(&plain).unwrap().unwrap(), before);
}

#[test]
fn an_index_from_before_the_media_columns_gains_them() {
    let dir = tempdir();
    let db = dir.0.join("old.sqlite");
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE photos (
                 id         INTEGER PRIMARY KEY,
                 path       TEXT NOT NULL UNIQUE,
                 size       INTEGER NOT NULL,
                 mtime_unix INTEGER,
                 extension  TEXT NOT NULL
             );
             INSERT INTO photos (path, size, mtime_unix, extension)
             VALUES ('/library/a.cr3', 10, 0, 'cr3'), ('/library/b.tif', 20, 0, 'tif');",
        )
        .unwrap();
    }
    let index = CatalogIndex::open(&db).unwrap();
    assert_eq!(index.count().unwrap(), 2);
    let a = index.media_facts("/library/a.cr3").unwrap().unwrap();
    assert_eq!(a.media_kind.as_deref(), Some("raw"));
    assert_eq!(a.decode_capability.as_deref(), Some("raw-worker"));
    assert_eq!(a.declared_colour, None);
    let b = index.media_facts("/library/b.tif").unwrap().unwrap();
    assert_eq!(b.decode_capability.as_deref(), Some("contract"));
    // Opening again finds the columns present and changes nothing.
    drop(index);
    let again = CatalogIndex::open(&db).unwrap();
    assert_eq!(again.media_facts("/library/b.tif").unwrap().unwrap(), b);
}
