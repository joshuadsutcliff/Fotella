//! The library rail's folder view, tree or flat (WI-23).
//!
//! Tree mode draws the folders of every root as a hierarchy. Each node shows
//! its name and its photo count with descendants. A parent expands and
//! collapses by a click on its arrow, or by Right and Left with the node
//! picked. Picking a node shows that folder and its descendants in the grid,
//! grouped by folder as the flat view groups them. Flat mode is the list the
//! rail always drew. The mode and the expanded folders persist in the
//! session settings, keyed by path, and a folder missing on load is dropped.

use std::collections::BTreeSet;
use std::path::PathBuf;

use iced::widget::{button, container, mouse_area, row, text, Column};
use iced::{Alignment, Length, Task};

use super::folder_tree::{
    ancestors, build_tree, in_subtree, tree_key, visible_rows, TreeKey, TreeRow,
};
use super::{Gallery, Message};
use crate::icons::Glyph;
use crate::theme;

/// What the tree view does.
#[derive(Debug, Clone)]
pub(crate) enum TreeMsg {
    /// Tree (true) or flat (false), from the toolbar, the View menu or the
    /// shortcut.
    Mode(bool),
    /// Pick a node: the grid shows it and its descendants.
    Pick(PathBuf),
    /// Expand or collapse one node, from its arrow.
    Toggle(PathBuf),
}

/// The tree view's state.
#[derive(Debug, Clone, Default)]
pub(super) struct TreeState {
    pub on: bool,
    pub expanded: BTreeSet<PathBuf>,
    /// The picked node, which narrows the grid in tree mode.
    pub node: Option<PathBuf>,
}

impl TreeState {
    /// The state a session restores: a folder that is no longer a directory
    /// loses its expanded key.
    pub fn restored(on: bool, expanded: &[PathBuf]) -> TreeState {
        TreeState {
            on,
            expanded: expanded.iter().filter(|p| p.is_dir()).cloned().collect(),
            node: None,
        }
    }
}

impl Gallery {
    /// The library roots the tree hangs from: the persisted library's roots,
    /// else the folder the window was opened on.
    fn tree_roots(&self) -> Vec<PathBuf> {
        match &self.library_snapshot {
            Some(s) if !s.roots.is_empty() => s.roots.iter().map(|r| r.path.clone()).collect(),
            _ => self.config.root.iter().cloned().collect(),
        }
    }

    /// The tree's rows, from the folder list and its library counts.
    pub(super) fn tree_rows(&self) -> Vec<TreeRow> {
        let folders: Vec<(PathBuf, usize)> = self
            .folders
            .iter()
            .enumerate()
            .map(|(f, folder)| (folder.path.clone(), self.folder_library_count(f)))
            .collect();
        build_tree(&self.tree_roots(), &folders)
    }

    /// Whether entry `i` shows under the tree's picked node. Always true in
    /// flat mode or with no node picked.
    pub(super) fn tree_admits(&self, i: usize) -> bool {
        match (&self.tree.node, self.tree.on) {
            (Some(node), true) => self
                .folders
                .get(self.folder_of[i])
                .is_some_and(|f| in_subtree(node, &f.path)),
            _ => true,
        }
    }

    /// Drop the picked node when no folder of the library is under it any
    /// more, so a reload that removed it does not leave the grid empty.
    pub(super) fn tree_reconcile(&mut self) {
        let gone = self
            .tree
            .node
            .as_ref()
            .is_some_and(|node| !self.folders.iter().any(|f| in_subtree(node, &f.path)));
        if gone {
            self.tree.node = None;
        }
    }

    /// Whether Left and Right drive the tree: tree mode, a node picked and no
    /// photo focused, so the grid's own arrows are not taken.
    pub(super) fn tree_keys_active(&self) -> bool {
        self.tree.on
            && self.tree.node.is_some()
            && self.selected.is_none()
            && self.lightbox.is_none()
    }

    pub(super) fn tree_update(&mut self, msg: TreeMsg) -> Task<Message> {
        match msg {
            TreeMsg::Mode(on) => {
                self.tree.on = on;
                if !on {
                    self.tree.node = None;
                }
                self.save_tree();
                self.filter_changed()
            }
            TreeMsg::Pick(path) => {
                let rows = self.tree_rows();
                // Parents of the picked folder expand, so it is in view.
                self.tree.expanded.extend(ancestors(&rows, &path));
                self.tree.node = Some(path);
                self.selected = None;
                self.selection.clear();
                self.save_tree();
                self.filter_changed()
            }
            TreeMsg::Toggle(path) => {
                if !self.tree.expanded.remove(&path) {
                    self.tree.expanded.insert(path);
                }
                self.save_tree();
                Task::none()
            }
        }
    }

    /// Right (true) or Left on the picked node.
    pub(super) fn tree_arrow(&mut self, right: bool) -> Task<Message> {
        let Some(node) = self.tree.node.clone() else {
            return Task::none();
        };
        let rows = self.tree_rows();
        let key = if right { TreeKey::Right } else { TreeKey::Left };
        let moved = tree_key(&rows, &mut self.tree.expanded, &node, key);
        self.save_tree();
        match moved {
            Some(to) => self.tree_update(TreeMsg::Pick(to)),
            None => Task::none(),
        }
    }

    /// Save the mode and the expanded set now, not only at exit.
    fn save_tree(&self) {
        if self.config.smoke || !self.config.edit_script.is_empty() {
            return;
        }
        let Some(path) = &self.config.prefs_path else {
            return;
        };
        let mut session = crate::prefs::load_session(path);
        session.folder_view_tree = self.tree.on;
        session.expanded_folders = self.tree.expanded.iter().cloned().collect();
        if let Err(e) = crate::prefs::save_session(path, &session) {
            eprintln!("folder view: could not save to {}: {e}", path.display());
        }
    }

    /// The rail's folder rows in tree mode.
    pub(super) fn tree_rail<'a>(&'a self, mut col: Column<'a, Message>) -> Column<'a, Message> {
        let m = self.m();
        let rows = self.tree_rows();
        let indent = m.gutter;
        let arrow_w = m.row_h * 0.7;
        for i in visible_rows(&rows, &self.tree.expanded) {
            let r = &rows[i];
            let open = self.tree.expanded.contains(&r.path);
            let arrow: iced::Element<'_, Message> = if r.has_children {
                button(text(if open { "\u{25be}" } else { "\u{25b8}" }).size(m.text.body))
                    .padding(0)
                    .width(arrow_w)
                    .style(theme::tool)
                    .on_press(Message::Tree(TreeMsg::Toggle(r.path.clone())))
                    .into()
            } else {
                container(text("")).width(arrow_w).into()
            };
            let picked = self.tree.node.as_ref() == Some(&r.path);
            let name = button(
                row![
                    crate::icons::icon(Glyph::Folder, (m.row_h * 0.7).round(), false),
                    text(format!("{} ({})", r.name, r.total))
                        .size(m.text.body)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(m.pad)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .height(m.row_h)
            .padding([0.0, m.pad])
            .style(theme::rail_row(picked))
            .on_press(Message::Tree(TreeMsg::Pick(r.path.clone())));
            let line = row![
                container(text("")).width(indent * (r.depth as f32 + 0.5)),
                arrow,
                name,
            ]
            .align_y(Alignment::Center);
            col = col.push(match r.folder {
                Some(f) => mouse_area(line)
                    .on_right_press(Message::RailContext(f))
                    .into(),
                None => iced::Element::from(line),
            });
        }
        col
    }
}
