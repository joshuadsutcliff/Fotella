//! File > Export Picture to Folder... (Picasa's "Export to Folder" dialog).
//!
//! The dialog asks for the export location, the folder name, the image size
//! ("Use original size", or "Resize to" with a slider of long-edge pixel
//! sizes), the image quality ("Automatic" or a number), whether to number the
//! files, and a text watermark. Export writes `<location>/<folder>/` with
//! each photo's edits applied and never replaces a file.
//!
//! Location, size, quality type and the quality number are remembered in the
//! settings file (Picasa keeps the first three in its registry as
//! `DefaultExportPath`, `FileExportSize` and `FileExportQualityType`).
//!
//! Picasa's "Automatic" quality number is unknown; Automatic here is
//! Fotella's fixed 90 ([`fotella_export::JPEG_QUALITY_AUTOMATIC`]). The size
//! slider's steps are Fotella's choice, not measured from Picasa.
//!
//! Numbering follows the tray's order: held photos first, then the selection
//! in library order. Fotella does not record the order the user clicked in.

use std::path::{Path, PathBuf};

use fotella_core::{ExportPrefs, ExportQualityType};
use fotella_export::{ExportOptions, JPEG_QUALITY_AUTOMATIC};
use iced::widget::{
    button, checkbox, column, container, opaque, row, slider, space, text, text_input,
};
use iced::{Alignment, Element, Length, Task};

use super::{file_name, Gallery, Message};
use crate::theme;

/// The long-edge sizes the "Resize to" slider steps through, in pixels.
pub(crate) const EXPORT_SIZES: [u32; 10] = [320, 480, 640, 800, 1024, 1280, 1600, 2048, 2560, 3200];

/// What the dialog's controls send.
#[derive(Debug, Clone)]
pub(crate) enum ExportDialogMsg {
    /// File > Export Picture to Folder...
    Open,
    Location(String),
    ChooseLocation,
    LocationPicked(Option<PathBuf>),
    Folder(String),
    /// "Use original size" (false) or "Resize to" (true).
    Resize(bool),
    /// The slider's step, an index into [`EXPORT_SIZES`].
    Size(usize),
    /// "Automatic" (false) or a numeric quality (true).
    CustomQuality(bool),
    Quality(u8),
    Numbering(bool),
    Watermark(String),
    Export,
    Cancel,
}

/// The open dialog.
#[derive(Debug, Clone)]
pub(super) struct ExportDialog {
    /// The photos to export, in the order they are numbered.
    pub targets: Vec<usize>,
    /// Opened on the Edit screen: the open photo's unsaved stack is exported.
    pub from_edit: bool,
    pub location: String,
    pub folder: String,
    pub resize: bool,
    pub size_step: usize,
    pub custom_quality: bool,
    pub quality: u8,
    pub numbering: bool,
    pub watermark: String,
    pub error: Option<String>,
}

/// The default export location: a `Fotella Exports` folder in the user's
/// pictures folder (Picasa's is `Pictures/Picasa/Exports`).
fn default_location() -> PathBuf {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_default();
    home.join("Pictures").join("Fotella Exports")
}

/// The slider step closest to `pixels`.
fn step_for(pixels: u32) -> usize {
    EXPORT_SIZES
        .iter()
        .enumerate()
        .min_by_key(|(_, s)| s.abs_diff(pixels))
        .map_or(0, |(i, _)| i)
}

impl ExportDialog {
    /// A dialog for `targets`, starting from the remembered choices.
    pub(super) fn new(
        targets: Vec<usize>,
        from_edit: bool,
        prefs: &ExportPrefs,
        folder: String,
    ) -> ExportDialog {
        ExportDialog {
            targets,
            from_edit,
            location: prefs
                .location
                .clone()
                .unwrap_or_else(default_location)
                .display()
                .to_string(),
            folder,
            resize: prefs.size != 0,
            size_step: step_for(if prefs.size == 0 { 1024 } else { prefs.size }),
            custom_quality: prefs.quality_type == ExportQualityType::Custom,
            quality: prefs.quality.clamp(1, 100),
            numbering: false,
            watermark: String::new(),
            error: None,
        }
    }

    /// The choices to remember.
    pub(super) fn prefs(&self) -> ExportPrefs {
        ExportPrefs {
            location: Some(PathBuf::from(self.location.trim()))
                .filter(|p| !p.as_os_str().is_empty()),
            size: if self.resize {
                EXPORT_SIZES[self.size_step]
            } else {
                0
            },
            quality_type: if self.custom_quality {
                ExportQualityType::Custom
            } else {
                ExportQualityType::Automatic
            },
            quality: self.quality,
        }
    }

    /// The options the export runs with.
    pub(super) fn options(&self) -> ExportOptions {
        ExportOptions {
            resize_long_edge: self.resize.then(|| EXPORT_SIZES[self.size_step]),
            jpeg_quality: if self.custom_quality {
                self.quality
            } else {
                JPEG_QUALITY_AUTOMATIC
            },
            watermark: Some(self.watermark.trim().to_owned()).filter(|w| !w.is_empty()),
            numbering: self.numbering,
            folder_name: self.folder.trim().to_owned(),
        }
    }

    /// Why Export must wait, if it must.
    fn problem(&self) -> Option<&'static str> {
        let folder = self.folder.trim();
        if self.location.trim().is_empty() {
            Some("Choose where to export")
        } else if folder.is_empty()
            || folder == "."
            || folder == ".."
            || folder.contains(['/', '\\'])
        {
            Some("Type a folder name, without slashes")
        } else {
            None
        }
    }
}

impl Gallery {
    pub(super) fn export_dialog_update(&mut self, msg: ExportDialogMsg) -> Task<Message> {
        match msg {
            ExportDialogMsg::Open => {
                if self.album_running {
                    return Task::none();
                }
                // An unreleased drag on the open photo belongs in the export.
                self.commit();
                let from_edit = self.lightbox.is_some();
                let targets = match &self.lightbox {
                    Some(lb) => vec![lb.index],
                    None => self.tray(),
                };
                if targets.is_empty() {
                    self.say("Select the photos to export first".into());
                    return Task::none();
                }
                let parents: Vec<Option<&Path>> = targets
                    .iter()
                    .map(|&i| self.config.entries[i].path.parent())
                    .collect();
                let folder = match parents.first().copied().flatten() {
                    Some(p) if parents.iter().all(|q| *q == Some(p)) => {
                        p.file_name().map(|n| n.to_string_lossy().into_owned())
                    }
                    _ => None,
                }
                .unwrap_or_else(|| "Fotella Export".into());
                self.menu = None;
                self.export_dialog = Some(ExportDialog::new(
                    targets,
                    from_edit,
                    &self.export_prefs,
                    folder,
                ));
            }
            ExportDialogMsg::Cancel => self.export_dialog = None,
            ExportDialogMsg::Location(t) => self.export_field(|d| d.location = t),
            ExportDialogMsg::ChooseLocation => {
                let start = self
                    .export_dialog
                    .as_ref()
                    .map(|d| PathBuf::from(d.location.trim()))
                    .filter(|p| !p.as_os_str().is_empty());
                return Task::perform(
                    super::setup_wizard::pick_folder("Choose Export Location", start),
                    |p| Message::ExportDialog(ExportDialogMsg::LocationPicked(p)),
                );
            }
            ExportDialogMsg::LocationPicked(Some(p)) => {
                self.export_field(|d| d.location = p.display().to_string());
            }
            ExportDialogMsg::LocationPicked(None) => {}
            ExportDialogMsg::Folder(t) => self.export_field(|d| d.folder = t),
            ExportDialogMsg::Resize(on) => self.export_field(|d| d.resize = on),
            ExportDialogMsg::Size(i) => {
                self.export_field(|d| d.size_step = i.min(EXPORT_SIZES.len() - 1))
            }
            ExportDialogMsg::CustomQuality(on) => self.export_field(|d| d.custom_quality = on),
            ExportDialogMsg::Quality(q) => self.export_field(|d| d.quality = q.clamp(1, 100)),
            ExportDialogMsg::Numbering(on) => self.export_field(|d| d.numbering = on),
            ExportDialogMsg::Watermark(t) => self.export_field(|d| d.watermark = t),
            ExportDialogMsg::Export => {
                let Some(d) = self.export_dialog.as_mut() else {
                    return Task::none();
                };
                if let Some(why) = d.problem() {
                    d.error = Some(why.into());
                    return Task::none();
                }
                let dialog = self.export_dialog.take().expect("the dialog is open");
                return self.export_folder(dialog);
            }
        }
        Task::none()
    }

    fn export_field(&mut self, f: impl FnOnce(&mut ExportDialog)) {
        if let Some(d) = self.export_dialog.as_mut() {
            f(d);
            d.error = None;
        }
    }

    /// Run the dialog's export on one worker thread and remember the choices.
    fn export_folder(&mut self, dialog: ExportDialog) -> Task<Message> {
        if self.album_running {
            return Task::none();
        }
        self.remember_export_choices(dialog.prefs());
        let plan: Vec<(PathBuf, crate::edit::MetadataChoice)> = dialog
            .targets
            .iter()
            .map(|&i| (self.config.entries[i].path.clone(), self.metadata_for(i)))
            .collect();
        // On the Edit screen the open stack is exported as it is, saved or not.
        let open = if dialog.from_edit {
            self.lightbox.as_ref().and_then(|lb| lb.stack.clone().ok())
        } else {
            None
        };
        let options = dialog.options();
        let location = PathBuf::from(dialog.location.trim());
        self.album_running = true;
        self.album_status = format!(
            "Exporting {} to {}",
            super::photos(plan.len()),
            location.join(&options.folder_name).display()
        );
        let edits = self.config.edits.clone();
        let (tx, rx) = iced::futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(crate::edit::export_to_folder_batch(
                edits.as_ref(),
                &plan,
                open.as_ref(),
                &options,
                &location,
            ));
        });
        Task::perform(rx, move |r| {
            Message::AlbumDone(
                super::Batch::Tray,
                r.unwrap_or_else(|_| {
                    vec![crate::edit::AlbumResult {
                        photo: PathBuf::from("export"),
                        metadata: crate::edit::MetadataChoice::Keep,
                        outcome: Err("export thread died".into()),
                        durability: fotella_core::durable::Durability::Confirmed,
                    }]
                }),
            )
        })
    }

    /// Keep the choices in memory and, except in a scripted or smoke run, in
    /// the settings file now rather than only at exit.
    fn remember_export_choices(&mut self, prefs: ExportPrefs) {
        self.export_prefs = prefs.clone();
        if self.config.smoke || !self.config.edit_script.is_empty() {
            return;
        }
        if let Some(path) = &self.config.prefs_path {
            if let Err(e) = crate::prefs::save_export_prefs(path, &prefs) {
                eprintln!(
                    "export: could not remember the choices in {}: {e}",
                    path.display()
                );
            }
        }
    }

    /// The dialog as a modal layer.
    pub(super) fn export_dialog_panel<'a>(&'a self, d: &'a ExportDialog) -> Element<'a, Message> {
        let m = self.m();
        let msg = Message::ExportDialog;
        let first = d
            .targets
            .first()
            .map(|&i| file_name(&self.config.entries[i].path));
        let title = match (d.targets.len(), first) {
            (1, Some(name)) => format!("Export to Folder: {name}"),
            (n, _) => format!("Export to Folder: {}", super::photos(n)),
        };
        let label = |s: &'static str| {
            text(s)
                .size(m.text.small)
                .width(Length::Fixed(m.icon * 6.0))
        };
        let input = |value: &'a str, on: fn(String) -> ExportDialogMsg| {
            text_input("", value)
                .on_input(move |t| Message::ExportDialog(on(t)))
                .size(m.text.small)
                .width(Length::Fill)
        };
        let seg = |face: &'static str, on: bool, action: ExportDialogMsg| {
            button(text(face).size(m.text.small))
                .padding([m.pad * 0.25, m.pad])
                .style(if on { theme::tool_on } else { theme::raised })
                .on_press(msg(action))
        };
        let size_line = format!("{} px", EXPORT_SIZES[d.size_step]);
        let size_slider: Element<'_, Message> = if d.resize {
            slider(
                0..=(EXPORT_SIZES.len() - 1) as u8,
                d.size_step as u8,
                move |v| msg(ExportDialogMsg::Size(usize::from(v))),
            )
            .width(Length::Fixed(m.icon * 8.0))
            .into()
        } else {
            super::shell::off_slider(
                d.size_step as f32 / (EXPORT_SIZES.len() - 1) as f32,
                m.icon * 8.0,
                m,
            )
        };
        let size = row![
            label("Image size"),
            row![
                seg("Original Size", !d.resize, ExportDialogMsg::Resize(false)),
                seg("Resize to", d.resize, ExportDialogMsg::Resize(true)),
            ]
            .spacing(m.hairline * 2.0),
            size_slider,
            text(if d.resize { size_line } else { String::new() }).size(m.text.small),
        ]
        .spacing(m.pad)
        .align_y(Alignment::Center);
        let quality_slider: Element<'_, Message> = if d.custom_quality {
            slider(1..=100u8, d.quality, move |v| {
                msg(ExportDialogMsg::Quality(v))
            })
            .width(Length::Fixed(m.icon * 8.0))
            .into()
        } else {
            super::shell::off_slider((d.quality.saturating_sub(1)) as f32 / 99.0, m.icon * 8.0, m)
        };
        let quality = row![
            label("Image quality"),
            row![
                seg(
                    "Automatic",
                    !d.custom_quality,
                    ExportDialogMsg::CustomQuality(false)
                ),
                seg(
                    "Custom Quality",
                    d.custom_quality,
                    ExportDialogMsg::CustomQuality(true)
                ),
            ]
            .spacing(m.hairline * 2.0),
            quality_slider,
            text(if d.custom_quality {
                d.quality.to_string()
            } else {
                String::new()
            })
            .size(m.text.small),
        ]
        .spacing(m.pad)
        .align_y(Alignment::Center);
        let mut content = column![
            text(title).size(m.text.title + 4.0),
            row![
                label("Export location"),
                input(&d.location, ExportDialogMsg::Location),
                button(text("Choose...").size(m.text.small))
                    .padding([m.pad * 0.25, m.pad])
                    .style(theme::raised)
                    .on_press(msg(ExportDialogMsg::ChooseLocation)),
            ]
            .spacing(m.pad)
            .align_y(Alignment::Center),
            row![
                label("Folder name"),
                input(&d.folder, ExportDialogMsg::Folder)
            ]
            .spacing(m.pad)
            .align_y(Alignment::Center),
            size,
            quality,
            checkbox(d.numbering)
                .label("Add numbers to the file names (folder-001, folder-002, ...)")
                .on_toggle(move |on| msg(ExportDialogMsg::Numbering(on)))
                .size(m.text.small)
                .text_size(m.text.small),
            row![
                label("Watermark"),
                input(&d.watermark, ExportDialogMsg::Watermark)
            ]
            .spacing(m.pad)
            .align_y(Alignment::Center),
        ]
        .spacing(m.pad);
        if let Some(e) = d.error.as_deref() {
            content = content.push(text(e).size(m.text.small).color(theme::tokens().warn));
        }
        content = content.push(
            row![
                space().width(Length::Fill),
                button(text("Cancel").size(m.text.body))
                    .padding([m.pad * 0.5, m.pad * 2.0])
                    .style(theme::raised)
                    .on_press(msg(ExportDialogMsg::Cancel)),
                button(text("Export").size(m.text.body))
                    .padding([m.pad * 0.5, m.pad * 2.0])
                    .style(theme::share)
                    .on_press_maybe(d.problem().is_none().then(|| msg(ExportDialogMsg::Export))),
            ]
            .spacing(m.pad)
            .align_y(Alignment::Center),
        );
        let max_w = (self.window.width - m.gutter * 4.0).max(280.0);
        let modal_w = (m.icon * 38.0).min(max_w);
        let max_h = (self.window.height - m.menu_h * 2.0).max(280.0);
        opaque(
            container(
                container(iced::widget::scrollable(content).height(Length::Shrink))
                    .padding(m.gutter * 2.0)
                    .style(theme::popup)
                    .width(Length::Fixed(modal_w))
                    .max_width(max_w)
                    .max_height(max_h),
            )
            .center(Length::Fill)
            .style(|_| container::Style::default().background(theme::tokens().scrim)),
        )
    }
}
