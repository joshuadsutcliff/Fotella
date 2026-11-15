//! WI-25 points 2 to 4, the UI half: Batch Rename and Revert Last Batch
//! Rename over a store whose single-photo rename moves the real file. The
//! pure planner's tests sit in `gallery::batch_rename::tests`.

use super::*;
use crate::gallery::batch_rename_view::BatchRenameMsg;
use crate::metadata::MetaField;

/// A store whose rename moves the file on disk, refuses a taken name, and
/// refuses each base name listed in `refuse` once. It counts the renames.
#[derive(Default)]
struct DiskMeta {
    refuse: std::sync::Mutex<Vec<String>>,
    renames: std::sync::Mutex<Vec<(PathBuf, String)>>,
}

impl MetadataStore for DiskMeta {
    fn load(&self, _: &std::path::Path) -> Result<PhotoMeta, String> {
        Ok(PhotoMeta::default())
    }
    fn save(&self, _: &std::path::Path, _: MetaField, _: &PhotoMeta) -> Result<(), String> {
        Ok(())
    }
    fn matching(&self, _: MetaFilter) -> Result<Option<Vec<PathBuf>>, String> {
        Ok(None)
    }
    fn rename_photo(&self, photo: &std::path::Path, base: &str) -> Result<PathBuf, String> {
        // Each listed name is refused once, as a passing fault would be.
        let mut refuse = self.refuse.lock().unwrap();
        if let Some(at) = refuse.iter().position(|r| r == base) {
            refuse.remove(at);
            return Err(format!("{base} is refused by the store"));
        }
        drop(refuse);
        let name = check_photo_name(&file_name(photo), base)?;
        let to = photo.with_file_name(&name);
        if to.exists() {
            return Err(format!("{name} already exists"));
        }
        std::fs::rename(photo, &to).map_err(|e| e.to_string())?;
        self.renames
            .lock()
            .unwrap()
            .push((photo.to_path_buf(), base.to_owned()));
        Ok(to)
    }
}

/// One folder holding `names`, every photo selected.
fn batch_gallery(tag: &str, names: &[&str]) -> (Gallery, Arc<DiskMeta>, PathBuf) {
    let dir = desk::tests::scratch(tag);
    let mut c = menu_gallery(0).config;
    for name in names {
        let p = dir.join(name);
        std::fs::write(&p, name).unwrap();
        c.entries.push(Entry {
            caption: name.to_string(),
            path: p,
        });
    }
    c.folders.push(Folder {
        name: "f".into(),
        path: dir.clone(),
        date: None,
        range: 0..names.len(),
    });
    let store = Arc::new(DiskMeta::default());
    c.metadata = store.clone();
    let (mut g, _) = Gallery::new(c);
    let _ = g.update(Message::SelectAll);
    (g, store, dir)
}

fn entry_names(g: &Gallery) -> Vec<String> {
    let mut v: Vec<String> = g
        .config
        .entries
        .iter()
        .map(|e| file_name(&e.path))
        .collect();
    v.sort();
    v
}

fn disk_names(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn batch_rename_preview_matches_apply() {
    let (mut g, _store, dir) = batch_gallery("laneg-batch-apply", &["a.png", "b.png", "c.png"]);
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Open));
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Text(
        "trip-{counter}".into(),
    )));
    let preview: Vec<String> = g
        .batch_rename
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .map(|r| r.new_name.clone())
        .collect();
    assert_eq!(preview, ["trip-001.png", "trip-002.png", "trip-003.png"]);
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Apply));
    assert_eq!(entry_names(&g), preview, "{}", g.status);
    assert_eq!(disk_names(&dir), preview);
    assert_eq!(g.status, "Renamed 3 of 3");
    let (label, on, _) = g.revert_offer();
    assert_eq!(label, "Revert Last Batch Rename (restores 3 names)");
    assert!(on.is_some());
}

#[test]
fn batch_rename_conflict_blocks_whole_batch_before_any_move() {
    let (mut g, store, dir) = batch_gallery("laneg-batch-conflict", &["a.png", "b.png"]);
    // A file outside the batch already has the second target name.
    std::fs::write(dir.join("x-2.png"), "other").unwrap();
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Open));
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Text(
        "x-{counter}".into(),
    )));
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Width("1".into())));
    let rows = g.batch_rename.as_ref().unwrap().rows.clone();
    assert!(rows[0].problem.is_none());
    assert!(rows[1]
        .problem
        .as_deref()
        .unwrap()
        .contains("outside this batch"));
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Apply));
    assert!(store.renames.lock().unwrap().is_empty(), "nothing moved");
    assert!(g.batch_rename.is_some(), "the dialog stays open");
    // Two members with one target block too.
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Text("same".into())));
    assert!(g
        .batch_rename
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .all(|r| r.problem.is_some()));
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Apply));
    assert!(store.renames.lock().unwrap().is_empty());
    assert_eq!(disk_names(&dir), ["a.png", "b.png", "x-2.png"]);
}

#[test]
fn batch_rename_chain_through_a_member_name() {
    // 1 becomes 2 and 2 becomes 3: the first target is a member's current
    // name, so the batch goes through temporary names.
    let (mut g, _store, dir) = batch_gallery("laneg-batch-chain", &["1.png", "2.png"]);
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Open));
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Text(
        "{counter}".into(),
    )));
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Start("2".into())));
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Width("1".into())));
    assert!(!batch_rename::blocked(
        &g.batch_rename.as_ref().unwrap().rows
    ));
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Apply));
    assert_eq!(disk_names(&dir), ["2.png", "3.png"], "{}", g.status);
    // The photo first named 1.png is now 2.png, by content.
    assert_eq!(std::fs::read_to_string(dir.join("2.png")).unwrap(), "1.png");
    assert_eq!(g.status, "Renamed 2 of 2");
}

#[test]
fn revert_batch_rename_restores_all_names() {
    let (mut g, _store, dir) = batch_gallery("laneg-batch-revert", &["1.png", "2.png", "3.png"]);
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Open));
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Text(
        "{counter}".into(),
    )));
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Start("2".into())));
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Width("1".into())));
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Apply));
    assert_eq!(disk_names(&dir), ["2.png", "3.png", "4.png"]);
    let _ = g.update(Message::BatchRename(BatchRenameMsg::RevertAsk));
    let d = g.batch_rename.as_ref().unwrap();
    assert!(d.revert && d.error.is_none());
    assert_eq!(d.rows.len(), 3, "the pre-check lists every member");
    let _ = g.update(Message::BatchRename(BatchRenameMsg::RevertConfirm));
    assert_eq!(
        disk_names(&dir),
        ["1.png", "2.png", "3.png"],
        "{}",
        g.status
    );
    assert_eq!(std::fs::read_to_string(dir.join("1.png")).unwrap(), "1.png");
    assert_eq!(entry_names(&g), ["1.png", "2.png", "3.png"]);
    assert_eq!(g.status, "Renamed back 3 of 3");
    assert!(g.revert_offer().1.is_none(), "one revert per batch");
}

#[test]
fn revert_refuses_when_member_renamed_since() {
    let (mut g, _store, dir) = batch_gallery("laneg-batch-refuse", &["a.png", "b.png"]);
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Open));
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Text(
        "{name}-x".into(),
    )));
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Apply));
    assert_eq!(disk_names(&dir), ["a-x.png", "b-x.png"]);
    // Renamed outside Fotella: the revert names the member and refuses.
    std::fs::rename(dir.join("b-x.png"), dir.join("b-y.png")).unwrap();
    let _ = g.update(Message::BatchRename(BatchRenameMsg::RevertAsk));
    let why = g.batch_rename.as_ref().unwrap().error.clone().unwrap();
    assert!(why.contains("b-x.png"), "{why}");
    let _ = g.update(Message::BatchRename(BatchRenameMsg::RevertConfirm));
    assert_eq!(disk_names(&dir), ["a-x.png", "b-y.png"], "nothing moved");
    // A rename in Fotella ends the offer.
    std::fs::rename(dir.join("b-y.png"), dir.join("b-x.png")).unwrap();
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Cancel));
    g.selection = vec![0];
    g.selected = Some(0);
    let _ = g.update(Message::RenameOpen);
    let _ = g.update(Message::RenameInput("solo".into()));
    let _ = g.update(Message::RenameCommit);
    assert!(g.revert_offer().1.is_none(), "{}", g.status);
}

#[test]
fn batch_rename_failure_stops_and_reports_renamed_n_of_m() {
    let (mut g, store, dir) = batch_gallery("laneg-batch-fail", &["a.png", "b.png", "c.png"]);
    store.refuse.lock().unwrap().push("b-x".into());
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Open));
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Text(
        "{name}-x".into(),
    )));
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Apply));
    assert!(g.status.starts_with("Renamed 1 of 3: "), "{}", g.status);
    assert_eq!(
        disk_names(&dir),
        ["a-x.png", "b.png", "c.png"],
        "the done rename stays"
    );
    assert!(
        g.revert_offer().1.is_none(),
        "a part-done batch has no revert"
    );
}

#[test]
fn batch_rename_failure_mid_chain_puts_temporary_names_back() {
    // 1 becomes 2 and 2 becomes 3 through temporary names. The store refuses
    // the first final name, so both photos go back to their own names.
    let (mut g, store, dir) = batch_gallery("laneg-batch-unpark", &["1.png", "2.png"]);
    store.refuse.lock().unwrap().push("2".into());
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Open));
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Text(
        "{counter}".into(),
    )));
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Start("2".into())));
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Width("1".into())));
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Apply));
    assert!(g.status.starts_with("Renamed 0 of 2: "), "{}", g.status);
    assert!(!g.status.contains("temporary"), "{}", g.status);
    assert_eq!(disk_names(&dir), ["1.png", "2.png"]);
    assert_eq!(std::fs::read_to_string(dir.join("1.png")).unwrap(), "1.png");
    assert_eq!(entry_names(&g), ["1.png", "2.png"]);
}

#[test]
fn revert_refuses_when_an_original_name_is_taken() {
    let (mut g, store, dir) = batch_gallery("laneg-batch-taken", &["a.png", "b.png"]);
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Open));
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Text(
        "{name}-x".into(),
    )));
    let _ = g.update(Message::BatchRename(BatchRenameMsg::Apply));
    std::fs::write(dir.join("a.png"), "newcomer").unwrap();
    let before = store.renames.lock().unwrap().len();
    let _ = g.update(Message::BatchRename(BatchRenameMsg::RevertAsk));
    let why = g.batch_rename.as_ref().unwrap().error.clone().unwrap();
    assert!(why.contains("a.png is now held by another file"), "{why}");
    let _ = g.update(Message::BatchRename(BatchRenameMsg::RevertConfirm));
    assert_eq!(store.renames.lock().unwrap().len(), before, "nothing moved");
    // Esc closes the dialog and no key reaches the grid behind it.
    let _ = g.update(Message::BatchRename(BatchRenameMsg::RevertAsk));
    let _ = g.update(press(Key::Named(Named::Escape), false));
    assert!(g.batch_rename.is_none());
}
