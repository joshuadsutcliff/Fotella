//! WI-16 UI half: per-photo selection, the remembered dated destination,
//! the erase confirmation, the toolbar button and Cmd+M.

use super::*;
use crate::gallery::import_panel::ImportMsg;
use crate::gallery::shell::erase_question;

/// A library that imports a chosen set: it records each request and copies
/// the photos where the request says, through the shared resolver, so the
/// test reads what landed on disk.
#[derive(Default)]
struct PickLibrary {
    snapshot: std::sync::Mutex<LibrarySnapshot>,
    requests: std::sync::Mutex<Vec<ImportRequest>>,
    erased: std::sync::Mutex<Vec<String>>,
}

impl LibrarySurface for PickLibrary {
    fn snapshot(&self) -> LibrarySnapshot {
        self.snapshot.lock().unwrap().clone()
    }
    fn start_scan(&self) -> Result<(), String> {
        Ok(())
    }
    fn reread(&self) {}
    fn pick_add_folder(&self) -> Result<(), String> {
        Ok(())
    }
    fn pick_add_file(&self) -> Result<(), String> {
        Ok(())
    }
    fn remove_root(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn pick_root(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn refresh_sources(&self) -> Result<(), String> {
        Ok(())
    }
    fn import_folder(&self, _: &std::path::Path, _: bool) -> Result<(), String> {
        Ok(())
    }
    fn erase_shoot(&self, shoot: &str) -> Result<(), String> {
        self.erased.lock().unwrap().push(shoot.to_owned());
        Ok(())
    }
    fn supports_photo_import(&self) -> bool {
        true
    }
    fn import_photos(&self, request: &ImportRequest) -> Result<(), String> {
        for photo in &request.photos {
            let day =
                CivilDate::from_system_time(std::fs::metadata(photo).unwrap().modified().unwrap());
            let dir = import_destination(&request.destination, &request.pattern, day)?;
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::copy(photo, dir.join(photo.file_name().unwrap())).unwrap();
        }
        self.requests.lock().unwrap().push(request.clone());
        Ok(())
    }
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fotella-laneg-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A card with three photos and a text file.
fn card(dir: &std::path::Path) -> PathBuf {
    let card = dir.join("card/DCIM/100CANON");
    std::fs::create_dir_all(&card).unwrap();
    for name in ["IMG_1.JPG", "IMG_2.JPG", "IMG_3.CR3", "notes.txt"] {
        std::fs::write(card.join(name), name).unwrap();
    }
    card
}

fn pick_gallery(library: &Arc<PickLibrary>, prefs: Option<PathBuf>) -> Gallery {
    let store: Arc<dyn EditStore> = Arc::new(Memory(Default::default()));
    let mut config = three_photos(store);
    config.library = Some(library.clone() as Arc<dyn LibrarySurface>);
    config.prefs_path = prefs;
    Gallery::new(config).0
}

fn files_under(dir: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(p.strip_prefix(dir).unwrap().display().to_string());
            }
        }
    }
    out.sort();
    out
}

#[test]
fn only_checked_photos_are_copied() {
    let dir = scratch("checked");
    let card = card(&dir);
    let dest = dir.join("library");
    let library = Arc::new(PickLibrary::default());
    let mut g = pick_gallery(&library, None);
    let _ = g.update(Message::GuidedImport(true));
    let _ = g.update(Message::Import(ImportMsg::Open(card.clone())));
    let source = g.import.source.as_ref().expect("the source opens");
    // The text file is not offered, and every photo starts checked.
    assert_eq!(source.pick.candidates().len(), 3);
    assert_eq!(source.pick.count(), 3);
    let two = source
        .pick
        .candidates()
        .iter()
        .position(|c| c.path.ends_with("IMG_2.JPG"))
        .unwrap();
    let _ = g.update(Message::Import(ImportMsg::Toggle(two)));
    let _ = g.update(Message::Import(ImportMsg::Destination(
        dest.display().to_string(),
    )));
    let _ = g.update(Message::Import(ImportMsg::Pattern("{YYYY}".into())));
    let _ = g.update(Message::Import(ImportMsg::Run));
    let requests = library.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 1, "one import ran: {}", g.status);
    let mut sent: Vec<_> = requests[0].photos.clone();
    sent.sort();
    assert_eq!(sent, vec![card.join("IMG_1.JPG"), card.join("IMG_3.CR3")]);
    assert!(!requests[0].erase, "erase was not asked for");
    let landed = files_under(&dest);
    assert_eq!(landed.len(), 2, "{landed:?}");
    assert!(
        landed.iter().all(|f| !f.ends_with("IMG_2.JPG")),
        "{landed:?}"
    );
    // Select None leaves nothing to import, and Run refuses.
    let _ = g.update(Message::Import(ImportMsg::Open(card.clone())));
    let _ = g.update(Message::Import(ImportMsg::None));
    let _ = g.update(Message::Import(ImportMsg::Run));
    assert_eq!(library.requests.lock().unwrap().len(), 1);
    assert_eq!(g.status, "No photos are checked");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn destination_pattern_resolves_and_is_remembered() {
    let dir = scratch("remembered");
    let card = card(&dir);
    let dest = dir.join("Pictures");
    let prefs = dir.join("settings.json");
    let library = Arc::new(PickLibrary::default());
    let mut g = pick_gallery(&library, Some(prefs.clone()));
    // A fresh session starts on the default pattern.
    assert_eq!(g.import.pattern, DEFAULT_IMPORT_PATTERN);
    let _ = g.update(Message::Import(ImportMsg::Open(card.clone())));
    let _ = g.update(Message::Import(ImportMsg::Destination(
        dest.display().to_string(),
    )));
    let _ = g.update(Message::Import(ImportMsg::Pattern(
        "Shoots/{YYYY-MM}".into(),
    )));
    let day = CivilDate::from_system_time(
        std::fs::metadata(card.join("IMG_1.JPG"))
            .unwrap()
            .modified()
            .unwrap(),
    );
    let want = dest.join(format!("Shoots/{:04}-{:02}", day.year, day.month));
    let today = CivilDate::from_system_time(SystemTime::now());
    assert_eq!(g.import.preview(today), Ok(want.clone()), "the preview");
    // A bad pattern is shown and Run refuses it.
    let _ = g.update(Message::Import(ImportMsg::Pattern("{nope}".into())));
    assert!(g.import.preview(today).is_err());
    let _ = g.update(Message::Import(ImportMsg::Run));
    assert!(library.requests.lock().unwrap().is_empty());
    let _ = g.update(Message::Import(ImportMsg::Pattern(
        "Shoots/{YYYY-MM}".into(),
    )));
    let _ = g.update(Message::Import(ImportMsg::Run));
    assert_eq!(library.requests.lock().unwrap().len(), 1, "{}", g.status);
    assert!(
        want.join("IMG_1.JPG").is_file(),
        "the photo landed at the preview path"
    );
    // Remembered now, before exit, and again by the exit save.
    let saved = crate::prefs::load_session(&prefs);
    assert_eq!(saved.import_destination.as_deref(), Some(dest.as_path()));
    assert_eq!(saved.import_pattern.as_deref(), Some("Shoots/{YYYY-MM}"));
    assert_eq!(
        g.session().import_pattern.as_deref(),
        Some("Shoots/{YYYY-MM}")
    );
    // The next launch starts from them.
    let g2 = pick_gallery(&library, Some(prefs.clone()));
    assert_eq!(g2.import.destination, dest.display().to_string());
    assert_eq!(g2.import.pattern, "Shoots/{YYYY-MM}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn whole_folder_import_stays_when_the_library_cannot_pick() {
    // A library without the selected-photo import keeps Import All, and
    // the per-photo Run says why it is off.
    let dir = scratch("nopick");
    let card = card(&dir);
    let library = Arc::new(FakeLibrary::default());
    let mut g = library_gallery(&library);
    let _ = g.update(Message::Import(ImportMsg::Open(card.clone())));
    assert_eq!(g.import.source.as_ref().unwrap().pick.count(), 3);
    let _ = g.update(Message::Import(ImportMsg::Destination("/tmp".into())));
    let _ = g.update(Message::Import(ImportMsg::Run));
    assert!(g.status.contains("WI-16 import backend"), "{}", g.status);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn erase_runs_only_from_its_confirmation() {
    let library = Arc::new(PickLibrary::default());
    *library.snapshot.lock().unwrap() = LibrarySnapshot {
        imports: vec![ImportProgressView {
            shoot: "ab".into(),
            completed: 2,
            total: 2,
            states: vec![("cataloged".into(), 2)],
            erase_offered: true,
            erase_refusal: None,
            notices: Vec::new(),
        }],
        ..LibrarySnapshot::default()
    };
    let mut g = pick_gallery(&library, None);
    let _ = g.update(Message::GuidedImport(true));
    let _ = g.update(Message::Import(ImportMsg::EraseAsk("ab".into())));
    assert_eq!(g.import.erase_ask.as_deref(), Some("ab"));
    assert!(
        library.erased.lock().unwrap().is_empty(),
        "asking erases nothing"
    );
    let _ = g.update(Message::Import(ImportMsg::EraseCancel));
    assert_eq!(g.import.erase_ask, None);
    assert!(
        library.erased.lock().unwrap().is_empty(),
        "Cancel erases nothing"
    );
    let _ = g.update(Message::Import(ImportMsg::EraseAsk("ab".into())));
    let _ = g.update(Message::LibraryErase("ab".into()));
    assert_eq!(*library.erased.lock().unwrap(), vec!["ab".to_string()]);
    assert_eq!(g.import.erase_ask, None);
    let q = erase_question("ab");
    assert!(q.contains("stay in your library") && q.contains("cannot be recovered"));
}

#[test]
fn toolbar_import_and_cmd_m_open_guided_import() {
    let row = commands::COMMANDS
        .iter()
        .find(|c| c.id == commands::Cmd::ImportFrom)
        .unwrap();
    assert!(row.bound, "Cmd+M is bound");
    let library = Arc::new(PickLibrary::default());
    let mut g = pick_gallery(&library, None);
    assert!(!g.guided_import);
    let _ = g.update(press(Key::Character("m".into()), true));
    assert!(g.guided_import, "Cmd+M opens Guided Import");
}
