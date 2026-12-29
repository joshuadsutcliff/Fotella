//! The Properties panel for the focused photo: its name, folder, pixel size,
//! camera fields and capture date, and the Adjust Date editor that sets or
//! reverts the capture date through [`MetadataStore`]. The store owns every
//! date format and parse; the panel shows `value` as handed.

use std::path::Path;
use std::time::SystemTime;

use chrono::{DateTime, Local, NaiveDateTime, TimeZone, Utc};
use iced::widget::{button, column, container, row, scrollable, space, text, text_input};
use iced::{Alignment, Element, Length};

use super::shell::{band, size_label};
use super::{file_name, Gallery, Message};
use crate::loader::PhotoInfo;
use crate::metadata::{CaptureDate, CaptureSource, MetaField, PhotoMeta};
use crate::theme;

/// The open Inspector drawer: the photo it describes and what was read for it.
pub(super) struct Props {
    /// The entry index of the photo described.
    pub(super) index: usize,
    /// Its header facts, read when the drawer opened or synced.
    pub(super) info: PhotoInfo,
    /// Its metadata as loaded from the store, capture date included.
    pub(super) meta: PhotoMeta,
    /// File size in bytes.
    pub(super) bytes: Option<u64>,
    /// File modification time.
    pub(super) modified: Option<SystemTime>,
    /// Embedded ICC profile or assumed sRGB summary.
    pub(super) color_profile: String,
    /// Virtual albums containing this photo.
    pub(super) albums: Vec<String>,
    /// Folder index in `Gallery::folders`.
    pub(super) folder_index: usize,
    /// Whether the Adjust Date editor shows.
    pub(super) adjusting: bool,
    /// The Adjust Date field's text.
    pub(super) date_draft: String,
}

/// The Adjust Date field, so opening the editor can focus it.
pub(super) const DATE_ID: &str = "gallery-adjust-date";

fn format_system_local(t: SystemTime) -> String {
    let dt: DateTime<Local> = t.into();
    dt.format("%Y-%m-%d %H:%M:%S").to_string()
}

fn format_capture_local(meta: &PhotoMeta) -> String {
    let Some(c) = &meta.capture else {
        return "No capture date".to_owned();
    };
    let formatted = if let Ok(dt) = DateTime::parse_from_rfc3339(&c.value) {
        dt.with_timezone(&Local)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string()
    } else if let Ok(naive) = NaiveDateTime::parse_from_str(&c.value, "%Y-%m-%dT%H:%M:%S") {
        if c.source == CaptureSource::Mtime {
            Utc.from_utc_datetime(&naive)
                .with_timezone(&Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        } else {
            naive.format("%Y-%m-%d %H:%M:%S").to_string()
        }
    } else if let Ok(naive) = NaiveDateTime::parse_from_str(&c.value, "%Y-%m-%d %H:%M:%S") {
        if c.source == CaptureSource::Mtime {
            Utc.from_utc_datetime(&naive)
                .with_timezone(&Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        } else {
            naive.format("%Y-%m-%d %H:%M:%S").to_string()
        }
    } else {
        c.value.clone()
    };
    let source = match c.source {
        CaptureSource::Mtime => "file modified (local)",
        _ => c.source.label(),
    };
    format!("{formatted} ({source})")
}

fn read_color_profile(path: &Path) -> String {
    match fotella_image::probe_source_file(path) {
        Ok(facts) => match facts.colour {
            fotella_image::DeclaredColour::Embedded(info) => info
                .description
                .unwrap_or_else(|| format!("Embedded ICC ({}.{})", info.version.0, info.version.1)),
            fotella_image::DeclaredColour::None => "sRGB (assumed)".to_owned(),
            fotella_image::DeclaredColour::Refused(reason) => format!("Refused ({reason})"),
        },
        Err(_) => "Unknown".to_owned(),
    }
}

impl Gallery {
    fn build_props(&mut self, index: usize, adjusting: bool, report_error: bool) -> Props {
        let path = self.config.entries[index].path.clone();
        let (info, bytes, modified) = match &self.facts {
            Some((fi, f)) if *fi == index => (f.info.clone(), f.bytes, f.modified),
            _ => {
                let info = self.config.loader.info(&path);
                let fs_meta = std::fs::metadata(&path).ok();
                let bytes = fs_meta.as_ref().map(|m| m.len());
                let modified = fs_meta.and_then(|m| m.modified().ok());
                (info, bytes, modified)
            }
        };
        let meta = match self.config.metadata.load(&path) {
            Ok(m) => m,
            Err(e) => {
                if report_error {
                    let name = file_name(&path);
                    self.set_status(format!("Could not read the metadata of {name}: {e}"));
                }
                self.meta
                    .get(index)
                    .and_then(|o| o.clone())
                    .unwrap_or_default()
            }
        };
        let color_profile = read_color_profile(&path);
        let albums = self
            .config
            .metadata
            .photo_albums(&path)
            .map(|list| {
                list.into_iter()
                    .map(|a| super::album_delete::shown_title(&a))
                    .collect()
            })
            .unwrap_or_default();
        let folder_index = self.folder_of.get(index).copied().unwrap_or(0);
        let date_draft = meta
            .capture
            .as_ref()
            .map(|c| c.value.clone())
            .unwrap_or_default();
        Props {
            index,
            info,
            meta,
            bytes,
            modified,
            color_profile,
            albums,
            folder_index,
            adjusting,
            date_draft,
        }
    }

    /// Open the Inspector drawer on the focused photo, with the Adjust Date
    /// editor when `adjust`. Nothing focused: nothing opens.
    pub(super) fn open_properties(&mut self, adjust: bool) -> iced::Task<Message> {
        let Some(i) = self.current() else {
            return iced::Task::none();
        };
        self.menu = None;
        self.props = Some(self.build_props(i, adjust, true));
        if adjust {
            iced::widget::operation::focus(DATE_ID)
        } else {
            iced::Task::none()
        }
    }

    /// Keep the open Inspector drawer in sync with the current focused photo.
    pub(super) fn sync_properties(&mut self) {
        let Some(prev) = &self.props else {
            return;
        };
        let Some(i) = self.current() else {
            self.props = None;
            return;
        };
        let adjusting = prev.index == i && prev.adjusting;
        let date_draft = (prev.index == i && adjusting).then(|| prev.date_draft.clone());
        let mut next = self.build_props(i, adjusting, false);
        if let Some(draft) = date_draft {
            next.date_draft = draft;
        }
        self.props = Some(next);
    }

    /// Close the Inspector drawer.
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

    /// The capture date line the panel shows (tested directly).
    #[cfg(test)]
    pub(super) fn capture_line(meta: &PhotoMeta) -> String {
        match &meta.capture {
            Some(c) => format!("{} ({})", c.value, c.source.label()),
            None => "No capture date".to_owned(),
        }
    }

    /// The non-blocking right-hand Inspector drawer rendered beside Library/Edit.
    pub(super) fn inspector_drawer<'a>(&'a self, p: &'a Props) -> Element<'a, Message> {
        let m = self.m();
        let path = &self.config.entries[p.index].path;
        let drawer_w = (m.side_w * 1.1).clamp(280.0, 320.0).round();
        let label_w = (drawer_w * 0.34).round();
        let rule = || {
            container(space().width(Length::Fill).height(m.hairline))
                .style(theme::fill(theme::tokens().rule))
        };
        let section =
            |title: &'static str| text(title).size(m.text.header).color(theme::tokens().title);
        let line = |label: &str, value: String| -> Element<'a, Message> {
            row![
                text(label.to_owned())
                    .size(m.text.small)
                    .color(theme::tokens().faint)
                    .width(Length::Fixed(label_w)),
                text(value).size(m.text.small).width(Length::Fill),
            ]
            .spacing(m.pad)
            .into()
        };

        let header = band(
            row![
                text("Inspector")
                    .size(m.text.header)
                    .color(theme::tokens().title)
                    .width(Length::Fill),
                button(text("\u{00d7}").size(m.text.header))
                    .padding([m.pad * 0.2, m.pad * 0.8])
                    .style(theme::tool)
                    .on_press(Message::Properties(false)),
            ]
            .padding([m.pad * 0.75, m.gutter])
            .align_y(Alignment::Center),
            theme::tokens().toolbar,
        );

        let folder_name = self
            .folders
            .get(p.folder_index)
            .map(|f| f.name.clone())
            .unwrap_or_else(|| {
                path.parent()
                    .and_then(|d| d.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            });
        let folder_row = row![
            text("Folder")
                .size(m.text.small)
                .color(theme::tokens().faint)
                .width(Length::Fixed(label_w)),
            button(
                text(folder_name)
                    .size(m.text.small)
                    .color(theme::tokens().selection),
            )
            .padding([m.pad * 0.15, m.pad * 0.4])
            .style(theme::tool)
            .on_press(Message::JumpToFolder(p.folder_index)),
        ]
        .spacing(m.pad)
        .align_y(Alignment::Center);

        let reveal_label = if cfg!(target_os = "macos") {
            "Reveal in Finder"
        } else {
            "Locate on Disk"
        };
        let folder_actions = row![
            space().width(Length::Fixed(label_w + m.pad)),
            button(text(reveal_label).size(m.text.small))
                .padding([m.pad * 0.25, m.pad])
                .style(theme::raised)
                .on_press(Message::RevealPath(path.clone())),
        ]
        .align_y(Alignment::Center);

        let mut list = column![
            section("File"),
            line("Name", file_name(path)),
            folder_row,
            folder_actions,
            line(
                "Dimensions",
                match p.info.dimensions {
                    Some((w, h)) => format!("{w} x {h} px"),
                    None => "Unknown".to_owned(),
                },
            ),
            line(
                "File size",
                p.bytes
                    .map(size_label)
                    .unwrap_or_else(|| "Unknown".to_owned()),
            ),
            line(
                "Modified",
                p.modified
                    .map(format_system_local)
                    .unwrap_or_else(|| "Unknown".to_owned()),
            ),
            line("Color profile", p.color_profile.clone()),
            line("Capture date", format_capture_local(&p.meta)),
        ]
        .spacing(m.pad * 0.75);

        if p.adjusting {
            list = list.push(
                text("Adjust Date")
                    .size(m.text.small)
                    .color(theme::tokens().title),
            );
            list = list.push(
                text_input("YYYY-MM-DD HH:MM:SS", &p.date_draft)
                    .id(DATE_ID)
                    .size(m.text.small)
                    .on_input(Message::DateDraft)
                    .on_submit(Message::SetDate),
            );
            list = list.push(
                row![
                    button(text("Set Date").size(m.text.small))
                        .style(theme::raised)
                        .padding([m.pad * 0.25, m.pad])
                        .on_press(Message::SetDate),
                    button(text("Revert").size(m.text.small))
                        .style(theme::raised)
                        .padding([m.pad * 0.25, m.pad])
                        .on_press_maybe(self.can_revert_date().then_some(Message::RevertDate)),
                ]
                .spacing(m.pad * 0.5),
            );
        } else {
            list = list.push(
                button(text("Adjust Date and Time...").size(m.text.small))
                    .style(theme::raised)
                    .padding([m.pad * 0.25, m.pad])
                    .on_press(Message::AdjustDate),
            );
        }

        list = list.push(rule());
        list = list.push(section("Camera & EXIF"));
        match &p.info.camera {
            None => {
                list = list.push(
                    text("No EXIF metadata")
                        .size(m.text.small)
                        .color(theme::tokens().faint),
                )
            }
            Some(fields) if fields.is_empty() => {
                list = list.push(
                    text("No EXIF metadata")
                        .size(m.text.small)
                        .color(theme::tokens().faint),
                );
            }
            Some(fields) => {
                for (k, v) in fields {
                    list = list.push(line(k, v.clone()));
                }
            }
        }

        list = list.push(rule());
        list = list.push(section("Annotation"));
        let caption_text = if p.meta.caption.trim().is_empty() {
            self.config.entries[p.index].caption.trim().to_owned()
        } else {
            p.meta.caption.trim().to_owned()
        };
        list = list.push(line(
            "Caption",
            if caption_text.is_empty() {
                "None".to_owned()
            } else {
                caption_text
            },
        ));
        list = list.push(line(
            "Keywords",
            if p.meta.keywords.is_empty() {
                "None".to_owned()
            } else {
                p.meta.keywords.join(", ")
            },
        ));
        list = list.push(line(
            "Albums",
            if p.albums.is_empty() {
                "None".to_owned()
            } else {
                p.albums.join(", ")
            },
        ));

        let body = scrollable(
            container(list)
                .padding(iced::Padding {
                    top: m.gutter,
                    right: (m.gutter * 1.25).max(16.0),
                    bottom: m.gutter,
                    left: m.gutter,
                })
                .width(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill);

        row![
            container(space().width(m.hairline).height(Length::Fill))
                .style(theme::fill(theme::tokens().rule)),
            container(column![header, rule(), body].height(Length::Fill))
                .width(Length::Fixed(drawer_w))
                .height(Length::Fill)
                .style(theme::fill(theme::tokens().toolbar)),
        ]
        .height(Length::Fill)
        .into()
    }
}
