//! WI-36: album deletion and orphan-token cleanup.
//!
//! Each case builds a real library (photos, sidecars, an index, the album
//! book) and deletes through the functions in `fotella_app::albums`. The test
//! names start with `delete_album` or `orphan_token` so that
//! `cargo test --workspace -- delete_album` selects the deletions.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use fotella_app::albums::{
    delete_album, delete_album_with, orphan_tokens, remove_orphan_token, DeleteStep,
};
use fotella_app::metadata::SidecarMetadata;
use fotella_app::sidecar::FOTELLA_SIDECAR;
use fotella_catalog::{CatalogIndex, Scanner};
use fotella_ui::metadata::MetadataStore;

struct Lib {
    dir: PathBuf,
    db: PathBuf,
    book: PathBuf,
    photos: Vec<PathBuf>,
}

fn lib(name: &str) -> Lib {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let root = std::env::temp_dir().join(format!(
        "fotella-wi36-{}-{name}-{nanos}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("photos");
    std::fs::create_dir_all(&dir).unwrap();
    let root = root.canonicalize().unwrap();
    let dir = root.join("photos");
    let photos: Vec<PathBuf> = ["a.jpg", "b.jpg", "c.jpg"]
        .iter()
        .map(|n| {
            let p = dir.join(n);
            std::fs::write(&p, format!("bytes of {n}")).unwrap();
            p
        })
        .collect();
    Lib {
        db: root.join("library.sqlite"),
        book: root.join("fotella-albums.ini"),
        dir,
        photos,
    }
}

impl Lib {
    fn store(&self) -> SidecarMetadata {
        let mut index = CatalogIndex::open(&self.db).unwrap();
        index
            .upsert_all(&Scanner::with_defaults().scan(&self.dir).unwrap())
            .unwrap();
        SidecarMetadata::new(index, None).with_album_book(self.book.clone())
    }

    fn sidecar(&self) -> String {
        std::fs::read_to_string(self.dir.join(FOTELLA_SIDECAR)).unwrap_or_default()
    }

    fn photo_bytes(&self) -> Vec<Vec<u8>> {
        self.photos
            .iter()
            .map(|p| std::fs::read(p).unwrap())
            .collect()
    }
}

/// An album with `a` and `b` as members, `c` outside it.
fn album_with_two(l: &Lib, store: &SidecarMetadata) -> String {
    let made = store.create_album("Trip", "June").unwrap();
    store.add_to_album(&l.photos[0], &made.token).unwrap();
    store.add_to_album(&l.photos[1], &made.token).unwrap();
    made.token
}

fn members(store: &SidecarMetadata, token: &str) -> Vec<PathBuf> {
    use fotella_app::albums::AlbumMembers;
    let mut v = store.members_of(token).unwrap();
    v.sort();
    v
}

#[test]
fn delete_album_removes_section_and_member_tokens() {
    let l = lib("remove");
    let store = l.store();
    let token = album_with_two(&l, &store);
    let book = store.album_book().unwrap().clone();
    assert_eq!(members(&store, &token).len(), 2);
    assert!(l.sidecar().contains(&token));

    let report = delete_album(&book, &store, &token).unwrap();
    assert_eq!(report.members_cleared, 2);
    assert!(report.section_removed);

    assert!(book.record(&token).unwrap().is_none());
    assert!(!std::fs::read_to_string(&l.book).unwrap().contains(&token));
    assert!(!l.sidecar().contains(&token), "{}", l.sidecar());
    assert!(members(&store, &token).is_empty());
    for p in &l.photos {
        assert!(!store.in_album(p, &token).unwrap());
    }
    // The album is gone from the list.
    assert!(store.albums().unwrap().iter().all(|a| a.token != token));
}

#[test]
fn delete_album_leaves_photos_untouched() {
    let l = lib("photos");
    let store = l.store();
    let token = album_with_two(&l, &store);
    let book = store.album_book().unwrap().clone();
    store
        .write(
            &l.photos[0],
            &fotella_catalog::DurableMetadata {
                caption: Some("keep me".into()),
                star: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
    let before = l.photo_bytes();
    delete_album(&book, &store, &token).unwrap();
    assert_eq!(l.photo_bytes(), before);
    for p in &l.photos {
        assert!(p.exists());
        assert!(
            store.photo(p).unwrap().is_some(),
            "{} left the index",
            p.display()
        );
    }
    let meta = store.load(&l.photos[0]).unwrap();
    assert_eq!(meta.caption, "keep me");
    assert!(meta.star);
    // A second album on the same photo survives the first one's deletion.
    let other = store.create_album("Other", "").unwrap();
    store.add_to_album(&l.photos[2], &other.token).unwrap();
    let again = album_with_two(&l, &store);
    delete_album(&book, &store, &again).unwrap();
    assert!(store.in_album(&l.photos[2], &other.token).unwrap());
    assert!(book.record(&other.token).unwrap().is_some());
}

#[test]
fn delete_album_killed_midway_rerun_converges() {
    // Stop after each possible point, then run again, and compare with a
    // deletion that was never interrupted.
    for stop_at in [
        DeleteStep::MemberCleared(1),
        DeleteStep::MemberCleared(2),
        DeleteStep::BeforeSection,
    ] {
        let l = lib("killed");
        let store = l.store();
        let token = album_with_two(&l, &store);
        let book = store.album_book().unwrap().clone();

        let stopped = delete_album_with(&book, &store, &token, &mut |s| {
            if s == stop_at {
                Err("killed".to_string())
            } else {
                Ok(())
            }
        });
        assert_eq!(stopped.unwrap_err(), "killed");
        // Part way: the album is still listed, never half-invisible.
        assert!(book.record(&token).unwrap().is_some(), "{stop_at:?}");

        let rerun = delete_album(&book, &store, &token).unwrap();
        assert!(rerun.section_removed, "{stop_at:?}");
        assert!(book.record(&token).unwrap().is_none());
        assert!(members(&store, &token).is_empty(), "{stop_at:?}");
        assert!(
            !l.sidecar().contains(&token),
            "{stop_at:?}: {}",
            l.sidecar()
        );

        // A third run has nothing left and says so.
        assert!(delete_album(&book, &store, &token).is_err());
        assert!(!std::fs::read_to_string(&l.book).unwrap().contains(&token));
    }
}

#[test]
fn orphan_token_is_listed_and_removable() {
    let l = lib("orphan");
    let store = l.store();
    let book = store.album_book().unwrap().clone();
    let named = store.create_album("Named", "").unwrap();
    store.add_to_album(&l.photos[2], &named.token).unwrap();
    // A token in two sidecars with no section in the book.
    let ghost = "fa-0000000000000bad";
    let sidecar = l.dir.join(FOTELLA_SIDECAR);
    let _ = Path::new(&sidecar);
    {
        use fotella_catalog::DurableMetadata;
        for p in &l.photos[..2] {
            store
                .write(
                    p,
                    &DurableMetadata {
                        albums: Some(vec![ghost.to_string()]),
                        ..Default::default()
                    },
                )
                .unwrap();
        }
    }
    let listed = orphan_tokens(&book, &store).unwrap();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0].token, ghost);
    assert_eq!(listed[0].members, 2);

    // A named album is not removable as an orphan.
    assert!(remove_orphan_token(&book, &store, &named.token).is_err());

    let report = remove_orphan_token(&book, &store, ghost).unwrap();
    assert_eq!(report.members_cleared, 2);
    assert!(!report.section_removed);
    assert!(orphan_tokens(&book, &store).unwrap().is_empty());
    assert!(!l.sidecar().contains(ghost));
    // The named album and its member are untouched.
    assert!(store.in_album(&l.photos[2], &named.token).unwrap());
    // Removing it again is refused: it is nowhere.
    assert!(remove_orphan_token(&book, &store, ghost).is_err());
}
