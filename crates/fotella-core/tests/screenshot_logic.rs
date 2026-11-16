use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use fotella_core::screenshot::{
    default_folder, ensure_folder, file_name, is_png, is_png_file, normalize_hotkey, unique_path,
    HotkeyError, ScreenshotSettings, Stamp, DEFAULT_HOTKEY, PNG_MAGIC,
};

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
            "fotella-screenshot-{test_name}-{}-{counter}-{nanos}",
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

fn stamp() -> Stamp {
    Stamp {
        year: 2026,
        month: 11,
        day: 11,
        hour: 9,
        minute: 15,
        second: 2,
    }
}

#[test]
fn file_name_zero_pads_fields_and_adds_nonzero_counter() {
    let _temp = TestDir::new("file-name");

    assert_eq!(file_name(&stamp(), 0), "Screenshot-2026-11-11-091502.png");
    assert_eq!(file_name(&stamp(), 1), "Screenshot-2026-11-11-091502-1.png");
    assert_eq!(
        file_name(&stamp(), 12),
        "Screenshot-2026-11-11-091502-12.png"
    );
}

#[test]
fn unique_path_skips_taken_names_without_creating_a_file() {
    let temp = TestDir::new("unique-path");
    let base = temp.path().join("Screenshot-2026-11-11-091502.png");
    let suffixed_one = temp.path().join("Screenshot-2026-11-11-091502-1.png");
    let suffixed_two = temp.path().join("Screenshot-2026-11-11-091502-2.png");

    assert_eq!(unique_path(temp.path(), &stamp()), base);
    assert!(!base.exists(), "unique_path must not create its result");

    fs::write(&base, b"taken").expect("create the base-name collision");
    assert_eq!(unique_path(temp.path(), &stamp()), suffixed_one);
    assert!(base.exists());
    assert!(
        !suffixed_one.exists(),
        "unique_path must not create its suffixed result"
    );

    fs::write(&suffixed_one, b"also taken").expect("create the first suffix collision");
    assert_eq!(unique_path(temp.path(), &stamp()), suffixed_two);
    assert!(base.exists());
    assert!(suffixed_one.exists());
    assert!(
        !suffixed_two.exists(),
        "unique_path must leave the returned path absent"
    );
}

#[test]
fn default_folder_is_below_the_supplied_home() {
    let temp = TestDir::new("default-folder");
    let supplied_home = temp.path().join("not-the-real-home");

    assert_eq!(
        default_folder(&supplied_home),
        supplied_home.join("Pictures/Fotella/Screenshots")
    );
}

#[test]
fn ensure_folder_creates_nested_dirs_accepts_existing_dir_and_rejects_file() {
    let temp = TestDir::new("ensure-folder");
    let nested = temp.path().join("one/two/three");

    ensure_folder(&nested).expect("create nested screenshot directory");
    assert!(nested.is_dir());
    ensure_folder(&nested).expect("accept an existing directory");

    let regular_file = temp.path().join("regular-file");
    fs::write(&regular_file, b"not a directory").expect("create regular file");
    assert!(ensure_folder(&regular_file).is_err());
}

#[test]
fn is_png_checks_for_the_complete_magic_prefix() {
    let _temp = TestDir::new("is-png");
    let mut png_with_data = PNG_MAGIC.to_vec();
    png_with_data.extend_from_slice(b"payload");

    assert!(is_png(&PNG_MAGIC));
    assert!(is_png(&png_with_data));
    assert!(!is_png(&PNG_MAGIC[..7]));
    assert!(!is_png(&[]));
    assert!(!is_png(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0, 0, 0]));
}

#[test]
fn is_png_file_checks_real_files_and_reports_a_missing_file() {
    let temp = TestDir::new("is-png-file");
    let png = temp.path().join("magic.png");
    let png_with_data = temp.path().join("magic-with-data.png");
    let short = temp.path().join("short.bin");
    let empty = temp.path().join("empty.bin");
    let jpeg = temp.path().join("image.jpg");

    fs::write(&png, PNG_MAGIC).expect("write PNG magic file");
    let mut bytes = PNG_MAGIC.to_vec();
    bytes.extend_from_slice(b"payload");
    fs::write(&png_with_data, bytes).expect("write PNG file with data");
    fs::write(&short, &PNG_MAGIC[..7]).expect("write short file");
    fs::write(&empty, []).expect("write empty file");
    fs::write(&jpeg, [0xFF, 0xD8, 0xFF, 0xE0]).expect("write JPEG-like file");

    assert!(is_png_file(&png).expect("read PNG magic file"));
    assert!(is_png_file(&png_with_data).expect("read PNG file with data"));
    assert!(!is_png_file(&short).expect("read short file"));
    assert!(!is_png_file(&empty).expect("read empty file"));
    assert!(!is_png_file(&jpeg).expect("read JPEG-like file"));
    assert!(is_png_file(&temp.path().join("missing.png")).is_err());
}

#[test]
fn normalize_hotkey_canonicalizes_supported_modifiers_and_keys() {
    let _temp = TestDir::new("normalize-hotkey-success");

    assert_eq!(
        normalize_hotkey("Cmd+Option+Shift+S"),
        Ok("super+alt+shift+KeyS".to_string())
    );
    assert_eq!(
        normalize_hotkey(" command + opt + shift + s "),
        Ok("super+alt+shift+KeyS".to_string())
    );
    assert_eq!(normalize_hotkey("Ctrl+A"), Ok("control+KeyA".to_string()));
    assert_eq!(normalize_hotkey("Alt+7"), Ok("alt+Digit7".to_string()));
    assert_eq!(normalize_hotkey("Shift+F5"), Ok("shift+F5".to_string()));
}

#[test]
fn normalize_hotkey_returns_each_contract_error_variant() {
    let _temp = TestDir::new("normalize-hotkey-errors");

    assert_eq!(normalize_hotkey("  "), Err(HotkeyError::Empty));
    assert_eq!(normalize_hotkey("S"), Err(HotkeyError::NoModifier));
    assert_eq!(normalize_hotkey("Cmd+Shift"), Err(HotkeyError::NoKey));
    assert_eq!(normalize_hotkey("Cmd+S+T"), Err(HotkeyError::TwoKeys));
    assert_eq!(
        normalize_hotkey("Cmd+Hyper"),
        Err(HotkeyError::Unknown("Hyper".to_string()))
    );
    assert_eq!(
        normalize_hotkey("Cmd+Command+S"),
        Err(HotkeyError::RepeatedModifier("Command".to_string()))
    );
}

#[test]
fn screenshot_settings_defaults_match_the_contract() {
    let _temp = TestDir::new("settings-defaults");
    let settings = ScreenshotSettings::default();

    assert!(settings.hotkey_enabled);
    assert_eq!(settings.hotkey, DEFAULT_HOTKEY);
    assert_eq!(settings.folder, None);
}

#[test]
fn screenshot_settings_first_run_and_folder_resolution_follow_folder_presence() {
    let temp = TestDir::new("settings-folder");
    let supplied_home = temp.path().join("supplied-home");
    let custom_folder = temp.path().join("custom-screenshots");
    let mut settings = ScreenshotSettings::default();

    assert!(settings.needs_first_run());
    assert_eq!(
        settings.folder_or_default(&supplied_home),
        supplied_home.join("Pictures/Fotella/Screenshots")
    );

    settings.folder = Some(custom_folder.clone());
    assert!(!settings.needs_first_run());
    assert_eq!(settings.folder_or_default(&supplied_home), custom_folder);
}
