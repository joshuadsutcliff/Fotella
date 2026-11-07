//! The P4-I8 gate: the theme and reduced-motion choices, driven through the
//! same messages the settings panel and the OS subscription send. `fresh`
//! below builds a NEW gallery over the same settings file, so it is a restart
//! as far as the choices go.
//!
//! These tests change the process's active tokens, so each takes `LOCK` and
//! `Restore` puts Classic Light and Auto motion back, even after a failure.
//! The window-side delivery of a real OS event is not proved here: no test
//! opens a window, so the OS message is sent by hand.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use fotella_app::edits::SidecarEdits;
use fotella_app::thumbs::ThumbLoader;
use fotella_core::{MemoryGovernor, MotionChoice, ThemeChoice};
use fotella_ui::gallery::{self, Harness};
use fotella_ui::theme::{self, OsMode, Preset};

static LOCK: Mutex<()> = Mutex::new(());

struct Restore(#[allow(dead_code)] MutexGuard<'static, ()>);

impl Drop for Restore {
    fn drop(&mut self) {
        theme::set_active(Preset::ClassicLight);
        theme::set_motion(MotionChoice::Auto);
    }
}

fn exclusive() -> Restore {
    let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    theme::set_active(Preset::ClassicLight);
    theme::set_motion(MotionChoice::Auto);
    Restore(guard)
}

fn governor() -> MemoryGovernor {
    fotella_core::PerformanceSettings::default()
        .memory_governor()
        .expect("default performance settings provide a governor")
}

fn tempdir(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("fotella-p4-i8-{name}-{n}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

/// A gallery over no photos, with `settings` as its settings file.
fn fresh(settings: &Path) -> Harness {
    let g = governor();
    let work = tempdir("work");
    let loader = Arc::new(
        ThumbLoader::open_with_governor(&work.join("thumbs"), gallery::THUMB_EDGE, g.clone())
            .unwrap(),
    );
    Harness::new(gallery::Config {
        title: String::new(),
        entries: Vec::new(),
        folders: Vec::new(),
        loader,
        edits: Arc::new(SidecarEdits::with_governor(g.clone())),
        workers: 1,
        metadata: Arc::new(fotella_ui::metadata::NoMetadata),
        library: None,
        smoke: false,
        root: None,
        edit_script: Vec::new(),
        prefs_path: Some(settings.to_path_buf()),
        performance: gallery::Performance::default(),
        window: None,
        snapshot: None,
        output: None,
        viewer: None,
        display: Some(fotella_ui::display::DisplayConfig {
            governor: g,
            source: Arc::from(fotella_image::display::platform_source()),
            gpu: Err("the test opens no GPU device".to_string()),
        }),
    })
}

#[test]
fn a_new_gallery_leaves_classic_light_active_and_the_default_choices() {
    let _x = exclusive();
    let dir = tempdir("default");
    let h = fresh(&dir.join("settings.json"));
    assert_eq!(h.theme_choice(), ThemeChoice::ClassicLight);
    assert_eq!(h.motion_choice(), MotionChoice::Auto);
    assert_eq!(theme::tokens(), Preset::ClassicLight.tokens());
    assert_eq!(h.iced_theme_name(), "Classic Light");
}

#[test]
fn the_os_message_switches_the_tokens_under_auto() {
    let _x = exclusive();
    let dir = tempdir("auto");
    let mut h = fresh(&dir.join("settings.json"));
    h.set_theme_choice(ThemeChoice::Auto);
    assert_eq!(theme::tokens(), Preset::ClassicLight.tokens());
    h.os_theme(OsMode::Dark);
    assert_eq!(theme::tokens(), Preset::Dark.tokens());
    assert_eq!(h.iced_theme_name(), "Dark");
    h.os_theme(OsMode::Light);
    assert_eq!(theme::tokens(), Preset::ClassicLight.tokens());
    h.os_theme(OsMode::Dark);
    h.os_theme(OsMode::None);
    assert_eq!(theme::tokens(), Preset::ClassicLight.tokens());
}

#[test]
fn the_os_message_changes_nothing_under_an_explicit_choice() {
    let _x = exclusive();
    let dir = tempdir("explicit");
    let mut h = fresh(&dir.join("settings.json"));
    for (choice, preset) in [
        (ThemeChoice::ClassicLight, Preset::ClassicLight),
        (ThemeChoice::Dark, Preset::Dark),
        (ThemeChoice::Pro, Preset::ProGrey),
        (ThemeChoice::Oled, Preset::OledBlack),
    ] {
        h.set_theme_choice(choice);
        assert_eq!(theme::tokens(), preset.tokens());
        for os in [OsMode::Dark, OsMode::Light, OsMode::None] {
            h.os_theme(os);
            assert_eq!(theme::tokens(), preset.tokens(), "{choice:?} under {os:?}");
            assert_eq!(h.iced_theme_name(), preset.name());
        }
    }
}

/// The appearance is remembered, so moving to Auto later uses it at once.
#[test]
fn choosing_auto_uses_the_appearance_already_reported() {
    let _x = exclusive();
    let dir = tempdir("remember");
    let mut h = fresh(&dir.join("settings.json"));
    h.os_theme(OsMode::Dark);
    assert_eq!(theme::tokens(), Preset::ClassicLight.tokens());
    h.set_theme_choice(ThemeChoice::Auto);
    assert_eq!(theme::tokens(), Preset::Dark.tokens());
}

#[test]
fn the_choices_persist_through_a_restart_and_apply_on_opening() {
    let _x = exclusive();
    let dir = tempdir("restart");
    let path = dir.join("settings.json");
    {
        let mut h = fresh(&path);
        h.set_theme_choice(ThemeChoice::Oled);
        h.set_motion_choice(MotionChoice::On);
    }
    // The process's state is gone at a real restart.
    theme::set_active(Preset::ClassicLight);
    theme::set_motion(MotionChoice::Auto);
    let h = fresh(&path);
    assert_eq!(h.theme_choice(), ThemeChoice::Oled);
    assert_eq!(h.motion_choice(), MotionChoice::On);
    assert_eq!(theme::tokens(), Preset::OledBlack.tokens());
    assert!(theme::reduced_motion());
    assert_eq!(h.iced_theme_name(), "OLED Black");

    let on_disk = fotella_core::Settings::load(&path).presentation;
    assert_eq!(on_disk.theme, ThemeChoice::Oled);
    assert_eq!(on_disk.reduced_motion, MotionChoice::On);
}

#[test]
fn the_motion_choice_decides_the_animation_length() {
    let _x = exclusive();
    let dir = tempdir("motion");
    let mut h = fresh(&dir.join("settings.json"));
    let full = Duration::from_millis(250);
    h.set_motion_choice(MotionChoice::On);
    assert_eq!(theme::motion(full), Duration::ZERO);
    h.set_motion_choice(MotionChoice::Off);
    assert_eq!(theme::motion(full), full);
    assert!(!theme::reduced_motion());
}
