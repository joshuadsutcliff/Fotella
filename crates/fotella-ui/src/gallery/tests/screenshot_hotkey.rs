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
