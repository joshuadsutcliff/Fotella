//! WI-36, the UI half: Delete Album... asks first, names the member count,
//! says the photos stay, and lists an orphan token as "Unnamed album". The
//! store half (section, member tokens, index rows, crash convergence) is the
//! album backend's.

use super::*;
use crate::gallery::album_delete::{delete_question, shown_title, AlbumDeleteMsg, UNNAMED_ALBUM};
use crate::metadata::{AlbumInfo, MetaField, ALBUM_DELETE_OFF};

#[derive(Default)]
struct AlbumMeta {
    albums: std::sync::Mutex<Vec<AlbumInfo>>,
    deleted: std::sync::Mutex<Vec<String>>,
}

impl MetadataStore for AlbumMeta {
    fn load(&self, _: &std::path::Path) -> Result<PhotoMeta, String> {
        Ok(PhotoMeta::default())
    }
    fn save(&self, _: &std::path::Path, _: MetaField, _: &PhotoMeta) -> Result<(), String> {
        Ok(())
    }
    fn matching(&self, _: MetaFilter) -> Result<Option<Vec<PathBuf>>, String> {
        Ok(None)
    }
    fn albums(&self) -> Result<Vec<AlbumInfo>, String> {
        Ok(self.albums.lock().unwrap().clone())
    }
    fn delete_album(&self, token: &str) -> Result<(), String> {
        self.albums.lock().unwrap().retain(|a| a.token != token);
        self.deleted.lock().unwrap().push(token.to_owned());
        Ok(())
    }
}

fn album(token: &str, title: &str, members: usize) -> AlbumInfo {
    AlbumInfo {
        token: token.into(),
        title: title.into(),
        description: String::new(),
        members,
    }
}

fn album_gallery(store: Arc<dyn MetadataStore>) -> Gallery {
    let edits: Arc<dyn EditStore> = Arc::new(Memory(Default::default()));
    let mut config = three_photos(edits);
    config.metadata = store;
    Gallery::new(config).0
}

#[test]
fn delete_album_asks_first_and_keeps_the_photos() {
    let store = Arc::new(AlbumMeta::default());
    store.albums.lock().unwrap().push(album("t1", "Trip", 2));
    let mut g = album_gallery(store.clone());
    let _ = g.update(Message::PickAlbum(Some("t1".into())));
    let _ = g.update(Message::AlbumDelete(AlbumDeleteMsg::Ask("t1".into())));
    assert_eq!(g.album_delete.as_deref(), Some("t1"));
    assert!(
        store.deleted.lock().unwrap().is_empty(),
        "asking deletes nothing"
    );
    let q = delete_question("Trip", 2);
    assert!(q.contains("2 photos") && q.contains("photos stay"), "{q}");
    let _ = g.update(Message::AlbumDelete(AlbumDeleteMsg::Cancel));
    assert!(
        store.deleted.lock().unwrap().is_empty(),
        "Cancel deletes nothing"
    );
    let _ = g.update(Message::AlbumDelete(AlbumDeleteMsg::Ask("t1".into())));
    let _ = g.update(Message::AlbumDelete(AlbumDeleteMsg::Confirm("t1".into())));
    assert_eq!(*store.deleted.lock().unwrap(), vec!["t1".to_string()]);
    assert!(g.albums.is_empty(), "the rail reloads");
    assert_eq!(g.album, None, "the deleted album is no longer selected");
    assert_eq!(g.config.entries.len(), 3, "the photos stay");
    assert_eq!(g.shown.len(), 3);
    assert!(g.status.contains("stay in your library"), "{}", g.status);
}

#[test]
fn delete_album_orphan_token_is_listed_and_removable() {
    let store = Arc::new(AlbumMeta::default());
    // The store gives the token as the title when no record exists.
    store.albums.lock().unwrap().push(album("tok9", "tok9", 1));
    let mut g = album_gallery(store.clone());
    assert_eq!(shown_title(&g.albums[0]), UNNAMED_ALBUM);
    assert_eq!(g.album_title("tok9"), UNNAMED_ALBUM);
    let _ = g.update(Message::AlbumDelete(AlbumDeleteMsg::Ask("tok9".into())));
    let _ = g.update(Message::AlbumDelete(AlbumDeleteMsg::Confirm("tok9".into())));
    assert_eq!(*store.deleted.lock().unwrap(), vec!["tok9".to_string()]);
    assert!(g.status.contains(UNNAMED_ALBUM), "{}", g.status);
}

#[test]
fn delete_album_without_the_backend_says_why() {
    let mut g = album_gallery(Arc::new(crate::metadata::NoMetadata));
    let _ = g.update(Message::AlbumDelete(AlbumDeleteMsg::Confirm("t1".into())));
    assert!(g.status.contains(ALBUM_DELETE_OFF), "{}", g.status);
}
