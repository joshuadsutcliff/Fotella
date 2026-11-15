//! E10: Folder > Export as HTML Page opens a dialog whose fields reach the
//! store as one request, and the menu entry is enabled.

use super::*;
use crate::edit::{HtmlExportRequest, HtmlExported};
use fotella_export::html::HtmlTemplate;
use std::sync::Mutex;

type Seen = (Vec<(PathBuf, String)>, HtmlExportRequest);

#[derive(Default)]
struct Recorder {
    seen: Mutex<Vec<Seen>>,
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
        Err("unused".into())
    }
    fn export_html(
        &self,
        photos: &[(PathBuf, String)],
        request: &HtmlExportRequest,
    ) -> Result<HtmlExported, String> {
        self.seen
            .lock()
            .unwrap()
            .push((photos.to_vec(), request.clone()));
        let dir = request.location.join(&request.folder);
        Ok(HtmlExported {
            index: dir.join("index.html"),
            dir,
            photos: photos.len(),
        })
    }
}

fn gallery(store: Arc<Recorder>) -> Gallery {
    Gallery::new(Config {
        title: String::new(),
        entries: (0..3)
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
        prefs_path: None,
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

fn send(g: &mut Gallery, m: HtmlDialogMsg) {
    let _ = g.update(Message::HtmlDialog(m));
}

#[test]
fn the_menu_entry_is_enabled_and_the_dialog_fields_reach_the_store() {
    let store = Arc::new(Recorder::default());
    let mut g = gallery(store.clone());
    let entry = g
        .menu_entries(MenuId::Folder)
        .into_iter()
        .find_map(|e| match e {
            crate::gallery::shell::MenuEntry::Item(label, message, _, _)
                if label.contains("Export as HTML Page") =>
            {
                Some(message)
            }
            _ => None,
        })
        .expect("the entry exists");
    assert!(entry.is_some(), "Export as HTML Page is enabled");

    send(&mut g, HtmlDialogMsg::Open);
    let d = g.html_dialog.as_ref().expect("the dialog is open");
    assert_eq!(d.targets, vec![0, 1, 2], "no tray: every shown photo");
    assert_eq!(
        fotella_export::html::HTML_SIZES[d.size_step],
        640,
        "640 is the default"
    );
    assert_eq!(d.template, HtmlTemplate::Grid);
    assert_eq!(d.folder, "Trip");

    send(&mut g, HtmlDialogMsg::Folder("a/b".into()));
    send(&mut g, HtmlDialogMsg::Export);
    assert!(g.html_dialog.is_some() && !g.album_running, "a slash waits");

    send(&mut g, HtmlDialogMsg::Title("My Trip".into()));
    send(&mut g, HtmlDialogMsg::Size(4));
    send(&mut g, HtmlDialogMsg::Template(HtmlTemplate::Slideshow));
    send(&mut g, HtmlDialogMsg::Location("/tmp/e10-out".into()));
    send(&mut g, HtmlDialogMsg::Folder("Page".into()));
    send(&mut g, HtmlDialogMsg::Export);
    assert!(g.html_dialog.is_none() && g.album_running);

    for _ in 0..200 {
        if !store.seen.lock().unwrap().is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let seen = store.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    let (photos, request) = &seen[0];
    assert_eq!(photos.len(), 3);
    assert_eq!(
        photos[1],
        (PathBuf::from("/shoots/Trip/1.png"), "1.png".to_string())
    );
    assert_eq!(
        *request,
        HtmlExportRequest {
            title: "My Trip".into(),
            template: HtmlTemplate::Slideshow,
            long_edge: 1024,
            location: PathBuf::from("/tmp/e10-out"),
            folder: "Page".into(),
        }
    );
}
