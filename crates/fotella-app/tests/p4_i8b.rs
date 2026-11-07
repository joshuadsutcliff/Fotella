//! The P4-I8b gate: `theme.toml` beside the settings file, through the gallery.
//! The overlay installs once per process, so this binary holds one test, which
//! covers a refusal first and then a good file across a restart.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fotella_app::edits::SidecarEdits;
use fotella_app::thumbs::ThumbLoader;
use fotella_core::ThemeChoice;
use fotella_ui::gallery::{self, Harness};
use fotella_ui::theme::{self, OsMode, Preset};

fn tempdir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fotella-p4-i8b-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

fn fresh(settings: &Path) -> Harness {
    let g = fotella_core::PerformanceSettings::default()
        .memory_governor()
        .unwrap();
    let work = settings.with_file_name("work");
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
fn a_theme_file_beside_the_settings_changes_what_the_app_reads() {
    let classic = Preset::ClassicLight.tokens();

    // Refused: reported, naming file and key; nothing applied; file untouched.
    let bad = tempdir("bad");
    let bad_file = bad.join("theme.toml");
    let bytes = b"ink = \"#123456\"\nnot_a_token = \"#123456\"\n";
    std::fs::write(&bad_file, bytes).unwrap();
    let mtime = std::fs::metadata(&bad_file).unwrap().modified().unwrap();
    let h = fresh(&bad.join("settings.json"));
    assert!(h.theme_note().contains("theme.toml"), "{}", h.theme_note());
    assert!(h.theme_note().contains("not_a_token"), "{}", h.theme_note());
    assert_eq!(theme::tokens(), classic);
    assert_eq!(std::fs::read(&bad_file).unwrap(), bytes);
    assert_eq!(
        std::fs::metadata(&bad_file).unwrap().modified().unwrap(),
        mtime
    );

    // No file: nothing shown, nothing changed.
    let none = tempdir("none");
    let h = fresh(&none.join("settings.json"));
    assert_eq!(h.theme_note(), "");
    assert_eq!(theme::tokens(), classic);

    // A good partial file applies at opening, under the default choice.
    let good = tempdir("good");
    let settings = good.join("settings.json");
    let good_file = good.join("theme.toml");
    let text = b"canvas = \"#123456\"\nphoto_ink = \"#654321\"\n";
    std::fs::write(&good_file, text).unwrap();
    let mtime = std::fs::metadata(&good_file).unwrap().modified().unwrap();
    let canvas = theme::swatch([0x12, 0x34, 0x56]);
    let mut h = fresh(&settings);
    assert_eq!(h.theme_note(), "");
    assert_eq!(theme::tokens().canvas, canvas);
    assert_eq!(theme::tokens().photo_ink, theme::swatch([0x65, 0x43, 0x21]));
    assert_eq!(theme::tokens().ink, classic.ink);

    // Follow system moves the preset and keeps the customisation.
    h.set_theme_choice(ThemeChoice::Auto);
    h.os_theme(OsMode::Dark);
    assert_eq!(theme::tokens().canvas, canvas);
    assert_eq!(theme::tokens().ink, Preset::Dark.tokens().ink);
    h.os_theme(OsMode::Light);
    assert_eq!(theme::tokens().canvas, canvas);
    assert_eq!(theme::tokens().ink, classic.ink);

    // An explicit choice, through a restart, keeps it too.
    h.set_theme_choice(ThemeChoice::Oled);
    drop(h);
    let h = fresh(&settings);
    assert_eq!(h.theme_choice(), ThemeChoice::Oled);
    assert_eq!(theme::tokens().canvas, canvas);
    assert_eq!(theme::tokens().ink, Preset::OledBlack.tokens().ink);

    assert_eq!(std::fs::read(&good_file).unwrap(), text);
    assert_eq!(
        std::fs::metadata(&good_file).unwrap().modified().unwrap(),
        mtime
    );
}
