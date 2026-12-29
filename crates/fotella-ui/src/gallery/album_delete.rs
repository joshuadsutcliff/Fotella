//! Album deletion, the UI half (WI-36): the rail's Delete Album... row, the
//! confirmation that names the member count and says the photos stay, and
//! the "Unnamed album" label for a token with no album record.
//!
//! The delete itself is the store's
//! ([`crate::metadata::MetadataStore::delete_album`]): it removes the album
//! section, the token from every member's sidecar and the index rows, under
//! the write lock, and never touches a photo.

use iced::widget::{button, column, container, opaque, row, text};
use iced::{Alignment, Element, Length, Task};

use super::{Gallery, Message};
use crate::metadata::AlbumInfo;
use crate::theme;

/// The rail's label for an album token with no title record.
pub(super) const UNNAMED_ALBUM: &str = "Unnamed album";

/// What the album delete does.
#[derive(Debug, Clone)]
pub(crate) enum AlbumDeleteMsg {
    /// Ask before deleting the album with this token.
    Ask(String),
    Confirm(String),
    Cancel,
}

/// The rail's title for `album`: its title, or "Unnamed album" when the
/// store has no record for the token and so gives the token itself.
pub(super) fn shown_title(album: &AlbumInfo) -> String {
    if album.title == album.token {
        UNNAMED_ALBUM.to_owned()
    } else {
        album.title.clone()
    }
}

/// The confirmation's sentence: the member count, and that photos stay.
pub(super) fn delete_question(title: &str, members: usize) -> String {
    let photos = super::photos(members);
    format!(
        "Delete the album \"{title}\"? It holds {photos}. The photos stay in your library and on disk. Only the album and its memberships are removed."
    )
}

impl Gallery {
    pub(super) fn album_delete_update(&mut self, msg: AlbumDeleteMsg) -> Task<Message> {
        match msg {
            AlbumDeleteMsg::Ask(token) => {
                self.menu = None;
                self.album_delete = Some(token);
                Task::none()
            }
            AlbumDeleteMsg::Cancel => {
                self.album_delete = None;
                Task::none()
            }
            AlbumDeleteMsg::Confirm(token) => {
                self.album_delete = None;
                let title = self
                    .albums
                    .iter()
                    .find(|a| a.token == token)
                    .map_or_else(|| UNNAMED_ALBUM.to_owned(), shown_title);
                match self.config.metadata.delete_album(&token) {
                    Ok(()) => {
                        self.set_status(format!(
                            "Deleted the album \"{title}\". Its photos stay in your library"
                        ));
                        self.load_albums();
                        if self.album.as_deref() == Some(token.as_str()) {
                            return self.pick_album(None);
                        }
                    }
                    Err(e) => {
                        self.set_status(format!("Could not delete the album \"{title}\": {e}"))
                    }
                }
                Task::none()
            }
        }
    }

    /// The confirmation dialog for the album waiting in `album_delete`.
    pub(super) fn album_delete_panel<'a>(&'a self, token: &'a str) -> Element<'a, Message> {
        let m = self.m();
        let (title, members) = self.albums.iter().find(|a| a.token == token).map_or_else(
            || (UNNAMED_ALBUM.to_owned(), 0),
            |a| (shown_title(a), a.members),
        );
        let content = column![
            text("Delete Album").size(m.text.title + 4.0),
            text(delete_question(&title, members)).size(m.text.body),
            row![
                button(text("Delete Album").size(m.text.body))
                    .style(theme::danger(false))
                    .padding([m.pad * 0.5, m.pad * 1.5])
                    .on_press(Message::AlbumDelete(AlbumDeleteMsg::Confirm(
                        token.to_owned()
                    ))),
                button(text("Cancel").size(m.text.body))
                    .style(theme::raised)
                    .padding([m.pad * 0.5, m.pad * 1.5])
                    .on_press(Message::AlbumDelete(AlbumDeleteMsg::Cancel)),
            ]
            .spacing(m.pad)
            .align_y(Alignment::Center),
        ]
        .spacing(m.pad * 2.0);
        let max_w = (self.window.width - m.gutter * 4.0).max(280.0);
        opaque(
            container(
                container(content)
                    .padding(m.gutter * 2.0)
                    .style(theme::popup)
                    .max_width((m.icon * 30.0).min(max_w)),
            )
            .center(Length::Fill)
            .style(|_| container::Style::default().background(theme::tokens().scrim)),
        )
    }
}
