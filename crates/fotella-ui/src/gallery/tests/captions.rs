//! View > Thumbnail Caption: the five modes reach the grid, the sizes are
//! read from the files, and None gives the caption row back.

use super::*;
use fotella_core::CaptionMode;

/// A loader that knows only each photo's header size.
struct Headers;
impl Loader for Headers {
    fn load(&self, _: &std::path::Path, _: u32) -> Result<Decoded, String> {
        Err("no pixels in this test".into())
    }
    fn info(&self, path: &std::path::Path) -> PhotoInfo {
        let dimensions = match path.file_name().unwrap().to_str().unwrap() {
            "a1.jpg" => Some((1024, 768)),
            "a2.jpg" => Some((640, 480)),
            "b1.jpg" => Some((300, 200)),
            _ => None,
        };
        PhotoInfo {
            dimensions,
            camera: None,
        }
    }
}

fn config(prefs: Option<PathBuf>) -> (Config, Arc<MemMeta>) {
    let store = Arc::new(MemMeta::default());
    let mut c = menu_gallery(0).config;
    for name in ["a1.jpg", "a2.jpg", "b1.jpg"] {
        let dir = if name.starts_with('a') { "A" } else { "B" };
        c.entries.push(Entry {
            path: format!("/lib/{dir}/{name}").into(),
            caption: name.into(),
        });
    }
    store.put(
        "/lib/A/a1.jpg",
        PhotoMeta {
            caption: "Beach".into(),
            keywords: vec!["sea".into(), "sun".into()],
            ..Default::default()
        },
    );
    c.folders.push(Folder {
        name: "lib".into(),
        path: "/lib".into(),
        date: None,
        range: 0..3,
    });
    c.loader = Arc::new(Headers);
    c.metadata = store.clone();
    c.prefs_path = prefs;
    (c, store)
}

fn harness(prefs: Option<PathBuf>) -> Harness {
    let mut h = Harness::new(config(prefs).0);
    h.set_visible(900.0, 0.0, 600.0);
    h
}

#[test]
fn each_menu_mode_changes_the_captions_the_grid_draws() {
    let mut h = harness(None);
    assert_eq!(h.caption_mode(), CaptionMode::None);
    assert_eq!(h.grid_captions(), ["", "", ""]);

    h.menu_press("Thumbnail Caption: File Name");
    assert_eq!(h.grid_captions(), ["a1.jpg", "a2.jpg", "b1.jpg"]);

    h.menu_press("Thumbnail Caption: Resolution");
    h.small_pictures_settle();
    assert_eq!(h.caption_mode(), CaptionMode::Resolution);
    assert_eq!(h.grid_captions(), ["1024 x 768", "640 x 480", "300 x 200"]);

    // An empty caption shows nothing; the one with a caption shows it.
    h.menu_press("Thumbnail Caption: Caption");
    assert_eq!(h.grid_captions(), ["Beach", "", ""]);

    h.menu_press("Thumbnail Caption: Tags");
    assert_eq!(h.grid_captions(), ["sea, sun", "", ""]);
}

#[test]
fn the_menu_marks_the_chosen_mode() {
    let mut h = harness(None);
    for (label, mode) in [
        ("Thumbnail Caption: None", CaptionMode::None),
        ("Thumbnail Caption: File Name", CaptionMode::Filename),
        ("Thumbnail Caption: Caption", CaptionMode::Caption),
        ("Thumbnail Caption: Resolution", CaptionMode::Resolution),
        ("Thumbnail Caption: Tags", CaptionMode::Tags),
    ] {
        assert_eq!(h.menu_item(label), Some((true, "")), "{label}");
        h.menu_press(label);
        assert_eq!(h.caption_mode(), mode);
    }
}

/// None takes the caption row out of the layout, so a row is exactly the
/// caption height shorter; any other mode puts it back.
#[test]
fn none_gives_the_caption_row_back_to_the_thumbnails() {
    let mut h = harness(None);
    let (none_row, none_caption) = h.grid_row_height();
    assert_eq!(none_caption, 0.0);
    h.menu_press("Thumbnail Caption: Tags");
    let (row, caption) = h.grid_row_height();
    assert!(caption > 0.0);
    assert_eq!(row - none_row, caption);
    h.menu_press("Thumbnail Caption: None");
    assert_eq!(h.grid_row_height(), (none_row, 0.0));
}

#[test]
fn the_chosen_mode_is_remembered_across_a_restart() {
    let dir = desk::tests::scratch("captions-restart");
    let prefs = dir.join("settings.json");
    let mut h = harness(Some(prefs.clone()));
    h.menu_press("Thumbnail Caption: Resolution");
    assert_eq!(
        crate::prefs::Presentation::load(&prefs).caption_mode,
        CaptionMode::Resolution
    );
    let text = std::fs::read_to_string(&prefs).unwrap();
    assert!(text.contains("\"caption_mode\": \"resolution\""), "{text}");
    let mut again = harness(Some(prefs));
    assert_eq!(again.caption_mode(), CaptionMode::Resolution);
    again.small_pictures_settle();
    assert_eq!(
        again.grid_captions(),
        ["1024 x 768", "640 x 480", "300 x 200"]
    );
}
