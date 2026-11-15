//! E15: Move to New Folder and Hide Folder, over a real library: PNG photos
//! on disk, a real `.fotella.ini` per folder, a catalog index and the
//! journaled move. Nothing here mocks the store.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use fotella_app::edits::SidecarEdits;
use fotella_app::metadata::SidecarMetadata;
use fotella_app::moves::journal_path;
use fotella_app::sidecar::FOTELLA_SIDECAR;
use fotella_app::thumbs::ThumbLoader;
use fotella_catalog::{CatalogIndex, LosslessIni, Scanner};
use fotella_core::MemoryGovernor;
use fotella_edit::{read_stack, write_stack, EditStack, Op};
use fotella_ui::gallery::{self, Entry, Folder, Harness};
use fotella_ui::metadata::MetadataStore;

fn governor() -> MemoryGovernor {
    fotella_core::PerformanceSettings::default()
        .memory_governor()
        .expect("default performance settings provide a governor")
}

fn tempdir(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("fotella-e15-{name}-{n}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

fn png(path: &Path, seed: u8) {
    let (w, h) = (48u32, 32u32);
    let mut rgba = Vec::new();
    for y in 0..h {
        for x in 0..w {
            rgba.extend_from_slice(&[
                (x as u8).wrapping_mul(3).wrapping_add(seed),
                y as u8 * 5,
                seed,
                255,
            ]);
        }
    }
    image::save_buffer(path, &rgba, w, h, image::ColorType::Rgba8).unwrap();
}

fn sidecar(folder: &Path) -> LosslessIni {
    let bytes = std::fs::read(folder.join(FOTELLA_SIDECAR)).ok();
    LosslessIni::parse_bytes(bytes.as_deref()).unwrap()
}

fn ops(folder: &Path, name: &str) -> Option<Vec<Op>> {
    let ini = sidecar(folder);
    ini.section(&format!("fotella.edit:{name}"))?;
    Some(read_stack(&ini, name).unwrap().ops().to_vec())
}

struct Lib {
    root: PathBuf,
    album: PathBuf,
    other: PathBuf,
    /// album/{a,b,c}.png then other/d.png
    files: Vec<PathBuf>,
}

impl Lib {
    /// A library root holding `Album` (a, b, c) and `Other` (d). a and b carry
    /// a Sepia edit stack and a caption; c carries a different edit.
    fn new(name: &str) -> Lib {
        let root = tempdir(name).join("lib");
        let album = root.join("Album");
        let other = root.join("Other");
        std::fs::create_dir_all(&album).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let mut files = Vec::new();
        for (i, (dir, n)) in [(&album, "a"), (&album, "b"), (&album, "c"), (&other, "d")]
            .into_iter()
            .enumerate()
        {
            let p = dir.join(format!("{n}.png"));
            png(&p, 40 + i as u8 * 30);
            files.push(p);
        }
        let lib = Lib {
            root,
            album,
            other,
            files,
        };
        let store = lib.store();
        store.project_all(&lib.files).unwrap();
        for (i, p) in lib.files.iter().take(3).enumerate() {
            store
                .write(
                    p,
                    &fotella_catalog::DurableMetadata {
                        caption: Some(format!("caption {i}")),
                        ..Default::default()
                    },
                )
                .unwrap();
        }
        drop(store);
        for (n, op) in [
            ("a.png", Op::Sepia(0.6)),
            ("b.png", Op::Sepia(0.9)),
            ("c.png", Op::Sepia(0.3)),
        ] {
            let mut ini = sidecar(&lib.album);
            write_stack(&mut ini, n, &EditStack::from_ops([op]).unwrap());
            std::fs::write(lib.album.join(FOTELLA_SIDECAR), ini.to_string_lossless()).unwrap();
        }
        lib
    }

    fn db(&self) -> PathBuf {
        self.root.parent().unwrap().join("library.sqlite")
    }

    fn store(&self) -> SidecarMetadata {
        let mut index = CatalogIndex::open(self.db()).unwrap();
        let scanned = Scanner::with_defaults().scan(&self.root).unwrap();
        index.upsert_all(&scanned).unwrap();
        SidecarMetadata::new(index, None)
            .with_move_journal(journal_path(self.root.parent().unwrap()))
    }

    /// A gallery over the library's four photos, as the app builds it after a
    /// restart: a fresh store over the same disk.
    fn harness(&self) -> Harness {
        let g = governor();
        let work = tempdir("work");
        let loader = Arc::new(
            ThumbLoader::open_with_governor(&work.join("thumbs"), gallery::THUMB_EDGE, g.clone())
                .unwrap(),
        );
        let folder = |name: &str, path: &Path, range| Folder {
            name: name.into(),
            path: path.to_path_buf(),
            date: None,
            range,
        };
        Harness::new(gallery::Config {
            title: String::new(),
            entries: self
                .files
                .iter()
                .map(|p| Entry {
                    path: p.clone(),
                    caption: String::new(),
                })
                .collect(),
            folders: vec![
                folder("Album", &self.album, 0..3),
                folder("Other", &self.other, 3..4),
            ],
            loader,
            edits: Arc::new(SidecarEdits::with_governor(g.clone())),
            workers: 1,
            metadata: Arc::new(self.store()),
            library: None,
            smoke: false,
            root: Some(self.root.clone()),
            edit_script: Vec::new(),
            prefs_path: None,
            performance: gallery::Performance::default(),
            window: None,
            snapshot: None,
            output: None,
            viewer: None,
            display: None,
        })
    }
}

#[test]
fn move_two_of_three_photos_to_trip_carries_files_and_edit_stacks() {
    let lib = Lib::new("move");
    let (a, b, c) = (
        lib.files[0].clone(),
        lib.files[1].clone(),
        lib.files[2].clone(),
    );
    let (bytes_a, bytes_b, bytes_c) = (
        std::fs::read(&a).unwrap(),
        std::fs::read(&b).unwrap(),
        std::fs::read(&c).unwrap(),
    );
    let c_section_before = sidecar(&lib.album).section("fotella.edit:c.png").map(|s| {
        s.entries()
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect::<Vec<_>>()
    });
    let store = lib.store();

    let (moved, failure) = store.move_to_new_folder(&[a.clone(), b.clone()], &lib.root, "Trip");
    assert_eq!(failure, None);
    let trip = lib.root.join("Trip");
    assert_eq!(moved, vec![trip.join("a.png"), trip.join("b.png")]);

    // Files: identical bytes in the new folder, gone from the old one.
    assert_eq!(std::fs::read(trip.join("a.png")).unwrap(), bytes_a);
    assert_eq!(std::fs::read(trip.join("b.png")).unwrap(), bytes_b);
    assert!(!a.exists() && !b.exists());
    // The third photo stays, byte for byte.
    assert_eq!(std::fs::read(&c).unwrap(), bytes_c);

    // Edit stacks: in the new folder's sidecar, gone from the old one.
    assert_eq!(ops(&trip, "a.png"), Some(vec![Op::Sepia(0.6)]));
    assert_eq!(ops(&trip, "b.png"), Some(vec![Op::Sepia(0.9)]));
    assert_eq!(ops(&lib.album, "a.png"), None);
    assert_eq!(ops(&lib.album, "b.png"), None);
    // The metadata records travelled too.
    assert!(sidecar(&trip).section("fotella.meta:a.png").is_some());
    assert!(sidecar(&lib.album).section("fotella.meta:a.png").is_none());
    // The third photo's entry is unchanged.
    assert_eq!(ops(&lib.album, "c.png"), Some(vec![Op::Sepia(0.3)]));
    let c_section_after = sidecar(&lib.album).section("fotella.edit:c.png").map(|s| {
        s.entries()
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect::<Vec<_>>()
    });
    assert_eq!(c_section_after, c_section_before);
    assert!(sidecar(&lib.album).section("fotella.meta:c.png").is_some());
    // No Picasa sidecar is written.
    assert!(!trip.join(".picasa.ini").exists());
    assert!(!trip.join("Picasa.ini").exists());
    // The catalog follows: the index row is at the new path.
    assert!(store.photo(&trip.join("a.png")).unwrap().is_some());
    assert!(store.photo(&a).unwrap().is_none());
}

#[test]
fn a_name_collision_in_the_target_refuses_and_moves_nothing() {
    let lib = Lib::new("collide");
    let (a, b) = (lib.files[0].clone(), lib.files[1].clone());
    let trip = lib.root.join("Trip");
    std::fs::create_dir_all(&trip).unwrap();
    std::fs::write(trip.join("b.png"), b"already here").unwrap();
    let store = lib.store();
    let sidecar_before = std::fs::read(lib.album.join(FOTELLA_SIDECAR)).unwrap();

    let (moved, failure) = store.move_to_new_folder(&[a.clone(), b.clone()], &lib.root, "Trip");
    assert!(moved.is_empty());
    assert!(failure.unwrap().contains("already exists"));
    assert!(a.exists() && b.exists(), "nothing left the old folder");
    assert!(
        !trip.join("a.png").exists(),
        "the free name was not moved either"
    );
    assert_eq!(std::fs::read(trip.join("b.png")).unwrap(), b"already here");
    assert_eq!(
        std::fs::read(lib.album.join(FOTELLA_SIDECAR)).unwrap(),
        sidecar_before
    );
    assert!(!trip.join(FOTELLA_SIDECAR).exists());

    // A bad name is refused before any folder is made.
    let (moved, failure) = store.move_to_new_folder(std::slice::from_ref(&a), &lib.root, "a/b");
    assert!(moved.is_empty() && failure.is_some());
    assert!(!lib.root.join("a").exists());
}

#[test]
fn the_dialog_creates_a_sibling_folder_and_the_photos_show_there() {
    let lib = Lib::new("dialog");
    let mut h = lib.harness();
    // Nothing selected: off with a reason.
    assert_eq!(
        h.menu_item("Move to New Folder..."),
        Some((false, "Select the photos to move first"))
    );
    h.select(0);
    h.select_range_to(1);
    assert_eq!(h.menu_item("Move to New Folder..."), Some((true, "")));
    h.menu_press("Move to New Folder...");
    // Album's parent is the library root: Trip is Album's sibling.
    let (error, target) = h.new_folder_dialog().expect("the dialog is open");
    assert_eq!(error, None);
    assert_eq!(target, lib.root.join(""));
    // An empty name is refused in the dialog.
    h.new_folder_commit();
    assert!(h.new_folder_dialog().unwrap().0.is_some());
    h.new_folder_type("Trip");
    assert_eq!(h.new_folder_dialog().unwrap().1, lib.root.join("Trip"));
    h.new_folder_commit();
    assert!(h.new_folder_dialog().is_none(), "the dialog closed");

    let trip = lib.root.join("Trip");
    assert!(trip.join("a.png").is_file() && trip.join("b.png").is_file());
    assert!(!lib.files[0].exists());
    assert_eq!(ops(&trip, "a.png"), Some(vec![Op::Sepia(0.6)]));
    // The gallery lists the moved entries at their new paths and the rail has the new folder.
    assert_eq!(h.entry_path(0), trip.join("a.png"));
    assert_eq!(h.entry_path(1), trip.join("b.png"));
    assert!(
        h.rail_rows().contains(&"Trip".to_string()),
        "{:?}",
        h.rail_rows()
    );
    assert_eq!(h.shown_entries().len(), 4);

    // Off again in the edit screen.
    h.open(2);
    assert!(!h.menu_item("Move to New Folder...").unwrap().0);
}

#[test]
fn hide_folder_removes_it_from_rail_and_grid_and_persists() {
    let lib = Lib::new("hide");
    let mut h = lib.harness();
    assert_eq!(h.rail_rows(), vec!["Album", "Other"]);
    assert_eq!(h.shown_entries(), vec![0, 1, 2, 3]);

    // Disabled with nothing picked; enabled once a photo is.
    assert_eq!(
        h.menu_item("Hide Folder"),
        Some((false, "Pick a folder first"))
    );
    h.select(3);
    assert_eq!(h.menu_item("Hide Folder"), Some((true, "")));
    h.folder_menu_press(1, "Hide Folder");

    assert_eq!(h.rail_rows(), vec!["Album"]);
    assert_eq!(
        h.shown_entries(),
        vec![0, 1, 2],
        "Other's photo left the grid"
    );
    assert_eq!(
        sidecar(&lib.other)
            .section("fotella.folder")
            .unwrap()
            .get("hidden"),
        Some("yes")
    );
    // The photos themselves are not marked hidden.
    assert!(sidecar(&lib.other)
        .section("fotella.meta:d.png")
        .is_none_or(|s| s.get("hidden").is_none()));

    // Show Hidden brings the folder and its photos back.
    h.menu_press("Show Hidden Photos");
    assert_eq!(h.rail_rows(), vec!["Album", "Other"]);
    assert_eq!(h.shown_entries(), vec![0, 1, 2, 3]);
    h.menu_press("Show Hidden Photos");
    assert_eq!(h.rail_rows(), vec!["Album"]);

    // The flag survives a restart: a new store and a new gallery over the same disk.
    drop(h);
    let mut h2 = lib.harness();
    assert_eq!(h2.rail_rows(), vec!["Album"]);
    assert_eq!(h2.shown_entries(), vec![0, 1, 2]);

    // Unhide: through Show Hidden, then the folder's context menu.
    h2.menu_press("Show Hidden Photos");
    assert_eq!(h2.rail_rows(), vec!["Album", "Other"]);
    h2.folder_menu_press(1, "Unhide Folder");
    h2.menu_press("Show Hidden Photos");
    assert_eq!(h2.rail_rows(), vec!["Album", "Other"]);
    assert_eq!(h2.shown_entries(), vec![0, 1, 2, 3]);
    assert!(
        sidecar(&lib.other).section("fotella.folder").is_none(),
        "the flag is removed, not set to no"
    );
    let mut h3 = lib.harness();
    assert_eq!(h3.rail_rows(), vec!["Album", "Other"]);
    let _ = &mut h3;
}

#[test]
fn hide_folder_is_off_when_the_store_keeps_no_folder_flags() {
    let lib = Lib::new("noflags");
    let g = governor();
    let work = tempdir("work2");
    let loader = Arc::new(
        ThumbLoader::open_with_governor(&work.join("thumbs"), gallery::THUMB_EDGE, g.clone())
            .unwrap(),
    );
    let mut h = Harness::new(gallery::Config {
        title: String::new(),
        entries: lib
            .files
            .iter()
            .map(|p| Entry {
                path: p.clone(),
                caption: String::new(),
            })
            .collect(),
        folders: vec![Folder {
            name: "Album".into(),
            path: lib.album.clone(),
            date: None,
            range: 0..4,
        }],
        loader,
        edits: Arc::new(SidecarEdits::with_governor(g.clone())),
        workers: 1,
        metadata: Arc::new(fotella_ui::metadata::NoMetadata),
        library: None,
        smoke: false,
        root: None,
        edit_script: Vec::new(),
        prefs_path: None,
        performance: gallery::Performance::default(),
        window: None,
        snapshot: None,
        output: None,
        viewer: None,
        display: None,
    });
    h.select(0);
    assert_eq!(
        h.menu_item("Hide Folder"),
        Some((false, "This session keeps no folder flags"))
    );
    assert_eq!(
        h.menu_item("Move to New Folder..."),
        Some((false, "This session cannot move photos"))
    );
}
