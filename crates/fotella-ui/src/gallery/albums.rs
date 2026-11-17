//! Search through the store, the virtual albums under the rail's Albums
//! header, and the capture-date order of the grid. The store owns every
//! answer: the gallery holds only what it was handed, shows a refusal on the
//! status line and changes no state on one.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use iced::widget::{button, column, container, opaque, row, text, text_input};
use iced::{Element, Length, Task};

use super::{operation, AbsoluteOffset, Gallery, Message, GRID_ID};
use crate::metadata::SearchQuery;
use crate::theme;

/// The New Album or Album Title and Description dialog.
pub(super) struct AlbumDialog {
    /// The album described, or `None` for a new one.
    pub(super) token: Option<String>,
    pub(super) title: String,
    pub(super) description: String,
}

/// The album dialog's title field, so opening it can focus it.
pub(super) const ALBUM_TITLE_ID: &str = "gallery-album-title";

impl Gallery {
    /// Whether the store is asked: a search text or an album is set.
    pub(super) fn search_active(&self) -> bool {
        !self.search.trim().is_empty() || self.album.is_some()
    }

    /// Ask the store which photos the search text and album admit, and hold
    /// its answer. `false` on a refusal: the reason is on the status line
    /// and the held answer is unchanged.
    pub(super) fn ask_search(&mut self) -> bool {
        if !self.search_active() {
            self.found = None;
            return true;
        }
        let query = SearchQuery {
            text: self.search.trim().to_owned(),
            album: self.album.clone(),
            filter: self.meta_filter,
        };
        match self.config.metadata.search(&query) {
            Ok(Some(paths)) => {
                self.found = Some(paths.into_iter().collect::<HashSet<_>>());
                true
            }
            Ok(None) => {
                self.found = None;
                true
            }
            Err(e) => {
                self.set_status(format!("Could not search the library: {e}"));
                false
            }
        }
    }

    /// A metadata write that can change the store's answer landed: ask
    /// again and narrow the grid to the new answer.
    pub(super) fn requery(&mut self) {
        if self.search_active() && self.ask_search() {
            self.refilter();
        }
    }

    /// Read the album list from the store. A refusal keeps the last list.
    pub(super) fn load_albums(&mut self) {
        match self.config.metadata.albums() {
            Ok(a) => self.albums = a,
            Err(e) => self.set_status(format!("Could not read the albums: {e}")),
        }
    }

    /// The selected album's title, as the store gave it.
    pub(super) fn album_title(&self, token: &str) -> String {
        self.albums
            .iter()
            .find(|a| a.token == token)
            .map_or_else(|| token.to_owned(), super::album_delete::shown_title)
    }

    /// Select album `token`, or clear the album with `None` or by selecting
    /// the selected album again. A refused search keeps the last album.
    pub(super) fn pick_album(&mut self, token: Option<String>) -> Task<Message> {
        let next = if token == self.album { None } else { token };
        let prev = std::mem::replace(&mut self.album, next);
        if !self.ask_search() {
            self.album = prev;
            return Task::none();
        }
        self.refilter();
        self.request_visible();
        operation::scroll_to(GRID_ID, AbsoluteOffset { x: 0.0, y: 0.0 })
    }

    /// Open the New Album dialog.
    pub(super) fn new_album(&mut self) -> Task<Message> {
        self.menu = None;
        self.album_dialog = Some(AlbumDialog {
            token: None,
            title: String::new(),
            description: String::new(),
        });
        iced::widget::operation::focus(ALBUM_TITLE_ID)
    }

    /// Open the Album Title and Description dialog on the selected album.
    pub(super) fn edit_album(&mut self) -> Task<Message> {
        let Some(token) = self.album.clone() else {
            return Task::none();
        };
        let (title, description) = self.albums.iter().find(|a| a.token == token).map_or_else(
            || (token.clone(), String::new()),
            |a| (a.title.clone(), a.description.clone()),
        );
        self.menu = None;
        self.album_dialog = Some(AlbumDialog {
            token: Some(token),
            title,
            description,
        });
        iced::widget::operation::focus(ALBUM_TITLE_ID)
    }

    /// The dialog's OK: create or describe the album through the store. A
    /// refusal goes on the status line and the dialog stays as typed.
    pub(super) fn save_album(&mut self) {
        let Some(d) = &self.album_dialog else {
            return;
        };
        let result = match &d.token {
            None => self.config.metadata.create_album(&d.title, &d.description),
            Some(t) => self
                .config
                .metadata
                .describe_album(t, &d.title, &d.description),
        };
        let created = d.token.is_none();
        match result {
            Ok(info) => {
                self.album_dialog = None;
                self.load_albums();
                let what = if created { "Created" } else { "Updated" };
                self.set_status(format!("{what} the album {}", info.title));
                self.requery();
            }
            Err(e) => self.set_status(e),
        }
    }

    /// The `album-title=` script step: create an album through the store (the
    /// album book), add the open photo to it when one is open, and remember
    /// it for `album-description=`. Prints what the store holds afterwards.
    pub(super) fn script_album_title(&mut self, title: &str) -> Task<Message> {
        match self.config.metadata.create_album(title, "") {
            Ok(info) => {
                let photo = self
                    .lightbox
                    .as_ref()
                    .map(|lb| self.config.entries[lb.index].path.clone());
                let added = photo
                    .as_ref()
                    .map(|p| self.config.metadata.add_to_album(p, &info.token));
                self.script_album = Some(info.token.clone());
                self.load_albums();
                println!(
                    "EDIT album-title created=true title={:?} members={} added={}",
                    info.title,
                    self.albums
                        .iter()
                        .find(|a| a.token == info.token)
                        .map_or(0, |a| a.members),
                    match added {
                        None => "no-photo".to_owned(),
                        Some(Ok(())) => "true".to_owned(),
                        Some(Err(e)) => format!("false({e})"),
                    }
                );
            }
            Err(e) => println!("EDIT album-title created=false error={e:?}"),
        }
        self.script_idle()
    }

    /// The `album-description=` script step: set the description of the album
    /// `album-title=` made last, keeping its title.
    pub(super) fn script_album_description(&mut self, description: &str) -> Task<Message> {
        let Some(token) = self.script_album.clone() else {
            println!("EDIT error=no-script-album step=album-description");
            return self.script_idle();
        };
        let title = self
            .albums
            .iter()
            .find(|a| a.token == token)
            .map_or_else(|| token.clone(), |a| a.title.clone());
        match self
            .config
            .metadata
            .describe_album(&token, &title, description)
        {
            Ok(info) => {
                self.load_albums();
                println!(
                    "EDIT album-description saved=true title={:?} description={:?}",
                    info.title, info.description
                );
            }
            Err(e) => println!("EDIT album-description saved=false error={e:?}"),
        }
        self.script_idle()
    }

    /// Add or remove the selected photos for the selected album, one store
    /// call per photo. The first refusal stops the run and goes on the
    /// status line.
    pub(super) fn album_membership(&mut self, add: bool) {
        let Some(token) = self.album.clone() else {
            return;
        };
        let targets = self.targets();
        if targets.is_empty() {
            return;
        }
        let mut done = 0;
        let mut refused = None;
        for i in targets {
            let path = self.config.entries[i].path.clone();
            let r = if add {
                self.config.metadata.add_to_album(&path, &token)
            } else {
                self.config.metadata.remove_from_album(&path, &token)
            };
            match r {
                Ok(()) => done += 1,
                Err(e) => {
                    refused = Some(e);
                    break;
                }
            }
        }
        if done > 0 {
            self.load_albums();
        }
        let title = self.album_title(&token);
        match refused {
            Some(e) => self.set_status(e),
            None if add => self.set_status(format!("Added {} to {title}", super::photos(done))),
            None => self.set_status(format!("Removed {} from {title}", super::photos(done))),
        }
        if done > 0 {
            self.requery();
        }
    }

    /// Ask the store for the capture-date order and follow it within each
    /// folder. Folders keep their order and bounds; a photo the order does
    /// not list keeps its place after the listed ones. Only the display
    /// rank moves, so every per-photo state stays with its photo.
    pub(super) fn resort(&mut self) {
        match self.config.metadata.capture_order() {
            Ok(Some(order)) => {
                let at: HashMap<&Path, usize> = order
                    .iter()
                    .enumerate()
                    .map(|(k, p)| (p.as_path(), k))
                    .collect();
                // Group by the folder each entry is in now, not by the
                // ranges the grid was built with: a moved photo ranks among
                // its destination's photos, and a copy ranks too. Each folder
                // keeps the set of ranks it holds, so folders keep their
                // order.
                let mut rank = self.rank.clone();
                for f in 0..self.folders.len() {
                    let mut ids: Vec<usize> = (0..self.folder_of.len())
                        .filter(|&i| self.folder_of[i] == f)
                        .collect();
                    let mut slots: Vec<usize> = ids.iter().map(|&i| self.rank[i]).collect();
                    slots.sort_unstable();
                    ids.sort_by_key(|&i| {
                        let p = self.config.entries[i].path.as_path();
                        (at.get(p).copied().unwrap_or(usize::MAX), self.rank[i])
                    });
                    for (&i, &r) in ids.iter().zip(&slots) {
                        rank[i] = r;
                    }
                }
                self.rank = rank;
                self.refilter();
                self.request_visible();
            }
            Ok(None) => {}
            Err(e) => self.set_status(format!("Could not reorder the library: {e}")),
        }
    }

    /// The Albums section of the rail: All Photos, each album with its
    /// member count, and the album actions.
    pub(super) fn album_rows(&self) -> Vec<Element<'_, Message>> {
        let m = self.m();
        let row_of = |label: String, on: Message, picked: bool| -> Element<'_, Message> {
            button(text(label).size(m.text.body).wrapping(text::Wrapping::None))
                .width(Length::Fill)
                .height(m.row_h)
                .padding([0.0, m.gutter])
                .style(theme::rail_row(picked))
                .on_press(on)
                .into()
        };
        let mut rows = vec![row_of(
            "All Photos".into(),
            Message::PickAlbum(None),
            self.album.is_none(),
        )];
        for a in &self.albums {
            rows.push(row_of(
                format!("{} ({})", super::album_delete::shown_title(a), a.members),
                Message::PickAlbum(Some(a.token.clone())),
                self.album.as_deref() == Some(a.token.as_str()),
            ));
        }
        rows.push(row_of("New Album...".into(), Message::NewAlbum, false));
        if self.album.is_some() {
            rows.push(row_of(
                "Album Title and Description...".into(),
                Message::EditAlbum,
                false,
            ));
            rows.push(row_of(
                "Add Selection to Album".into(),
                Message::AlbumMembership(true),
                false,
            ));
            rows.push(row_of(
                "Remove Selection from Album".into(),
                Message::AlbumMembership(false),
                false,
            ));
            if let Some(token) = self.album.clone() {
                rows.push(row_of(
                    "Delete Album...".into(),
                    Message::AlbumDelete(super::AlbumDeleteMsg::Ask(token)),
                    false,
                ));
            }
        }
        rows
    }

    /// The album dialog, drawn as the Properties panel is.
    pub(super) fn album_panel<'a>(&'a self, d: &'a AlbumDialog) -> Element<'a, Message> {
        let m = self.m();
        let heading = if d.token.is_none() {
            "New Album"
        } else {
            "Album Title and Description"
        };
        let list = column![
            text(heading).size(m.text.title + 4.0),
            text_input("Title", &d.title)
                .id(ALBUM_TITLE_ID)
                .size(m.text.body)
                .on_input(Message::AlbumTitle)
                .on_submit(Message::AlbumSave),
            text_input("Description (optional)", &d.description)
                .size(m.text.body)
                .on_input(Message::AlbumDescription)
                .on_submit(Message::AlbumSave),
            row![
                button(text("OK").size(m.text.body))
                    .style(theme::raised)
                    .padding([m.pad * 0.5, m.pad * 2.0])
                    .on_press(Message::AlbumSave),
                button(text("Cancel").size(m.text.body))
                    .style(theme::raised)
                    .padding([m.pad * 0.5, m.pad * 2.0])
                    .on_press(Message::AlbumCancel),
            ]
            .spacing(m.pad),
        ]
        .spacing(m.pad);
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
