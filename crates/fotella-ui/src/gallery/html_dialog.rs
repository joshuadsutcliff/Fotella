//! Folder > Export as HTML Page... (Picasa's "Export as HTML Page").
//!
//! The dialog asks for a page title, an image size (a preset long edge: 320,
//! 480, 640, 800 or 1024; 640 is the default), a template, the export location
//! and a folder name. Export writes a new `<location>/<folder>/` (or
//! `<folder>-2` when that exists) holding `index.html`, `target<N>.html`,
//! `style.css`, `images/` and `thumbnails/`; nothing existing is replaced.
//!
//! Picasa has six HTML templates plus "XML Code"; Fotella has two (a
//! thumbnail grid and a slideshow) and no `.picasa.ini`. The photos are the
//! tray (held plus selected) when it is not empty, else every photo the grid
//! shows, in grid order.

use std::path::{Path, PathBuf};

use fotella_export::html::{HtmlTemplate, DEFAULT_HTML_SIZE, HTML_SIZES};
use iced::widget::{button, column, container, opaque, row, space, text, text_input};
use iced::{Alignment, Element, Length, Task};

use super::{Gallery, Message};
use crate::edit::{HtmlExportRequest, HtmlExported};
use crate::theme;

/// What the dialog's controls send.
#[derive(Debug, Clone)]
pub(crate) enum HtmlDialogMsg {
    /// Folder > Export as HTML Page...
    Open,
    Title(String),
    /// An index into [`HTML_SIZES`].
    Size(usize),
    Template(HtmlTemplate),
    Location(String),
    ChooseLocation,
    LocationPicked(Option<PathBuf>),
    Folder(String),
    Export,
    Cancel,
}

/// The open dialog.
#[derive(Debug, Clone)]
pub(super) struct HtmlDialog {
    /// The photos, in page order.
    pub targets: Vec<usize>,
    pub title: String,
    pub size_step: usize,
    pub template: HtmlTemplate,
    pub location: String,
    pub folder: String,
    pub error: Option<String>,
}

impl HtmlDialog {
    fn request(&self) -> HtmlExportRequest {
        HtmlExportRequest {
            title: self.title.trim().to_owned(),
            template: self.template,
            long_edge: HTML_SIZES[self.size_step],
            location: PathBuf::from(self.location.trim()),
            folder: self.folder.trim().to_owned(),
        }
    }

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

fn default_location(saved: Option<&Path>) -> String {
    saved
        .map(Path::to_path_buf)
        .unwrap_or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(PathBuf::from)
                .unwrap_or_default()
                .join("Pictures")
                .join("Fotella Exports")
        })
        .display()
        .to_string()
}

impl Gallery {
    /// The photos Export as HTML Page covers: the tray, else what the grid shows.
    fn html_targets(&self) -> Vec<usize> {
        let tray = self.tray();
        if !tray.is_empty() {
            return tray;
        }
        self.shown
            .iter()
            .copied()
            .filter(|&i| !self.trashed[i])
            .collect()
    }

    /// Whether the Folder menu entry is offered.
    pub(super) fn html_export_offered(&self) -> bool {
        !self.album_running && !self.html_targets().is_empty()
    }

    pub(super) fn html_dialog_update(&mut self, msg: HtmlDialogMsg) -> Task<Message> {
        match msg {
            HtmlDialogMsg::Open => {
                if self.album_running {
                    return Task::none();
                }
                let targets = self.html_targets();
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
                .unwrap_or_else(|| "Fotella Web Page".into());
                self.menu = None;
                self.html_dialog = Some(HtmlDialog {
                    targets,
                    title: folder.clone(),
                    size_step: HTML_SIZES
                        .iter()
                        .position(|&s| s == DEFAULT_HTML_SIZE)
                        .unwrap_or(0),
                    template: HtmlTemplate::Grid,
                    location: default_location(self.export_prefs.location.as_deref()),
                    folder,
                    error: None,
                });
            }
            HtmlDialogMsg::Cancel => self.html_dialog = None,
            HtmlDialogMsg::Title(t) => self.html_field(|d| d.title = t),
            HtmlDialogMsg::Size(i) => {
                self.html_field(|d| d.size_step = i.min(HTML_SIZES.len() - 1))
            }
            HtmlDialogMsg::Template(t) => self.html_field(|d| d.template = t),
            HtmlDialogMsg::Location(t) => self.html_field(|d| d.location = t),
            HtmlDialogMsg::ChooseLocation => {
                let start = self
                    .html_dialog
                    .as_ref()
                    .map(|d| PathBuf::from(d.location.trim()))
                    .filter(|p| !p.as_os_str().is_empty());
                return Task::perform(
                    super::setup_wizard::pick_folder("Choose HTML Export Location", start),
                    |p| Message::HtmlDialog(HtmlDialogMsg::LocationPicked(p)),
                );
            }
            HtmlDialogMsg::LocationPicked(Some(p)) => {
                self.html_field(|d| d.location = p.display().to_string());
            }
            HtmlDialogMsg::LocationPicked(None) => {}
            HtmlDialogMsg::Folder(t) => self.html_field(|d| d.folder = t),
            HtmlDialogMsg::Export => {
                let Some(d) = self.html_dialog.as_mut() else {
                    return Task::none();
                };
                if let Some(why) = d.problem() {
                    d.error = Some(why.into());
                    return Task::none();
                }
                let dialog = self.html_dialog.take().expect("the dialog is open");
                return self.export_html(dialog);
            }
        }
        Task::none()
    }

    fn html_field(&mut self, f: impl FnOnce(&mut HtmlDialog)) {
        if let Some(d) = self.html_dialog.as_mut() {
            f(d);
            d.error = None;
        }
    }

    /// Run the export on one worker thread.
    fn export_html(&mut self, dialog: HtmlDialog) -> Task<Message> {
        if self.album_running {
            return Task::none();
        }
        let photos: Vec<(PathBuf, String)> = dialog
            .targets
            .iter()
            .map(|&i| {
                let e = &self.config.entries[i];
                (e.path.clone(), e.caption.clone())
            })
            .collect();
        let request = dialog.request();
        self.album_running = true;
        self.album_status = format!(
            "Exporting {} as an HTML page to {}",
            super::photos(photos.len()),
            request.location.join(&request.folder).display()
        );
        let edits = self.config.edits.clone();
        let (tx, rx) = iced::futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(edits.export_html(&photos, &request));
        });
        Task::perform(rx, |r| {
            Message::HtmlExportDone(r.unwrap_or_else(|_| Err("HTML export thread died".into())))
        })
    }

    /// The export finished: say where the page is, or why it failed.
    pub(super) fn html_export_done(&mut self, result: Result<HtmlExported, String>) {
        self.album_running = false;
        self.album_status = match result {
            Ok(done) => {
                self.show_toast(
                    format!("Exported HTML page ({})", super::photos(done.photos)),
                    Some(done.index.clone()),
                );
                format!(
                    "HTML page: {} exported to {}",
                    super::photos(done.photos),
                    done.index.display()
                )
            }
            Err(e) => format!("HTML page: export failed. {e}"),
        };
    }

    /// The dialog as a modal layer.
    pub(super) fn html_dialog_panel<'a>(&'a self, d: &'a HtmlDialog) -> Element<'a, Message> {
        let m = self.m();
        let msg = Message::HtmlDialog;
        let label = |s: &'static str| {
            text(s)
                .size(m.text.small)
                .width(Length::Fixed(m.icon * 6.0))
        };
        let input = |value: &'a str, on: fn(String) -> HtmlDialogMsg| {
            text_input("", value)
                .on_input(move |t| Message::HtmlDialog(on(t)))
                .size(m.text.small)
                .width(Length::Fill)
        };
        let choice = |name: String, on: bool, press: HtmlDialogMsg| {
            let b = button(text(name).size(m.text.small))
                .padding([m.pad * 0.25, m.pad])
                .style(if on { theme::tool_on } else { theme::raised });
            if on {
                b
            } else {
                b.on_press(msg(press))
            }
        };
        let mut sizes = row![label("Image size")]
            .spacing(m.pad)
            .align_y(Alignment::Center);
        for (i, px) in HTML_SIZES.iter().enumerate() {
            sizes = sizes.push(choice(
                format!("{px} px"),
                i == d.size_step,
                HtmlDialogMsg::Size(i),
            ));
        }
        let mut templates = row![label("Template")]
            .spacing(m.pad)
            .align_y(Alignment::Center);
        for t in HtmlTemplate::ALL {
            templates = templates.push(choice(
                t.label().to_owned(),
                t == d.template,
                HtmlDialogMsg::Template(t),
            ));
        }
        let mut content = column![
            text(format!(
                "Export as HTML Page: {}",
                super::photos(d.targets.len())
            ))
            .size(m.text.title + 4.0),
            row![label("Title"), input(&d.title, HtmlDialogMsg::Title)]
                .spacing(m.pad)
                .align_y(Alignment::Center),
            sizes,
            templates,
            row![
                label("Location"),
                input(&d.location, HtmlDialogMsg::Location),
                button(text("Choose...").size(m.text.small))
                    .padding([m.pad * 0.25, m.pad])
                    .style(theme::raised)
                    .on_press(msg(HtmlDialogMsg::ChooseLocation)),
            ]
            .spacing(m.pad)
            .align_y(Alignment::Center),
            row![
                label("Folder name"),
                input(&d.folder, HtmlDialogMsg::Folder)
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
                    .on_press(msg(HtmlDialogMsg::Cancel)),
                button(text("Export").size(m.text.body))
                    .padding([m.pad * 0.5, m.pad * 2.0])
                    .style(theme::share)
                    .on_press_maybe(d.problem().is_none().then(|| msg(HtmlDialogMsg::Export))),
            ]
            .spacing(m.pad)
            .align_y(Alignment::Center),
        );
        opaque(
            container(
                container(content)
                    .padding(m.gutter * 2.0)
                    .style(theme::popup)
                    .width(Length::Fixed(m.icon * 38.0))
                    .max_width(m.icon * 42.0),
            )
            .center(Length::Fill)
            .style(|_| container::Style::default().background(theme::tokens().scrim)),
        )
    }
}
