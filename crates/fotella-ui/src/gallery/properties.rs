//! The Properties panel for the focused photo: its name, folder, pixel size,
//! camera fields and capture date, and the Adjust Date editor that sets or
//! reverts the capture date through [`MetadataStore`]. The store owns every
//! date format and parse; the panel shows `value` as handed.

use iced::widget::{button, column, container, opaque, row, text, text_input};
use iced::{Element, Length};

use super::{file_name, Gallery, Message};
use crate::loader::PhotoInfo;
use crate::metadata::{CaptureDate, CaptureSource, MetaField, PhotoMeta};
use crate::theme;

/// The open Properties panel: the photo it describes and what was read for it.
pub(super) struct Props {
    /// The entry index of the photo described.
    pub(super) index: usize,
    /// Its header facts, read once when the panel opened.
    pub(super) info: PhotoInfo,
    /// Its metadata as loaded from the store, capture date included.
    pub(super) meta: PhotoMeta,
    /// Whether the Adjust Date editor shows.
    pub(super) adjusting: bool,
    /// The Adjust Date field's text.
    pub(super) date_draft: String,
}

/// The Adjust Date field, so opening the editor can focus it.
pub(super) const DATE_ID: &str = "gallery-adjust-date";

impl Gallery {
    /// Open the Properties panel on the focused photo, with the Adjust Date
    /// editor when `adjust`. Nothing focused: nothing opens.
    pub(super) fn open_properties(&mut self, adjust: bool) -> iced::Task<Message> {
        let Some(i) = self.current() else {
            return iced::Task::none();
        };
        let path = self.config.entries[i].path.clone();
        let info = self.config.loader.info(&path);
        let meta = match self.config.metadata.load(&path) {
            Ok(m) => m,
            Err(e) => {
                let name = file_name(&path);
                self.set_status(format!("Could not read the metadata of {name}: {e}"));
                PhotoMeta::default()
            }
        };
        let date_draft = meta
            .capture
            .as_ref()
            .map(|c| c.value.clone())
            .unwrap_or_default();
        self.menu = None;
        self.props = Some(Props {
            index: i,
            info,
            meta,
            adjusting: adjust,
            date_draft,
        });
        if adjust {
            iced::widget::operation::focus(DATE_ID)
        } else {
            iced::Task::none()
        }
    }

    /// Close the Properties panel.
    pub(super) fn close_properties(&mut self) {
        self.props = None;
    }

    /// Whether Revert to File Date is on: only an override can be reverted.
    pub(super) fn can_revert_date(&self) -> bool {
        self.props.as_ref().is_some_and(|p| {
            p.meta
                .capture
                .as_ref()
                .is_some_and(|c| c.source == CaptureSource::Fotella)
        })
    }

    /// Set Date: hand the field's text to the store for the described photo
    /// only. A refusal goes on the status line and nothing else changes.
    pub(super) fn set_date(&mut self) {
        let Some(p) = &self.props else {
            return;
        };
        let path = self.config.entries[p.index].path.clone();
        let index = p.index;
        let draft = p.date_draft.clone();
        match self.config.metadata.set_capture_date(&path, &draft) {
            Ok(c) => {
                let value = c.value.clone();
                self.hold_capture(index, Some(c));
                self.set_status(format!("Capture date set to {value}"));
                self.resort();
            }
            Err(e) => self.set_status(e),
        }
    }

    /// Revert to File Date: clear the override through the store and show
    /// the date it reverts to. A refusal changes nothing.
    pub(super) fn revert_date(&mut self) {
        if !self.can_revert_date() {
            return;
        }
        let Some(p) = &self.props else {
            return;
        };
        let path = self.config.entries[p.index].path.clone();
        let index = p.index;
        match self.config.metadata.clear(&path, MetaField::CaptureDate) {
            Ok(meta) => {
                let s = match &meta.capture {
                    Some(c) => format!(
                        "Capture date reverted to {} ({})",
                        c.value,
                        c.source.label()
                    ),
                    None => "Capture date reverted; no date could be derived".to_owned(),
                };
                if let Some(p) = self.props.as_mut() {
                    p.date_draft = meta
                        .capture
                        .as_ref()
                        .map(|c| c.value.clone())
                        .unwrap_or_default();
                    p.meta = meta.clone();
                }
                self.meta[index] = Some(meta);
                self.set_status(s);
                self.resort();
            }
            Err(e) => self.set_status(e),
        }
    }

    /// Show `capture` as the described photo's date, in the panel and the
    /// held metadata.
    fn hold_capture(&mut self, index: usize, capture: Option<CaptureDate>) {
        if let Some(p) = self.props.as_mut() {
            p.date_draft = capture
                .as_ref()
                .map(|c| c.value.clone())
                .unwrap_or_default();
            p.meta.capture = capture.clone();
        }
        if let Some(m) = self.meta[index].as_mut() {
            m.capture = capture;
        }
    }

    /// The capture date line the panel shows.
    pub(super) fn capture_line(meta: &PhotoMeta) -> String {
        match &meta.capture {
            Some(c) => format!("{} ({})", c.value, c.source.label()),
            None => "No capture date".to_owned(),
        }
    }

    /// The panel, drawn as the shortcuts window is: a popup over a scrim.
    pub(super) fn properties_panel<'a>(&'a self, p: &'a Props) -> Element<'a, Message> {
        let m = self.m();
        let path = &self.config.entries[p.index].path;
        let line = |label: &str, value: String| -> Element<'a, Message> {
            row![
                text(label.to_owned())
                    .size(m.text.body)
                    .color(theme::tokens().faint)
                    .width(m.menu_list_w * 0.5),
                text(value).size(m.text.body).width(Length::Fill),
            ]
            .spacing(m.gutter)
            .into()
        };
        let mut list = column![text("Properties").size(m.text.title + 4.0)].spacing(m.pad);
        list = list.push(line("Name", file_name(path)));
        list = list.push(line(
            "Folder",
            path.parent()
                .map(|f| f.display().to_string())
                .unwrap_or_default(),
        ));
        list = list.push(line(
            "Dimensions",
            match p.info.dimensions {
                Some((w, h)) => format!("{w} x {h} pixels"),
                None => "Unknown".to_owned(),
            },
        ));
        list = list.push(line("Capture date", Self::capture_line(&p.meta)));
        match &p.info.camera {
            None => list = list.push(text("No EXIF block").size(m.text.body)),
            Some(fields) => {
                for (k, v) in fields {
                    list = list.push(line(k, v.clone()));
                }
            }
        }
        if p.adjusting {
            list = list.push(text("Adjust Date").size(m.text.header));
            list = list.push(
                text_input("YYYY-MM-DD HH:MM:SS", &p.date_draft)
                    .id(DATE_ID)
                    .size(m.text.body)
                    .on_input(Message::DateDraft)
                    .on_submit(Message::SetDate),
            );
            list = list.push(
                row![
                    button(text("Set Date").size(m.text.body))
                        .style(theme::raised)
                        .padding([m.pad * 0.5, m.pad * 2.0])
                        .on_press(Message::SetDate),
                    button(text("Revert to File Date").size(m.text.body))
                        .style(theme::raised)
                        .padding([m.pad * 0.5, m.pad * 2.0])
                        .on_press_maybe(self.can_revert_date().then_some(Message::RevertDate)),
                ]
                .spacing(m.pad),
            );
        } else {
            list = list.push(
                button(text("Adjust Date and Time...").size(m.text.body))
                    .style(theme::raised)
                    .padding([m.pad * 0.5, m.pad * 2.0])
                    .on_press(Message::AdjustDate),
            );
        }
        list = list.push(
            button(text("Close").size(m.text.body))
                .style(theme::raised)
                .padding([m.pad * 0.5, m.pad * 2.0])
                .on_press(Message::Properties(false)),
        );
        opaque(
            container(
                container(list)
                    .width(m.menu_list_w * 1.5)
                    .padding(m.gutter * 2.0)
                    .style(theme::popup),
            )
            .center(Length::Fill)
            .style(|_| container::Style::default().background(theme::tokens().scrim)),
        )
    }
}
