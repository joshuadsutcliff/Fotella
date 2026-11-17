//! The `caption=`, `keywords=`, `album-title=`, `album-description=` and
//! `text=` edit-script steps (P7-I7b). Each goes through the same store call
//! the UI makes; non-ASCII text must come back byte for byte.

use super::*;
use crate::edit::EditStep;
use crate::metadata::{AlbumInfo, MetaField};
use std::collections::HashMap;

const TEXTS: [&str; 4] = ["東京カメラ", "照片管理", "Café Münchën", "🌸 Zoë"];

#[derive(Default)]
struct Store {
    metas: std::sync::Mutex<HashMap<PathBuf, PhotoMeta>>,
    saves: std::sync::Mutex<Vec<MetaField>>,
    albums: std::sync::Mutex<Vec<AlbumInfo>>,
    members: std::sync::Mutex<Vec<(PathBuf, String)>>,
}

impl MetadataStore for Store {
    fn load(&self, p: &std::path::Path) -> Result<PhotoMeta, String> {
        Ok(self
            .metas
            .lock()
            .unwrap()
            .get(p)
            .cloned()
            .unwrap_or_default())
    }
    fn save(&self, p: &std::path::Path, f: MetaField, m: &PhotoMeta) -> Result<(), String> {
        self.saves.lock().unwrap().push(f);
        self.metas
            .lock()
            .unwrap()
            .insert(p.to_path_buf(), m.clone());
        Ok(())
    }
    fn matching(&self, _: MetaFilter) -> Result<Option<Vec<PathBuf>>, String> {
        Ok(None)
    }
    fn albums(&self) -> Result<Vec<AlbumInfo>, String> {
        Ok(self.albums.lock().unwrap().clone())
    }
    fn create_album(&self, title: &str, description: &str) -> Result<AlbumInfo, String> {
        let a = AlbumInfo {
            token: format!("tok{}", self.albums.lock().unwrap().len()),
            title: title.into(),
            description: description.into(),
            members: 0,
        };
        self.albums.lock().unwrap().push(a.clone());
        Ok(a)
    }
    fn describe_album(&self, token: &str, title: &str, d: &str) -> Result<AlbumInfo, String> {
        let mut all = self.albums.lock().unwrap();
        let a = all
            .iter_mut()
            .find(|a| a.token == token)
            .ok_or("no album")?;
        a.title = title.into();
        a.description = d.into();
        Ok(a.clone())
    }
    fn add_to_album(&self, p: &std::path::Path, token: &str) -> Result<(), String> {
        self.members
            .lock()
            .unwrap()
            .push((p.to_path_buf(), token.into()));
        let mut all = self.albums.lock().unwrap();
        if let Some(a) = all.iter_mut().find(|a| a.token == token) {
            a.members += 1;
        }
        Ok(())
    }
}

fn open_gallery(store: Arc<Store>) -> Gallery {
    let edits: Arc<dyn EditStore> = Arc::new(Memory(Default::default()));
    let mut config = three_photos(edits);
    config.metadata = store;
    let mut g = Gallery::new(config).0;
    let _ = g.open(0);
    g
}

#[test]
fn the_new_verbs_parse_with_utf8_values() {
    for t in TEXTS {
        let s = EditStep::parse_script(&format!(
            "caption={t},keywords={t};x,album-title={t},album-description={t},text={t}"
        ))
        .unwrap();
        assert_eq!(
            s,
            vec![
                EditStep::Caption(t.into()),
                EditStep::Keywords(vec![t.into(), "x".into()]),
                EditStep::AlbumTitle(t.into()),
                EditStep::AlbumDescription(t.into()),
                EditStep::Text(t.into()),
            ]
        );
    }
    assert_eq!(
        EditStep::parse_script("caption=,keywords=").unwrap(),
        vec![EditStep::Caption(String::new()), EditStep::Keywords(vec![])]
    );
    assert!(EditStep::parse_script("album-title=").is_err());
}

#[test]
fn caption_and_keywords_save_through_the_store_and_round_trip() {
    for t in TEXTS {
        let store = Arc::new(Store::default());
        let mut g = open_gallery(store.clone());
        let _ = g.script_caption(t.into());
        let _ = g.script_keywords(vec![t.into(), "plain".into()]);
        let m = store.load(std::path::Path::new("a.png")).unwrap();
        assert_eq!(m.caption, t);
        assert_eq!(m.keywords, vec![t.to_owned(), "plain".to_owned()]);
        assert_eq!(
            *store.saves.lock().unwrap(),
            vec![MetaField::Caption, MetaField::Keywords]
        );
        // Clearing writes an empty value back through the same call.
        let _ = g.script_caption(String::new());
        let _ = g.script_keywords(vec![]);
        let m = store.load(std::path::Path::new("a.png")).unwrap();
        assert!(m.caption.is_empty() && m.keywords.is_empty());
    }
}

#[test]
fn album_verbs_create_describe_and_add_the_open_photo() {
    for t in TEXTS {
        let store = Arc::new(Store::default());
        let mut g = open_gallery(store.clone());
        let _ = g.script_album_title(t);
        let _ = g.script_album_description(t);
        let all = store.albums.lock().unwrap().clone();
        assert_eq!(all.len(), 1);
        assert_eq!((all[0].title.as_str(), all[0].description.as_str()), (t, t));
        assert_eq!(all[0].members, 1);
        assert_eq!(
            *store.members.lock().unwrap(),
            vec![(PathBuf::from("a.png"), all[0].token.clone())]
        );
    }
}

#[test]
fn album_description_without_an_album_changes_nothing() {
    let store = Arc::new(Store::default());
    let mut g = open_gallery(store.clone());
    let _ = g.script_album_description("x");
    assert!(store.albums.lock().unwrap().is_empty());
}

#[test]
fn text_verb_stores_one_undoable_text_op_with_utf8_intact() {
    for t in TEXTS {
        let store = Arc::new(Memory(Default::default()));
        let mut g = one_photo(store.clone());
        let _ = g.open(0);
        let _ = g.text_change(true, |b| b.with_text(t));
        let stored = store.0.lock().unwrap().get(fotella_edit::OpKind::Text);
        match stored {
            Some(fotella_edit::Op::Text(b)) => assert_eq!(b.text(), t),
            other => panic!("no text op stored: {other:?}"),
        }
        assert_eq!(store.0.lock().unwrap().journal().len(), 1);
    }
}
