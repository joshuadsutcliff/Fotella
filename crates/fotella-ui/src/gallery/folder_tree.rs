//! The library's folder view as a tree. Pure logic, no iced.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// One row of the folder tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeRow {
    /// The folder this row stands for.
    pub path: PathBuf,
    /// The last path component, or the whole path for a top-level node.
    pub name: String,
    /// 0 for a top-level node.
    pub depth: usize,
    /// Photos in this folder itself.
    pub own: usize,
    /// Own photos plus the own photos of every descendant.
    pub total: usize,
    /// Whether any row sits directly below this one.
    pub has_children: bool,
    /// Index into the `folders` slice when this node is one of them.
    pub folder: Option<usize>,
}

#[derive(Default)]
struct Node {
    own: usize,
    folder: Option<usize>,
    top: bool,
    children: BTreeSet<PathBuf>,
}

fn sort_key(path: &Path, top: bool) -> (String, String) {
    let name = row_name(path, top);
    (name.to_lowercase(), name)
}

fn row_name(path: &Path, top: bool) -> String {
    if top {
        return path.to_string_lossy().into_owned();
    }
    path.file_name().map_or_else(
        || path.to_string_lossy().into_owned(),
        |n| n.to_string_lossy().into_owned(),
    )
}

fn emit(
    nodes: &BTreeMap<PathBuf, Node>,
    path: &Path,
    depth: usize,
    rows: &mut Vec<TreeRow>,
) -> usize {
    let node = &nodes[path];
    let at = rows.len();
    rows.push(TreeRow {
        path: path.to_path_buf(),
        name: row_name(path, node.top),
        depth,
        own: node.own,
        total: node.own,
        has_children: !node.children.is_empty(),
        folder: node.folder,
    });
    let mut kids: Vec<&PathBuf> = node.children.iter().collect();
    kids.sort_by_key(|k| sort_key(k, false));
    let mut total = node.own;
    for kid in kids {
        total += emit(nodes, kid, depth + 1, rows);
    }
    rows[at].total = total;
    total
}

/// The tree in preorder. `roots` are the library roots. `folders` are (path, photo count) for each photo folder. Every directory between a root and a folder is a node, so the tree has no gaps, and the root itself is the top node of its subtree. A folder under no root becomes a top-level node of its own (its parents are not added). Siblings sort by name, case-insensitive, then by exact name. When roots nest, a folder belongs to the deepest root holding it. A root with no folder under it is left out. Counts roll up.
pub fn build_tree(roots: &[PathBuf], folders: &[(PathBuf, usize)]) -> Vec<TreeRow> {
    let mut nodes: BTreeMap<PathBuf, Node> = BTreeMap::new();
    for (index, (folder, count)) in folders.iter().enumerate() {
        let root = roots
            .iter()
            .filter(|r| folder.starts_with(r))
            .max_by_key(|r| r.components().count());
        let mut path = root.cloned().unwrap_or_else(|| folder.clone());
        nodes.entry(path.clone()).or_default().top = true;
        if let Some(root) = root {
            if let Ok(rel) = folder.strip_prefix(root) {
                for part in rel {
                    let parent = path.clone();
                    path.push(part);
                    nodes.entry(path.clone()).or_default();
                    if let Some(p) = nodes.get_mut(&parent) {
                        p.children.insert(path.clone());
                    }
                }
            }
        }
        let node = nodes.entry(path).or_default();
        node.own += count;
        node.folder.get_or_insert(index);
    }
    let mut tops: Vec<&PathBuf> = nodes
        .iter()
        .filter(|(_, n)| n.top)
        .map(|(p, _)| p)
        .collect();
    tops.sort_by_key(|p| sort_key(p, true));
    let mut rows = Vec::new();
    for top in tops {
        emit(&nodes, top, 0, &mut rows);
    }
    rows
}

/// The indices of rows shown: a row is shown when every ancestor row in the tree is in `expanded`. Top-level rows always show.
pub fn visible_rows(rows: &[TreeRow], expanded: &BTreeSet<PathBuf>) -> Vec<usize> {
    let mut shown = Vec::new();
    let mut hidden_below: Option<usize> = None;
    for (i, row) in rows.iter().enumerate() {
        if let Some(depth) = hidden_below {
            if row.depth > depth {
                continue;
            }
            hidden_below = None;
        }
        shown.push(i);
        if row.has_children && !expanded.contains(&row.path) {
            hidden_below = Some(row.depth);
        }
    }
    shown
}

/// The paths of every ancestor row of `path` in the tree, top first, not including `path`. Used to auto-expand the parents of a selected folder.
pub fn ancestors(rows: &[TreeRow], path: &Path) -> Vec<PathBuf> {
    let Some(at) = rows.iter().position(|r| r.path == path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut want = rows[at].depth;
    for row in rows[..at].iter().rev() {
        if want == 0 {
            break;
        }
        if row.depth == want - 1 {
            out.push(row.path.clone());
            want -= 1;
        }
    }
    out.reverse();
    out
}

/// Drop every key that is not a row with children (a missing or emptied folder). Returns how many were dropped.
// The gallery drops a missing folder's key on load by checking the disk
// (`TreeState::restored`), so only the tests call this row-based prune.
#[cfg_attr(not(test), allow(dead_code))]
pub fn prune_expanded(expanded: &mut BTreeSet<PathBuf>, rows: &[TreeRow]) -> usize {
    let keep: BTreeSet<&PathBuf> = rows
        .iter()
        .filter(|r| r.has_children)
        .map(|r| &r.path)
        .collect();
    let before = expanded.len();
    expanded.retain(|p| keep.contains(p));
    before - expanded.len()
}

/// Whether a photo in `folder` shows when the tree node `node` is selected: the node itself and all its descendants (component-wise, so "/a/bc" is not under "/a/b").
pub fn in_subtree(node: &Path, folder: &Path) -> bool {
    folder.starts_with(node)
}

/// A key the tree responds to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeKey {
    /// The left arrow.
    Left,
    /// The right arrow.
    Right,
}

/// Keyboard on the tree, with `current` the selected node. Right: a collapsed parent expands (selection stays, returns None), an expanded parent moves to its first child (returns Some(child path)), a leaf does nothing. Left: an expanded parent collapses (returns None), otherwise the selection moves to the parent row if there is one (Some(parent)). A `current` not in the tree does nothing.
pub fn tree_key(
    rows: &[TreeRow],
    expanded: &mut BTreeSet<PathBuf>,
    current: &Path,
    key: TreeKey,
) -> Option<PathBuf> {
    let at = rows.iter().position(|r| r.path == current)?;
    let row = &rows[at];
    match key {
        TreeKey::Right => {
            if !row.has_children {
                None
            } else if !expanded.contains(&row.path) {
                expanded.insert(row.path.clone());
                None
            } else {
                rows.get(at + 1).map(|r| r.path.clone())
            }
        }
        TreeKey::Left => {
            if row.has_children && expanded.contains(&row.path) {
                expanded.remove(&row.path);
                None
            } else {
                ancestors(rows, current).pop()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    fn folders(list: &[(&str, usize)]) -> Vec<(PathBuf, usize)> {
        list.iter().map(|(s, n)| (p(s), *n)).collect()
    }

    fn shape(rows: &[TreeRow]) -> Vec<(String, usize, usize, usize)> {
        rows.iter()
            .map(|r| {
                (
                    r.path.to_string_lossy().into_owned(),
                    r.depth,
                    r.own,
                    r.total,
                )
            })
            .collect()
    }

    fn row(path: &str, depth: usize, own: usize, total: usize) -> (String, usize, usize, usize) {
        (path.to_string(), depth, own, total)
    }

    fn small() -> Vec<TreeRow> {
        build_tree(
            &[p("/lib")],
            &folders(&[("/lib/2024/trip", 3), ("/lib/2024", 2), ("/lib/b", 1)]),
        )
    }

    #[test]
    fn tree_builder_nests_by_path_and_rolls_up_counts() {
        let roots = [p("/lib"), p("/other")];
        let list = folders(&[
            ("/lib/2024/trip", 3),
            ("/lib/2024", 2),
            ("/lib/Zed", 1),
            ("/lib/apple/x", 4),
            ("/other/b", 6),
            ("/other/A", 7),
            ("/stray/pics", 5),
        ]);
        let rows = build_tree(&roots, &list);
        assert_eq!(
            shape(&rows),
            vec![
                row("/lib", 0, 0, 10),
                row("/lib/2024", 1, 2, 5),
                row("/lib/2024/trip", 2, 3, 3),
                row("/lib/apple", 1, 0, 4),
                row("/lib/apple/x", 2, 4, 4),
                row("/lib/Zed", 1, 1, 1),
                row("/other", 0, 0, 13),
                row("/other/A", 1, 7, 7),
                row("/other/b", 1, 6, 6),
                row("/stray/pics", 0, 5, 5),
            ]
        );
        assert_eq!(rows[0].name, "/lib");
        assert_eq!(rows[2].name, "trip");
        assert_eq!(rows[9].name, "/stray/pics");
        assert!(rows[0].has_children && rows[1].has_children && !rows[2].has_children);
        assert_eq!(rows[0].folder, None);
        assert_eq!(rows[1].folder, Some(1));
        assert_eq!(rows[2].folder, Some(0));
        assert_eq!(rows[9].folder, Some(6));

        // Nested roots: a folder belongs to the deepest root holding it.
        let roots = [p("/lib"), p("/lib/2024")];
        let list = folders(&[("/lib/x", 1), ("/lib/2024/trip", 2)]);
        let rows = build_tree(&roots, &list);
        assert_eq!(
            shape(&rows),
            vec![
                row("/lib", 0, 0, 1),
                row("/lib/x", 1, 1, 1),
                row("/lib/2024", 0, 0, 2),
                row("/lib/2024/trip", 1, 2, 2),
            ]
        );

        // A root with no folder under it is left out.
        let rows = build_tree(&[p("/empty"), p("/lib")], &folders(&[("/lib/a", 1)]));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].path, p("/lib"));
    }

    #[test]
    fn visible_rows_follow_expansion() {
        let rows = small();
        let mut open = BTreeSet::new();
        assert_eq!(visible_rows(&rows, &open), vec![0]);
        open.insert(p("/lib"));
        assert_eq!(visible_rows(&rows, &open), vec![0, 1, 3]);
        open.insert(p("/lib/2024"));
        assert_eq!(visible_rows(&rows, &open), vec![0, 1, 2, 3]);
        open.remove(&p("/lib"));
        assert_eq!(visible_rows(&rows, &open), vec![0]);
    }

    #[test]
    fn ancestors_of_a_deep_folder() {
        let rows = small();
        assert_eq!(
            ancestors(&rows, &p("/lib/2024/trip")),
            vec![p("/lib"), p("/lib/2024")]
        );
        assert_eq!(ancestors(&rows, &p("/lib/b")), vec![p("/lib")]);
        assert!(ancestors(&rows, &p("/lib")).is_empty());
        assert!(ancestors(&rows, &p("/nowhere")).is_empty());
    }

    #[test]
    fn prune_drops_missing_folders() {
        let rows = small();
        let mut open: BTreeSet<PathBuf> =
            [p("/lib"), p("/lib/2024"), p("/lib/b"), p("/gone")].into();
        assert_eq!(prune_expanded(&mut open, &rows), 2);
        assert_eq!(open, [p("/lib"), p("/lib/2024")].into());
        assert_eq!(prune_expanded(&mut open, &rows), 0);
    }

    #[test]
    fn in_subtree_is_component_wise() {
        assert!(in_subtree(&p("/a/b"), &p("/a/b")));
        assert!(in_subtree(&p("/a/b"), &p("/a/b/c/d")));
        assert!(!in_subtree(&p("/a/b"), &p("/a/bc")));
        assert!(!in_subtree(&p("/a/b"), &p("/a")));
    }

    #[test]
    fn keyboard_collapse_expand() {
        let rows = build_tree(&[p("/lib")], &folders(&[("/lib/a/b", 1)]));
        let mut open = BTreeSet::new();

        let got = tree_key(&rows, &mut open, &p("/lib"), TreeKey::Right);
        assert_eq!(got, None);
        assert_eq!(open, [p("/lib")].into());

        let got = tree_key(&rows, &mut open, &p("/lib"), TreeKey::Right);
        assert_eq!(got, Some(p("/lib/a")));
        assert_eq!(open, [p("/lib")].into());

        let got = tree_key(&rows, &mut open, &p("/lib/a"), TreeKey::Left);
        assert_eq!(got, Some(p("/lib")));
        assert_eq!(open, [p("/lib")].into());

        let got = tree_key(&rows, &mut open, &p("/lib"), TreeKey::Left);
        assert_eq!(got, None);
        assert!(open.is_empty());

        // A top-level collapsed row has no parent, a leaf does nothing on Right.
        assert_eq!(tree_key(&rows, &mut open, &p("/lib"), TreeKey::Left), None);
        assert_eq!(
            tree_key(&rows, &mut open, &p("/lib/a/b"), TreeKey::Right),
            None
        );
        assert_eq!(
            tree_key(&rows, &mut open, &p("/nope"), TreeKey::Right),
            None
        );
    }
}
