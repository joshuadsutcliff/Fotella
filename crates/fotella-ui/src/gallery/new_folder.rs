//! File > Move to New Folder... and Folder > Hide Folder / Unhide Folder.
//!
//! Move to New Folder (Picasa: the Folder Properties dialog, which creates
//! `Pictures/<name>` and moves the selection into it). Fotella's rule: the
//! new folder is a sibling of the first selected photo's folder, that is
//! `<parent of that folder>/<name>`. When that folder is a library root, so
//! its parent lies outside the library, the new folder goes inside it
//! instead (`<that folder>/<name>`) so the photos stay in the library. The
//! dialog shows the exact path before anything happens. The store creates the
//! folder and moves every photo with its sidecar records and edit stack
//! through the journaled move; it never overwrites, and it moves nothing when
//! any name is taken. Fotella writes no `.picasa.ini` into the new folder.
//!
//! Hide Folder keeps one flag per folder in the folder's own `.fotella.ini`
//! (`[fotella.folder]` `hidden=yes`), the way a photo's hidden flag lives in
//! its `[fotella.meta:<file>]` section. A hidden folder leaves the rail and
//! the grid. View > Show Hidden Photos brings hidden photos and hidden
//! folders back. The flag covers that folder only, not its subfolders.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use iced::widget::{button, column, container, mouse_area, opaque, row, text, text_input};
use iced::{Element, Length, Task};

use super::{file_name, photos, Folder, Gallery, Message};
use crate::theme;

/// The longest folder name, in UTF-8 bytes.
const NAME_MAX: usize = 255;

/// Why `name` cannot name a new folder, or `Ok` with the trimmed name.
pub fn check_folder_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Type a folder name".into());
    }
    if name == "." || name == ".." {
        return Err("That is not a folder name".into());
    }
    if name.len() > NAME_MAX {
        return Err(format!("A folder name takes at most {NAME_MAX} bytes"));
    }
    if name.ends_with('.') {
        return Err("A folder name cannot end with a dot".into());
    }
    if let Some(c) = name
        .chars()
        .find(|c| c.is_control() || "/\\:*?\"<>|".contains(*c))
    {
        return Err(format!("A folder name cannot contain {c:?}"));
    }
    Ok(name.to_string())
}

/// What the dialog and the menus send.
#[derive(Debug, Clone)]
pub(crate) enum NewFolderMsg {
    /// File > Move to New Folder...
    Open,
    /// The name field changed.
    Name(String),
    /// Enter or the Move button.
    Commit,
    /// Esc, or the Cancel button.
    Cancel,
    /// A press on the card itself, which is not a press on the scrim.
    Keep,
}

/// The open dialog: the photos it moves, where the folder goes, the name.
pub(super) struct NewFolderDialog {
    entries: Vec<usize>,
    parent: PathBuf,
    name: String,
    error: Option<String>,
}

const NAME_ID: &str = "gallery-new-folder";

/// Why Move to New Folder is off, or `None` when it is on.
pub(super) fn move_refusal(in_edit: bool, targets: usize, can_move: bool) -> Option<&'static str> {
    if in_edit {
        Some("Go back to the library first")
    } else if targets == 0 {
        Some("Select the photos to move first")
    } else if !can_move {
        Some("This session cannot move photos")
    } else {
        None
    }
}

impl Gallery {
    /// The reason Move to New Folder is off now, or `None`.
    pub(super) fn move_to_new_folder_refusal(&self) -> Option<&'static str> {
        move_refusal(
            self.lightbox.is_some(),
            self.targets().len(),
            self.config.metadata.can_move_photos(),
        )
    }

    /// Where the new folder goes for these entries: the rule in the module doc.
    fn new_folder_parent(&self, first: usize) -> Option<PathBuf> {
        let folder = self.config.entries[first].path.parent()?.to_path_buf();
        let parent = folder.parent()?.to_path_buf();
        let roots = self.tree_roots();
        let inside = |p: &Path| roots.iter().any(|r| p.starts_with(r));
        if roots.is_empty() || inside(&parent) {
            Some(parent)
        } else {
            Some(folder)
        }
    }

    fn new_folder_update(&mut self, msg: NewFolderMsg) -> Task<Message> {
        match msg {
            NewFolderMsg::Open => {
                if self.move_to_new_folder_refusal().is_some() {
                    return Task::none();
                }
                let entries = self.targets();
                let Some(parent) = self.new_folder_parent(entries[0]) else {
                    return Task::none();
                };
                self.menu = None;
                self.new_folder = Some(NewFolderDialog {
                    entries,
                    parent,
                    name: String::new(),
                    error: None,
                });
                iced::widget::operation::focus(NAME_ID)
            }
            NewFolderMsg::Name(t) => {
                if let Some(d) = self.new_folder.as_mut() {
                    d.name = t;
                    d.error = None;
                }
                Task::none()
            }
            NewFolderMsg::Cancel => {
                self.new_folder = None;
                Task::none()
            }
            NewFolderMsg::Keep => Task::none(),
            NewFolderMsg::Commit => self.commit_new_folder(),
        }
    }

    /// The open dialog's refusal text and the path it would create, for the harness.
    pub(super) fn new_folder_state(&self) -> Option<(Option<String>, PathBuf)> {
        let d = self.new_folder.as_ref()?;
        Some((d.error.clone(), d.parent.join(d.name.trim())))
    }

    fn commit_new_folder(&mut self) -> Task<Message> {
        let Some(d) = &self.new_folder else {
            return Task::none();
        };
        let name = match check_folder_name(&d.name) {
            Ok(n) => n,
            Err(e) => {
                if let Some(d) = self.new_folder.as_mut() {
                    d.error = Some(e);
                }
                return Task::none();
            }
        };
        let (entries, parent) = (d.entries.clone(), d.parent.clone());
        let paths = self.paths_of(&entries);
        let (moved, failure) = self
            .config
            .metadata
            .move_to_new_folder(&paths, &parent, &name);
        if let Some(why) = &failure {
            if moved.is_empty() {
                if let Some(d) = self.new_folder.as_mut() {
                    d.error = Some(why.clone());
                }
                return Task::none();
            }
        }
        self.new_folder = None;
        // WI-25: a move after a batch ends its revert offer.
        self.last_batch = None;
        let target = parent.join(&name);
        let f = self.folder_index_for(&target);
        for (&i, at) in entries.iter().zip(moved.iter()) {
            self.moved(i, at.clone(), Some(f));
        }
        self.refresh_folder_meta();
        self.status = match failure {
            None => format!("Moved {} to {name}", photos(moved.len())),
            Some(why) => format!("Moved {} of {}; {why}", moved.len(), entries.len()),
        };
        self.refilter();
        self.request_visible();
        Task::none()
    }

    /// The index of the folder at `path`, added to the rail when the gallery
    /// does not list it yet.
    fn folder_index_for(&mut self, path: &Path) -> usize {
        if let Some(f) = self.folders.iter().position(|f| f.path == path) {
            return f;
        }
        self.folders.push(Folder {
            name: file_name(path),
            path: path.to_path_buf(),
            date: std::fs::metadata(path).and_then(|m| m.modified()).ok(),
            range: 0..0,
        });
        self.folders.len() - 1
    }

    pub(super) fn new_folder_panel<'a>(&'a self, d: &'a NewFolderDialog) -> Element<'a, Message> {
        let m = self.m();
        let shown = match check_folder_name(&d.name) {
            Ok(n) => d.parent.join(n),
            Err(_) => d.parent.join("<name>"),
        };
        let mut list = column![
            text("Move to New Folder").size(m.text.title + 4.0),
            text(format!("Moving {}", photos(d.entries.len()))).size(m.text.small),
            text_input("Folder name", &d.name)
                .id(NAME_ID)
                .size(m.text.body)
                .on_input(|t| Message::NewFolder(NewFolderMsg::Name(t)))
                .on_submit(Message::NewFolder(NewFolderMsg::Commit)),
            text(format!("Creates {}", shown.display())).size(m.text.small),
        ]
        .spacing(m.pad);
        if let Some(e) = &d.error {
            list = list.push(
                text(e.clone())
                    .size(m.text.small)
                    .color(theme::tokens().title),
            );
        }
        list = list.push(
            row![
                button(text("Move").size(m.text.body))
                    .style(theme::raised)
                    .padding([m.pad * 0.5, m.pad * 2.0])
                    .on_press(Message::NewFolder(NewFolderMsg::Commit)),
                button(text("Cancel").size(m.text.body))
                    .style(theme::raised)
                    .padding([m.pad * 0.5, m.pad * 2.0])
                    .on_press(Message::NewFolder(NewFolderMsg::Cancel)),
            ]
            .spacing(m.pad),
        );
        let card = mouse_area(
            container(list)
                .width(m.menu_list_w * 1.5)
                .padding(m.gutter * 2.0)
                .style(theme::popup),
        )
        .on_press(Message::NewFolder(NewFolderMsg::Keep));
        opaque(
            mouse_area(
                container(card)
                    .center(Length::Fill)
                    .style(|_| container::Style::default().background(theme::tokens().scrim)),
            )
            .on_press(Message::NewFolder(NewFolderMsg::Cancel)),
        )
    }

    // ---- Hide Folder ------------------------------------------------------

    /// Read every listed folder's hidden flag. `None` when the store keeps no
    /// folder flags, which turns Hide Folder off.
    pub(super) fn load_folder_flags(&mut self) {
        let mut hidden = BTreeSet::new();
        let mut supported = false;
        for f in &self.folders {
            if f.path.as_os_str().is_empty() {
                continue;
            }
            if let Ok(h) = self.config.metadata.folder_hidden(&f.path) {
                supported = true;
                if h {
                    hidden.insert(f.path.clone());
                }
            }
        }
        self.hidden_folders = supported.then_some(hidden);
    }

    pub(super) fn can_hide_folders(&self) -> bool {
        self.hidden_folders.is_some()
    }

    /// Whether folder `f` carries the hidden flag.
    pub(super) fn folder_flagged(&self, f: usize) -> bool {
        match (&self.hidden_folders, self.folders.get(f)) {
            (Some(set), Some(folder)) => set.contains(&folder.path),
            _ => false,
        }
    }

    /// Whether folder `f` shows in the rail and the grid: not hidden, or
    /// Show Hidden is on.
    pub(super) fn folder_listed(&self, f: usize) -> bool {
        self.meta_filter.show_hidden || !self.folder_flagged(f)
    }

    /// The Hide Folder / Unhide Folder menu entry for folder `f`.
    pub(super) fn hide_folder_offer(
        &self,
        f: Option<usize>,
    ) -> (String, Option<Message>, &'static str) {
        let hidden = f.is_some_and(|f| self.folder_flagged(f));
        let label = if hidden {
            "Unhide Folder"
        } else {
            "Hide Folder"
        }
        .to_owned();
        let usable = f.filter(|&f| {
            self.folders
                .get(f)
                .is_some_and(|x| !x.path.as_os_str().is_empty())
        });
        match (usable, self.can_hide_folders()) {
            (_, false) => (label, None, "This session keeps no folder flags"),
            (None, _) => (label, None, "Pick a folder first"),
            (Some(f), true) => (label, Some(Message::HideFolder(f, !hidden)), ""),
        }
    }

    /// Set folder `f` hidden or shown through the store.
    pub(super) fn set_folder_hidden(&mut self, f: usize, hide: bool) -> Task<Message> {
        let Some(folder) = self.folders.get(f) else {
            return Task::none();
        };
        let (path, name) = (folder.path.clone(), folder.name.clone());
        match self.config.metadata.set_folder_hidden(&path, hide) {
            Ok(()) => {
                if let Some(set) = self.hidden_folders.as_mut() {
                    if hide {
                        set.insert(path);
                    } else {
                        set.remove(&path);
                    }
                }
                if hide && self.folder == Some(f) && !self.meta_filter.show_hidden {
                    self.folder = None;
                }
                self.status = format!("{} folder {name}", if hide { "Hid" } else { "Unhid" });
                self.refilter();
                self.request_visible();
            }
            Err(e) => self.status = format!("Could not change folder {name}: {e}"),
        }
        Task::none()
    }

    /// The folder the Folder menu acts on: the one picked in the rail, else
    /// the focused photo's.
    pub(super) fn menu_folder(&self) -> Option<usize> {
        self.folder
            .or_else(|| self.selected.map(|i| self.folder_of[i]))
    }

    pub(super) fn new_folder_msg(&mut self, msg: NewFolderMsg) -> Task<Message> {
        self.new_folder_update(msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names() {
        assert_eq!(check_folder_name("  Trip ").unwrap(), "Trip");
        for bad in ["", "  ", ".", "..", "a/b", "a\\b", "x.", "a:b", "a\u{0}b"] {
            assert!(check_folder_name(bad).is_err(), "{bad:?}");
        }
        assert!(check_folder_name(&"x".repeat(256)).is_err());
    }
}
