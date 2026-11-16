//! File Types end to end: a fresh settings file admits every type, a choice
//! saved to the settings file is read back by the launch path and applied, and
//! the library scan then leaves the deselected type out. One test, because it
//! sets the process-wide choice and this binary has no other test.

use std::path::Path;

use fotella_catalog::{ScanOptions, Scanner};
use fotella_core::{FileKind, FileTypes};

const JPEG: &[u8] = b"\xff\xd8\xff\xe0\0\x10JFIF\0 padding padding padding";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDRpadding padding";
const GIF: &[u8] = b"GIF89a\x01\0\x01\0\x80\0\0padding padding";

fn library_scan(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = Scanner::new(ScanOptions::library_default())
        .scan(root)
        .unwrap()
        .iter()
        .map(|p| p.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// What `main` does at launch: load the saved choice and apply it.
fn launch(settings: &Path) -> FileTypes {
    let (types, import) = fotella_ui::prefs::load_file_type_prefs(settings);
    fotella_core::set_active_file_types(types);
    fotella_core::set_detect_duplicates_active(import.detect_duplicates);
    types
}

#[test]
fn a_saved_file_types_choice_is_applied_at_launch_and_filters_the_scan() {
    let dir = std::env::temp_dir().join(format!("fotella-ft-persist-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let photos = dir.join("photos");
    std::fs::create_dir_all(&photos).unwrap();
    let photos = std::fs::canonicalize(&photos).unwrap();
    std::fs::write(photos.join("a.jpg"), JPEG).unwrap();
    std::fs::write(photos.join("b.png"), PNG).unwrap();
    std::fs::write(photos.join("c.gif"), GIF).unwrap();
    let settings = dir.join("settings.json");

    // No settings file yet: every type is on and every file is listed.
    let fresh = launch(&settings);
    assert!(
        FileKind::ALL.iter().all(|k| fresh.get(*k)),
        "default all on"
    );
    assert_eq!(library_scan(&photos), ["a.jpg", "b.png", "c.gif"]);

    // The user switches PNG off; it is saved.
    let mut chosen = FileTypes::default();
    chosen.set(FileKind::Png, false);
    let import = fotella_core::ImportPrefs::default();
    fotella_ui::prefs::save_file_type_prefs(&settings, &chosen, &import).unwrap();

    // A new launch reads it, applies it, and the scan skips PNG only.
    fotella_core::set_active_file_types(FileTypes::default());
    assert_eq!(launch(&settings), chosen);
    assert_eq!(library_scan(&photos), ["a.jpg", "c.gif"]);

    // Switching it back on persists and restores the file.
    fotella_ui::prefs::save_file_type_prefs(&settings, &FileTypes::default(), &import).unwrap();
    assert_eq!(launch(&settings), FileTypes::default());
    assert_eq!(library_scan(&photos), ["a.jpg", "b.png", "c.gif"]);

    fotella_core::set_active_file_types(FileTypes::default());
    let _ = std::fs::remove_dir_all(&dir);
}
