//! E17: the Options "Detect duplicates while importing" choice reaches the next
//! import engine through the process-wide setting. Its own test binary, because
//! it flips a process-wide value that the other import tests would race on.

use std::fs;
use std::path::Path;

use fotella_app::fixtures;
use fotella_app::import::{ImportPlan, Importer};
use fotella_app::metadata::SidecarMetadata;
use fotella_catalog::import::StateDetail;
use fotella_catalog::{AddOutcome, CatalogIndex, ImportJournal, Library, RootId};

fn importer(db: &Path, journal: &Path, root: &Path) -> Importer {
    let mut library = Library::beside(db).unwrap();
    if library.roots().is_empty() {
        let id = RootId::parse("fr-0123456789abcdef").unwrap();
        fs::write(
            root.join(fotella_catalog::ROOT_MARKER_NAME),
            id.marker_contents(),
        )
        .unwrap();
        let mut membership = CatalogIndex::open(db).unwrap();
        match library.add_root(root, &mut membership).unwrap() {
            AddOutcome::Added(added) => assert_eq!(added.id, id),
            other => panic!("expected the root to be added, got {other:?}"),
        }
    }
    Importer::new(
        ImportJournal::open(journal).unwrap(),
        SidecarMetadata::new(CatalogIndex::open(db).unwrap(), None),
        CatalogIndex::open(db).unwrap(),
        db,
    )
}

#[test]
fn a_new_importer_follows_the_process_wide_duplicate_choice() {
    let base = std::env::temp_dir().join(format!("fotella-e17-dup-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let base = {
        fs::create_dir_all(&base).unwrap();
        base.canonicalize().unwrap()
    };
    let card = base.join("card");
    let root = base.join("library");
    let dest = root.join("2026-11-03");
    let data = base.join("appdata");
    for d in [&card, &dest, &data] {
        fs::create_dir_all(d).unwrap();
    }
    let (db, journal) = (data.join("catalog.sqlite"), data.join("journal"));
    let sources = vec![fixtures::write_photo(&card, "a.jpg").unwrap()];
    let plan = || ImportPlan {
        sources: sources.clone(),
        root_dir: root.clone(),
        root: RootId::parse("fr-0123456789abcdef").unwrap(),
        dest_dir: dest.clone(),
        erase_requested: false,
    };
    let names = || {
        let mut v: Vec<String> = fs::read_dir(&dest)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with('.'))
            .collect();
        v.sort();
        v
    };
    let state = |imp: &Importer, shoot| imp.journal().latest_detail(shoot, 0).unwrap().unwrap();

    assert!(fotella_core::detect_duplicates_active(), "on by default");
    let mut first = importer(&db, &journal, &root);
    first.run(&plan()).unwrap();
    assert_eq!(names(), ["a.jpg"]);

    fotella_core::set_detect_duplicates_active(false);
    let mut off = importer(&db, &journal, &root);
    fotella_core::set_detect_duplicates_active(true);
    let shoot = off.run(&plan()).unwrap();
    assert!(matches!(state(&off, shoot), StateDetail::Cataloged { .. }));
    assert_eq!(names(), ["a-1.jpg", "a.jpg"], "copied under a free name");

    let mut on = importer(&db, &journal, &root);
    let shoot = on.run(&plan()).unwrap();
    assert!(matches!(state(&on, shoot), StateDetail::Duplicate { .. }));
    assert_eq!(names(), ["a-1.jpg", "a.jpg"], "nothing more copied");
    let _ = fs::remove_dir_all(&base);
}
