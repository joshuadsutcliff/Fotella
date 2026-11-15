//! The library's folder view as a tree. Pure logic, no iced.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use fotella_core::FolderSort;

/// What the folder sorts read about one folder (or, for a tree node, about
/// the node and everything under it).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FolderMeta {
    /// Photos counted.
    pub count: usize,
    /// Total bytes of the photos, `None` when any photo's size is unknown.
    pub bytes: Option<u64>,
    /// The earliest photo date.
    pub created: Option<SystemTime>,
    /// The latest modification time of the folder or its photos.
    pub changed: Option<SystemTime>,
}

impl FolderMeta {
    /// Fold `o` into this one: counts and bytes add, the earliest date and
    /// the latest change win. A folder with no photos counts as empty and
    /// does not make the bytes unknown.
    pub fn merge(&mut self, o: &FolderMeta) {
        self.bytes = match (self.bytes, o.bytes, self.count == 0, o.count == 0) {
            (_, _, _, true) => self.bytes,
            (_, b, true, _) => b,
            (Some(a), Some(b), _, _) => Some(a + b),
            _ => None,
        };
        self.count += o.count;
        self.created = match (self.created, o.created) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        self.changed = match (self.changed, o.changed) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
    }
}

/// The indices of `items` (name, meta) in the order `sort` gives, then
/// reversed when `reverse`. `Library` keeps the given order. Name sorts A to
/// Z ignoring case. Dates sort newest first, a missing date last. Size sorts
/// largest first, by total bytes when every item has them and by photo count
/// otherwise. Ties fall back to the name, then to the given order.
pub fn sort_order(items: &[(String, FolderMeta)], sort: FolderSort, reverse: bool) -> Vec<usize> {
    let mut order: Vec<usize> = (0..items.len()).collect();
    let by_bytes = items.iter().all(|(_, m)| m.bytes.is_some());
    let newest = |a: Option<SystemTime>, b: Option<SystemTime>| match (a, b) {
        (Some(a), Some(b)) => b.cmp(&a),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    };
    let name = |i: usize| (items[i].0.to_lowercase(), items[i].0.clone());
    let size = |i: usize| {
        if by_bytes {
            items[i].1.bytes.unwrap_or(0)
        } else {
            items[i].1.count as u64
        }
    };
    if sort != FolderSort::Library {
        order.sort_by(|&a, &b| {
            let main = match sort {
                FolderSort::Library | FolderSort::Name => Ordering::Equal,
                FolderSort::CreationDate => newest(items[a].1.created, items[b].1.created),
                FolderSort::RecentChanges => newest(items[a].1.changed, items[b].1.changed),
                FolderSort::Size => size(b).cmp(&size(a)),
            };
            main.then_with(|| name(a).cmp(&name(b))).then(a.cmp(&b))
        });
    }
    if reverse {
        order.reverse();
    }
    order
}

/// How the tree orders and shows its rows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TreeOptions {
    pub sort: FolderSort,
    pub reverse: bool,
    /// Collapse a chain of photo-less single-child folders into one row.
    pub simplified: bool,
}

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
    meta: FolderMeta,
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

fn aggregate(
    nodes: &BTreeMap<PathBuf, Node>,
    path: &Path,
    out: &mut BTreeMap<PathBuf, FolderMeta>,
) -> FolderMeta {
    let node = &nodes[path];
    let mut meta = node.meta;
    for kid in &node.children {
        let k = aggregate(nodes, kid, out);
        meta.merge(&k);
    }
    out.insert(path.to_path_buf(), meta);
    meta
}

/// `paths` ordered for display: by name as before, or by `opts`.
fn order_paths<'a>(
    paths: Vec<&'a PathBuf>,
    top: bool,
    metas: &BTreeMap<PathBuf, FolderMeta>,
    opts: TreeOptions,
) -> Vec<&'a PathBuf> {
    let mut paths = paths;
    paths.sort_by_key(|k| sort_key(k, top));
    if opts.sort == FolderSort::Library {
        if opts.reverse {
            paths.reverse();
        }
        return paths;
    }
    let items: Vec<(String, FolderMeta)> = paths
        .iter()
        .map(|p| (row_name(p, top), metas[*p]))
        .collect();
    sort_order(&items, opts.sort, opts.reverse)
        .into_iter()
        .map(|i| paths[i])
        .collect()
}

fn emit(
    nodes: &BTreeMap<PathBuf, Node>,
    metas: &BTreeMap<PathBuf, FolderMeta>,
    opts: TreeOptions,
    path: &Path,
    depth: usize,
    rows: &mut Vec<TreeRow>,
) -> usize {
    // Simplified: a node with no photos of its own and exactly one child
    // shares its row with that child, down the chain.
    let mut at_path = path;
    let mut name = row_name(path, nodes[path].top);
    loop {
        let n = &nodes[at_path];
        let (true, 0, 1) = (opts.simplified, n.own, n.children.len()) else {
            break;
        };
        let kid = n.children.iter().next().expect("one child");
        name = format!("{name}/{}", row_name(kid, false));
        at_path = kid;
    }
    let node = &nodes[at_path];
    let at = rows.len();
    rows.push(TreeRow {
        path: at_path.to_path_buf(),
        name,
        depth,
        own: node.own,
        total: node.own,
        has_children: !node.children.is_empty(),
        folder: node.folder,
    });
    let kids = order_paths(node.children.iter().collect(), false, metas, opts);
    let mut total = node.own;
    for kid in kids {
        total += emit(nodes, metas, opts, kid, depth + 1, rows);
    }
    rows[at].total = total;
    total
}

/// The tree in preorder. `roots` are the library roots. `folders` are (path, photo count) for each photo folder. Every directory between a root and a folder is a node, so the tree has no gaps, and the root itself is the top node of its subtree. A folder under no root becomes a top-level node of its own (its parents are not added). Siblings sort by name, case-insensitive, then by exact name. When roots nest, a folder belongs to the deepest root holding it. A root with no folder under it is left out. Counts roll up.
pub fn build_tree(roots: &[PathBuf], folders: &[(PathBuf, usize)]) -> Vec<TreeRow> {
    build_tree_with(roots, folders, &[], TreeOptions::default())
}

/// [`build_tree`] with a sort and the simplified view. `metas[i]` describes `folders[i]`; a missing one reads as empty. Sibling rows, and the top-level rows, order by `opts.sort` on the node's meta rolled up over its descendants. With `opts.simplified`, a node with no photos of its own and one child shares a row with that child ("Pictures/2024/Trip"); the row's path, folder and counts are the deepest node's.
pub fn build_tree_with(
    roots: &[PathBuf],
    folders: &[(PathBuf, usize)],
    metas: &[FolderMeta],
    opts: TreeOptions,
) -> Vec<TreeRow> {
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
        if let Some(m) = metas.get(index) {
            node.meta.merge(m);
        }
        node.folder.get_or_insert(index);
    }
    let mut rolled = BTreeMap::new();
    for (p, n) in &nodes {
        if n.top {
            aggregate(&nodes, p, &mut rolled);
        }
    }
    let tops: Vec<&PathBuf> = nodes
        .iter()
        .filter(|(_, n)| n.top)
        .map(|(p, _)| p)
        .collect();
    let mut rows = Vec::new();
    for top in order_paths(tops, true, &rolled, opts) {
        emit(&nodes, &rolled, opts, top, 0, &mut rows);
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

    fn at(secs: u64) -> Option<SystemTime> {
        Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs))
    }

    fn meta(count: usize, bytes: Option<u64>, created: u64, changed: u64) -> FolderMeta {
        FolderMeta {
            count,
            bytes,
            created: at(created),
            changed: at(changed),
        }
    }

    /// Known names, sizes, counts and dates; "delta" and "gamma" tie on size.
    fn fixture() -> Vec<(String, FolderMeta)> {
        vec![
            ("alpha".into(), meta(3, Some(300), 500, 900)),
            ("Beta".into(), meta(1, Some(100), 100, 1000)),
            ("gamma".into(), meta(5, Some(200), 300, 100)),
            ("delta".into(), meta(2, Some(200), 400, 700)),
        ]
    }

    fn named(items: &[(String, FolderMeta)], order: &[usize]) -> Vec<String> {
        order.iter().map(|&i| items[i].0.clone()).collect()
    }

    #[test]
    fn each_folder_sort_gives_its_exact_sequence_and_reverse_inverts_it() {
        let f = fixture();
        let cases: [(FolderSort, [&str; 4]); 5] = [
            (FolderSort::Library, ["alpha", "Beta", "gamma", "delta"]),
            (FolderSort::Name, ["alpha", "Beta", "delta", "gamma"]),
            (
                FolderSort::CreationDate,
                ["alpha", "delta", "gamma", "Beta"],
            ),
            (
                FolderSort::RecentChanges,
                ["Beta", "alpha", "delta", "gamma"],
            ),
            (FolderSort::Size, ["alpha", "delta", "gamma", "Beta"]),
        ];
        for (sort, want) in cases {
            let got = named(&f, &sort_order(&f, sort, false));
            assert_eq!(got, want, "{sort:?}");
            let mut rev: Vec<&str> = want.to_vec();
            rev.reverse();
            assert_eq!(
                named(&f, &sort_order(&f, sort, true)),
                rev,
                "{sort:?} reversed"
            );
        }
    }

    #[test]
    fn size_sort_falls_back_to_photo_count_when_bytes_are_unknown() {
        let mut f = fixture();
        f[1].1.bytes = None;
        // Counts: gamma 5, alpha 3, delta 2, Beta 1.
        let got = named(&f, &sort_order(&f, FolderSort::Size, false));
        assert_eq!(got, ["gamma", "alpha", "delta", "Beta"]);
    }

    #[test]
    fn a_missing_date_sorts_last() {
        let mut f = fixture();
        f[0].1.created = None;
        let got = named(&f, &sort_order(&f, FolderSort::CreationDate, false));
        assert_eq!(got, ["delta", "gamma", "Beta", "alpha"]);
    }

    #[test]
    fn simplified_tree_collapses_only_single_child_chains_without_photos() {
        let list = folders(&[
            ("/lib/Pictures/2024/Trip", 3),
            ("/lib/Mixed", 1),
            ("/lib/Mixed/sub", 2),
            ("/lib/Fork/a", 1),
            ("/lib/Fork/b", 1),
        ]);
        let opts = TreeOptions {
            simplified: true,
            ..Default::default()
        };
        let rows = build_tree_with(&[p("/lib")], &list, &[], opts);
        let got: Vec<(String, String, usize, usize)> = rows
            .iter()
            .map(|r| {
                (
                    r.name.clone(),
                    r.path.to_string_lossy().into_owned(),
                    r.depth,
                    r.total,
                )
            })
            .collect();
        let want = |n: &str, path: &str, d, t| (n.to_string(), path.to_string(), d, t);
        assert_eq!(
            got,
            vec![
                want("/lib", "/lib", 0, 8),
                want("Fork", "/lib/Fork", 1, 2),
                want("a", "/lib/Fork/a", 2, 1),
                want("b", "/lib/Fork/b", 2, 1),
                want("Mixed", "/lib/Mixed", 1, 3),
                want("sub", "/lib/Mixed/sub", 2, 2),
                want("Pictures/2024/Trip", "/lib/Pictures/2024/Trip", 1, 3),
            ]
        );
        // The merged row is the deepest folder, with its folder index.
        assert_eq!(rows[6].folder, Some(0));
        assert!(!rows[6].has_children);
        // Off, the same folders show every level.
        let plain = build_tree(&[p("/lib")], &list);
        assert_eq!(plain.len(), 9);
        // A chain from the top collapses too.
        let top = build_tree_with(&[p("/r")], &folders(&[("/r/x/y", 1)]), &[], opts);
        assert_eq!(top.len(), 1);
        assert_eq!((top[0].name.as_str(), top[0].depth), ("/r/x/y", 0));
    }

    #[test]
    fn tree_siblings_sort_by_their_rolled_up_meta() {
        let list = folders(&[
            ("/lib/a", 1),
            ("/lib/b/x", 1),
            ("/lib/b/y", 1),
            ("/lib/c", 1),
        ]);
        let metas = [
            meta(1, Some(50), 1, 1),
            meta(1, Some(40), 1, 1),
            meta(1, Some(40), 1, 1),
            meta(1, Some(60), 1, 1),
        ];
        let names = |opts| -> Vec<String> {
            build_tree_with(&[p("/lib")], &list, &metas, opts)
                .iter()
                .map(|r| r.name.clone())
                .collect()
        };
        let size = TreeOptions {
            sort: FolderSort::Size,
            ..Default::default()
        };
        // b rolls up to 80, c 60, a 50.
        assert_eq!(names(size), ["/lib", "b", "x", "y", "c", "a"]);
        let rev = TreeOptions {
            reverse: true,
            ..size
        };
        assert_eq!(names(rev), ["/lib", "a", "c", "b", "y", "x"]);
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
