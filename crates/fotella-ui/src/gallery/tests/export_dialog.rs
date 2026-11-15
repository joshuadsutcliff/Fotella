//! E9: File > Export Picture to Folder opens a dialog whose fields reach the
//! store as options, and whose location, size and quality are remembered.

use super::*;
use crate::edit::{ExportRequest, ExportedFile};
use crate::gallery::export_dialog::EXPORT_SIZES;
use fotella_core::{ExportPrefs, ExportQualityType};
use std::sync::Mutex;

/// Records each folder export it is asked for and writes nothing.
#[derive(Default)]
struct Recorder {
    seen: Mutex<Vec<(PathBuf, bool, ExportRequest)>>,
}

impl EditStore for Recorder {
    fn load(&self, _: &std::path::Path) -> Result<EditStack, String> {
        Ok(EditStack::default())
    }
    fn save(&self, _: &std::path::Path, _: &EditStack) -> Result<(), String> {
        Ok(())
    }
    fn export(
        &self,
        _: &std::path::Path,
        _: &EditStack,
        _: MetadataChoice,
    ) -> Result<PathBuf, String> {
        Err("the dialog does not use the plain export".into())
    }
    fn export_to_folder(
        &self,
        photo: &std::path::Path,
        stack: Option<&EditStack>,
        _: MetadataChoice,
        request: &ExportRequest,
    ) -> Result<ExportedFile, String> {
        self.seen
            .lock()
            .unwrap()
            .push((photo.to_path_buf(), stack.is_some(), request.clone()));
        Ok(ExportedFile::confirmed(
            request
                .location
                .join(&request.options.folder_name)
                .join("out.jpg"),
        ))
    }
}

fn gallery(store: Arc<Recorder>, prefs: Option<PathBuf>) -> Gallery {
    Gallery::new(Config {
        title: String::new(),
        entries: (0..4)
            .map(|i| Entry {
                path: format!("/shoots/Trip/{i}.png").into(),
                caption: format!("{i}.png"),
            })
            .collect(),
        folders: Vec::new(),
        loader: Arc::new(Budgeted(std::sync::Mutex::new(64))),
        edits: store,
        workers: 1,
        smoke: false,
        root: None,
        edit_script: Vec::new(),
        prefs_path: prefs,
        performance: Performance::default(),
        window: None,
        snapshot: None,
        display: None,
        metadata: Arc::new(crate::metadata::NoMetadata),
        library: None,
        output: None,
        viewer: None,
    })
    .0
}

fn send(g: &mut Gallery, m: ExportDialogMsg) {
    let _ = g.update(Message::ExportDialog(m));
}

#[test]
fn the_dialog_fields_reach_the_store_and_the_choices_are_remembered() {
    let dir = std::env::temp_dir().join(format!("fotella-export-dialog-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let prefs = dir.join("settings.json");
    let store = Arc::new(Recorder::default());
    let mut g = gallery(store.clone(), Some(prefs.clone()));

    let _ = g.update(Message::Press(Press::Select(1)));
    let _ = g.update(modifiers(keyboard::Modifiers::SHIFT));
    let _ = g.update(Message::Press(Press::Select(3)));
    send(&mut g, ExportDialogMsg::Open);
    let d = g.export_dialog.as_ref().expect("the dialog is open");
    assert_eq!(d.targets, vec![1, 2, 3]);
    assert_eq!(
        d.folder, "Trip",
        "the folder name starts as the source folder"
    );
    assert!(!d.resize && !d.custom_quality && !d.numbering && d.watermark.is_empty());

    // A missing folder name keeps Export from running.
    send(&mut g, ExportDialogMsg::Folder("   ".into()));
    send(&mut g, ExportDialogMsg::Export);
    assert!(
        g.export_dialog.is_some() && !g.album_running,
        "blank folder name waits"
    );

    let out = dir.join("out");
    send(&mut g, ExportDialogMsg::Location(out.display().to_string()));
    send(&mut g, ExportDialogMsg::Folder("Holiday".into()));
    send(&mut g, ExportDialogMsg::Resize(true));
    send(&mut g, ExportDialogMsg::Size(3));
    send(&mut g, ExportDialogMsg::CustomQuality(true));
    send(&mut g, ExportDialogMsg::Quality(60));
    send(&mut g, ExportDialogMsg::Numbering(true));
    send(&mut g, ExportDialogMsg::Watermark(" (c) Me ".into()));
    send(&mut g, ExportDialogMsg::Export);
    assert!(g.export_dialog.is_none() && g.album_running);
    assert!(g.album_status.contains("Holiday"), "{}", g.album_status);

    // The worker thread runs the store; wait for its three calls.
    for _ in 0..200 {
        if store.seen.lock().unwrap().len() == 3 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let seen = store.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 3);
    for (n, (photo, open, request)) in seen.iter().enumerate() {
        assert_eq!(photo, &PathBuf::from(format!("/shoots/Trip/{}.png", n + 1)));
        assert!(!open, "a library export has no open stack");
        assert_eq!(request.index, n + 1, "numbered in tray order");
        assert_eq!(request.location, out);
        let o = &request.options;
        assert_eq!(o.folder_name, "Holiday");
        assert_eq!(o.resize_long_edge, Some(800));
        assert_eq!(o.jpeg_quality, 60);
        assert_eq!(o.watermark.as_deref(), Some("(c) Me"));
        assert!(o.numbering);
    }

    // Remembered in memory and in the settings file, and kept by the session
    // save the gallery makes at exit.
    let want = ExportPrefs {
        location: Some(out.clone()),
        size: 800,
        quality_type: ExportQualityType::Custom,
        quality: 60,
    };
    assert_eq!(g.export_prefs, want);
    assert_eq!(crate::prefs::load_export_prefs(&prefs), want);
    assert_eq!(g.session().export, want);

    // A fresh gallery over the same file starts the dialog from them.
    let mut again = gallery(Arc::new(Recorder::default()), Some(prefs.clone()));
    let _ = again.update(Message::Press(Press::Select(0)));
    send(&mut again, ExportDialogMsg::Open);
    let d = again.export_dialog.as_ref().unwrap();
    assert_eq!(
        (
            d.location.as_str(),
            d.resize,
            EXPORT_SIZES[d.size_step],
            d.custom_quality,
            d.quality
        ),
        (out.to_str().unwrap(), true, 800, true, 60)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn automatic_quality_and_original_size_send_the_defaults() {
    let store = Arc::new(Recorder::default());
    let mut g = gallery(store.clone(), None);
    let _ = g.update(Message::Press(Press::Select(0)));
    send(&mut g, ExportDialogMsg::Open);
    send(&mut g, ExportDialogMsg::Location("/tmp/e9-out".into()));
    send(&mut g, ExportDialogMsg::Quality(33));
    let o = g.export_dialog.as_ref().unwrap().options();
    assert_eq!(o.resize_long_edge, None);
    assert_eq!(
        o.jpeg_quality,
        fotella_export::JPEG_QUALITY_AUTOMATIC,
        "Automatic ignores the number"
    );
    assert_eq!(o.watermark, None);
    send(&mut g, ExportDialogMsg::Cancel);
    assert!(g.export_dialog.is_none());
}
