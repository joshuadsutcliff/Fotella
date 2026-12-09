//! The hotkey's two failure messages as the gallery reports them: a key
//! another program holds (the conflict message) and a service or OS refusal
//! (the registration error). The registrar is a fake, so these tests prove
//! the gallery's status line, alert and saved settings, not any pixels and
//! not what the real OS does.

use super::*;
use crate::screenshot::{RegisterError, Registrar, ScreenshotMsg, ScreenshotState};
use fotella_core::screenshot::ScreenshotSettings;

struct Holds(&'static [&'static str], Option<&'static str>);

impl Registrar for Holds {
    fn register(&mut self, normalized: &str) -> Result<u32, RegisterError> {
        if let Some(why) = self.1 {
            return Err(RegisterError::Failed(why.to_owned()));
        }
        if self.0.contains(&normalized) {
            Err(RegisterError::Taken)
        } else {
            Ok(1)
        }
    }
    fn unregister(&mut self, _: &str) -> Result<(), String> {
        Ok(())
    }
}

fn live_gallery() -> Gallery {
    let edits: Arc<dyn EditStore> = Arc::new(Memory(Default::default()));
    let mut g = Gallery::new(three_photos(edits)).0;
    g.shots = ScreenshotState::live(ScreenshotSettings::default(), None);
    g.shots.first_run = false;
    g
}

#[test]
fn a_taken_hotkey_at_start_shows_the_conflict_in_status_and_alert() {
    let mut g = live_gallery();
    g.boot_hotkey(Ok(Box::new(Holds(&["super+alt+shift+KeyS"], None))));
    let conflict = "Cmd+Option+Shift+S is already used by another program or another copy of Fotella. Choose a different hotkey.";
    assert_eq!(g.status, format!("Screenshot hotkey: {conflict}"));
    assert_eq!(
        g.shots.alert.as_deref(),
        Some(format!("The screenshot hotkey is off. {conflict}").as_str())
    );
    assert!(g.screenshot_alert().is_some(), "the alert layer is built");
}

#[test]
fn a_service_that_does_not_start_shows_the_registration_error() {
    let mut g = live_gallery();
    g.boot_hotkey(Err("it was already started in this session".to_owned()));
    assert_eq!(
        g.status,
        "Screenshot hotkey: The hotkey service did not start: it was already started in this session"
    );
    assert!(g.shots.alert.as_deref().unwrap().contains("did not start"));
}

#[test]
fn an_os_refusal_at_start_shows_its_reason() {
    let mut g = live_gallery();
    g.boot_hotkey(Ok(Box::new(Holds(&[], Some("the OS refused")))));
    assert_eq!(
        g.status,
        "Screenshot hotkey: Cmd+Option+Shift+S could not be registered: the OS refused"
    );
}

#[test]
fn a_clean_start_has_no_alert() {
    let mut g = live_gallery();
    g.boot_hotkey(Ok(Box::new(Holds(&[], None))));
    assert!(g.shots.alert.is_none());
    assert!(g.shots.hotkey_error.is_none());
}

#[test]
fn applying_a_taken_hotkey_reports_it_and_saves_nothing() {
    let dir = std::env::temp_dir().join(format!("fotella-hotkey-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("settings.json");
    let mut g = live_gallery();
    g.config.prefs_path = Some(path.clone());
    g.boot_hotkey(Ok(Box::new(Holds(&["control+shift+Digit9"], None))));
    assert!(g.shots.alert.is_none());
    let _ = g.update(Message::Screenshot(ScreenshotMsg::HotkeyDraft(
        "Ctrl+Shift+9".to_owned(),
    )));
    let _ = g.update(Message::Screenshot(ScreenshotMsg::ApplyHotkey));
    assert!(
        g.status
            .starts_with("Screenshot hotkey: Ctrl+Shift+9 is already used"),
        "{}",
        g.status
    );
    assert_eq!(g.shots.settings.hotkey, "Cmd+Option+Shift+S");
    assert!(!path.exists(), "a refused hotkey is not saved");
    let _ = std::fs::remove_dir_all(&dir);
}

fn temp_settings(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("fotella-hotkey-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    (dir.clone(), dir.join("settings.json"))
}

/// Off in the settings panel is stored as `hotkey_enabled: false`, and a new
/// launch (`enable_screenshots`, which reads the file) reads false back.
#[test]
fn settings_panel_off_is_saved_and_reads_back_off() {
    let (dir, path) = temp_settings("panel-off");
    let mut g = live_gallery();
    g.config.prefs_path = Some(path.clone());
    g.boot_hotkey(Ok(Box::new(Holds(&[], None))));
    assert!(g.shots.settings.hotkey_enabled);

    let _ = g.update(Message::Screenshot(ScreenshotMsg::Enabled(false)));
    assert!(!g.shots.settings.hotkey_enabled);
    let raw = std::fs::read_to_string(&path).unwrap();
    assert!(raw.contains("\"hotkey_enabled\": false"), "{raw}");
    assert!(
        !fotella_core::Settings::try_load(&path)
            .unwrap()
            .screenshot
            .hotkey_enabled
    );

    // A fresh launch.
    let edits: Arc<dyn EditStore> = Arc::new(Memory(Default::default()));
    let mut config = three_photos(edits);
    config.prefs_path = Some(path.clone());
    let mut relaunched = Gallery::new(config).0;
    let _ = relaunched.enable_screenshots();
    assert!(relaunched.shots.live);
    assert!(!relaunched.shots.settings.hotkey_enabled);
    assert!(relaunched.shots.menu_shortcut().is_none());
    relaunched.boot_hotkey(Ok(Box::new(Holds(&[], None))));
    assert!(
        !relaunched.shots.is_hotkey(1),
        "Off at launch registers nothing"
    );
    assert_eq!(
        relaunched.shots.hotkey_status(),
        ("The hotkey is off.".to_owned(), false)
    );

    // On again is stored and read back too.
    let _ = g.update(Message::Screenshot(ScreenshotMsg::Enabled(true)));
    assert!(
        fotella_core::Settings::try_load(&path)
            .unwrap()
            .screenshot
            .hotkey_enabled
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Off in the setup window, then Done: the saved file says off and the
/// window reopened from it (Preferences) shows Off.
#[test]
fn setup_off_then_done_is_saved_and_reopens_off() {
    use crate::gallery::setup_wizard::SetupMsg;
    let (dir, path) = temp_settings("setup-off");
    let mut g = live_gallery();
    g.config.prefs_path = Some(path.clone());
    g.shots.home = Some(dir.join("home"));
    g.open_setup_wizard();
    assert!(g.setup.as_ref().unwrap().hotkey_enabled, "On by default");
    g.boot_hotkey(Ok(Box::new(Holds(&[], None))));
    let _ = g.update(Message::Setup(SetupMsg::HotkeyOn(false)));
    assert!(!g.setup.as_ref().unwrap().hotkey_enabled);
    assert!(
        !fotella_core::Settings::try_load(&path)
            .unwrap()
            .screenshot
            .hotkey_enabled,
        "saved at once"
    );
    // Untick Pictures (on by default): this gallery has no library to add
    // a folder to, and a failed add reopens setup by design.
    let _ = g.update(Message::Setup(SetupMsg::ToggleFolder(0)));
    assert!(g.setup.as_ref().unwrap().watched().is_empty());
    let _ = g.update(Message::Setup(SetupMsg::Done));
    let saved = fotella_core::Settings::try_load(&path).unwrap();
    assert!(!saved.screenshot.hotkey_enabled);
    assert_eq!(saved.setup_version, fotella_core::CURRENT_SETUP_VERSION);

    g.open_setup_wizard();
    let w = g.setup.as_ref().unwrap();
    assert!(!w.hotkey_enabled);
    assert_eq!(w.hotkey_line(), ("Off".to_owned(), false));
    let _ = std::fs::remove_dir_all(&dir);
}

fn screenshot_row(g: &Gallery) -> Vec<String> {
    g.shortcut_rows()
        .into_iter()
        .filter(|(_, label, _)| *label == "Take Screenshot")
        .map(|(group, _, keys)| format!("{group}: {keys}"))
        .collect()
}

/// The shortcuts window lists Take Screenshot once, with the configured
/// hotkey, and says Off when the hotkey is off. The rows are what the window
/// draws; the drawing itself is not looked at here.
#[test]
fn the_shortcuts_window_lists_the_screenshot_hotkey_or_off() {
    let mut g = live_gallery();
    if !crate::screenshot::SUPPORTED {
        assert_eq!(screenshot_row(&g), ["Tools: Not available"]);
        return;
    }
    assert_eq!(
        screenshot_row(&g),
        [if cfg!(target_os = "macos") {
            "Tools: \u{2318}\u{2325}\u{21e7}S"
        } else {
            "Tools: Cmd+Option+Shift+S"
        }],
        "default"
    );
    g.shots.settings.hotkey = "Ctrl+Shift+9".to_owned();
    assert_eq!(
        screenshot_row(&g),
        [if cfg!(target_os = "macos") {
            "Tools: \u{2303}\u{21e7}9"
        } else {
            "Tools: Ctrl+Shift+9"
        }],
        "configured"
    );
    g.shots.settings.hotkey_enabled = false;
    assert_eq!(screenshot_row(&g), ["Tools: Off"]);
    // The table's own rows are all still there, in order.
    let without: Vec<_> = g
        .shortcut_rows()
        .into_iter()
        .filter(|(_, label, _)| *label != "Take Screenshot")
        .collect();
    assert_eq!(without, commands::listed());
}

/// A gallery that never turned screenshots on (a test or scripted run) still
/// shows the default hotkey.
#[test]
fn a_gallery_without_the_service_lists_the_default_hotkey() {
    let edits: Arc<dyn EditStore> = Arc::new(Memory(Default::default()));
    let g = Gallery::new(three_photos(edits)).0;
    let rows = screenshot_row(&g);
    if crate::screenshot::SUPPORTED {
        assert_eq!(
            rows,
            [if cfg!(target_os = "macos") {
                "Tools: \u{2318}\u{2325}\u{21e7}S"
            } else {
                "Tools: Cmd+Option+Shift+S"
            }]
        );
    } else {
        assert_eq!(rows, ["Tools: Not available"]);
    }
}

/// The window prints a heading whenever the group changes, so the screenshot
/// row must sit inside the Tools rows: no group may appear in two runs.
#[test]
fn the_screenshot_row_does_not_split_a_group_into_two_headings() {
    let g = live_gallery();
    let mut seen: Vec<&str> = Vec::new();
    let mut last = "";
    for (group, _, _) in g.shortcut_rows() {
        if group != last {
            assert!(!seen.contains(&group), "{group} has two headings");
            seen.push(group);
            last = group;
        }
    }
    assert!(seen.contains(&"Tools"));
}
