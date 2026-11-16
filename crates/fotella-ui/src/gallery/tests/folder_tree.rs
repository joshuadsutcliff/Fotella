//! WI-23: the folder view as a tree, in the gallery. The pure builder's
//! tests sit in `gallery::folder_tree::tests`.

use super::*;
use crate::gallery::tree_view::TreeMsg;

/// A root with `home`, `trip`, `trip/day1` and `trip/day2`, two photos
/// each, and its settings file.
fn tree_config(name: &str) -> (Config, PathBuf) {
    let dir = desk::tests::scratch(name);
    let mut c = menu_gallery(0).config;
    for (f, folder) in ["home", "trip", "trip/day1", "trip/day2"]
        .iter()
        .enumerate()
    {
        let path = dir.join(folder);
        std::fs::create_dir_all(&path).unwrap();
        for i in 0..2 {
            let p = path.join(format!("{}{i}.png", folder.replace('/', "-")));
            std::fs::write(&p, "photo").unwrap();
            c.entries.push(Entry {
                caption: file_name(&p),
                path: p,
            });
        }
        c.folders.push(Folder {
            name: folder.to_string(),
            path,
            date: None,
            range: f * 2..(f + 1) * 2,
        });
    }
    c.root = Some(dir.clone());
    c.prefs_path = Some(dir.join("settings.json"));
    (c, dir)
}

fn shown_names(g: &Gallery) -> Vec<String> {
    g.shown
        .iter()
        .map(|&i| file_name(&g.config.entries[i].path))
        .collect()
}

#[test]
fn selecting_parent_shows_descendants_grouped() {
    let (c, dir) = tree_config("laneg-tree-pick");
    let (mut g, _) = Gallery::new(c);
    let _ = g.update(Message::Tree(TreeMsg::Mode(true)));
    assert_eq!(g.shown.len(), 8, "no node picked shows every photo");
    let _ = g.update(Message::Tree(TreeMsg::Pick(dir.join("trip"))));
    let mut names = shown_names(&g);
    names.sort();
    assert_eq!(
        names,
        [
            "trip-day10.png",
            "trip-day11.png",
            "trip-day20.png",
            "trip-day21.png",
            "trip0.png",
            "trip1.png"
        ]
    );
    // Grouped by folder as the flat view groups them: one section each.
    assert_eq!(g.sections.len(), 3, "{:?}", g.sections);
    assert!(g.sections.iter().all(|&(_, n)| n == 2));
    // A leaf shows itself only, and its parent auto-expands.
    let _ = g.update(Message::Tree(TreeMsg::Pick(dir.join("trip/day2"))));
    assert_eq!(shown_names(&g), ["trip-day20.png", "trip-day21.png"]);
    assert!(g.tree.expanded.contains(&dir.join("trip")));
    // The rows roll up the counts.
    let rows = g.tree_rows();
    let trip = rows.iter().find(|r| r.path == dir.join("trip")).unwrap();
    assert_eq!((trip.own, trip.total), (2, 6));
    // Flat mode shows every folder again.
    let _ = g.update(Message::Tree(TreeMsg::Mode(false)));
    assert_eq!(g.shown.len(), 8);
    assert_eq!(g.tree.node, None);
}

#[test]
fn tree_expansion_persists_across_restart() {
    let (c, dir) = tree_config("laneg-tree-persist");
    let (mut g, _) = Gallery::new(c.clone());
    let _ = g.update(Message::Tree(TreeMsg::Mode(true)));
    let _ = g.update(Message::Tree(TreeMsg::Toggle(dir.clone())));
    let _ = g.update(Message::Tree(TreeMsg::Toggle(dir.join("trip"))));
    let saved = crate::prefs::load_session(c.prefs_path.as_ref().unwrap());
    assert!(
        saved.folder_view_tree,
        "saved when changed, not only at exit"
    );
    assert_eq!(saved.expanded_folders, vec![dir.clone(), dir.join("trip")]);
    let (g2, _) = Gallery::new(c.clone());
    assert!(g2.tree.on);
    assert!(g2.tree.expanded.contains(&dir.join("trip")));
    // A folder missing on load loses its key.
    std::fs::rename(dir.join("trip"), dir.join("trip-moved")).unwrap();
    let (g3, _) = Gallery::new(c);
    assert!(!g3.tree.expanded.contains(&dir.join("trip")));
    assert!(g3.tree.expanded.contains(&dir));
}

#[test]
fn keyboard_collapse_expand_in_the_rail() {
    let (c, dir) = tree_config("laneg-tree-keys");
    let (mut g, _) = Gallery::new(c);
    let _ = g.update(Message::Tree(TreeMsg::Mode(true)));
    let _ = g.update(Message::Tree(TreeMsg::Pick(dir.join("trip"))));
    assert!(g.tree_keys_active());
    let right = || press(Key::Named(Named::ArrowRight), false);
    let left = || press(Key::Named(Named::ArrowLeft), false);
    // Right expands the collapsed parent, then moves to its first child.
    let _ = g.update(right());
    assert!(g.tree.expanded.contains(&dir.join("trip")));
    assert_eq!(g.tree.node.as_deref(), Some(dir.join("trip").as_path()));
    let _ = g.update(right());
    assert_eq!(
        g.tree.node.as_deref(),
        Some(dir.join("trip/day1").as_path())
    );
    // Left on a leaf moves to the parent, then collapses it.
    let _ = g.update(left());
    assert_eq!(g.tree.node.as_deref(), Some(dir.join("trip").as_path()));
    let _ = g.update(left());
    assert!(!g.tree.expanded.contains(&dir.join("trip")));
}

#[test]
fn tree_and_flat_mirror_toolbar_menu_and_shortcut() {
    let (c, _dir) = tree_config("laneg-tree-shortcut");
    let (mut g, _) = Gallery::new(c);
    for id in [commands::Cmd::TreeView, commands::Cmd::FlatList] {
        let row = commands::COMMANDS.iter().find(|r| r.id == id).unwrap();
        assert!(row.bound, "{} is bound", row.label);
    }
    let tree = Message::Key(keyboard::Event::KeyPressed {
        modified_key: Key::Character("t".into()),
        key: Key::Character("t".into()),
        physical_key: keyboard::key::Physical::Unidentified(
            keyboard::key::NativeCode::Unidentified,
        ),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::COMMAND | keyboard::Modifiers::SHIFT,
        text: None,
        repeat: false,
    });
    let _ = g.update(tree);
    assert!(g.tree.on, "Cmd+Shift+T shows the tree");
    let (label, msg, _) = g.command(commands::Cmd::FlatList);
    assert!(label.ends_with("Folder View: Flat List"));
    let _ = g.update(msg.unwrap());
    assert!(!g.tree.on);
}

#[test]
fn a_picked_folder_that_leaves_the_library_is_dropped() {
    let (c, dir) = tree_config("laneg-tree-gone");
    let (mut g, _) = Gallery::new(c);
    let _ = g.update(Message::Tree(TreeMsg::Mode(true)));
    let _ = g.update(Message::Tree(TreeMsg::Pick(dir.join("trip/day2"))));
    g.folders.retain(|f| !f.path.ends_with("day2"));
    g.tree_reconcile();
    assert_eq!(g.tree.node, None);
    let _ = g.update(Message::Tree(TreeMsg::Pick(dir.join("trip"))));
    g.tree_reconcile();
    assert!(g.tree.node.is_some(), "a node with folders under it stays");
}
