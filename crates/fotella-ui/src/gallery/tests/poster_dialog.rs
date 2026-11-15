//! E12: Create > Make a Poster opens the Poster Settings dialog; its fields
//! reach the store as one call on the selected photo, and the menu entry is
//! enabled exactly when a photo is selected.

use super::*;
use fotella_export::poster::PosterSettings;
use std::sync::Mutex;

#[derive(Default)]
struct Recorder {
    seen: Mutex<Vec<(PathBuf, PosterSettings)>>,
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
    fn make_poster(
        &self,
        photo: &std::path::Path,
        settings: &PosterSettings,
    ) -> Result<Vec<PathBuf>, String> {
        self.seen
            .lock()
            .unwrap()
            .push((photo.to_path_buf(), *settings));
        Ok(vec![photo.with_file_name("0-0-1.jpg")])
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

fn poster_entry(g: &Gallery) -> Option<Message> {
    g.menu_entries(MenuId::Create)
        .into_iter()
        .find_map(|e| match e {
            crate::gallery::shell::MenuEntry::Item(label, message, _, _)
                if label.contains("Make a Poster") =>
            {
                Some(message)
            }
            _ => None,
        })
        .expect("the entry exists")
}

#[test]
fn make_a_poster_is_enabled_with_a_selection_and_sends_the_dialog_fields() {
    let store = Arc::new(Recorder::default());
    let mut g = gallery(store.clone());
    g.selected = None;
    assert!(poster_entry(&g).is_none(), "disabled without a selection");
    g.selected = Some(1);
    assert!(poster_entry(&g).is_some(), "enabled with a selection");

    let send = |g: &mut Gallery, m| {
        let _ = g.update(Message::PosterDialog(m));
    };
    send(&mut g, PosterDialogMsg::Open);
    let d = g.poster_dialog.as_ref().expect("the dialog is open");
    assert_eq!(d.photo, 1);
    assert_eq!(
        d.settings,
        PosterSettings {
            grid: 2,
            overlap_percent: 0
        },
        "Picasa's defaults"
    );
    send(&mut g, PosterDialogMsg::Grid(5));
    send(&mut g, PosterDialogMsg::Overlap(33));
    assert_eq!(
        g.poster_dialog.as_ref().unwrap().settings,
        PosterSettings::default()
    );
    send(&mut g, PosterDialogMsg::Grid(3));
    send(&mut g, PosterDialogMsg::Overlap(10));
    send(&mut g, PosterDialogMsg::Ok);
    assert!(g.poster_dialog.is_none() && g.album_running);
    for _ in 0..200 {
        if !store.seen.lock().unwrap().is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let seen = store.seen.lock().unwrap().clone();
    assert_eq!(
        seen,
        vec![(
            PathBuf::from("/shoots/Trip/1.png"),
            PosterSettings {
                grid: 3,
                overlap_percent: 10
            }
        )]
    );
}

#[test]
fn cancel_closes_the_dialog_without_calling_the_store() {
    let store = Arc::new(Recorder::default());
    let mut g = gallery(store.clone());
    g.selected = Some(0);
    let _ = g.update(Message::PosterDialog(PosterDialogMsg::Open));
    let _ = g.update(Message::PosterDialog(PosterDialogMsg::Cancel));
    assert!(g.poster_dialog.is_none() && !g.album_running);
    assert!(store.seen.lock().unwrap().is_empty());
}
