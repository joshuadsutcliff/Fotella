//! The command table: the one list of every command that carries a keyboard
//! shortcut. Each row has a stable id, its label, its shortcut keys and
//! whether a key press runs it. The menus print their shortcut column from
//! it, the key handler dispatches from it, and the Keyboard Shortcuts window
//! (Help menu) lists its bound rows, so the three cannot drift apart.
//!
//! The honesty rule holds here as in the menus: a row whose command is not
//! built is unbound; its shortcut still prints beside the menu item, which is
//! drawn disabled with the reason on hover, and its key does nothing.
//! What a bound row does at a given moment, enabled or not and why, is
//! [`Gallery::command`].

use iced::keyboard::{key::Named, Key, Modifiers};

use super::shell::check;
use super::slideshow::SlideSource;
use super::{Gallery, Message};
use crate::edit::FlipDir;

/// The modifier the table's shortcuts use, as it is printed. macOS reads
/// `⌘` where other systems read `Ctrl+`; the key handler matches either
/// through [`Modifiers::command`]. This is the only place it is spelled.
pub(super) const COMMAND_KEY: &str = if cfg!(target_os = "macos") {
    "\u{2318}"
} else {
    "Ctrl+"
};

pub(super) const SHIFT_KEY: &str = if cfg!(target_os = "macos") {
    "\u{21e7}"
} else {
    "Shift+"
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Cmd {
    NewAlbum,
    AddFile,
    ImportFrom,
    OpenInEditor,
    Rename,
    LocateOnDisk,
    DeleteFromDisk,
    Print,
    Email,
    ClosePhoto,
    Quit,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    InvertSelection,
    MarkStrip,
    EditView,
    Slideshow,
    Timeline,
    TreeView,
    FlatList,
    Properties,
    FocusSearch,
    Performance,
    RotateCw,
    RotateCcw,
    FlipHorizontal,
    FlipVertical,
    Star,
    Hold,
}

/// A key the table names: a character, or one of the named keys it uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum KeyName {
    Char(&'static str),
    Enter,
    Delete,
    Backspace,
    F2,
}

/// A key with its modifiers. `command` is Cmd on macOS, Ctrl elsewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Shortcut {
    pub key: KeyName,
    pub command: bool,
    pub shift: bool,
}

const fn plain(key: KeyName) -> Shortcut {
    Shortcut {
        key,
        command: false,
        shift: false,
    }
}

const fn cmd(c: &'static str) -> Shortcut {
    Shortcut {
        key: KeyName::Char(c),
        command: true,
        shift: false,
    }
}

const fn cmd_shift(c: &'static str) -> Shortcut {
    Shortcut {
        key: KeyName::Char(c),
        command: true,
        shift: true,
    }
}

impl Shortcut {
    /// As printed: `⌘⇧Z` on macOS, `Ctrl+Shift+Z` elsewhere.
    pub(super) fn text(self) -> String {
        let key = match self.key {
            KeyName::Char(",") => ",".to_owned(),
            KeyName::Char(c) => c.to_uppercase(),
            KeyName::Enter => "Enter".to_owned(),
            KeyName::Delete => "Delete".to_owned(),
            KeyName::Backspace => {
                if cfg!(target_os = "macos") {
                    "\u{232b}".to_owned()
                } else {
                    "Backspace".to_owned()
                }
            }
            KeyName::F2 => "F2".to_owned(),
        };
        format!(
            "{}{}{key}",
            if self.command { COMMAND_KEY } else { "" },
            if self.shift { SHIFT_KEY } else { "" }
        )
    }

    /// Whether this press is this shortcut. Command and Shift must match
    /// exactly, so Cmd+Z and Cmd+Shift+Z stay apart, and Alt/Control never
    /// bleed into a plain shortcut.
    pub(super) fn matches(self, key: &Key, mods: Modifiers) -> bool {
        if self.command != mods.command()
            || self.shift != mods.shift()
            || mods.alt()
            || (mods.control() && !mods.command())
        {
            return false;
        }
        match (self.key, key) {
            (KeyName::Char(c), Key::Character(k)) => k.eq_ignore_ascii_case(c),
            (KeyName::Enter, Key::Named(Named::Enter)) => true,
            (KeyName::Delete, Key::Named(Named::Delete)) => true,
            (KeyName::Backspace, Key::Named(Named::Backspace)) => true,
            (KeyName::F2, Key::Named(Named::F2)) => true,
            _ => false,
        }
    }
}

/// One row of the table.
pub(super) struct Command {
    pub id: Cmd,
    /// The label as the menu prints it, and as the shortcuts window lists it.
    pub label: &'static str,
    /// The keys; the first is the one the menu prints.
    pub keys: &'static [Shortcut],
    /// A key press runs it. False for a command not built yet.
    pub bound: bool,
    /// The key is the screen's own navigation, read by the gallery's
    /// `on_key` (Enter opens the selected photo); the table describes it
    /// and does not dispatch it, so an open menu still gets its Enter.
    pub screen: bool,
    /// The heading it is listed under in the shortcuts window.
    pub group: &'static str,
}

const fn row(
    id: Cmd,
    label: &'static str,
    keys: &'static [Shortcut],
    bound: bool,
    group: &'static str,
) -> Command {
    Command {
        id,
        label,
        keys,
        bound,
        screen: false,
        group,
    }
}

const DELETE_KEYS: &[Shortcut] = if cfg!(target_os = "macos") {
    &[
        plain(KeyName::Backspace),
        Shortcut {
            key: KeyName::Backspace,
            command: true,
            shift: false,
        },
        plain(KeyName::Delete),
    ]
} else {
    &[plain(KeyName::Delete), plain(KeyName::Backspace)]
};

pub(super) const COMMANDS: [Command; 33] = [
    row(Cmd::NewAlbum, "New Album...", &[cmd("n")], true, "File"),
    row(
        Cmd::AddFile,
        "Add File to Library...",
        &[cmd("o")],
        true,
        "File",
    ),
    row(Cmd::ImportFrom, "Import From...", &[cmd("m")], true, "File"),
    row(
        Cmd::OpenInEditor,
        "Open File(s) in an Editor",
        &[cmd_shift("o")],
        true,
        "File",
    ),
    row(
        Cmd::Rename,
        "Rename...",
        &[plain(KeyName::F2)],
        true,
        "File",
    ),
    row(
        Cmd::LocateOnDisk,
        "Locate on Disk",
        &[Shortcut {
            key: KeyName::Enter,
            command: true,
            shift: false,
        }],
        true,
        "File",
    ),
    row(
        Cmd::DeleteFromDisk,
        "Delete from Disk",
        DELETE_KEYS,
        true,
        "File",
    ),
    row(Cmd::Print, "Print...", &[cmd("p")], true, "File"),
    row(Cmd::Email, "E-Mail...", &[cmd("e")], true, "File"),
    row(Cmd::ClosePhoto, "Close Photo", &[cmd("w")], true, "File"),
    row(Cmd::Quit, "Quit", &[cmd("q")], true, "File"),
    row(Cmd::Undo, "Undo", &[cmd("z")], true, "Edit"),
    row(Cmd::Redo, "Redo", &[cmd_shift("z"), cmd("y")], true, "Edit"),
    row(Cmd::Cut, "Cut", &[cmd("x")], true, "Edit"),
    row(Cmd::Copy, "Copy", &[cmd("c")], true, "Edit"),
    row(Cmd::Paste, "Paste", &[cmd("v")], true, "Edit"),
    row(Cmd::SelectAll, "Select All", &[cmd("a")], true, "Edit"),
    row(
        Cmd::InvertSelection,
        "Invert Selection",
        &[cmd_shift("i")],
        true,
        "Edit",
    ),
    row(
        Cmd::MarkStrip,
        "Mark to Strip Metadata",
        &[plain(KeyName::Char("m"))],
        true,
        "Edit",
    ),
    Command {
        id: Cmd::EditView,
        label: "Edit View",
        keys: &[plain(KeyName::Enter)],
        bound: true,
        screen: true,
        group: "View",
    },
    row(Cmd::Slideshow, "Slideshow", &[cmd("4")], true, "View"),
    row(Cmd::Timeline, "Timeline", &[cmd("5")], true, "View"),
    row(
        Cmd::TreeView,
        "Folder View: Tree View",
        &[cmd_shift("t")],
        true,
        "View",
    ),
    row(
        Cmd::FlatList,
        "Folder View: Flat List",
        &[cmd_shift("l")],
        true,
        "View",
    ),
    row(Cmd::Properties, "Properties", &[cmd("i")], true, "View"),
    row(Cmd::FocusSearch, "Search", &[cmd("f")], true, "View"),
    row(
        Cmd::Performance,
        "Settings...",
        &[cmd(",")],
        true,
        "Tools",
    ),
    row(
        Cmd::RotateCw,
        "Rotate Clockwise",
        &[plain(KeyName::Char("]"))],
        true,
        "Picture",
    ),
    row(
        Cmd::RotateCcw,
        "Rotate Counter-Clockwise",
        &[plain(KeyName::Char("["))],
        true,
        "Picture",
    ),
    row(
        Cmd::FlipHorizontal,
        "Flip Horizontal",
        &[cmd_shift("h")],
        true,
        "Picture",
    ),
    row(
        Cmd::FlipVertical,
        "Flip Vertical",
        &[cmd_shift("v")],
        true,
        "Picture",
    ),
    row(
        Cmd::Star,
        "Star",
        &[plain(KeyName::Char("s"))],
        true,
        "Picture",
    ),
    row(
        Cmd::Hold,
        "Hold in Tray",
        &[plain(KeyName::Char("h"))],
        true,
        "Picture",
    ),
];

/// A thumbnail's right-click menu: the table's photo commands, `None` for a
/// separator. Each entry is the table's row, so its label, shortcut and
/// state are the menu bar's.
pub(super) const PHOTO_CONTEXT: &[Option<Cmd>] = &[
    Some(Cmd::EditView),
    Some(Cmd::OpenInEditor),
    None,
    Some(Cmd::MarkStrip),
    None,
    Some(Cmd::Cut),
    Some(Cmd::Copy),
    None,
    Some(Cmd::Rename),
    Some(Cmd::LocateOnDisk),
    Some(Cmd::DeleteFromDisk),
    None,
    Some(Cmd::Print),
    Some(Cmd::Email),
    None,
    Some(Cmd::SelectAll),
];

/// A folder's right-click menu, from its header band or its rail row.
pub(super) const FOLDER_CONTEXT: &[Option<Cmd>] = &[
    Some(Cmd::Slideshow),
    None,
    Some(Cmd::LocateOnDisk),
];

/// The table row for `id`.
pub(super) fn command_row(id: Cmd) -> &'static Command {
    COMMANDS
        .iter()
        .find(|c| c.id == id)
        .expect("every command id has a table row")
}

/// The row whose shortcut this press is, if any.
pub(super) fn find(key: &Key, mods: Modifiers) -> Option<&'static Command> {
    COMMANDS
        .iter()
        .find(|c| c.keys.iter().any(|s| s.matches(key, mods)))
}

/// What the shortcuts window lists: each bound row's group, label and keys,
/// in table order.
pub(super) fn listed() -> Vec<(&'static str, &'static str, String)> {
    COMMANDS
        .iter()
        .filter(|c| c.bound)
        .map(|c| {
            let keys: Vec<String> = c.keys.iter().map(|s| s.text()).collect();
            (c.group, c.label, keys.join(" or "))
        })
        .collect()
}

/// A label with the photo count appended when it acts on several.
fn counted(label: String, n: usize) -> String {
    if n > 1 {
        format!("{label} ({n} photos)")
    } else {
        label
    }
}

impl Gallery {
    /// What `id` does on a folder's right-click menu: the table's label,
    /// shortcut and state, with a reason that names the folder operation
    /// where the photo command's reason would name photos. Commands with no
    /// folder meaning of their own keep [`Self::command`]'s answer.
    pub(super) fn folder_command(
        &self,
        id: Cmd,
        folder: usize,
    ) -> (String, Option<Message>, &'static str) {
        let label = command_row(id).label.to_owned();
        match id {
            Cmd::LocateOnDisk => {
                let path = self
                    .folders
                    .get(folder)
                    .map(|f| f.path.clone())
                    .filter(|p| !p.as_os_str().is_empty());
                (
                    label,
                    path.map(Message::RevealPath),
                    "fotella was not given this folder's path",
                )
            }
            Cmd::Slideshow => (
                label,
                self.sections
                    .iter()
                    .any(|&(f, _)| f == folder)
                    .then_some(Message::SlideshowStart(SlideSource::Folder(folder))),
                "No photos in this folder are showing",
            ),
            _ => self.command(id),
        }
    }

    /// Create > Picture Collage...: what it runs now and why it is off. The
    /// workspace takes the photo tray (the held photos, then the selection).
    pub(super) fn collage_offer(&self) -> (Option<Message>, &'static str) {
        match (&self.config.output, self.tray().is_empty()) {
            (None, _) => (None, "No output engine is configured"),
            (Some(_), true) => (None, "Hold or select photos for the tray first"),
            (Some(_), false) => (Some(Message::CollageOpen), ""),
        }
    }

    /// Tools > Output Jobs...: the panel, with the running count.
    pub(super) fn output_jobs_offer(&self) -> (String, Option<Message>, &'static str) {
        let running = self
            .output_jobs
            .iter()
            .filter(|v| crate::print_view::job_active(v))
            .count();
        let label = if running > 0 {
            format!("Output Jobs ({running} running)...")
        } else {
            "Output Jobs...".to_owned()
        };
        match &self.config.output {
            Some(_) => (label, Some(Message::OutputPanel(true)), ""),
            None => (label, None, "No output engine is configured"),
        }
    }

    /// What `id` does now: the label to print, the message it runs (None
    /// when it is disabled) and the reason shown when it is disabled. The
    /// menus and the key handler both read this, so a key runs exactly what
    /// its menu item runs.
    pub(super) fn command(&self, id: Cmd) -> (String, Option<Message>, &'static str) {
        let label = command_row(id).label.to_owned();
        let in_edit = self.lightbox.is_some();
        let current = self.current();
        let no_pick = "Select a photo first";
        let off = |why: &'static str| (label.clone(), None, why);
        match id {
            Cmd::NewAlbum => (label, Some(Message::NewAlbum), ""),
            Cmd::AddFile => match &self.config.library {
                Some(_) => (label, Some(Message::LibraryAddFile), ""),
                None => off("No persisted library is open"),
            },
            Cmd::ImportFrom => match &self.config.library {
                Some(_) => (label, Some(Message::GuidedImport(true)), ""),
                None => off("No persisted library is open"),
            },
            // Every target photo, the count printed when there are several:
            // the selection in the library, the open photo in the Edit screen.
            Cmd::OpenInEditor | Cmd::LocateOnDisk => {
                let targets = self.targets();
                let label = counted(label, targets.len());
                match (targets.is_empty(), id) {
                    (true, _) => (label, None, no_pick),
                    (false, Cmd::OpenInEditor) => {
                        (label, Some(Message::OpenExternally(targets)), "")
                    }
                    (false, _) => (label, Some(Message::Reveal(targets)), ""),
                }
            }
            // Asks first, stating the count; the dialog's button moves exactly
            // the stated photos.
            Cmd::DeleteFromDisk => {
                let targets = self.selected_set();
                let why = if in_edit {
                    "Go back to the library first"
                } else if !self.desk.can_trash() {
                    super::desk::NO_TRASH_REASON
                } else {
                    no_pick
                };
                let on = (!in_edit && self.desk.can_trash() && !targets.is_empty())
                    .then(|| Message::TrashAsk(targets.clone()));
                (counted(label, targets.len()), on, why)
            }
            // One photo, in the library. The field edits its base name.
            Cmd::Rename => {
                match super::rename::rename_refusal(in_edit, self.targets().len()) {
                    None => (label, Some(Message::RenameOpen), ""),
                    Some(why) => off(why),
                }
            }
            // The modal prints the focused photo, or every selected one.
            Cmd::Print => {
                let targets = self.targets();
                match (&self.config.output, targets.is_empty()) {
                    (None, _) => off("No output engine is configured"),
                    (Some(_), true) => off(no_pick),
                    (Some(_), false) => (label, Some(Message::PrintOpen), ""),
                }
            }
            // Native mail client only; the target photos, in the library or
            // the Edit screen. Google Mail is a cloud service and is deferred.
            Cmd::Email => {
                let targets = self.targets();
                let label = counted(label, targets.len());
                if targets.is_empty() {
                    (label, None, no_pick)
                } else {
                    (label, Some(Message::Email(targets)), "")
                }
            }
            // The in-app clipboard: the targets' paths, nothing moves until
            // Paste.
            Cmd::Cut | Cmd::Copy => {
                let targets = self.targets();
                let label = counted(label, targets.len());
                let why = if in_edit {
                    "Go back to the library first"
                } else {
                    no_pick
                };
                let on = (!in_edit && !targets.is_empty()).then_some(if id == Cmd::Cut {
                    Message::Cut
                } else {
                    Message::CopyPhotos
                });
                (label, on, why)
            }
            Cmd::Paste => {
                let n = self.clipboard.as_ref().map_or(0, |c| c.photos.len());
                let label = counted(label, n);
                let why = if in_edit {
                    "Go back to the library first"
                } else if n == 0 {
                    "Nothing to paste: cut or copy photos first"
                } else {
                    "Select a photo in the folder to paste into"
                };
                let on = (!in_edit && n > 0 && self.selected.is_some()).then_some(Message::Paste);
                (label, on, why)
            }
            Cmd::InvertSelection => (
                label,
                (!in_edit && !self.shown.is_empty()).then_some(Message::InvertSelection),
                if in_edit {
                    "Go back to the library first"
                } else {
                    "No photos are showing"
                },
            ),
            Cmd::SelectAll => (
                label,
                (!in_edit && !self.shown.is_empty()).then_some(Message::SelectAll),
                if in_edit {
                    "Go back to the library first"
                } else {
                    "No photos are showing"
                },
            ),
            Cmd::Slideshow => {
                if in_edit || !self.shown.is_empty() {
                    let start = Message::SlideshowStart(SlideSource::Current);
                    (label, Some(start), "")
                } else {
                    off("No photos are showing")
                }
            }
            Cmd::Timeline => match self.timeline_off {
                Some(why) => off(why),
                None if in_edit => off("Go back to the library first"),
                None if self.shown.is_empty() => off("No photos are showing"),
                None => (label, Some(Message::TimelineOpen), ""),
            },
            // WI-23: the label carries the check mark the View menu shows.
            Cmd::TreeView => (
                format!("{}{label}", super::shell::check(self.tree.on)),
                Some(Message::Tree(super::TreeMsg::Mode(true))),
                "",
            ),
            Cmd::FlatList => (
                format!("{}{label}", super::shell::check(!self.tree.on)),
                Some(Message::Tree(super::TreeMsg::Mode(false))),
                "",
            ),
            Cmd::ClosePhoto => (
                if in_edit {
                    label
                } else {
                    "Close Window".to_owned()
                },
                Some(if in_edit {
                    Message::Close
                } else {
                    Message::Exit
                }),
                "",
            ),
            Cmd::Quit => (label, Some(Message::Exit), ""),
            Cmd::Undo | Cmd::Redo => {
                let (undo, redo) = self.history_state();
                let state = if id == Cmd::Undo { undo } else { redo };
                (
                    label,
                    state.ok().map(|()| {
                        if id == Cmd::Undo {
                            Message::Undo
                        } else {
                            Message::Redo
                        }
                    }),
                    state.err().unwrap_or_default(),
                )
            }
            // Every selected photo is marked, or unmarked when all of them
            // already are; the open photo alone in the Edit screen.
            Cmd::MarkStrip => {
                let targets = self.targets();
                if targets.is_empty() {
                    return (label, None, no_pick);
                }
                let all = targets.iter().all(|&i| self.strip[i]);
                (
                    if all {
                        "Unmark Strip Metadata".to_owned()
                    } else {
                        label
                    },
                    Some(Message::MarkStrip(targets, !all)),
                    "",
                )
            }
            Cmd::EditView => (
                format!("{}{label}", check(in_edit)),
                current.filter(|_| !in_edit).map(Message::Edit),
                if in_edit {
                    "The Edit screen is showing"
                } else {
                    no_pick
                },
            ),
            Cmd::Properties => {
                let open = self.props.is_some();
                let on = if open {
                    Some(Message::Properties(false))
                } else {
                    current.map(|_| Message::Properties(true))
                };
                (
                    if open {
                        format!("{}{label}", check(true))
                    } else {
                        label
                    },
                    on,
                    no_pick,
                )
            }
            Cmd::FocusSearch => (
                label,
                (!in_edit).then_some(Message::FocusSearch),
                "The search field is in the library; go back to it first",
            ),
            Cmd::Performance => (label, Some(Message::Panel(self.panel.is_none())), ""),
            Cmd::RotateCw | Cmd::RotateCcw => {
                let dir = if id == Cmd::RotateCw {
                    crate::edit::RotateDir::Right
                } else {
                    crate::edit::RotateDir::Left
                };
                let single_why = if in_edit {
                    "Editing is off for this photo"
                } else {
                    no_pick
                };
                let (on, why) = self.rotate_action(dir, single_why);
                (label, on, why)
            }
            // The open photo only: a flip is one edit on the Edit screen.
            Cmd::FlipHorizontal | Cmd::FlipVertical => {
                let dir = if id == Cmd::FlipHorizontal {
                    FlipDir::Horizontal
                } else {
                    FlipDir::Vertical
                };
                (
                    label,
                    self.flip_offered().then_some(Message::Flip(dir)),
                    if in_edit {
                        "Flip is off for this photo"
                    } else {
                        "Open a photo on the Edit screen first"
                    },
                )
            }
            Cmd::Star => (
                format!("{}{label}", check(self.star_on())),
                current.map(|_| Message::ToggleStar),
                no_pick,
            ),
            Cmd::Hold => {
                let targets = self.targets();
                let all_held = !targets.is_empty() && targets.iter().all(|i| self.held.contains(i));
                (
                    format!("{}{label}", check(all_held)),
                    (!targets.is_empty()).then_some(Message::ToggleHold),
                    no_pick,
                )
            }
        }
    }
}
