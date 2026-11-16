//! Rename a photo in place (WI-22): F2, File > Rename... and the photo
//! context menu. The field edits the base name only. The extension is fixed
//! in 1.0 and is drawn after the field.
//!
//! [`check_photo_name`] is the one name check. The store runs it before it
//! moves anything, and the field runs it on Enter so a refusal shows at once
//! and nothing is written. The store does the rename through the journaled
//! move. The gallery only re-keys the entry to the path the store returns.
//!
//! The field opens as a small modal over the grid, the way the album dialog
//! does. Enter commits. Esc cancels. A click on the scrim outside the field
//! commits, which is how this field meets "focus loss commits": iced 0.14
//! gives a text input no blur event.

use std::path::{Path, PathBuf};

use iced::widget::{button, column, container, mouse_area, opaque, row, text, text_input};
use iced::{Element, Length, Task};

use super::{file_name, Gallery, Message};
use crate::theme;

/// The longest file name, in UTF-8 bytes, that every supported file system
/// takes.
pub const NAME_MAX_BYTES: usize = 255;

/// Characters Windows refuses in a file name. They are refused on every
/// platform so a library moves between machines.
const WINDOWS_INVALID: &[char] = &['<', '>', ':', '"', '|', '?', '*', '\\'];

/// Windows device names. A base name equal to one of them, in any case and
/// with or without an extension, is refused.
const WINDOWS_RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// The fixed extension of `old_name`, with its dot, or empty.
pub fn fixed_extension(old_name: &str) -> String {
    Path::new(old_name)
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default()
}

/// The base name of `old_name`: the name without its fixed extension.
pub fn base_name(old_name: &str) -> String {
    let ext = fixed_extension(old_name);
    old_name[..old_name.len() - ext.len()].to_owned()
}

/// Check the base name `base` typed for the photo now named `old_name`, and
/// return the full new name with the old extension. The error is the sentence
/// the window shows. A name that collides with another file is the store's
/// check, because only the store reads the folder.
pub fn check_photo_name(old_name: &str, base: &str) -> Result<String, String> {
    if base.is_empty() {
        return Err("The name is empty".into());
    }
    if base.contains('/') || base.contains('\\') {
        return Err("A name cannot hold a path separator (/ or \\)".into());
    }
    if base.starts_with('.') {
        return Err("A name cannot start with a dot".into());
    }
    if let Some(c) = base
        .chars()
        .find(|c| WINDOWS_INVALID.contains(c) || c.is_control())
    {
        let shown = if c.is_control() {
            format!("U+{:04X}", c as u32)
        } else {
            c.to_string()
        };
        return Err(format!(
            "A name cannot hold {shown}, because Windows refuses it"
        ));
    }
    // Windows drops a trailing dot or space from a whole name. With an
    // extension after the base, the base's last character is not the name's.
    if fixed_extension(old_name).is_empty() && (base.ends_with('.') || base.ends_with(' ')) {
        return Err("A name cannot end with a dot or a space, because Windows drops them".into());
    }
    let device = base.split('.').next().unwrap_or(base).to_ascii_uppercase();
    if WINDOWS_RESERVED.contains(&device.as_str()) {
        return Err(format!(
            "{device} is a device name on Windows and cannot name a file"
        ));
    }
    let name = format!("{base}{}", fixed_extension(old_name));
    if name.len() > NAME_MAX_BYTES {
        return Err(format!(
            "The name is {} bytes long. The limit is {NAME_MAX_BYTES}",
            name.len()
        ));
    }
    if name == old_name {
        return Err("The name is unchanged".into());
    }
    Ok(name)
}

/// The rename field: the entry it renames and the base name as typed.
pub(super) struct RenameField {
    pub(super) entry: usize,
    pub(super) base: String,
    /// The fixed extension, drawn after the field.
    pub(super) ext: String,
    /// Why the last commit was refused. The field stays open.
    pub(super) error: Option<String>,
}

/// The rename field's id, so opening it can focus it and select the name.
pub(super) const RENAME_ID: &str = "gallery-rename";

/// Why Rename is off for a set of targets, or `None` when it is on.
pub(super) fn rename_refusal(in_edit: bool, targets: usize) -> Option<&'static str> {
    if in_edit {
        Some("Go back to the library first")
    } else if targets == 0 {
        Some("Select a photo first")
    } else if targets > 1 {
        Some("Rename one photo at a time")
    } else {
        None
    }
}

/// The disabled-reason text Undo shows after a rename, when there is nothing
/// else to undo.
pub(super) const RENAME_NO_UNDO: &str = "Renaming a photo cannot be undone";

impl Gallery {
    /// Open the rename field on the one target photo, its base name
    /// selected.
    pub(super) fn start_rename(&mut self) -> Task<Message> {
        let targets = self.targets();
        if rename_refusal(self.lightbox.is_some(), targets.len()).is_some() {
            return Task::none();
        }
        let i = targets[0];
        let old = file_name(&self.config.entries[i].path);
        self.menu = None;
        self.rename = Some(RenameField {
            entry: i,
            base: base_name(&old),
            ext: fixed_extension(&old),
            error: None,
        });
        iced::widget::operation::focus(RENAME_ID)
            .chain(iced::widget::operation::select_all(RENAME_ID))
    }

    /// Commit the field: check the name, rename through the store, re-key
    /// the entry. A refusal stays in the field and nothing changes.
    pub(super) fn commit_rename(&mut self) -> Task<Message> {
        let Some(field) = &self.rename else {
            return Task::none();
        };
        let i = field.entry;
        let path = self.config.entries[i].path.clone();
        let old = file_name(&path);
        // F2 and then Enter or a click away with the name as it was: the
        // field closes and nothing is written.
        if field.base == base_name(&old) {
            self.rename = None;
            return Task::none();
        }
        let new_name = match check_photo_name(&old, &field.base) {
            Ok(n) => n,
            Err(e) => {
                if let Some(f) = self.rename.as_mut() {
                    f.error = Some(e);
                }
                return Task::none();
            }
        };
        match self.config.metadata.rename_photo(&path, &field.base) {
            Ok(at) => {
                self.rename = None;
                // WI-25: a rename after a batch ends its revert offer.
                self.last_batch = None;
                self.renamed(i, at);
                self.set_status(format!("Renamed {old} to {new_name}"));
                self.refilter();
                self.request_visible();
                // Set last: a refocus during the refilter clears it.
                self.renamed_last = true;
                Task::none()
            }
            Err(e) => {
                if let Some(f) = self.rename.as_mut() {
                    f.error = Some(e);
                }
                Task::none()
            }
        }
    }

    /// Entry `i` now lives at `at`. Its index stays, so its held metadata,
    /// marks and folder follow it. Every path-keyed hold is re-keyed and the
    /// old thumbnail slot is dropped so the loader reads the new file.
    pub(super) fn renamed(&mut self, i: usize, at: PathBuf) {
        let old = std::mem::replace(&mut self.config.entries[i].path, at.clone());
        self.config.entries[i].caption = file_name(&at);
        self.date.rekey(&old, &at);
        self.pipeline.set_path(i, at.clone());
        if self.facts.as_ref().is_some_and(|(f, _)| *f == i) {
            self.facts = None;
        }
        if let Some(found) = self.found.as_mut() {
            if found.remove(&old) {
                found.insert(at.clone());
            }
        }
        if let Some(size) = self.sizes.remove(&old) {
            self.sizes.insert(at.clone(), size);
        }
        if let Some(dupes) = self.dupes.as_mut() {
            if dupes.remove(&old) {
                dupes.insert(at.clone());
            }
        }
        if let Some(clip) = self.clipboard.as_mut() {
            for p in clip.photos.iter_mut().filter(|p| **p == old) {
                *p = at.clone();
            }
        }
        self.refresh_thumb(i);
    }

    /// The rename field, drawn as the album dialog is. A click on the scrim
    /// commits.
    pub(super) fn rename_panel<'a>(&'a self, f: &'a RenameField) -> Element<'a, Message> {
        let m = self.m();
        let old = file_name(&self.config.entries[f.entry].path);
        let mut list = column![
            text("Rename").size(m.text.title + 4.0),
            text(format!("Renaming {old}")).size(m.text.small),
            row![
                text_input("Name", &f.base)
                    .id(RENAME_ID)
                    .size(m.text.body)
                    .on_input(Message::RenameInput)
                    .on_submit(Message::RenameCommit),
                text(f.ext.clone()).size(m.text.body),
            ]
            .spacing(m.pad * 0.5)
            .align_y(iced::Alignment::Center),
        ]
        .spacing(m.pad);
        if let Some(e) = &f.error {
            list = list.push(
                text(e.clone())
                    .size(m.text.small)
                    .color(theme::tokens().title),
            );
        }
        list = list.push(
            row![
                button(text("Rename").size(m.text.body))
                    .style(theme::raised)
                    .padding([m.pad * 0.5, m.pad * 2.0])
                    .on_press(Message::RenameCommit),
                button(text("Cancel").size(m.text.body))
                    .style(theme::raised)
                    .padding([m.pad * 0.5, m.pad * 2.0])
                    .on_press(Message::RenameCancel),
            ]
            .spacing(m.pad),
        );
        let card = mouse_area(
            container(list)
                .width(m.menu_list_w * 1.5)
                .padding(m.gutter * 2.0)
                .style(theme::popup),
        )
        // A press on the card itself is not a press outside it.
        .on_press(Message::RenameKeep);
        opaque(
            mouse_area(
                container(card)
                    .center(Length::Fill)
                    .style(|_| container::Style::default().background(theme::tokens().scrim)),
            )
            .on_press(Message::RenameCommit),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One row per rule of WI-22 change 2. The collision rule is the store's
    /// and is tested in fotella-app.
    #[test]
    fn rename_invalid_names_table() {
        let long = "x".repeat(NAME_MAX_BYTES);
        let rows: &[(&str, &str)] = &[
            ("", "empty"),
            ("a/b", "path separator"),
            ("a\\b", "path separator"),
            (".hidden", "start with a dot"),
            ("a<b", "Windows refuses"),
            ("a>b", "Windows refuses"),
            ("a:b", "Windows refuses"),
            ("a\"b", "Windows refuses"),
            ("a|b", "Windows refuses"),
            ("a?b", "Windows refuses"),
            ("a*b", "Windows refuses"),
            ("a\tb", "Windows refuses"),
            ("CON", "device name"),
            ("con", "device name"),
            ("Nul.backup", "device name"),
            ("COM1", "device name"),
            ("lpt9", "device name"),
            (long.as_str(), "The limit is 255"),
            ("IMG_0001", "unchanged"),
        ];
        for (base, why) in rows {
            let err = check_photo_name("IMG_0001.jpg", base).unwrap_err();
            assert!(err.contains(why), "{base:?}: {err}");
        }
        // A trailing dot or space ends the whole name only when the photo
        // has no extension. Before an extension Windows keeps it.
        for base in ["trailing.", "trailing "] {
            let err = check_photo_name("IMG_0001", base).unwrap_err();
            assert!(err.contains("end with a dot or a space"), "{base:?}: {err}");
            assert!(check_photo_name("IMG_0001.jpg", base).is_ok(), "{base:?}");
        }
    }

    #[test]
    fn rename_keeps_the_extension_and_admits_ordinary_names() {
        assert_eq!(
            check_photo_name("IMG_0001.jpg", "Beach day").unwrap(),
            "Beach day.jpg"
        );
        assert_eq!(check_photo_name("a.CR2", "b.v2").unwrap(), "b.v2.CR2");
        assert_eq!(check_photo_name("noext", "other").unwrap(), "other");
        // A case-only change is a change.
        assert_eq!(check_photo_name("a.jpg", "A").unwrap(), "A.jpg");
        // CONSOLE is not a device name.
        assert_eq!(check_photo_name("a.jpg", "CONSOLE").unwrap(), "CONSOLE.jpg");
        // 255 bytes including the extension is the limit, multibyte counted
        // in bytes.
        let base = "x".repeat(NAME_MAX_BYTES - 4);
        assert!(check_photo_name("a.jpg", &base).is_ok());
        let wide = "\u{00e9}".repeat(126);
        assert!(check_photo_name("a.jpg", &wide)
            .unwrap_err()
            .contains("The limit is 255"));
    }

    #[test]
    fn rename_base_and_extension_split() {
        assert_eq!(base_name("IMG_0001.jpg"), "IMG_0001");
        assert_eq!(fixed_extension("IMG_0001.jpg"), ".jpg");
        assert_eq!(base_name("a.b.CR2"), "a.b");
        assert_eq!(base_name("noext"), "noext");
        assert_eq!(fixed_extension("noext"), "");
    }

    #[test]
    fn rename_refusal_names_why() {
        assert_eq!(rename_refusal(false, 1), None);
        assert!(rename_refusal(false, 0).is_some());
        assert!(rename_refusal(false, 2).is_some());
        assert!(rename_refusal(true, 1).is_some());
    }
}
