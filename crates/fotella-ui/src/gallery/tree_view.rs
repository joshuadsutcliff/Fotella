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

use iced::widget::tooltip::Position;
use iced::widget::{button, container, mouse_area, row, text, Column};
use iced::{Alignment, Element, Length, Task};

use super::folder_tree::{
    ancestors, build_tree_with, in_subtree, sort_order, tree_key, visible_rows, FolderMeta,
    TreeKey, TreeOptions, TreeRow,
};
use super::{Gallery, Message};
use crate::icons::Glyph;
use crate::metrics::Metrics;
use crate::theme;
use fotella_core::{FolderSort, FolderViewPrefs};

/// What the tree view does.
#[derive(Debug, Clone)]
pub(crate) enum TreeMsg {
    /// Tree (true) or flat (false), from the toolbar, the View menu or the
    /// shortcut.
    Mode(bool),
    /// Folder > Sort by: how the rail orders its folders.
    Sort(FolderSort),
    /// Folder > Reverse Sort.
    Reverse(bool),
    /// Folder > Simplified Tree View.
    Simplified(bool),
    /// Pick a node: the grid shows it and its descendants.
    Pick(PathBuf),
    /// Clear the picked node so every folder shows again.
    Clear,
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
    /// The folder sort, Reverse Sort and Simplified Tree choices.
    pub view: FolderViewPrefs,
    /// What the size and date sorts read, one per folder; empty until a sort
    /// that needs it is chosen.
    pub meta: Vec<FolderMeta>,
}

impl TreeState {
    /// The state a session restores: a folder that is no longer a directory
    /// loses its expanded key.
    pub fn restored(on: bool, expanded: &[PathBuf]) -> TreeState {
        TreeState {
            on,
            expanded: expanded.iter().filter(|p| p.is_dir()).cloned().collect(),
            node: None,
            ..Default::default()
        }
    }
}

impl Gallery {
    /// The library roots the tree hangs from: the persisted library's roots,
    /// else the folder the window was opened on.
    pub(super) fn tree_roots(&self) -> Vec<PathBuf> {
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
            .filter(|&(f, _)| self.folder_listed(f))
            .map(|(f, folder)| (folder.path.clone(), self.folder_library_count(f)))
            .collect();
        let opts = TreeOptions {
            sort: self.tree.view.sort,
            reverse: self.tree.view.reverse,
            simplified: self.tree.view.simplified,
        };
        build_tree_with(&self.tree_roots(), &folders, &self.tree.meta, opts)
    }

    /// What the size and date sorts read for folder `f`. Size is the total
    /// bytes of its photos (unknown if any file cannot be read, so the sort
    /// falls back to photo counts). Creation date is the earliest photo date
    /// (the file's creation time, else its modification time), else the
    /// folder's own date. Recent changes is the latest modification time of
    /// the folder or any photo. Reads the files, so it runs when a sort is
    /// chosen or the folders change, not on every draw.
    fn read_folder_meta(&self) -> Vec<FolderMeta> {
        let mut metas: Vec<FolderMeta> = self
            .folders
            .iter()
            .map(|_| FolderMeta {
                bytes: Some(0),
                ..Default::default()
            })
            .collect();
        for (i, entry) in self.config.entries.iter().enumerate() {
            let Some(&f) = self.folder_of.get(i) else {
                continue;
            };
            if self.trashed.get(i).copied().unwrap_or(false) {
                continue;
            }
            let m = &mut metas[f];
            m.count += 1;
            match std::fs::metadata(&entry.path) {
                Ok(md) => {
                    m.bytes = m.bytes.map(|b| b + md.len());
                    let modified = md.modified().ok();
                    let born = md.created().ok().or(modified);
                    m.created = [m.created, born].into_iter().flatten().min();
                    m.changed = [m.changed, modified].into_iter().flatten().max();
                }
                Err(_) => m.bytes = None,
            }
        }
        for (m, folder) in metas.iter_mut().zip(&self.folders) {
            if m.created.is_none() {
                m.created = folder.date;
            }
            let dir = std::fs::metadata(&folder.path)
                .ok()
                .and_then(|d| d.modified().ok());
            m.changed = [m.changed, dir].into_iter().flatten().max();
        }
        metas
    }

    /// Read the sort data again when the chosen sort needs it.
    pub(super) fn refresh_folder_meta(&mut self) {
        self.tree.meta = match self.tree.view.sort {
            FolderSort::CreationDate | FolderSort::RecentChanges | FolderSort::Size => {
                self.read_folder_meta()
            }
            FolderSort::Library | FolderSort::Name => Vec::new(),
        };
    }

    /// The folders in the order the flat rail lists them.
    pub(super) fn rail_order(&self) -> Vec<usize> {
        let items: Vec<(String, FolderMeta)> = self
            .folders
            .iter()
            .enumerate()
            .map(|(f, folder)| {
                let meta = self
                    .tree
                    .meta
                    .get(f)
                    .copied()
                    .unwrap_or_else(|| FolderMeta {
                        count: self.folder_library_count(f),
                        ..Default::default()
                    });
                (folder.name.clone(), meta)
            })
            .collect();
        sort_order(&items, self.tree.view.sort, self.tree.view.reverse)
            .into_iter()
            .filter(|&f| self.folder_listed(f))
            .collect()
    }

    /// The names of the folders the rail shows, top to bottom. In tree mode
    /// these are the visible rows' names.
    pub(super) fn rail_row_names(&self) -> Vec<String> {
        if self.tree.on {
            let rows = self.tree_rows();
            visible_rows(&rows, &self.tree.expanded)
                .into_iter()
                .map(|i| rows[i].name.clone())
                .collect()
        } else {
            self.rail_order()
                .into_iter()
                .map(|f| self.folders[f].name.clone())
                .collect()
        }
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
            TreeMsg::Sort(sort) => {
                self.tree.view.sort = sort;
                self.refresh_folder_meta();
                self.save_tree();
                Task::none()
            }
            TreeMsg::Reverse(on) => {
                self.tree.view.reverse = on;
                self.save_tree();
                Task::none()
            }
            TreeMsg::Simplified(on) => {
                self.tree.view.simplified = on;
                self.save_tree();
                Task::none()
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
            TreeMsg::Clear => {
                self.tree.node = None;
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
        session.folder_view = self.tree.view;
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
        let folder_icon = (m.row_h * 0.7).round();
        let rail_w = self.rail_width();
        for i in visible_rows(&rows, &self.tree.expanded) {
            let r = &rows[i];
            let open = self.tree.expanded.contains(&r.path);
            let arrow: Element<'_, Message> = if r.has_children {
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
            let count = format!(" ({})", r.total);
            let row_indent = indent * (r.depth as f32 + 0.5);
            let name_room = (rail_w
                - row_indent
                - arrow_w
                - 2.0 * m.pad
                - folder_icon
                - m.pad
                - m.gutter * 1.5
                - Metrics::text_width(&count, m.text.body))
            .max(m.text.body * 3.0);
            let shown_name = Metrics::middle_ellipsize(&r.name, name_room, m.text.body)
                .unwrap_or_else(|| r.name.clone());
            let name = button(
                row![
                    crate::icons::icon(Glyph::Folder, folder_icon, false),
                    text(format!("{shown_name}{count}"))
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
                container(text("")).width(row_indent),
                arrow,
                name,
            ]
            .align_y(Alignment::Center);
            let row_widget: Element<'_, Message> = match r.folder {
                Some(f) => mouse_area(line)
                    .on_right_press(Message::RailContext(f))
                    .into(),
                None => Element::from(line),
            };
            let tip = if r.path.as_os_str().is_empty() {
                r.name.clone()
            } else {
                r.path.display().to_string()
            };
            col = col.push(self.hint(row_widget, tip, Position::Right));
        }
        col
    }
}
