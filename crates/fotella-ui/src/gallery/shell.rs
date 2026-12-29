//! The window's bands, top to bottom, as the legacy app 3.9 draws them in
//! `library-full.png`: the menu bar, the toolbar, the body (folder rail
//! beside the grid) and the status bar (a blue facts strip over the selection
//! tray and the photo actions). The Edit screen swaps the toolbar and the
//! body for its own (see [`super::edit_screen`]); the menu bar and the status
//! bar stay. An open menu, the toolbar settings menu and the About box are
//! layers over the bands.
//!
//! Every size comes from the gallery's [`Metrics`], every colour from
//! [`theme`]. Buttons are icons, drawn by [`crate::icons`], with their name
//! on hover; the toolbar settings menu (the gear at the toolbar's right end)
//! turns text labels on beside them.
//!
//! The honesty rule decides every control here: one with an engine behind it
//! is enabled; one without is drawn disabled, with the reason on hover.

use iced::widget::image::FilterMethod;
use iced::widget::tooltip::Position;
use iced::widget::{
    button, column, container, image, mouse_area, opaque, pick_list, row, scrollable, slider,
    space, stack, text, text_input, tooltip,
};
use iced::{mouse, Alignment, Color, ContentFit, Element, Length};

use super::commands::{command_row, listed, Cmd, Shortcut, FOLDER_CONTEXT, PHOTO_CONTEXT};
use super::viewport::{self, ScaleMode};
use super::{
    date_label, file_name, photos, ContextTarget, Gallery, MenuId, Message, PhotoSort, Slot,
    CELL_DEFAULT, CELL_MAX, CELL_MIN, GRID_ID, SEARCH_ID,
};
use super::{BatchCmd, BatchEditMsg, ExportDialogMsg, HtmlDialogMsg};
use crate::edit::RotateDir;
use crate::icons::{icon, Glyph};
use crate::metrics::Metrics;
use crate::photo_grid::{HeaderStyle, PhotoGrid};
use crate::theme;
use fotella_core::{CaptionMode, FolderSort};

/// The selection tray's share of the status bar, per `library-photo-tray.png`.
const TRAY_SHARE: f32 = 0.3;

pub(super) const NO_ALBUM: &str = "Select an album in the Albums list first";

/// One row of a menu: an item, enabled with what it does or disabled with
/// the reason shown on hover, with the shortcut the command table gives it,
/// or a separator.
pub(super) enum MenuEntry {
    Item(String, Option<Message>, &'static str, Option<Shortcut>),
    Sep,
}

pub(super) const MENUS: [(MenuId, &str); 8] = [
    (MenuId::File, "File"),
    (MenuId::Edit, "Edit"),
    (MenuId::View, "View"),
    (MenuId::Folder, "Folder"),
    (MenuId::Picture, "Picture"),
    (MenuId::Create, "Create"),
    (MenuId::Tools, "Tools"),
    (MenuId::Help, "Help"),
];

impl Gallery {
    pub(super) fn m(&self) -> &Metrics {
        &self.metrics
    }

    /// The Single View control: from the library it opens the current photo
    /// alone on the Edit screen, the one viewing path there is, and Back to
    /// Library reverses it; on a compare it returns to the one photo.
    pub(super) fn single_view_offer(&self) -> (Option<Message>, &'static str) {
        match &self.lightbox {
            Some(lb) if lb.compare != super::CompareMode::Off => {
                (Some(Message::CompareTo(super::CompareMode::Off)), "")
            }
            Some(_) => (None, "The open photo is already showing alone"),
            None => (self.current().map(Message::Edit), "Select a photo first"),
        }
    }

    pub(super) fn view(&self) -> Element<'_, Message> {
        if let Some(v) = &self.viewer {
            return self.viewer_view(v);
        }
        let m = self.m();
        let modern = theme::is_modern();
        let (top, body) = match &self.lightbox {
            Some(lb) => (self.edit_nav(lb), self.edit_body(lb)),
            None => (
                if modern {
                    self.darkroom_toolbar()
                } else {
                    self.toolbar()
                },
                self.body(),
            ),
        };
        let bottom = if modern {
            self.darkroom_status_bar()
        } else {
            self.status_bar()
        };
        // In Darkroom Gallery on macOS, the native NSMenu owns the menu bar so
        // no redundant in-window menu bar takes vertical space. Classic Picasa
        // preserves the authentic in-window menu bar alongside native NSMenu.
        let shell = if modern && cfg!(target_os = "macos") {
            column![top, self.rule(), body, self.rule(), bottom]
        } else if modern {
            column![
                self.menu_bar(),
                self.rule(),
                top,
                self.rule(),
                body,
                self.rule(),
                bottom
            ]
        } else {
            column![self.menu_bar(), self.rule(), top, self.rule(), body, bottom]
        };
        let mut layers = stack![shell].width(Length::Fill).height(Length::Fill);
        if let Some(menu) = self.menu {
            let list = opaque(self.menu_list(menu));
            let placed: Element<'_, Message> = if menu == MenuId::Settings {
                // Dropped from the gear, right-aligned under the toolbar.
                column![
                    space().height(m.menu_h + m.toolbar_h + 1.0),
                    row![space().width(Length::Fill), list, space().width(m.gutter)]
                ]
                .into()
            } else if menu == MenuId::BatchEdit {
                // A flyout beside the Picture menu, level with its Batch Edit row.
                let picture = MENUS
                    .iter()
                    .position(|(id, _)| *id == MenuId::Picture)
                    .unwrap_or(0) as f32
                    * m.menu_w
                    + m.gutter;
                column![
                    space().height(m.menu_h + m.row_h * 7.0),
                    row![space().width(picture + m.menu_list_w), list]
                ]
                .into()
            } else if let MenuId::Context(_) = menu {
                // At the pointer, moved in from the window's edges so it fits.
                let (x, y) = self.context_origin(menu);
                column![space().height(y), row![space().width(x), list]].into()
            } else {
                let at = MENUS.iter().position(|(id, _)| *id == menu).unwrap_or(0) as f32
                    * m.menu_w
                    + m.gutter;
                column![space().height(m.menu_h), row![space().width(at), list]].into()
            };
            layers = layers
                .push(
                    mouse_area(space().width(Length::Fill).height(Length::Fill))
                        .on_press(Message::Menu(None))
                        .on_right_press(Message::Menu(None)),
                )
                .push(placed);
        }
        if let Some(focus) = self.panel {
            layers = layers.push(self.settings_panel(focus));
        }
        if self.about {
            let max_w = (self.window.width - m.gutter * 4.0).max(280.0);
            layers = layers.push(opaque(
                mouse_area(
                    container(
                        mouse_area(
                            container(
                                column![
                                    text("Fotella").size(m.text.title + 4.0),
                                    text(format!("Version {}", env!("CARGO_PKG_VERSION"))).size(m.text.body),
                                    text("Fotella is a photo organiser with no database; it keeps lossless edits in a sidecar beside your photos.")
                                        .size(m.text.small),
                                    button(text("Close").size(m.text.body))
                                        .style(theme::raised)
                                        .padding([m.pad * 0.5, m.pad * 2.0])
                                        .on_press(Message::About(false)),
                                ]
                                .spacing(m.pad * 2.0),
                            )
                            .max_width((m.icon * 28.0).min(max_w))
                            .padding(m.gutter * 2.0)
                            .style(theme::popup),
                        )
                        .on_press(Message::Noop),
                    )
                    .center(Length::Fill)
                    .style(|_| container::Style::default().background(theme::tokens().scrim)),
                )
                .on_press(Message::About(false)),
            ));
        }
        if let Some(dialog) = self.update_dialog_layer() {
            layers = layers.push(dialog);
        }
        if let Some(setup) = self.setup_wizard_layer() {
            layers = layers.push(setup);
        }
        if let Some(alert) = self.screenshot_alert() {
            layers = layers.push(alert);
        }
        if let Some(d) = &self.album_dialog {
            layers = layers.push(self.album_panel(d));
        }
        if let Some(targets) = &self.album_picker {
            layers = layers.push(self.album_picker_panel(targets));
        }
        if let Some(r) = &self.rename {
            layers = layers.push(self.rename_panel(r));
        }
        if let Some(d) = &self.new_folder {
            layers = layers.push(self.new_folder_panel(d));
        }
        if let Some(d) = &self.batch_rename {
            layers = layers.push(self.batch_rename_panel(d));
        }
        if let Some(d) = &self.export_dialog {
            layers = layers.push(self.export_dialog_panel(d));
        }
        if let Some(d) = &self.html_dialog {
            layers = layers.push(self.html_dialog_panel(d));
        }
        if let Some(d) = &self.poster_dialog {
            layers = layers.push(self.poster_dialog_panel(d));
        }
        if self.batch_edit.ask {
            layers = layers.push(self.batch_undo_panel());
        }
        if let Some(token) = &self.album_delete {
            layers = layers.push(self.album_delete_panel(token));
        }
        if self.shortcuts {
            layers = layers.push(self.shortcuts_window());
        }
        if let Some(items) = &self.confirm_trash {
            layers = layers.push(self.trash_dialog(items));
        }
        if let Some(d) = &self.print {
            layers = layers.push(crate::print_view::print_modal(
                d,
                m,
                &crate::print_view::PrintMsgs {
                    field: Message::PrintField,
                    choose_path: Message::PrintChoosePath,
                    save: Message::PrintSavePdf,
                    print: Message::PrintSend,
                    close: Message::PrintClose,
                },
            ));
        }
        if let Some(d) = &self.collage {
            layers = layers.push(crate::collage_view::collage_workspace(
                d,
                m,
                &crate::collage_view::CollageMsgs {
                    field: Message::CollageField,
                    choose_path: Message::CollageChoosePath,
                    export: Message::CollageExport,
                    close: Message::CollageClose,
                },
            ));
        }
        if self.output_panel {
            layers = layers.push(crate::print_view::jobs_panel(
                &self.output_jobs,
                &self.output_checking,
                &self.output_notice,
                m,
                &crate::print_view::JobMsgs {
                    cancel: Message::OutputCancel,
                    check: Message::OutputCheck,
                    print_again: Message::OutputRetryAsk,
                    close: Message::OutputPanel(false),
                },
            ));
        }
        if let Some(id) = self.output_retry {
            let job = self.output_jobs.iter().find(|v| v.id == id);
            layers = layers.push(crate::print_view::retry_dialog(
                crate::print_view::retry_question(job),
                m,
                Message::OutputRetryConfirm(id),
                Message::OutputRetryCancel,
            ));
        }
        if self.folder_manager {
            layers = layers.push(self.folder_manager_panel());
        }
        if self.guided_import {
            layers = layers.push(self.guided_import_panel());
        }
        if let Some((report, applied)) = &self.picasa_import {
            layers = layers.push(self.picasa_import_panel(report, *applied));
        }
        if let Some(t) = &self.timeline {
            layers = layers.push(self.timeline_layer(t));
        }
        if let Some(run) = &self.slideshow {
            layers = layers.push(self.slideshow_layer(run));
        }
        if let Some(toast) = &self.toast {
            layers = layers.push(self.export_toast_layer(toast));
        }
        layers.into()
    }

    fn folder_manager_panel(&self) -> Element<'_, Message> {
        let m = self.m();
        let mut roots = column![
            text("Folder Manager").size(m.text.title + 4.0),
            text("Library folders and what each scan skipped").size(m.text.small),
        ]
        .spacing(m.pad);
        if let Some(snapshot) = &self.library_snapshot {
            if !snapshot.progress.is_empty() {
                roots = roots.push(text(snapshot.progress.clone()).size(m.text.small));
            }
            if snapshot.roots.is_empty() {
                roots = roots.push(text("No folders are in this library.").size(m.text.body));
            }
            for root in &snapshot.roots {
                let id = root.id.clone();
                let mut actions = row![text(format!(
                    "{}  [{}]",
                    root.path.display(),
                    root.status.label()
                ))
                .size(m.text.body)
                .width(Length::Fill)]
                .spacing(m.pad);
                // A library that could not be read has no row to act on.
                if !id.is_empty() {
                    actions = actions.push(
                        button(text("Remove").size(m.text.small))
                            .style(theme::raised)
                            .on_press(Message::LibraryRemoveRoot(id.clone())),
                    );
                }
                if matches!(root.status, super::LibraryRootStatus::Cloned) {
                    actions = actions.push(
                        button(text("Choose surviving path").size(m.text.small))
                            .style(theme::raised)
                            .on_press(Message::LibraryPickRoot(id)),
                    );
                }
                roots = roots.push(actions);
                if let super::LibraryRootStatus::Relocated { from } = &root.status {
                    roots = roots.push(
                        text(format!("    moved from {}", from.display()))
                            .size(m.text.small)
                            .color(theme::tokens().faint),
                    );
                }
                for (depth, name) in super::folder_tree(&root.path, &root.folders) {
                    roots = roots
                        .push(text(format!("{}{name}", "    ".repeat(depth))).size(m.text.small));
                }
                for skipped in &root.unreadable {
                    roots = roots.push(
                        text(format!("    skipped unreadable: {}", skipped.display()))
                            .size(m.text.small)
                            .color(theme::tokens().faint),
                    );
                }
                for skipped in &root.nested_roots {
                    roots = roots.push(
                        text(format!("    skipped nested library: {}", skipped.display()))
                            .size(m.text.small)
                            .color(theme::tokens().faint),
                    );
                }
            }
            for refused in &snapshot.refused_sidecars {
                roots = roots.push(
                    text(format!("sidecar refused: {refused}"))
                        .size(m.text.small)
                        .color(theme::tokens().faint),
                );
            }
        }
        roots = roots.push(
            row![
                button(text("Add Folder...").size(m.text.body))
                    .style(theme::raised)
                    .on_press(Message::LibraryAddFolder),
                button(text("Add File...").size(m.text.body))
                    .style(theme::raised)
                    .on_press(Message::LibraryAddFile),
                button(text("Close").size(m.text.body))
                    .style(theme::raised)
                    .on_press(Message::FolderManager(false)),
            ]
            .spacing(m.pad),
        );
        self.library_panel(roots)
    }

    /// File > Import Picasa Library...: the preview before Apply, then what
    /// the import wrote (WI-17).
    fn picasa_import_panel(
        &self,
        report: &crate::metadata::PicasaImportReport,
        applied: bool,
    ) -> Element<'_, Message> {
        let m = self.m();
        let title = if applied {
            "Picasa Import: Done"
        } else {
            "Import Picasa Library: Preview"
        };
        let mut content = column![text(title).size(m.text.title + 4.0)].spacing(m.pad);
        if !applied {
            content = content.push(
                text("Apply fills only fields Fotella does not have yet. Undo Picasa Import removes exactly this import.")
                    .size(m.text.small),
            );
        }
        for line in report.lines() {
            content = content.push(text(line).size(m.text.body));
        }
        let apply = button(text("Apply").size(m.text.body)).style(theme::raised);
        let apply = if !applied && report.writes() > 0 {
            apply.on_press(Message::PicasaImportApply)
        } else {
            apply
        };
        content = content.push(
            row![
                apply,
                button(text("Close").size(m.text.body))
                    .style(theme::raised)
                    .on_press(Message::PicasaImportClose),
            ]
            .spacing(m.pad),
        );
        self.library_panel(content)
    }

    fn guided_import_panel(&self) -> Element<'_, Message> {
        let m = self.m();
        let mut content = column![
            text("Guided Import").size(m.text.title + 4.0),
            text("Mounted-volume DCIM folders are supported. Direct PTP and MTP connections are not supported.")
                .size(m.text.small),
        ]
        .spacing(m.pad);
        let supported = self
            .config
            .library
            .as_ref()
            .is_some_and(|l| l.supports_photo_import());
        if let (Some(source), Some(snapshot)) = (&self.import.source, &self.library_snapshot) {
            content = content.push(self.import_source_view(source, snapshot.importing, supported));
            return self.library_panel(content);
        }
        if let Some(snapshot) = &self.library_snapshot {
            for source in &snapshot.sources {
                content = content.push(
                    text(format!("{}: {}", source.label, source.capability)).size(m.text.body),
                );
                if source.supported {
                    for folder in &source.folders {
                        content =
                            content.push(
                                row![
                                    text(folder.display().to_string())
                                        .size(m.text.small)
                                        .width(Length::Fill),
                                    // One import at a time: the buttons are off
                                    // while one runs, and Cancel is offered.
                                    button(text("Choose Photos...").size(m.text.small))
                                        .style(theme::raised)
                                        .on_press_maybe((!snapshot.importing).then(|| {
                                            Message::Import(super::ImportMsg::Open(folder.clone()))
                                        })),
                                    button(text("Import All").size(m.text.small))
                                        .style(theme::raised)
                                        .on_press_maybe((!snapshot.importing).then(|| {
                                            Message::LibraryImport(folder.clone(), false)
                                        })),
                                    button(text("Import All, then offer erase").size(m.text.small))
                                        .style(theme::raised)
                                        .on_press_maybe((!snapshot.importing).then(|| {
                                            Message::LibraryImport(folder.clone(), true)
                                        })),
                                ]
                                .spacing(m.pad),
                            );
                    }
                }
            }
            if snapshot.import_cancellable {
                content = content.push(
                    row![
                        text(snapshot.status.clone())
                            .size(m.text.small)
                            .width(Length::Fill),
                        button(text("Cancel").size(m.text.small))
                            .style(theme::raised)
                            .on_press(Message::LibraryCancelImport),
                    ]
                    .spacing(m.pad),
                );
            }
            if let Some(error) = &snapshot.journal_error {
                content = content.push(text(error.clone()).size(m.text.small));
            }
            for import in &snapshot.imports {
                let states = import
                    .states
                    .iter()
                    .map(|(state, count)| format!("{count} {state}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let mut line = row![text(format!(
                    "Shoot {}: {}/{} ({states})",
                    import.shoot, import.completed, import.total
                ))
                .size(m.text.small)
                .width(Length::Fill)];
                // Erase is offered only after a finished import, and runs
                // only from its own confirmation (WI-16 point 5).
                if import.erase_offered && !snapshot.importing {
                    line = line.push(
                        button(text("Erase verified sources...").size(m.text.small))
                            .style(theme::raised)
                            .on_press(Message::Import(super::ImportMsg::EraseAsk(
                                import.shoot.clone(),
                            ))),
                    );
                }
                content = content.push(line.spacing(m.pad));
                if self.import.erase_ask.as_deref() == Some(import.shoot.as_str())
                    && import.erase_offered
                    && !snapshot.importing
                {
                    let hold_pct = self.erase_hold_progress(&import.shoot);
                    let erase_label = match hold_pct {
                        Some(p) => format!("Holding to Erase ({:.0}%)", p * 100.0),
                        None => "Hold to Erase".to_owned(),
                    };
                    let erase_btn = mouse_area(
                        container(text(erase_label).size(m.text.small))
                            .padding([m.pad * 0.4, m.pad * 1.2])
                            .style(theme::danger_box(hold_pct.is_some())),
                    )
                    .interaction(mouse::Interaction::Pointer)
                    .on_press(Message::EraseHoldStart(import.shoot.clone()))
                    .on_release(Message::EraseHoldCancel)
                    .on_exit(Message::EraseHoldCancel);
                    content = content.push(
                        row![
                            text(erase_question(&import.shoot))
                                .size(m.text.small)
                                .width(Length::Fill),
                            self.hint(
                                erase_btn,
                                "Press and hold for 0.7 s to permanently erase verified card sources",
                                Position::Top,
                            ),
                            button(text("Cancel").size(m.text.small))
                                .padding([m.pad * 0.4, m.pad])
                                .style(theme::raised)
                                .on_press(Message::Import(super::ImportMsg::EraseCancel)),
                        ]
                        .spacing(m.pad)
                        .align_y(Alignment::Center),
                    );
                }
                for notice in import.erase_refusal.iter().chain(&import.notices) {
                    content = content.push(text(format!("    {notice}")).size(m.text.small));
                }
            }
        }
        content = content.push(
            row![
                button(text("Refresh devices").size(m.text.body))
                    .style(theme::raised)
                    .on_press(Message::LibraryRefreshSources),
                button(text("Close").size(m.text.body))
                    .style(theme::raised)
                    .on_press(Message::GuidedImport(false)),
            ]
            .spacing(m.pad),
        );
        self.library_panel(content)
    }

    /// The modal frame both library panels sit in.
    fn library_panel<'a>(
        &self,
        content: iced::widget::Column<'a, Message>,
    ) -> Element<'a, Message> {
        let m = self.m();
        opaque(
            container(
                container(scrollable(content).height(Length::Fill))
                    .padding(m.gutter * 2.0)
                    .style(theme::popup),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(m.gutter * 4.0)
            .style(|_| container::Style::default().background(theme::tokens().scrim)),
        )
    }

    /// Edit > Undo Delete: the label, with the count it puts back, and its
    /// message, or why it is off.
    pub(super) fn undo_delete(&self) -> (String, Option<Message>, &'static str) {
        match self.trash_undo.last() {
            Some(batch) if self.lightbox.is_none() => (
                format!("Undo Delete ({})", photos(batch.len())),
                Some(Message::UndoTrash),
                "",
            ),
            Some(_) => ("Undo Delete".into(), None, "Go back to the library first"),
            None => (
                "Undo Delete".into(),
                None,
                "Nothing has been moved to the Trash",
            ),
        }
    }

    /// The delete dialog's question: the count and the names it will move.
    pub(super) fn trash_question(&self, items: &[usize]) -> String {
        let names: Vec<String> = items
            .iter()
            .take(5)
            .map(|&i| file_name(&self.config.entries[i].path))
            .collect();
        let more = items.len().saturating_sub(names.len());
        format!(
            "Move {} to the Trash? {}{}",
            photos(items.len()),
            names.join(", "),
            if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            }
        )
    }

    /// The delete dialog: states the count before anything moves.
    fn trash_dialog(&self, items: &[usize]) -> Element<'_, Message> {
        let m = self.m();
        let max_w = (self.window.width - m.gutter * 4.0).max(280.0);
        opaque(
            container(
                container(
                    column![
                        text(self.trash_question(items)).size(m.text.body),
                        text("Edit > Undo Delete puts them back.").size(m.text.small),
                        row![
                            button(text("Move to Trash").size(m.text.body))
                                .style(theme::danger(false))
                                .padding([m.pad * 0.5, m.pad * 2.0])
                                .on_press(Message::TrashConfirm(items.to_vec())),
                            button(text("Cancel").size(m.text.body))
                                .style(theme::raised)
                                .padding([m.pad * 0.5, m.pad * 2.0])
                                .on_press(Message::TrashCancel),
                        ]
                        .spacing(m.pad),
                    ]
                    .spacing(m.pad * 2.0),
                )
                .width((m.menu_list_w * 1.5).min(max_w))
                .padding(m.gutter * 2.0)
                .style(theme::popup),
            )
            .center(Length::Fill)
            .style(|_| container::Style::default().background(theme::tokens().scrim)),
        )
    }

    /// B10: what the grid says when it shows nothing, and the action that
    /// names and performs the next step: the message, the action's label,
    /// its message, and why it is off. `None` while photos are showing.
    pub(super) fn empty_state(
        &self,
    ) -> Option<(String, &'static str, Option<Message>, &'static str)> {
        if !self.shown.is_empty() {
            return None;
        }
        let root = self
            .config
            .root
            .clone()
            .filter(|p| !p.as_os_str().is_empty());
        Some(if self.config.entries.is_empty() {
            (
                "No photos in this folder. Add photos to it, then open fotella on it again.".into(),
                "Show the Folder",
                root.map(Message::RevealPath),
                "fotella was not given the folder's path",
            )
        } else if self.search_active() {
            (
                match &self.album {
                    Some(t) if self.search.trim().is_empty() => {
                        format!("No photos match the album \"{}\"", self.album_title(t))
                    }
                    _ => format!("No photos match \"{}\"", self.search.trim()),
                },
                "Clear the Search",
                Some(Message::ShowAll),
                "",
            )
        } else if self.trashed.iter().all(|&t| t) {
            let (_, on, why) = self.undo_delete();
            (
                "Every photo here is in the Trash".into(),
                "Undo Delete",
                on,
                why,
            )
        } else {
            (
                "No photos match the active filter".into(),
                "Clear Filters",
                Some(Message::ClearFilters),
                "",
            )
        })
    }

    /// What the shortcuts window lists: the command table's bound rows, then
    /// the Take Screenshot row with the user's own hotkey (the static table
    /// cannot hold it).
    pub(super) fn shortcut_rows(&self) -> Vec<(&'static str, &'static str, String)> {
        let mut rows = listed();
        let row = self.shots.shortcut_row();
        // After the table's last row of the same group, so the window prints
        // one heading for it.
        let at = rows
            .iter()
            .rposition(|(g, _, _)| *g == row.0)
            .map_or(rows.len(), |i| i + 1);
        rows.insert(at, row);
        rows
    }

    /// Help > Keyboard Shortcuts: the command table's bound rows, under
    /// their menu's heading, label left and keys right. Closed by Escape,
    /// its Close button or a click anywhere, as the About box is.
    fn shortcuts_window(&self) -> Element<'_, Message> {
        let m = self.m();
        let mut list = column![text("Keyboard Shortcuts").size(m.text.title + 4.0)].spacing(m.pad);
        let mut group = "";
        for (g, label, keys) in self.shortcut_rows() {
            if g != group {
                group = g;
                list = list.push(space().height(m.pad));
                list = list.push(text(g).size(m.text.body).color(theme::tokens().faint));
            }
            list = list.push(
                row![
                    text(label).size(m.text.body).width(Length::Fill),
                    text(keys).size(m.text.body),
                ]
                .spacing(m.gutter * 2.0),
            );
        }
        list = list.push(space().height(m.pad));
        list = list.push(
            button(text("Close").size(m.text.body))
                .style(theme::raised)
                .padding([m.pad * 0.5, m.pad * 2.0])
                .on_press(Message::Shortcuts(false)),
        );
        let max_w = (self.window.width - m.gutter * 4.0).max(280.0);
        let max_h = (self.window.height - m.menu_h * 2.0).max(280.0);
        opaque(
            mouse_area(
                container(
                    mouse_area(
                        container(scrollable(list).height(Length::Shrink))
                            .width((m.menu_list_w * 1.5).min(max_w))
                            .max_height(max_h)
                            .padding(m.gutter * 2.0)
                            .style(theme::popup),
                    )
                    .on_press(Message::Noop),
                )
                .center(Length::Fill)
                .style(|_| container::Style::default().background(theme::tokens().scrim)),
            )
            .on_press(Message::Shortcuts(false)),
        )
    }

    /// A one-pixel line in the legacy app's rule grey.
    pub(super) fn rule(&self) -> Element<'_, Message> {
        container(space().width(Length::Fill).height(self.m().hairline))
            .style(theme::fill(theme::tokens().rule))
            .into()
    }

    fn menu_bar(&self) -> Element<'_, Message> {
        let m = self.m();
        let titles = MENUS.iter().map(|&(id, name)| {
            // The click toggles the title's menu; the pointer entering it
            // while another menu is open switches to it.
            mouse_area(
                button(text(name).size(m.text.body).width(Length::Fill).center())
                    .width(m.menu_w)
                    .height(Length::Fill)
                    .padding(0)
                    .style(if self.menu == Some(id) {
                        theme::tool_on
                    } else {
                        theme::tool
                    })
                    .on_press(Message::Menu(Some(id))),
            )
            .on_enter(Message::MenuHover(id))
            .into()
        });
        band(
            row(titles)
                .padding([0.0, m.gutter])
                .height(m.menu_h)
                .align_y(Alignment::Center),
            theme::tokens().menu_bar,
        )
    }

    /// Rotate action for both Picture menu and status bar: routes multi-photo
    /// library selections through the batch edit engine, and single/open photos
    /// through single-photo Rotate.
    pub(super) fn rotate_action(
        &self,
        dir: RotateDir,
        single_why: &'static str,
    ) -> (Option<Message>, &'static str) {
        if self.lightbox.is_none() && self.several() {
            let offer = self.batch_edit_offer();
            let msg = offer
                .is_ok()
                .then_some(Message::BatchEdit(BatchEditMsg::Run(match dir {
                    RotateDir::Right => BatchCmd::RotateCw,
                    RotateDir::Left => BatchCmd::RotateCcw,
                })));
            (msg, offer.err().unwrap_or(""))
        } else {
            (
                self.rotate_offered().then_some(Message::Rotate(dir)),
                single_why,
            )
        }
    }

    /// Each menu's items in the order the menu captures show them. Folder,
    /// Picture and Create were not captured; theirs follow the legacy app 3.9's
    /// context menu and are marked so in the layout spec. fotella's own
    /// additions (album export, the metadata choice, undo and redo, full
    /// screen) sit with the group they belong to. The menu draws from this
    /// table and the keyboard walks it, so both agree on what is enabled.
    pub(super) fn menu_entries(&self, menu: MenuId) -> Vec<MenuEntry> {
        let n = self.library_count(0..self.config.entries.len());
        let current = self.current();
        let in_edit = self.lightbox.is_some();
        let no_pick = "Select a photo first";
        let editable = self.lightbox.as_ref().is_some_and(|lb| lb.stack.is_ok());
        let export_one = match (in_edit, current) {
            (true, _) => (editable && !self.album_running)
                .then_some(Message::ExportDialog(ExportDialogMsg::Open)),
            (false, Some(_)) => {
                (!self.album_running).then_some(Message::ExportDialog(ExportDialogMsg::Open))
            }
            (false, None) => None,
        };
        let item = |label: &str, on: Option<Message>, why: &'static str| {
            MenuEntry::Item(label.to_owned(), on, why, None)
        };
        let cmd = |id: Cmd| self.cmd_entry(id);
        let sep = || MenuEntry::Sep;
        match menu {
            MenuId::Context(target) => {
                let f = match target {
                    ContextTarget::FolderHeader(f) | ContextTarget::RailRow(f) => f,
                    ContextTarget::Thumb(_) => 0,
                };
                let folder = |id: Cmd| {
                    let (label, on, why) = self.folder_command(id, f);
                    MenuEntry::Item(label, on, why, command_row(id).keys.first().copied())
                };
                match target {
                    ContextTarget::Thumb(_) => {
                        let mut entries: Vec<MenuEntry> = PHOTO_CONTEXT
                            .iter()
                            .map(|id| id.map_or(MenuEntry::Sep, cmd))
                            .collect();
                        entries.push(MenuEntry::Sep);
                        entries.push(item(
                            "Add to Album...",
                            (!in_edit && !self.targets().is_empty())
                                .then_some(Message::OpenAlbumPicker),
                            if in_edit {
                                "Go back to the library first"
                            } else {
                                "Select or hold a photo first"
                            },
                        ));
                        entries
                    }
                    ContextTarget::FolderHeader(_) | ContextTarget::RailRow(_) => {
                        let mut entries: Vec<MenuEntry> = FOLDER_CONTEXT
                            .iter()
                            .map(|id| id.map_or(MenuEntry::Sep, folder))
                            .collect();
                        let (label, on, why) = self.hide_folder_offer(Some(f));
                        entries.push(MenuEntry::Sep);
                        entries.push(MenuEntry::Item(label, on, why, None));
                        entries
                    }
                }
            }
            MenuId::File => vec![
                cmd(Cmd::NewAlbum),
                sep(),
                item(
                    "Add Folder to Library...",
                    self.config
                        .library
                        .as_ref()
                        .map(|_| Message::LibraryAddFolder),
                    "No persisted library is open",
                ),
                cmd(Cmd::AddFile),
                cmd(Cmd::ImportFrom),
                item(
                    "Import Picasa Library...",
                    self.config
                        .library
                        .as_ref()
                        .map(|_| Message::PicasaImportPick),
                    crate::gallery::PICASA_IMPORT_OFF,
                ),
                item(
                    "Undo Picasa Import",
                    self.config
                        .library
                        .as_ref()
                        .filter(|l| l.picasa_undo_available())
                        .map(|_| Message::PicasaImportUndo),
                    "No Picasa import to undo",
                ),
                item(
                    "File Types...",
                    Some(Message::PanelAt(super::PanelRow::FileType(
                        fotella_core::FileKind::Bmp,
                    ))),
                    "",
                ),
                sep(),
                cmd(Cmd::OpenInEditor),
                sep(),
                {
                    let refusal = self.move_to_new_folder_refusal();
                    item(
                        "Move to New Folder...",
                        refusal
                            .is_none()
                            .then_some(Message::NewFolder(super::new_folder::NewFolderMsg::Open)),
                        refusal.unwrap_or(""),
                    )
                },
                cmd(Cmd::Rename),
                sep(),
                {
                    let (on, why) = self.reset_all_offer();
                    item("Revert", on, why)
                },
                sep(),
                item(
                    "Save As...",
                    (in_edit && editable).then_some(Message::SaveAs),
                    "Open a photo for editing first",
                ),
                item(
                    "Save a Copy",
                    (in_edit && editable).then_some(Message::SaveCopy),
                    "Open a photo for editing first",
                ),
                item(
                    "Export Picture to Folder...",
                    export_one,
                    if in_edit {
                        "Editing is off for this photo"
                    } else {
                        no_pick
                    },
                ),
                item(
                    &format!("Export Album ({n})"),
                    (!self.album_running && n > 0).then_some(Message::ExportAlbum),
                    if self.album_running {
                        "An export is running"
                    } else {
                        "No photos"
                    },
                ),
                item(
                    &format!("{}Keep Metadata on Export", check(self.keep_metadata)),
                    Some(Message::KeepMetadata(!self.keep_metadata)),
                    "",
                ),
                sep(),
                cmd(Cmd::LocateOnDisk),
                cmd(Cmd::DeleteFromDisk),
                sep(),
                cmd(Cmd::Print),
                {
                    let (_, on, why) = self.command(Cmd::Print);
                    item(
                        "Print Contact Sheet...",
                        on.map(|_| Message::PrintContactSheetOpen),
                        why,
                    )
                },
                cmd(Cmd::Email),
                sep(),
                cmd(Cmd::Quit),
            ],
            MenuId::Edit => vec![
                cmd(Cmd::Undo),
                cmd(Cmd::Redo),
                {
                    let (label, on, why) = self.undo_delete();
                    item(&label, on, why)
                },
                {
                    let (label, on, why) = self.revert_offer();
                    item(&label, on, why)
                },
                sep(),
                cmd(Cmd::Cut),
                cmd(Cmd::Copy),
                cmd(Cmd::Paste),
                sep(),
                {
                    let (on, why) = self.copy_adjustments_offer();
                    item("Copy All Effects", on, why)
                },
                {
                    let (on, why) = self.paste_adjustments_offer();
                    item("Paste All Effects", on, why)
                },
                sep(),
                {
                    let (on, why) = self.copy_text_offer();
                    item("Copy Text", on, why)
                },
                {
                    let (on, why) = self.paste_text_offer();
                    item("Paste Text", on, why)
                },
                sep(),
                cmd(Cmd::SelectAll),
                item(
                    "Select Starred",
                    (!in_edit && !self.shown.is_empty()).then_some(Message::SelectStarred),
                    if in_edit {
                        "Go back to the library first"
                    } else {
                        "No photos are shown"
                    },
                ),
                cmd(Cmd::InvertSelection),
                item(
                    "Clear Selection",
                    (!in_edit && self.selected.is_some()).then_some(Message::Deselect),
                    if in_edit {
                        "Go back to the library first"
                    } else {
                        "Nothing is selected"
                    },
                ),
                sep(),
                cmd(Cmd::MarkStrip),
            ],
            MenuId::View => vec![
                item(
                    &format!("{}Library View", check(!in_edit)),
                    in_edit.then_some(Message::Close),
                    "The library is showing",
                ),
                item(
                    &format!("{}Small Thumbnails", check(self.cell == CELL_MIN)),
                    Some(Message::Zoom(CELL_MIN)),
                    "",
                ),
                item(
                    &format!("{}Normal Thumbnails", check(self.cell == CELL_DEFAULT)),
                    Some(Message::Zoom(CELL_DEFAULT)),
                    "",
                ),
                cmd(Cmd::EditView),
                sep(),
                item(
                    "Properties",
                    current.map(|_| Message::Properties(true)),
                    no_pick,
                ),
                sep(),
                cmd(Cmd::Slideshow),
                cmd(Cmd::Timeline),
                sep(),
                cmd(Cmd::TreeView),
                cmd(Cmd::FlatList),
                item(
                    &format!("{}Show Sidebar", check(self.sidebar_open)),
                    Some(Message::ToggleSidebar),
                    "",
                ),
                sep(),
                item(
                    &format!("{}Small Pictures", check(self.show_small)),
                    Some(Message::SmallPictures(!self.show_small)),
                    "",
                ),
                item(
                    &format!("{}Show Starred Only", check(self.meta_filter.starred_only)),
                    Some(Message::StarredOnly(!self.meta_filter.starred_only)),
                    "",
                ),
                item(
                    &format!("{}Show Hidden Photos", check(self.meta_filter.show_hidden)),
                    Some(Message::ShowHidden(!self.meta_filter.show_hidden)),
                    "",
                ),
                sep(),
                {
                    // WI-20: enabled only on a surface a retained compositor
                    // observation proves. Elsewhere it says why.
                    let why = self
                        .display
                        .as_ref()
                        .map_or(Some(crate::display::NOT_VERIFIED_HERE), |d| {
                            d.color_management_disabled_reason()
                        });
                    item(
                        &format!("{}Use Color Management", check(self.prefs.color_management)),
                        why.is_none().then_some(Message::ToggleColorManagement),
                        why.unwrap_or(""),
                    )
                },
                item(
                    &format!("{}Display Mode: Full Screen", check(self.fullscreen)),
                    Some(Message::FullScreen),
                    "",
                ),
                sep(),
                item(
                    &format!(
                        "{}Thumbnail Caption: None",
                        check(self.prefs.caption_mode == CaptionMode::None)
                    ),
                    Some(Message::CaptionMode(CaptionMode::None)),
                    "",
                ),
                item(
                    &format!(
                        "{}Thumbnail Caption: File Name",
                        check(self.prefs.caption_mode == CaptionMode::Filename)
                    ),
                    Some(Message::CaptionMode(CaptionMode::Filename)),
                    "",
                ),
                item(
                    &format!(
                        "{}Thumbnail Caption: Caption",
                        check(self.prefs.caption_mode == CaptionMode::Caption)
                    ),
                    Some(Message::CaptionMode(CaptionMode::Caption)),
                    "",
                ),
                item(
                    &format!(
                        "{}Thumbnail Caption: Resolution",
                        check(self.prefs.caption_mode == CaptionMode::Resolution)
                    ),
                    Some(Message::CaptionMode(CaptionMode::Resolution)),
                    "",
                ),
                item(
                    &format!(
                        "{}Thumbnail Caption: Tags",
                        check(self.prefs.caption_mode == CaptionMode::Tags)
                    ),
                    Some(Message::CaptionMode(CaptionMode::Tags)),
                    "",
                ),
            ],
            MenuId::Folder => vec![
                item(
                    &format!(
                        "{}Sort by Library Order",
                        check(self.tree.view.sort == FolderSort::Library)
                    ),
                    Some(Message::Tree(super::TreeMsg::Sort(FolderSort::Library))),
                    "",
                ),
                {
                    let sort = self.tree.view.sort;
                    item(
                        &format!(
                            "{}Sort by Creation Date",
                            check(sort == FolderSort::CreationDate)
                        ),
                        Some(Message::Tree(super::TreeMsg::Sort(
                            FolderSort::CreationDate,
                        ))),
                        "",
                    )
                },
                {
                    let sort = self.tree.view.sort;
                    item(
                        &format!(
                            "{}Sort by Recent Changes",
                            check(sort == FolderSort::RecentChanges)
                        ),
                        Some(Message::Tree(super::TreeMsg::Sort(
                            FolderSort::RecentChanges,
                        ))),
                        "",
                    )
                },
                {
                    let sort = self.tree.view.sort;
                    item(
                        &format!("{}Sort by Size", check(sort == FolderSort::Size)),
                        Some(Message::Tree(super::TreeMsg::Sort(FolderSort::Size))),
                        "",
                    )
                },
                {
                    let sort = self.tree.view.sort;
                    item(
                        &format!("{}Sort by Name", check(sort == FolderSort::Name)),
                        Some(Message::Tree(super::TreeMsg::Sort(FolderSort::Name))),
                        "",
                    )
                },
                item(
                    &format!("{}Reverse Sort", check(self.tree.view.reverse)),
                    Some(Message::Tree(super::TreeMsg::Reverse(
                        !self.tree.view.reverse,
                    ))),
                    "",
                ),
                item(
                    &format!("{}Simplified Tree View", check(self.tree.view.simplified)),
                    Some(Message::Tree(super::TreeMsg::Simplified(
                        !self.tree.view.simplified,
                    ))),
                    "",
                ),
                {
                    let (label, on, why) = self.hide_folder_offer(self.menu_folder());
                    item(&label, on, why)
                },
                {
                    // The folder picked in the rail, else the focused photo's.
                    let folder = self.folder.or_else(|| current.map(|i| self.folder_of[i]));
                    match folder {
                        Some(f) => {
                            let (label, on, why) = self.folder_command(Cmd::LocateOnDisk, f);
                            MenuEntry::Item(label, on, why, None)
                        }
                        None => item("Locate on Disk", None, "Pick a folder first"),
                    }
                },
                sep(),
                item(
                    "Export as HTML Page...",
                    self.html_export_offered()
                        .then_some(Message::HtmlDialog(HtmlDialogMsg::Open)),
                    if self.album_running {
                        "An export is running"
                    } else {
                        "No photos to export"
                    },
                ),
            ],
            MenuId::Picture => vec![
                item(
                    "Edit Picture",
                    current.filter(|_| !in_edit).map(Message::Edit),
                    if in_edit {
                        "The photo is open"
                    } else {
                        no_pick
                    },
                ),
                sep(),
                cmd(Cmd::RotateCw),
                cmd(Cmd::RotateCcw),
                cmd(Cmd::FlipHorizontal),
                cmd(Cmd::FlipVertical),
                sep(),
                item(
                    "Batch Edit",
                    self.batch_edit_offer()
                        .is_ok()
                        .then_some(Message::Menu(Some(MenuId::BatchEdit))),
                    self.batch_edit_offer().err().unwrap_or(""),
                ),
                item(
                    "Auto Red Eye",
                    self.lightbox
                        .as_ref()
                        .is_some_and(|lb| lb.base.is_some() && lb.final_frame_editable())
                        .then_some(Message::AutoRedEye),
                    if in_edit {
                        "This photo cannot take red-eye edits"
                    } else {
                        "Open the photo first"
                    },
                ),
                item(
                    "Add to Album...",
                    (!in_edit && !self.targets().is_empty()).then_some(Message::OpenAlbumPicker),
                    if in_edit {
                        "Go back to the library first"
                    } else {
                        no_pick
                    },
                ),
                item(
                    "Batch Rename...",
                    (!in_edit && !self.targets().is_empty())
                        .then_some(Message::BatchRename(super::BatchRenameMsg::Open)),
                    if in_edit {
                        "Go back to the library first"
                    } else {
                        "Select the photos to rename first"
                    },
                ),
                cmd(Cmd::Star),
                cmd(Cmd::Hold),
                item(
                    if self.hidden_on() { "Unhide" } else { "Hide" },
                    current.map(|_| Message::ToggleHidden),
                    no_pick,
                ),
                item(
                    "Picture Properties...",
                    current.map(|_| Message::Properties(self.props.is_none())),
                    no_pick,
                ),
            ],
            MenuId::BatchEdit => {
                let why = self.batch_edit_offer().err().unwrap_or("");
                let on = self.batch_edit_offer().is_ok();
                let run = |label: &str, cmd: BatchCmd| {
                    item(
                        label,
                        on.then_some(Message::BatchEdit(BatchEditMsg::Run(cmd))),
                        why,
                    )
                };
                vec![
                    run("Rotate Clockwise", BatchCmd::RotateCw),
                    run("Rotate Counter-Clockwise", BatchCmd::RotateCcw),
                    sep(),
                    run("Auto Contrast", BatchCmd::AutoContrast),
                    run("Auto Color", BatchCmd::AutoColor),
                    run("I'm Feeling Lucky", BatchCmd::Lucky),
                    sep(),
                    run("Sepia", BatchCmd::Effect("Sepia")),
                    run("Sharpen", BatchCmd::Effect("Sharpen")),
                    run("Warmify", BatchCmd::Effect("Warmify")),
                    run("Film Grain", BatchCmd::Effect("Film Grain")),
                    run("B&W", BatchCmd::Effect("B&W")),
                    sep(),
                    run("Auto Red Eye", BatchCmd::AutoRedEye),
                    sep(),
                    item(
                        "Rename...",
                        on.then_some(Message::BatchRename(super::BatchRenameMsg::Open)),
                        why,
                    ),
                    sep(),
                    item(
                        "Undo All Edits...",
                        on.then_some(Message::BatchEdit(BatchEditMsg::Ask)),
                        why,
                    ),
                ]
            }
            MenuId::Create => vec![
                {
                    let (on, why) = self.collage_offer();
                    item("Picture Collage...", on, why)
                },
                {
                    let (on, why) = self.poster_offer();
                    item("Make a Poster...", on, why)
                },
                {
                    let (on, why) = self.desktop_offer();
                    item("Set as Desktop", on, why)
                },
            ],
            MenuId::Tools => vec![
                {
                    let (on, why) = self.screenshot_offer();
                    item("Take Screenshot", on, why)
                },
                item(
                    "Screenshot Settings...",
                    crate::screenshot::SUPPORTED.then_some(Message::Panel(true)),
                    crate::screenshot::MAC_ONLY,
                ),
                sep(),
                item(
                    "Folder Manager...",
                    self.config
                        .library
                        .as_ref()
                        .map(|_| Message::FolderManager(true)),
                    "No persisted library is open",
                ),
                {
                    let (label, on, why) = self.output_jobs_offer();
                    item(&label, on, why)
                },
                sep(),
                item(
                    "Adjust Date and Time...",
                    current.map(|_| Message::AdjustDate),
                    no_pick,
                ),
                sep(),
                cmd(Cmd::Performance),
                item(
                    "Configure Buttons...",
                    Some(Message::PanelAt(super::PanelRow::Labels)),
                    "",
                ),
            ],
            MenuId::Help => vec![
                item("Keyboard Shortcuts", Some(Message::Shortcuts(true)), ""),
                {
                    let (on, why) = self.error_log_entry();
                    item("Show the Error Log", on, why)
                },
                sep(),
                item(
                    "Check for Updates...",
                    Some(Message::Update(crate::update::UpdateMsg::Check {
                        manual: true,
                    })),
                    "",
                ),
                sep(),
                item("About fotella", Some(Message::About(true)), ""),
            ],
            MenuId::Settings => vec![
                item(
                    &format!("{}Show Button Labels", check(self.prefs.labels)),
                    Some(Message::Labels(!self.prefs.labels)),
                    "",
                ),
                item(
                    &format!(
                        "{}Show File Names Under Thumbnails",
                        check(self.prefs.caption_mode == CaptionMode::Filename)
                    ),
                    Some(Message::Captions(
                        self.prefs.caption_mode != CaptionMode::Filename,
                    )),
                    "",
                ),
                sep(),
                cmd(Cmd::Performance),
            ],
        }
    }

    /// An item the command table owns: its label, state and shortcut come
    /// from the table, so the key runs what the item runs, on the menu bar
    /// and in a right-click menu alike.
    pub(super) fn cmd_entry(&self, id: Cmd) -> MenuEntry {
        let (label, on, why) = self.command(id);
        MenuEntry::Item(label, on, why, command_row(id).keys.first().copied())
    }

    /// Where a right-click menu's top left goes: at the pointer, moved left
    /// and up as far as it must to stay inside the window.
    pub(super) fn context_origin(&self, menu: MenuId) -> (f32, f32) {
        let m = self.m();
        let h: f32 = self
            .menu_entries(menu)
            .iter()
            .map(|e| match e {
                MenuEntry::Item(..) => m.row_h,
                MenuEntry::Sep => m.pad + m.hairline,
            })
            .sum::<f32>()
            + m.hairline * 4.0;
        let at = self.context_at;
        (
            at.x.min(self.window.width - m.menu_list_w).max(0.0),
            at.y.min(self.window.height - h).max(0.0),
        )
    }

    fn menu_list(&self, menu: MenuId) -> Element<'_, Message> {
        let items = self
            .menu_entries(menu)
            .into_iter()
            .enumerate()
            .map(|(i, entry)| match entry {
                MenuEntry::Item(label, on, why, keys) => {
                    // The Take Screenshot item shows the user's own hotkey,
                    // which the static shortcut table cannot hold.
                    let keys = match keys {
                        Some(k) => k.text(),
                        None if label == "Take Screenshot" => {
                            self.shots.menu_shortcut().unwrap_or_default()
                        }
                        None => String::new(),
                    };
                    self.item(&label, keys, on, why, self.menu_cursor == Some(i))
                }
                MenuEntry::Sep => self.separator(),
            });
        let m = self.m();
        // The menu fits the window: a short window scrolls it.
        let max_h = (self.window.height - m.menu_h - m.gutter).max(m.row_h * 4.0);
        container(scrollable(column(items).spacing(0)).height(Length::Shrink))
            .width(m.menu_list_w)
            .max_height(max_h)
            .padding(m.hairline * 2.0)
            .style(theme::popup)
            .into()
    }

    /// Cleaned-up Classic Picasa library toolbar: removes the HIG-violating
    /// trailing gear icon and duplicate top-toolbar Info button while keeping
    /// classic Picasa rhythm, responsive 960px clamping, and 2px focus rings.
    fn toolbar(&self) -> Element<'_, Message> {
        let m = self.m();
        let views = row![
            self.toggle_icon_focused(
                Glyph::Flat,
                !self.tree.on,
                self.shell_focus == Some(super::ShellFocus::FlatView),
                Message::Tree(super::TreeMsg::Mode(false)),
                "Flat List: every folder in one list",
            ),
            self.toggle_icon_focused(
                Glyph::Tree,
                self.tree.on,
                self.shell_focus == Some(super::ShellFocus::TreeView),
                Message::Tree(super::TreeMsg::Mode(true)),
                "Tree View: folders nested under their parents",
            ),
        ]
        .spacing(0);
        let filters = column![
            text("Filters")
                .size(m.text.small * 0.9)
                .color(theme::tokens().faint),
            row![
                self.toggle_icon_focused(
                    Glyph::Star,
                    self.meta_filter.starred_only,
                    self.shell_focus == Some(super::ShellFocus::StarFilter),
                    Message::StarredOnly(!self.meta_filter.starred_only),
                    "Show starred photos only",
                ),
                self.duplicate_chip(),
                match self.date_slider(m.icon * 5.0) {
                    Some((slider, tip)) => self.hint(slider, tip, Position::Bottom),
                    None => self.hint(
                        column![
                            off_slider(0.0, m.icon * 5.0, m),
                            text("Date Range")
                                .size(m.text.small * 0.85)
                                .color(theme::tokens().faint),
                        ]
                        .align_x(Alignment::Center),
                        self.date.off.clone().unwrap_or_else(|| {
                            format!(
                                "Filter photos by date range ({})",
                                super::date_view::NO_DATED_PHOTOS
                            )
                        }),
                        Position::Bottom,
                    ),
                },
            ]
            .spacing(m.hairline * 2.0)
            .align_y(Alignment::Center),
        ]
        .spacing(0)
        .align_x(Alignment::Center);
        let mut search_row = row![
            self.hint(
                icon(Glyph::Zoom, m.icon, false),
                "Search matches file names, captions, keywords and album titles",
                Position::Bottom
            ),
            text_input("Search photos...", &self.search)
                .id(SEARCH_ID)
                .on_input(Message::Search)
                .size(m.text.body)
                .padding([m.pad * 0.5, m.pad]),
        ]
        .spacing(m.pad * 0.75)
        .align_y(Alignment::Center);
        if !self.search.is_empty() {
            search_row = search_row.push(
                self.hint(
                    button(text("\u{00d7}").size(m.text.body))
                        .padding([m.pad * 0.25, m.pad * 0.75])
                        .style(theme::tool)
                        .on_press(Message::Search(String::new())),
                    "Clear search",
                    Position::Bottom,
                ),
            );
        }
        let search = container(search_row).width(Length::FillPortion(4));
        let sort_picker = self.hint(
            column![
                text("Sort").size(m.text.small).color(theme::tokens().faint),
                pick_list(
                    &PhotoSort::ALL[..],
                    Some(self.photo_sort),
                    Message::PhotoSort
                )
                .text_size(m.text.small)
                .padding([m.pad * 0.25, m.pad]),
            ]
            .spacing(0)
            .align_x(Alignment::Start),
            "Sort displayed photos within each folder",
            Position::Bottom,
        );
        let gap = if self.prefs.labels && self.window.width < 1160.0 {
            m.pad * 0.5
        } else {
            m.pad
        };
        let bar = row![
            self.icon_button_focused(
                Glyph::Import,
                self.config
                    .library
                    .is_some()
                    .then_some(Message::GuidedImport(true)),
                self.shell_focus == Some(super::ShellFocus::Import),
                if self.config.library.is_some() {
                    "Import photos from a card or folder (File > Import From...)"
                } else {
                    "Import needs a persisted library"
                }
            ),
            self.icon_button_focused(
                Glyph::AddToAlbum,
                (!self.targets().is_empty()).then_some(Message::OpenAlbumPicker),
                self.shell_focus == Some(super::ShellFocus::AddToAlbum),
                "Select or hold a photo first"
            ),
            views,
            space().width(Length::FillPortion(1)),
            filters,
            space().width(gap),
            sort_picker,
            space().width(gap),
            search,
        ]
        .spacing(gap)
        .padding([0.0, m.gutter])
        .height(m.toolbar_h)
        .align_y(Alignment::Center);
        band(bar, theme::inactive_tint(theme::tokens().toolbar))
    }

    /// Opt-in Darkroom Gallery top command strip (Concept B): 3 disciplined
    /// Operate groups (<= 4 choices each), translucent `chrome_surface(...)`
    /// band swapping to opaque under Reduced Transparency, centered focal search.
    fn darkroom_toolbar(&self) -> Element<'_, Message> {
        let m = self.m();
        let leading = row![
            self.hint(
                button(
                    text(if self.sidebar_open {
                        "\u{25e7}"
                    } else {
                        "\u{25a1}"
                    })
                    .size(m.text.body)
                )
                .padding([m.pad * 0.4, m.pad * 0.8])
                .style(if self.sidebar_open {
                    theme::tool_on
                } else {
                    theme::tool
                })
                .on_press(Message::ToggleSidebar),
                "Toggle Sidebar",
                Position::Bottom,
            ),
            self.icon_button_focused(
                Glyph::Import,
                self.config
                    .library
                    .is_some()
                    .then_some(Message::GuidedImport(true)),
                self.shell_focus == Some(super::ShellFocus::Import),
                if self.config.library.is_some() {
                    "Import photos from a card or folder"
                } else {
                    "Import needs a persisted library"
                },
            ),
            self.icon_button_focused(
                Glyph::AddToAlbum,
                (!self.targets().is_empty()).then_some(Message::OpenAlbumPicker),
                self.shell_focus == Some(super::ShellFocus::AddToAlbum),
                "Select or hold a photo first",
            ),
            container(
                row![
                    button(text("Flat").size(m.text.small))
                        .padding([m.pad * 0.25, m.pad * 0.75])
                        .style(theme::segmented(
                            !self.tree.on,
                            self.shell_focus == Some(super::ShellFocus::FlatView)
                        ))
                        .on_press(Message::Tree(super::TreeMsg::Mode(false))),
                    button(text("Tree").size(m.text.small))
                        .padding([m.pad * 0.25, m.pad * 0.75])
                        .style(theme::segmented(
                            self.tree.on,
                            self.shell_focus == Some(super::ShellFocus::TreeView)
                        ))
                        .on_press(Message::Tree(super::TreeMsg::Mode(true))),
                ]
                .spacing(2)
            )
            .padding(2)
            .style(theme::card),
        ]
        .spacing(m.pad * 0.75)
        .align_y(Alignment::Center);

        let mut search_row = row![
            icon(Glyph::Zoom, m.icon, false),
            text_input("Search photos, captions, tags...", &self.search)
                .id(SEARCH_ID)
                .on_input(Message::Search)
                .size(m.text.body)
                .padding([m.pad * 0.4, m.pad]),
        ]
        .spacing(m.pad * 0.75)
        .align_y(Alignment::Center);
        if !self.search.is_empty() {
            search_row = search_row.push(
                button(text("\u{00d7}").size(m.text.body))
                    .padding([m.pad * 0.2, m.pad * 0.6])
                    .style(theme::tool)
                    .on_press(Message::Search(String::new())),
            );
        }
        let center_search = container(search_row).width(Length::FillPortion(4));

        let trailing = row![
            self.toggle_icon_focused(
                Glyph::Star,
                self.meta_filter.starred_only,
                self.shell_focus == Some(super::ShellFocus::StarFilter),
                Message::StarredOnly(!self.meta_filter.starred_only),
                "Show starred photos only",
            ),
            self.duplicate_chip(),
            self.hint(
                pick_list(
                    &PhotoSort::ALL[..],
                    Some(self.photo_sort),
                    Message::PhotoSort
                )
                .text_size(m.text.small)
                .padding([m.pad * 0.3, m.pad]),
                "Sort displayed photos",
                Position::Bottom,
            ),
            match self.current() {
                Some(_) => self.toggle_icon_focused(
                    Glyph::Info,
                    self.props.is_some(),
                    self.shell_focus == Some(super::ShellFocus::Inspector),
                    Message::Properties(self.props.is_none()),
                    "Inspector: show or hide photo details",
                ),
                None if self.props.is_some() => self.toggle_icon_focused(
                    Glyph::Info,
                    true,
                    self.shell_focus == Some(super::ShellFocus::Inspector),
                    Message::Properties(false),
                    "Inspector: hide photo details",
                ),
                None => self.icon_button_focused(
                    Glyph::Info,
                    None,
                    self.shell_focus == Some(super::ShellFocus::Inspector),
                    "Select a photo first",
                ),
            },
        ]
        .spacing(m.pad * 0.75)
        .align_y(Alignment::Center);

        let bar = row![
            leading,
            space().width(Length::FillPortion(1)),
            center_search,
            space().width(Length::FillPortion(1)),
            trailing,
        ]
        .spacing(m.pad)
        .padding([0.0, m.gutter * 1.25])
        .height(44.0)
        .align_y(Alignment::Center);

        container(bar)
            .width(Length::Fill)
            .style(theme::chrome_fill(theme::tokens().toolbar))
            .into()
    }

    fn body(&self) -> Element<'_, Message> {
        let m = self.m();
        let mut r = row![].height(Length::Fill);
        if self.sidebar_open {
            let divider = mouse_area(
                row![
                    container(space().width(m.pad * 0.6).height(Length::Fill))
                        .style(theme::fill(theme::tokens().rail)),
                    container(space().width(m.hairline).height(Length::Fill))
                        .style(theme::fill(theme::tokens().rule)),
                ]
                .height(Length::Fill),
            )
            .on_press(Message::ResizeStart)
            .interaction(mouse::Interaction::ResizingHorizontally);
            let rail_w = self.effective_rail_width();
            r = r
                .push(
                    container(self.left_panel())
                        .width(rail_w)
                        .height(Length::Fill)
                        .padding(if theme::is_modern() {
                            iced::Padding {
                                top: m.pad,
                                right: m.pad,
                                bottom: m.pad,
                                left: m.pad,
                            }
                        } else {
                            iced::Padding::ZERO
                        })
                        .style(theme::fill(theme::tokens().rail)),
                )
                .push(divider);
        }
        r = r.push(self.grid_area());
        if let Some(p) = &self.props {
            r = r.push(self.inspector_drawer(p));
        }
        r.into()
    }

    /// Per `library-left-panel.png`: a `Folders (N)` header over a flat list
    /// of `name (count)` rows, newest first, each led by its folder icon as
    /// `library-full.png` shows. Albums, People and Places follow beneath, at
    /// zero, with the reason. A name too long for the rail is cut with an
    /// ellipsis and shown whole on hover.
    fn effective_rail_width(&self) -> f32 {
        let m = self.m();
        if theme::is_modern() && self.panel_w.is_none() {
            220.0_f32.clamp(m.rail_min, m.rail_max)
        } else {
            self.rail_width()
        }
    }

    fn left_panel(&self) -> Element<'_, Message> {
        let m = self.m();
        let folder_icon = (m.row_h * 0.7).round();
        let room =
            (self.effective_rail_width() - 2.0 * m.gutter - folder_icon - m.pad - m.gutter * 1.5)
                .max(m.text.body * 3.0);
        let modern = theme::is_modern();
        let header = |label: String, on: Option<Message>| {
            let text_label = if modern {
                text(label.to_uppercase())
                    .size(m.text.small)
                    .color(theme::tokens().faint)
            } else {
                text(label)
                    .size(m.text.header)
                    .color(theme::tokens().rail_text)
            };
            button(text_label)
                .width(Length::Fill)
                .height(m.row_h)
                .padding([0.0, m.gutter * 0.5])
                .style(move |_, _| {
                    if modern {
                        button::Style::default()
                    } else {
                        button::Style {
                            background: Some(theme::tokens().rail_header.into()),
                            border: iced::Border {
                                color: theme::tokens().rail_header_shade,
                                width: 1.0,
                                radius: 0.0.into(),
                            },
                            ..button::Style::default()
                        }
                    }
                })
                .on_press_maybe(on)
        };
        let arrow = if self.collapsed[0] {
            "\u{25b8}"
        } else {
            "\u{25be}"
        };
        let mut col = column![header(
            format!(
                "{arrow} Folders ({})",
                (0..self.folders.len())
                    .filter(|&f| self.folder_listed(f))
                    .count()
            ),
            Some(Message::Collapse(0))
        )]
        .spacing(0);
        if !self.collapsed[0] && self.tree.on {
            col = self.tree_rail(col);
        } else if !self.collapsed[0] {
            for f in self.rail_order() {
                let folder = &self.folders[f];
                // The count always shows; only the name is cut to make room.
                let display_name = self.folder_display_name(f);
                let count = format!(" ({})", self.folder_size(f));
                let full = format!("{display_name}{count}");
                let cut = Metrics::middle_ellipsize(
                    &display_name,
                    (room - Metrics::text_width(&count, m.text.body)).max(m.text.body * 2.0),
                    m.text.body,
                )
                .map(|name| format!("{name}{count}"));
                let row_button = button(
                    container(
                        row![
                            icon(Glyph::Folder, folder_icon, false),
                            text(cut.unwrap_or(full))
                                .size(m.text.body)
                                .wrapping(text::Wrapping::None),
                        ]
                        .spacing(m.pad)
                        .align_y(Alignment::Center),
                    )
                    .height(Length::Fill)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .height(m.row_h)
                .padding([0.0, m.gutter])
                .style(theme::rail_row_focused(
                    self.folder == Some(f),
                    self.shell_focus == Some(super::ShellFocus::RailFolder(f)),
                ))
                .on_press(Message::PickFolder(Some(f)));
                // A right press opens the folder's menu; the left press is
                // the button's.
                let row_button = mouse_area(row_button).on_right_press(Message::RailContext(f));
                let tip = if folder.path.as_os_str().is_empty() {
                    folder.name.clone()
                } else {
                    folder.path.display().to_string()
                };
                col = col.push(self.hint(row_button, tip, Position::Right));
            }
        }
        let arrow = if self.collapsed[1] {
            "\u{25b8}"
        } else {
            "\u{25be}"
        };
        col = col.push(header(
            format!("{arrow} Albums ({})", self.albums.len()),
            Some(Message::Collapse(1)),
        ));
        if !self.collapsed[1] {
            for r in self.album_rows() {
                col = col.push(r);
            }
        }
        scrollable(col)
            .height(Length::Fill)
            .on_scroll(|v| Message::RailScrolled(v.absolute_offset().y))
            .into()
    }

    /// How the grid draws its folder headers, labels included. The
    /// scrollable's padding is the gutter, so the folder icon and the first
    /// thumbnail column share it; the header is inset by 0.
    pub(super) fn grid_header_style(&self) -> HeaderStyle {
        HeaderStyle {
            gutter: 0.0,
            ..HeaderStyle::new(self.m(), self.prefs.labels)
        }
    }

    fn grid_area(&self) -> Element<'_, Message> {
        let m = self.m();
        let mut area = column![];
        let chips = self.active_filter_chips();
        if !chips.is_empty() {
            let mut chip_row = row![].spacing(m.pad);
            for (label, clear_msg, tip) in chips {
                let chip = self.hint(
                    button(text(format!("{label} \u{d7}")).size(m.text.small))
                        .padding([m.pad * 0.25, m.pad])
                        .style(theme::tool_on)
                        .on_press(clear_msg),
                    tip,
                    Position::Bottom,
                );
                chip_row = chip_row.push(chip);
            }
            area = area.push(
                container(
                    row![
                        container(chip_row.wrap()).width(Length::Fill),
                        row![
                            text(self.library_count_line())
                                .size(m.text.small)
                                .color(theme::tokens().faint),
                            button(text("Clear All").size(m.text.small))
                                .padding([m.pad * 0.25, m.pad])
                                .style(theme::raised)
                                .on_press(Message::ClearFilters),
                        ]
                        .spacing(m.pad)
                        .align_y(Alignment::Center),
                    ]
                    .spacing(m.pad * 1.5)
                    .align_y(Alignment::Center),
                )
                .padding([m.pad * 0.5, m.gutter])
                .width(Length::Fill)
                .style(theme::fill(theme::tokens().toolbar)),
            );
        }
        let grid: Element<'_, Message> = if let Some((say, action, on, why)) = self.empty_state() {
            let label = if on.is_some() {
                action.to_owned()
            } else {
                format!("{action} ({why})")
            };
            container(
                column![
                    text(say).size(m.text.body),
                    button(text(label).size(m.text.body))
                        .style(theme::raised)
                        .padding([m.pad * 0.25, m.pad])
                        .on_press_maybe(on),
                ]
                .spacing(m.pad * 2.0)
                .align_x(Alignment::Center),
            )
            .center(Length::Fill)
            .style(theme::fill(theme::tokens().canvas))
            .into()
        } else {
            let style = self.grid_header_style();
            let active = self
                .folder
                .and_then(|f| self.sections.iter().position(|&(s, _)| s == f));
            scrollable(
                container(
                    PhotoGrid::new(self.layout(), self)
                        .style(style)
                        .active(active)
                        .selected(self.selected.and_then(|i| self.pos_of(i)))
                        .on_press(Message::Press)
                        .on_visible(Message::Visible),
                )
                .padding([0.0, m.gutter]),
            )
            .id(GRID_ID)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|t, s| {
                let mut st = scrollable::default(t, s);
                st.container = st.container.background(theme::tokens().canvas);
                st
            })
            .into()
        };
        area.push(grid)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    /// The facts strip's text: `Folder > file`, date, pixel size, file size,
    /// and the photo's place among those shown. Facts not read yet are left
    /// out rather than guessed.
    pub(super) fn facts_line(&self) -> String {
        let Some(i) = self.current() else {
            return format!(
                "{}, {} thumbnails ready, {} failed",
                self.library_count_line(),
                self.ready,
                self.failed
            );
        };
        let mut parts = vec![format!(
            "{} > {}",
            self.folders[self.folder_of[i]].name,
            file_name(&self.config.entries[i].path)
        )];
        // WI-34: a photo the loader refuses outright says why on its row.
        parts.extend(self.config.loader.refusal(&self.config.entries[i].path));
        if let Some((_, f)) = self.facts.as_ref().filter(|(f, _)| *f == i) {
            parts.extend(f.modified.map(|m| date_label(Some(m))));
            parts.extend(f.info.dimensions.map(|(w, h)| format!("{w}x{h} pixels")));
            parts.extend(f.bytes.map(size_label));
        }
        if let Some(p) = self.pos_of(i) {
            parts.push(format!("({} of {})", p + 1, self.shown.len()));
        }
        if self.lightbox.is_none() && self.several() {
            parts.push(format!("{} selected", photos(self.selection.len())));
        }
        parts.join("     ")
    }

    /// The left edge the status bar's text lines up on: the first thumbnail
    /// column in the library, the photo stage in the Edit screen.
    pub(super) fn content_x(&self) -> f32 {
        let m = self.m();
        match self.lightbox {
            Some(_) => m.side_w + m.hairline + m.gutter,
            None => self.rail_width() + m.pad * 0.6 + m.hairline + m.gutter,
        }
    }

    /// Per `library-photo-tray.png` and `edit-caption.png`: the blue facts
    /// strip, then the selection tray on the left, the star, rotate and
    /// output buttons in the middle, and the zoom slider and the people,
    /// places, tags and info buttons on the right.
    pub(super) fn status_bar(&self) -> Element<'_, Message> {
        let m = self.m();
        let in_edit = self.lightbox.is_some();
        let marked = self.strip.iter().filter(|&&s| s).count();
        let metadata = match (self.keep_metadata, marked) {
            (false, _) => "exports strip metadata, keep colour profile".to_owned(),
            (true, 0) => "exports keep metadata".to_owned(),
            (true, n) => format!("{n} marked STRIP, colour profile kept"),
        };
        let action = self
            .lightbox
            .as_ref()
            .map_or(self.status.as_str(), |lb| lb.status.as_str());
        let notes: Vec<&str> = [
            self.album_status.as_str(),
            self.conflict_status.as_str(),
            action,
            metadata.as_str(),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();
        let notes = notes.join("  |  ");
        // The facts get the room left of the notes; whichever is too long is
        // cut, and shown whole on hover.
        let left = self.content_x();
        let width = self.window.width - left - m.gutter;
        let notes_w = Metrics::text_width(&notes, m.text.small).min(width * 0.45);
        let facts = self.facts_line();
        let strip = container(
            row![
                space().width(left - m.gutter),
                self.fitted(
                    facts,
                    width - notes_w - m.gutter * 2.0,
                    m.text.small,
                    theme::tokens().strip_text
                ),
                space().width(Length::Fill),
                self.fitted(notes, notes_w, m.text.small, theme::tokens().strip_notes),
            ]
            .spacing(m.gutter)
            .padding([0.0, m.gutter])
            .height(m.strip_h)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .style(theme::fill(theme::tokens().strip));

        let tray = self.tray();
        let thumbs: Element<'_, Message> = if tray.is_empty() {
            space().width(m.tray_thumb).height(m.tray_thumb).into()
        } else {
            scrollable(row(tray.iter().map(|&i| self.tray_thumb(i))).spacing(m.pad))
                .direction(scrollable::Direction::Horizontal(
                    scrollable::Scrollbar::new().width(3).scroller_width(3),
                ))
                .height(m.tray_thumb + 6.0)
                .into()
        };
        let label = if self.held.is_empty() {
            "Selection".to_owned()
        } else {
            format!("Selection, {} held", self.held.len())
        };
        let can_hold = self.selected_set().iter().any(|i| !self.held.contains(i));
        let tray_box = container(
            row![
                thumbs,
                container(
                    text(label)
                        .size(m.text.body)
                        .color(theme::tokens().tray_label)
                )
                .center_x(Length::Fill),
                column![
                    self.icon_button(
                        Glyph::Hold,
                        can_hold.then_some(Message::Hold),
                        "Select a photo that is not already held"
                    ),
                    self.icon_button(
                        Glyph::Clear,
                        (!self.held.is_empty()).then_some(Message::ClearTray),
                        "Nothing is held"
                    ),
                    self.icon_button(
                        Glyph::Album,
                        self.album.is_some().then_some(Message::EditAlbum),
                        NO_ALBUM
                    ),
                ]
                .spacing(0)
                .align_x(Alignment::End),
            ]
            .spacing(m.pad * 2.0)
            .padding([0.0, m.gutter])
            .align_y(Alignment::Center),
        )
        .width((self.window.width * TRAY_SHARE).max(m.tray_thumb * 5.0))
        .height(Length::Fill)
        .align_y(Alignment::Center)
        .style(theme::fill(theme::tokens().tray));

        let single_rotate_why = if in_edit {
            "Editing is off for this photo"
        } else {
            "Select a photo first"
        };
        let (rot_left, rot_left_why) = self.rotate_action(RotateDir::Left, single_rotate_why);
        let (rot_right, rot_right_why) = self.rotate_action(RotateDir::Right, single_rotate_why);
        let (export, export_why) = if in_edit {
            let lb = self.lightbox.as_ref();
            let ready = lb.is_some_and(|lb| !lb.exporting && lb.base.is_some() && lb.stack.is_ok());
            (
                ready.then_some(Message::Export),
                "The photo is still opening, exporting, or not editable",
            )
        } else {
            (
                (!self.album_running && !tray.is_empty()).then_some(Message::ExportTray),
                if self.album_running {
                    "An export is running"
                } else {
                    "Select or hold a photo first"
                },
            )
        };
        let (export_dialog, export_dialog_why) = if in_edit {
            let ready = self
                .lightbox
                .as_ref()
                .is_some_and(|lb| !lb.exporting && lb.base.is_some() && lb.stack.is_ok());
            (
                (ready && !self.album_running)
                    .then_some(Message::ExportDialog(ExportDialogMsg::Open)),
                if self.album_running {
                    "An export is running"
                } else {
                    "The photo is still opening, exporting, or not editable"
                },
            )
        } else {
            (
                (!self.album_running && !tray.is_empty())
                    .then_some(Message::ExportDialog(ExportDialogMsg::Open)),
                if self.album_running {
                    "An export is running"
                } else {
                    "Select or hold a photo first"
                },
            )
        };
        let export_enabled = export_dialog.is_some();
        let export_cta = self.hint(
            button(
                container(
                    text("Export...")
                        .size(m.text.body)
                        .wrapping(text::Wrapping::None),
                )
                .center_x(Length::Fill),
            )
            .width(
                (m.icon * 5.5)
                    .max(self.window.width * 0.043)
                    .min(m.icon * 8.0),
            )
            .padding([m.pad * 0.5, m.pad])
            .style(theme::share_focused(
                self.shell_focus == Some(super::ShellFocus::ExportCta),
            ))
            .on_press_maybe(export_dialog),
            if export_enabled {
                "Export selected or held photos to a folder".to_owned()
            } else {
                format!("Export...: {export_dialog_why}")
            },
            Position::Top,
        );
        let actions = column![
            row![
                match self.current() {
                    Some(_) => self.toggle_icon(
                        Glyph::Star,
                        self.star_on(),
                        Message::ToggleStar,
                        "Star or unstar the selected photos",
                    ),
                    None => self.icon_button(Glyph::Star, None, "Select a photo to star it"),
                },
                self.icon_button(Glyph::RotateLeft, rot_left, rot_left_why),
                self.icon_button(Glyph::RotateRight, rot_right, rot_right_why),
            ]
            .spacing(m.hairline),
            row![
                export_cta,
                {
                    let (_, on, why) = self.command(Cmd::Email);
                    self.icon_button(Glyph::Email, on, why)
                },
                {
                    let (_, on, why) = self.command(Cmd::Print);
                    self.icon_button(Glyph::Print, on, why)
                },
                self.icon_button(Glyph::Export, export, export_why),
            ]
            .spacing(m.pad)
            .align_y(Alignment::Center),
        ]
        .spacing(m.pad * 0.5);

        let mut right = row![].spacing(m.pad).align_y(Alignment::Center);
        let (single, single_why) = self.single_view_offer();
        right = right.push(self.labeled_text_tool("\u{25a2}", "Single View", single, single_why));
        if let Some(lb) = &self.lightbox {
            let active = self.active_zoom_preset(lb);
            right = right
                .push(self.labeled_text_tool_toggle(
                    "\u{25a3}",
                    "Fit",
                    active == Some(ScaleMode::Fit),
                    Some(Message::ViewMode(ScaleMode::Fit)),
                    "",
                ))
                .push(self.labeled_text_tool_toggle(
                    "\u{25a9}",
                    "Fill",
                    active == Some(ScaleMode::Fill),
                    Some(Message::ViewMode(ScaleMode::Fill)),
                    "",
                ))
                .push(self.text_tool_toggle(
                    "1:1",
                    "Actual Size",
                    active == Some(ScaleMode::Pixel1To1),
                    Some(Message::ViewMode(ScaleMode::Pixel1To1)),
                    "",
                ));
        }
        let slider_w = m.icon * 6.0;
        let zoom: Element<'_, Message> = if let Some(lb) = &self.lightbox {
            let relative = lb.viewport.relative;
            let readout = self.zoom_readout(lb);
            self.hint(
                row![
                    icon(Glyph::Zoom, m.icon, false),
                    slider(0.0..=1.0, viewport::slider_pos(relative), |t| {
                        Message::ViewRelative(viewport::relative_at(t))
                    })
                    .step(0.01_f32)
                    .width(slider_w),
                    text(readout)
                        .size(m.text.small)
                        .color(theme::tokens().ink)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(m.pad)
                .align_y(Alignment::Center),
                "Zoom: scale the photo about its centre; the wheel zooms about the pointer",
                Position::Top,
            )
        } else {
            self.hint(
                row![
                    icon(Glyph::Zoom, m.icon, false),
                    slider(CELL_MIN..=CELL_MAX, self.cell, Message::Zoom).width(slider_w),
                ]
                .spacing(m.pad)
                .align_y(Alignment::Center),
                "Zoom: thumbnail size",
                Position::Top,
            )
        };
        right = right
            .push(zoom)
            .push(space().width(m.gutter))
            .push(match self.current() {
                Some(_) => self.toggle_icon_focused(
                    Glyph::Info,
                    self.props.is_some(),
                    self.shell_focus == Some(super::ShellFocus::Inspector),
                    Message::Properties(self.props.is_none()),
                    "Inspector: show or hide photo details",
                ),
                None => self.icon_button_focused(
                    Glyph::Info,
                    None,
                    self.shell_focus == Some(super::ShellFocus::Inspector),
                    "Select a photo first",
                ),
            });

        let tray_row = row![
            tray_box,
            container(space().width(m.hairline).height(Length::Fill))
                .style(theme::fill(theme::tokens().rule)),
            container(
                row![actions, space().width(Length::Fill), right]
                    .spacing(m.gutter)
                    .align_y(Alignment::Center)
            )
            .padding([0.0, m.gutter])
            .height(Length::Fill)
            .align_y(Alignment::Center)
            .width(Length::Fill),
        ]
        .height(m.tray_h);
        column![strip, band(tray_row, theme::tokens().tray_actions)].into()
    }

    /// Opt-in Darkroom Gallery compact bottom instrument bar (Concept B):
    /// collapses Picasa's tall double tray into one sleek 46px chrome bar,
    /// expanding a held-photo tray row only when photos are held.
    fn darkroom_status_bar(&self) -> Element<'_, Message> {
        let m = self.m();
        let in_edit = self.lightbox.is_some();
        let tray = self.tray();
        let facts = self.facts_line();
        let facts_w = (self.window.width * 0.44).max(200.0);

        let single_rotate_why = if in_edit {
            "Editing is off for this photo"
        } else {
            "Select a photo first"
        };
        let (rot_left, rot_left_why) = self.rotate_action(RotateDir::Left, single_rotate_why);
        let (rot_right, rot_right_why) = self.rotate_action(RotateDir::Right, single_rotate_why);
        let export_dialog = if in_edit {
            let ready = self
                .lightbox
                .as_ref()
                .is_some_and(|lb| !lb.exporting && lb.base.is_some() && lb.stack.is_ok());
            (ready && !self.album_running).then_some(Message::ExportDialog(ExportDialogMsg::Open))
        } else {
            (!self.album_running && !tray.is_empty())
                .then_some(Message::ExportDialog(ExportDialogMsg::Open))
        };

        let slider_w = m.icon * 5.0;
        let zoom: Element<'_, Message> = if let Some(lb) = &self.lightbox {
            let relative = lb.viewport.relative;
            let readout = self.zoom_readout(lb);
            row![
                icon(Glyph::Zoom, m.icon, false),
                slider(0.0..=1.0, viewport::slider_pos(relative), |t| {
                    Message::ViewRelative(viewport::relative_at(t))
                })
                .step(0.01_f32)
                .width(slider_w),
                text(readout)
                    .size(m.text.small)
                    .color(theme::tokens().ink)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(m.pad * 0.75)
            .align_y(Alignment::Center)
            .into()
        } else {
            row![
                icon(Glyph::Zoom, m.icon, false),
                slider(CELL_MIN..=CELL_MAX, self.cell, Message::Zoom).width(slider_w),
            ]
            .spacing(m.pad * 0.75)
            .align_y(Alignment::Center)
            .into()
        };

        let (single, single_why) = self.single_view_offer();
        let mut mid = row![
            self.labeled_text_tool("\u{25a2}", "Single View", single, single_why),
            zoom,
        ]
        .spacing(m.pad)
        .align_y(Alignment::Center);
        if let Some(lb) = &self.lightbox {
            let active = self.active_zoom_preset(lb);
            mid = mid
                .push(self.labeled_text_tool_toggle(
                    "\u{25a3}",
                    "Fit",
                    active == Some(ScaleMode::Fit),
                    Some(Message::ViewMode(ScaleMode::Fit)),
                    "",
                ))
                .push(self.labeled_text_tool_toggle(
                    "\u{25a9}",
                    "Fill",
                    active == Some(ScaleMode::Fill),
                    Some(Message::ViewMode(ScaleMode::Fill)),
                    "",
                ));
        }

        let actions = row![
            match self.current() {
                Some(_) => self.toggle_icon(
                    Glyph::Star,
                    self.star_on(),
                    Message::ToggleStar,
                    "Star or unstar selected photos",
                ),
                None => self.icon_button(Glyph::Star, None, "Select a photo to star it"),
            },
            self.icon_button(Glyph::RotateLeft, rot_left, rot_left_why),
            self.icon_button(Glyph::RotateRight, rot_right, rot_right_why),
            button(
                text("Export...")
                    .size(m.text.small)
                    .wrapping(text::Wrapping::None),
            )
            .padding([m.pad * 0.45, m.pad * 1.5])
            .style(theme::share_focused(
                self.shell_focus == Some(super::ShellFocus::ExportCta),
            ))
            .on_press_maybe(export_dialog),
        ]
        .spacing(m.pad * 0.75)
        .align_y(Alignment::Center);

        let bar = container(
            row![
                self.fitted(facts, facts_w, m.text.small, theme::tokens().ink),
                space().width(Length::Fill),
                mid,
                space().width(m.gutter),
                actions,
            ]
            .spacing(m.pad)
            .padding([0.0, m.gutter * 1.25])
            .height(46.0)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .style(theme::chrome_fill(theme::tokens().tray_actions));

        if self.held.is_empty() {
            bar.into()
        } else {
            let held_strip = container(
                row![
                    text(format!("Held ({})", self.held.len()))
                        .size(m.text.small)
                        .color(theme::tokens().faint),
                    scrollable(row(self.held.iter().map(|&i| self.tray_thumb(i))).spacing(m.pad))
                        .direction(scrollable::Direction::Horizontal(
                            scrollable::Scrollbar::new().width(3).scroller_width(3),
                        ))
                        .height(m.tray_thumb + 6.0)
                        .width(Length::Fill),
                    button(text("Clear Held").size(m.text.small))
                        .padding([m.pad * 0.25, m.pad])
                        .style(theme::raised)
                        .on_press(Message::ClearTray),
                ]
                .spacing(m.pad)
                .padding([m.pad * 0.5, m.gutter * 1.25])
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .style(theme::fill(theme::tokens().tray));
            column![held_strip, self.rule(), bar].into()
        }
    }

    fn tray_thumb(&self, i: usize) -> Element<'_, Message> {
        let m = self.m();
        let held = self.held.contains(&i);
        let edge = m.tray_thumb;
        let inner: Element<'_, Message> = match &self.slots[i] {
            Slot::Ready(t) => image(t.handle.clone())
                .width(edge)
                .height(edge)
                .content_fit(ContentFit::Contain)
                .filter_method(FilterMethod::Linear)
                .into(),
            _ => space().width(edge).height(edge).into(),
        };
        let clickable = button(inner)
            .padding(0)
            .style(theme::tool)
            .on_press(Message::SelectTrayPhoto(i));
        // Nested corner radius: outer frame radius derives cleanly from control radius.
        let frame_r = theme::control_radius();
        let framed = container(clickable).padding(1).style(move |_| {
            container::Style::default()
                .background(theme::tokens().tray)
                .border(iced::Border {
                    color: if held {
                        theme::tokens().held
                    } else {
                        theme::tokens().rule
                    },
                    width: if held { 2.0 } else { 1.0 },
                    radius: frame_r.into(),
                })
        });
        if held {
            let unhold = self.hint(
                button(text("\u{00d7}").size(m.text.small * 0.85))
                    .padding([0.0, 3.0])
                    .style(theme::raised)
                    .on_press(Message::Unhold(i)),
                "Remove from Hold Tray",
                Position::Top,
            );
            stack![
                framed,
                container(unhold)
                    .width(Length::Fill)
                    .align_x(Alignment::End),
            ]
            .into()
        } else {
            framed.into()
        }
    }

    /// `content` with `why` in a box on hover.
    pub(super) fn hint<'a>(
        &self,
        content: impl Into<Element<'a, Message>>,
        why: impl Into<String>,
        at: Position,
    ) -> Element<'a, Message> {
        let m = self.m();
        let tip = container(
            text(why.into())
                .size(m.text.small)
                .color(theme::tokens().ink),
        )
        .padding([m.pad * 0.5, m.pad])
        .max_width(m.text.small * 30.0)
        .style(theme::popup);
        tooltip(content, tip, at).gap(4).into()
    }

    /// An icon, and its name beside it when labels are on.
    pub(super) fn glyph_label<'a>(&self, g: Glyph, dim: bool) -> Element<'a, Message> {
        let m = self.m();
        let colour = if g == Glyph::Share {
            theme::tokens().on_accent
        } else if dim {
            theme::tokens().disabled
        } else {
            theme::tokens().ink
        };
        if self.prefs.labels {
            row![
                icon(g, m.icon, dim),
                text(g.name())
                    .size(m.text.small)
                    .color(colour)
                    .wrapping(text::Wrapping::None)
            ]
            .spacing(m.pad * 0.75)
            .align_y(Alignment::Center)
            .into()
        } else {
            icon(g, m.icon, dim).into()
        }
    }

    /// An icon button: enabled with a message and its name on hover, or
    /// drawn dimmed with its name and why it is disabled.
    pub(super) fn icon_button<'a>(
        &self,
        g: Glyph,
        on: Option<Message>,
        why: &'a str,
    ) -> Element<'a, Message> {
        self.icon_button_focused(g, on, false, why)
    }

    pub(super) fn icon_button_focused<'a>(
        &self,
        g: Glyph,
        on: Option<Message>,
        focused: bool,
        why: &'a str,
    ) -> Element<'a, Message> {
        let m = self.m();
        let enabled = on.is_some();
        let b = button(self.glyph_label(g, !enabled))
            .padding(m.pad * 0.5)
            .style(theme::tool_focused(focused))
            .on_press_maybe(on);
        let tip = if enabled {
            g.name().to_owned()
        } else {
            format!("{}: {why}", g.name())
        };
        self.hint(b, tip, Position::Bottom)
    }

    /// An icon button that toggles, drawn pressed while `on`.
    pub(super) fn toggle_icon<'a>(
        &self,
        g: Glyph,
        on: bool,
        msg: Message,
        tip: &'a str,
    ) -> Element<'a, Message> {
        self.toggle_icon_focused(g, on, false, msg, tip)
    }

    pub(super) fn toggle_icon_focused<'a>(
        &self,
        g: Glyph,
        on: bool,
        focused: bool,
        msg: Message,
        tip: &'a str,
    ) -> Element<'a, Message> {
        let m = self.m();
        let b = button(self.glyph_label(g, false))
            .padding(m.pad * 0.5)
            .style(move |t, s| {
                if on {
                    theme::tool_on_focused(focused)(t, s)
                } else {
                    theme::tool_focused(focused)(t, s)
                }
            })
            .on_press(msg);
        let state = if on { "on" } else { "off" };
        self.hint(
            b,
            format!("{}: {tip} ({state})", g.name()),
            Position::Bottom,
        )
    }

    /// The duplicate chip on the Filters column: carries a compact "Dupes"
    /// label so the double-square glyph is never ambiguous.
    fn duplicate_chip(&self) -> Element<'_, Message> {
        let on = self.dupes_only;
        let tip = if self.dupes.is_none() {
            "Duplicates: no library index, so no duplicates are known".to_owned()
        } else {
            format!(
                "Duplicates: show exact duplicates only ({})",
                if on { "on" } else { "off" }
            )
        };
        let m = self.m();
        let colour = if self.dupes.is_some() {
            theme::tokens().ink
        } else {
            theme::tokens().disabled
        };
        let focused = self.shell_focus == Some(super::ShellFocus::DupesFilter);
        let b = button(
            row![
                text("\u{29c9}").size(m.text.body).color(colour),
                text("Dupes")
                    .size(m.text.small)
                    .color(colour)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(m.pad * 0.4)
            .align_y(Alignment::Center),
        )
        .padding([m.pad * 0.35, m.pad * 0.75])
        .style(move |t, s| {
            if on {
                theme::tool_on_focused(focused)(t, s)
            } else {
                theme::tool_focused(focused)(t, s)
            }
        })
        .on_press_maybe(self.dupes.is_some().then_some(Message::DuplicatesOnly(!on)));
        self.hint(b, tip, Position::Bottom)
    }

    /// Ambiguous glyph control that always displays a compact text label
    /// (`Single View`, `Fit`, `Fill`) alongside the symbol.
    pub(super) fn labeled_text_tool<'a>(
        &self,
        glyph: &'a str,
        name: &'a str,
        on: Option<Message>,
        why: &'a str,
    ) -> Element<'a, Message> {
        self.labeled_text_tool_toggle(glyph, name, false, on, why)
    }

    pub(super) fn labeled_text_tool_toggle<'a>(
        &self,
        glyph: &'a str,
        name: &'a str,
        active: bool,
        on: Option<Message>,
        why: &'a str,
    ) -> Element<'a, Message> {
        let m = self.m();
        let enabled = on.is_some();
        let colour = if enabled {
            theme::tokens().ink
        } else {
            theme::tokens().disabled
        };
        let face = row![
            text(glyph).size(m.text.body).color(colour),
            text(name)
                .size(m.text.small)
                .color(colour)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(m.pad * 0.4)
        .align_y(Alignment::Center);
        let b = button(face)
            .padding([m.pad * 0.35, m.pad * 0.75])
            .style(if active { theme::tool_on } else { theme::tool })
            .on_press_maybe(on);
        self.hint(
            b,
            if enabled {
                if active {
                    format!("{name} (active)")
                } else {
                    name.to_owned()
                }
            } else {
                format!("{name}: {why}")
            },
            Position::Top,
        )
    }

    /// A text-glyph button that highlights with [`theme::tool_on`] while `active`.
    pub(super) fn text_tool_toggle<'a>(
        &self,
        glyph: &'a str,
        name: &'a str,
        active: bool,
        on: Option<Message>,
        why: &'a str,
    ) -> Element<'a, Message> {
        let m = self.m();
        let enabled = on.is_some();
        let colour = if enabled {
            theme::tokens().ink
        } else {
            theme::tokens().disabled
        };
        let face: Element<'a, Message> = if self.prefs.labels {
            row![
                text(glyph).size(m.text.body).color(colour),
                text(name).size(m.text.small).color(colour)
            ]
            .spacing(m.pad * 0.75)
            .align_y(Alignment::Center)
            .into()
        } else {
            container(text(glyph).size(m.text.body).color(colour))
                .center_x(m.icon)
                .into()
        };
        let b = button(face)
            .padding(m.pad * 0.5)
            .style(if active { theme::tool_on } else { theme::tool })
            .on_press_maybe(on);
        self.hint(
            b,
            if enabled {
                if active {
                    format!("{name} (active)")
                } else {
                    name.to_owned()
                }
            } else {
                format!("{name}: {why}")
            },
            Position::Bottom,
        )
    }

    /// `s` at `size`, cut with an ellipsis to `width` if it must be, with the
    /// whole text on hover when it was cut.
    fn fitted<'a>(&self, s: String, width: f32, size: f32, colour: Color) -> Element<'a, Message> {
        match Metrics::ellipsize(&s, width.max(size * 3.0), size) {
            None => text(s)
                .size(size)
                .color(colour)
                .wrapping(text::Wrapping::None)
                .into(),
            Some(cut) => self.hint(
                text(cut)
                    .size(size)
                    .color(colour)
                    .wrapping(text::Wrapping::None),
                s,
                Position::Top,
            ),
        }
    }

    /// A menu item: picks `on` and closes the menu, or is disabled with `why`.
    /// `lit` is the keyboard highlight, drawn as the pointer's hover is.
    /// One menu row; `keys` is the shortcut column's text, empty for none.
    fn item<'a>(
        &self,
        label: &str,
        keys: String,
        on: Option<Message>,
        why: &'a str,
        lit: bool,
    ) -> Element<'a, Message> {
        let m = self.m();
        let enabled = on.is_some();
        // The label on the left, the shortcut right-aligned in its own
        // column, as the legacy app's menus lay them out. Every item fills the
        // menu's fixed width, so the column lines up down the menu.
        let b = button(
            row![
                text(label.to_owned())
                    .size(m.text.body)
                    .wrapping(text::Wrapping::None),
                space().width(Length::Fill),
                text(keys).size(m.text.body).wrapping(text::Wrapping::None),
            ]
            .spacing(m.gutter),
        )
        .width(Length::Fill)
        .padding([(m.row_h - m.text.body * 1.3) / 2.0, m.gutter])
        .style(move |t, status| {
            theme::menu_item(t, if lit { button::Status::Hovered } else { status })
        })
        .on_press_maybe(on.map(|msg| Message::Pick(Box::new(msg))));
        if enabled {
            b.into()
        } else {
            self.hint(b, why, Position::Right)
        }
    }

    fn separator<'a>(&self) -> Element<'a, Message> {
        let m = self.m();
        container(
            container(space().width(Length::Fill).height(m.hairline))
                .style(theme::fill(theme::tokens().rule_soft)),
        )
        .padding([m.pad * 0.5, m.pad])
        .into()
    }

    /// Floating export completion toast above the status bar, with a clickable
    /// "Show in Finder" action when an output path is available. Only the card
    /// itself is `opaque` so clicks outside pass straight through.
    fn export_toast_layer<'a>(&'a self, toast: &'a super::ExportToast) -> Element<'a, Message> {
        let m = self.m();
        let reveal_label = if cfg!(target_os = "macos") {
            "Show in Finder"
        } else {
            "Show in Folder"
        };
        let mut content = row![text(toast.message.as_str())
            .size(m.text.body)
            .color(theme::tokens().ink),]
        .spacing(m.pad * 1.5)
        .align_y(Alignment::Center);
        if toast.reveal.is_some() {
            content = content.push(
                button(
                    text(reveal_label)
                        .size(m.text.small)
                        .color(theme::tokens().on_accent)
                        .wrapping(text::Wrapping::None),
                )
                .padding([m.pad * 0.4, m.pad * 1.2])
                .style(theme::share)
                .on_press(Message::ToastReveal),
            );
        }
        content = content.push(
            button(
                text("\u{00d7}")
                    .size(m.text.body)
                    .color(theme::tokens().ink),
            )
            .padding([m.pad * 0.2, m.pad * 0.6])
            .style(theme::raised)
            .on_press(Message::ToastDismiss),
        );
        let card = opaque(
            container(content)
                .padding([m.pad * 1.2, m.gutter * 1.2])
                .style(theme::popup),
        );
        let bottom = if self.lightbox.is_some() {
            m.bottom_h() + m.caption_h + m.gutter
        } else {
            m.bottom_h() + m.gutter
        };
        container(card)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(iced::Padding {
                top: m.gutter,
                right: m.gutter,
                bottom,
                left: m.gutter,
            })
            .align_x(iced::alignment::Horizontal::Right)
            .align_y(iced::alignment::Vertical::Bottom)
            .into()
    }
}

/// A file size as the legacy app writes it: `427KB`, or `3.1MB` past a megabyte.
pub(super) fn size_label(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1}MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{}KB", bytes.div_ceil(1024))
    }
}

pub(super) fn band<'a>(
    content: impl Into<Element<'a, Message>>,
    color: Color,
) -> Element<'a, Message> {
    container(content)
        .width(Length::Fill)
        .style(theme::fill(color))
        .into()
}

pub(super) fn check(on: bool) -> &'static str {
    if on {
        "\u{2713}  "
    } else {
        "     "
    }
}

/// A slider drawn disabled: a track and a knob at `at` (0 to 1), no input.
pub(super) fn off_slider<'a>(at: f32, width: f32, m: &Metrics) -> Element<'a, Message> {
    let knob_w = (m.icon * 0.6).round();
    let track = container(space().width(width).height(3)).style(theme::fill(theme::tokens().rule));
    let knob = container(space().width(knob_w).height(m.icon * 0.85)).style(|_| {
        container::Style::default()
            .background(theme::tokens().tray)
            .border(iced::Border {
                color: theme::tokens().rule,
                width: 1.0,
                radius: 2.0.into(),
            })
    });
    stack![
        container(track).height(m.icon).align_y(Alignment::Center),
        container(row![
            space().width((width - knob_w) * at.clamp(0.0, 1.0)),
            knob
        ])
        .height(m.icon)
        .align_y(Alignment::Center),
    ]
    .into()
}

/// The erase confirmation's question (WI-16 point 5): what goes and what
/// stays.
pub(super) fn erase_question(shoot: &str) -> String {
    format!(
        "Erase the verified source files of shoot {shoot} from the card? The imported photos stay in your library. Erased card files cannot be recovered."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_as_legacy_writes_them() {
        assert_eq!(size_label(12 * 1024), "12KB");
        assert_eq!(size_label(437_000), "427KB");
        assert_eq!(size_label(1), "1KB");
        assert_eq!(size_label(3_250_000), "3.1MB");
    }
}
