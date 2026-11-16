use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use fotella_core::screenshot::{ScreenshotSettings, DEFAULT_HOTKEY};
use fotella_core::{ComputeBackend, Settings};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TestDir {
    path: PathBuf,
}

impl TestDir {
    fn new(test_name: &str) -> Self {
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock must be after the Unix epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "fotella-screenshot-settings-{test_name}-{}-{counter}-{nanos}",
            std::process::id()
        ));
        fs::create_dir(&path).expect("create unique test directory");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn settings_save_and_load_preserve_screenshot_settings() {
    let temp = TestDir::new("round-trip");
    let path = temp.path().join("nested/settings.json");
    let expected = ScreenshotSettings {
        hotkey_enabled: false,
        hotkey: "Ctrl+F5".to_string(),
        folder: Some(temp.path().join("chosen-folder")),
    };
    let settings = Settings {
        screenshot: expected.clone(),
        ..Default::default()
    };

    settings.save(&path).expect("save settings");
    let loaded = Settings::load(&path);

    assert_eq!(loaded.screenshot, expected);
}

#[test]
fn settings_without_screenshot_key_load_screenshot_defaults() {
    let temp = TestDir::new("missing-key");
    let path = temp.path().join("settings.json");
    let mut settings = Settings::default();
    settings.presentation.button_labels = true;
    let mut json = serde_json::to_value(settings).expect("serialize settings");
    json.as_object_mut()
        .expect("Settings serializes as an object")
        .remove("screenshot");
    fs::write(
        &path,
        serde_json::to_vec_pretty(&json).expect("serialize JSON without screenshot key"),
    )
    .expect("write settings without screenshot key");

    let loaded = Settings::load(&path);

    assert_eq!(loaded.screenshot, ScreenshotSettings::default());
    assert!(loaded.presentation.button_labels);
}

#[test]
fn damaged_screenshot_value_defaults_without_discarding_other_sections() {
    let temp = TestDir::new("damaged-value");
    let path = temp.path().join("settings.json");
    let mut settings = Settings::default();
    settings.performance.backend = ComputeBackend::Cpu;
    settings.performance.memory_budget_mb = 512;
    settings.performance.worker_threads = 3;
    settings.presentation.filename_captions = true;
    settings.screenshot.hotkey_enabled = false;
    settings.screenshot.hotkey = "Ctrl+9".to_string();
    let mut json = serde_json::to_value(settings).expect("serialize settings");
    json.as_object_mut()
        .expect("Settings serializes as an object")
        .insert("screenshot".to_string(), serde_json::json!(42));
    fs::write(
        &path,
        serde_json::to_vec_pretty(&json).expect("serialize damaged screenshot settings"),
    )
    .expect("write settings with damaged screenshot value");

    let loaded = Settings::load(&path);

    assert_eq!(loaded.screenshot, ScreenshotSettings::default());
    assert!(loaded.screenshot.hotkey_enabled);
    assert_eq!(loaded.screenshot.hotkey, DEFAULT_HOTKEY);
    assert_eq!(loaded.performance.backend, ComputeBackend::Cpu);
    assert_eq!(loaded.performance.memory_budget_mb, 512);
    assert_eq!(loaded.performance.worker_threads, 3);
    assert!(loaded.presentation.filename_captions);
}
