use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use fotella_core::screenshot::DEFAULT_HOTKEY;
use fotella_core::{
    recommended_setup_answers, SetupAnswers, Settings, ThemeChoice, CURRENT_SETUP_VERSION,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TestDir(PathBuf);

impl TestDir {
    fn new(name: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p = std::env::temp_dir().join(format!(
            "fotella-first-run-{name}-{}-{n}-{nanos}",
            std::process::id()
        ));
        fs::create_dir(&p).unwrap();
        Self(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn answers(hotkey_enabled: bool) -> SetupAnswers {
    SetupAnswers {
        theme: ThemeChoice::Dark,
        screenshot_folder: PathBuf::from("/shots/here"),
        hotkey_enabled,
        hotkey: "Cmd+Shift+9".to_string(),
        watched_folders: vec![PathBuf::from("/a/Pictures"), PathBuf::from("/b/Extra")],
    }
}

fn round_trip(hotkey_enabled: bool) {
    let dir = TestDir::new("rt");
    let path = dir.path().join("sub/settings.json");
    let mut s = Settings::default();
    assert!(s.needs_first_run_setup());
    s.commit_setup(&answers(hotkey_enabled));
    s.save(&path).unwrap();

    let loaded = Settings::try_load(&path).unwrap();
    assert_eq!(loaded.presentation.theme, ThemeChoice::Dark);
    assert_eq!(loaded.screenshot.folder, Some(PathBuf::from("/shots/here")));
    assert_eq!(loaded.screenshot.hotkey_enabled, hotkey_enabled);
    assert_eq!(loaded.screenshot.hotkey, "Cmd+Shift+9");
    assert_eq!(
        loaded.watched_folders,
        vec![PathBuf::from("/a/Pictures"), PathBuf::from("/b/Extra")]
    );
    assert_eq!(loaded.setup_version, 1);
    assert_eq!(CURRENT_SETUP_VERSION, 1);
    assert!(!loaded.needs_first_run_setup());

    let raw: serde_json::Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(raw["presentation"]["theme"], "dark");
    assert_eq!(raw["screenshot"]["folder"], "/shots/here");
    assert_eq!(raw["screenshot"]["hotkey_enabled"], hotkey_enabled);
    assert_eq!(raw["screenshot"]["hotkey"], "Cmd+Shift+9");
    assert_eq!(raw["watched_folders"][0], "/a/Pictures");
    assert_eq!(raw["watched_folders"][1], "/b/Extra");
    assert_eq!(raw["setup_version"], 1);
}

#[test]
fn setup_answers_are_stored_with_hotkey_on() {
    round_trip(true);
}

#[test]
fn setup_answers_are_stored_with_hotkey_off() {
    round_trip(false);
}

#[test]
fn an_old_settings_file_needs_setup() {
    let dir = TestDir::new("old");
    let path = dir.path().join("settings.json");
    fs::write(
        &path,
        r#"{"presentation":{"theme":"pro"},"screenshot":{"hotkey_enabled":false,"hotkey":"Cmd+Shift+8","folder":"/old/shots"}}"#,
    )
    .unwrap();
    let s = Settings::try_load(&path).unwrap();
    assert_eq!(s.setup_version, 0);
    assert!(s.watched_folders.is_empty());
    assert!(s.needs_first_run_setup());
    // The old answers stay as they were.
    assert_eq!(s.presentation.theme, ThemeChoice::Pro);
    assert_eq!(s.screenshot.hotkey, "Cmd+Shift+8");
    assert!(!s.screenshot.hotkey_enabled);
}

#[test]
fn recommended_answers_use_the_defaults() {
    let home = Path::new("/home/x");
    let a = recommended_setup_answers(home);
    assert_eq!(a.theme, ThemeChoice::Auto);
    assert_eq!(
        a.screenshot_folder,
        PathBuf::from("/home/x/Pictures/Fotella/Screenshots")
    );
    assert!(a.hotkey_enabled);
    assert_eq!(a.hotkey, DEFAULT_HOTKEY);
    assert_eq!(a.watched_folders, vec![PathBuf::from("/home/x/Pictures")]);
}
