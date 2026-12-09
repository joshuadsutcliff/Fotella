//! Create > Make a Poster... (Picasa's "Poster Settings" dialog).
//!
//! The dialog picks a poster size (2x2, 3x3 or 4x4 tiles; 2x2 is the default)
//! and an overlap in percent of the tile side (0 by default). OK renders the
//! photo with its saved edits and writes the JPEG tiles beside it as
//! `<row>-<col>-<stem>.jpg`, at source resolution divided by the grid (no
//! upscale). Nothing existing is replaced; if a name is taken the whole set
//! moves to `<stem>-2` (see [`fotella_export::poster`]).

use std::path::PathBuf;

use fotella_export::poster::{PosterSettings, POSTER_GRIDS};
use iced::widget::{button, column, container, opaque, row, text};
use iced::{Alignment, Element, Length, Task};

use super::{Gallery, Message};
use crate::theme;

/// The overlap choices, in percent.
pub(crate) const POSTER_OVERLAPS: [u8; 4] = [0, 5, 10, 20];

/// What the dialog's controls send.
#[derive(Debug, Clone)]
pub(crate) enum PosterDialogMsg {
    /// Create > Make a Poster...
    Open,
    Grid(u8),
    Overlap(u8),
    Ok,
    Cancel,
}

/// The open dialog.
#[derive(Debug, Clone)]
pub(super) struct PosterDialog {
    /// The photo, as an index into the entries.
    pub photo: usize,
    pub settings: PosterSettings,
}

impl Gallery {
    /// The photo Make a Poster covers: the open photo, else the selected one.
    fn poster_photo(&self) -> Option<usize> {
        self.current().filter(|&i| !self.trashed[i])
    }

    /// Whether the Create menu entry is offered, and why not.
    pub(super) fn poster_offer(&self) -> (Option<Message>, &'static str) {
        if self.album_running {
            return (None, "A task is running");
        }
        match self.poster_photo() {
            Some(_) => (Some(Message::PosterDialog(PosterDialogMsg::Open)), ""),
            None => (None, "Select a photo first"),
        }
    }

    pub(super) fn poster_dialog_update(&mut self, msg: PosterDialogMsg) -> Task<Message> {
        match msg {
            PosterDialogMsg::Open => {
                if self.album_running {
                    return Task::none();
                }
                let Some(photo) = self.poster_photo() else {
                    self.say("Select a photo first".into());
                    return Task::none();
                };
                self.menu = None;
                self.poster_dialog = Some(PosterDialog {
                    photo,
                    settings: PosterSettings::default(),
                });
            }
            PosterDialogMsg::Grid(n) => {
                if let Some(d) = self
                    .poster_dialog
                    .as_mut()
                    .filter(|_| POSTER_GRIDS.contains(&n))
                {
                    d.settings.grid = n;
                }
            }
            PosterDialogMsg::Overlap(p) => {
                if let Some(d) = self
                    .poster_dialog
                    .as_mut()
                    .filter(|_| POSTER_OVERLAPS.contains(&p))
                {
                    d.settings.overlap_percent = p;
                }
            }
            PosterDialogMsg::Cancel => self.poster_dialog = None,
            PosterDialogMsg::Ok => {
                let Some(d) = self.poster_dialog.take() else {
                    return Task::none();
                };
                return self.make_poster(d);
            }
        }
        Task::none()
    }

    /// Run the poster on one worker thread.
    fn make_poster(&mut self, d: PosterDialog) -> Task<Message> {
        if self.album_running {
            return Task::none();
        }
        let photo = self.config.entries[d.photo].path.clone();
        self.album_running = true;
        self.album_status = format!(
            "Making a {n}x{n} poster of {}",
            photo.display(),
            n = d.settings.grid
        );
        let edits = self.config.edits.clone();
        let (tx, rx) = iced::futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(edits.make_poster(&photo, &d.settings));
        });
        Task::perform(rx, |r| {
            Message::PosterDone(r.unwrap_or_else(|_| Err("Poster thread died".into())))
        })
    }

    /// The poster finished: say what was written, or why it failed.
    pub(super) fn poster_done(&mut self, result: Result<Vec<PathBuf>, String>) {
        self.album_running = false;
        self.album_status = match result {
            Ok(files) => match (files.first().cloned(), files.last()) {
                (Some(first), Some(last)) => {
                    let msg = format!("Saved {} poster tiles", files.len());
                    let summary = format!(
                        "Poster: wrote {} tiles, {} to {}",
                        files.len(),
                        first.display(),
                        last.display()
                    );
                    self.show_toast(msg, Some(first));
                    summary
                }
                _ => "Poster: no tiles were written".into(),
            },
            Err(e) => format!("Poster: failed. {e}"),
        };
    }

    /// The dialog as a modal layer.
    pub(super) fn poster_dialog_panel<'a>(&'a self, d: &'a PosterDialog) -> Element<'a, Message> {
        let m = self.m();
        let msg = Message::PosterDialog;
        let label = |s: &'static str| {
            text(s)
                .size(m.text.small)
                .width(Length::Fixed(m.icon * 6.0))
        };
        let choice = |name: String, on: bool, press: PosterDialogMsg| {
            let b = button(text(name).size(m.text.small)).style(theme::raised);
            if on {
                b
            } else {
                b.on_press(msg(press))
            }
        };
        let mut sizes = row![label("Poster size")]
            .spacing(m.pad)
            .align_y(Alignment::Center);
        for n in POSTER_GRIDS {
            sizes = sizes.push(choice(
                format!("{n}x{n} ({}%)", u32::from(n) * 100),
                n == d.settings.grid,
                PosterDialogMsg::Grid(n),
            ));
        }
        let mut overlaps = row![label("Overlap")]
            .spacing(m.pad)
            .align_y(Alignment::Center);
        for p in POSTER_OVERLAPS {
            overlaps = overlaps.push(choice(
                format!("{p}%"),
                p == d.settings.overlap_percent,
                PosterDialogMsg::Overlap(p),
            ));
        }
        let name = self.config.entries[d.photo].caption.as_str();
        let content = column![
            text(format!("Poster Settings: {name}")).size(m.text.title + 4.0),
            sizes,
            overlaps,
            row![
                button(text("OK").size(m.text.body))
                    .style(theme::raised)
                    .on_press(msg(PosterDialogMsg::Ok)),
                button(text("Cancel").size(m.text.body))
                    .style(theme::raised)
                    .on_press(msg(PosterDialogMsg::Cancel)),
            ]
            .spacing(m.pad),
        ]
        .spacing(m.pad);
        opaque(
            container(
                container(content)
                    .padding(m.gutter * 2.0)
                    .style(theme::popup)
                    .max_width(m.icon * 40.0),
            )
            .center(Length::Fill)
            .style(|_| container::Style::default().background(theme::tokens().scrim)),
        )
    }
}
