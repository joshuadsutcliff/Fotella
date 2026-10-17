//! The library window's four bands, top to bottom, per the Picasa layout
//! spec: the menu bar, the toolbar, the body (folder list beside the
//! lightbox grid) and the bottom bar (photo tray, output buttons, selection
//! actions). The photo viewer and an open menu are layers over them.
//!
//! The honesty rule decides every control here: one with an engine behind it
//! is enabled; one without is drawn disabled, with the reason on hover.

use iced::widget::image::FilterMethod;
use iced::widget::tooltip::Position;
use iced::widget::{
    button, column, container, image, mouse_area, opaque, row, rule, scrollable, slider, space, stack, text,
    text_input, tooltip,
};
use iced::{mouse, Alignment, Color, ContentFit, Element, Length, Radians, Rotation};

use super::{
    date_label, photos, Gallery, Lightbox, MenuId, Message, Slot, CELL_DEFAULT, CELL_MAX, CELL_MIN, GRID_ID,
};
use crate::edit::RotateDir;
use crate::photo_grid::PhotoGrid;

/// The menu bar's height; the viewer and the open menu sit below it.
const MENU_H: f32 = 30.0;
/// Each menu title's width, so an open menu can drop from under its title.
const MENU_W: f32 = 62.0;
const MENU_PAD: f32 = 6.0;
const MENU_LIST_W: f32 = 270.0;
const TRAY_W: f32 = 300.0;
const TRAY_THUMB: f32 = 44.0;

const FAINT: Color = Color::from_rgb(0.55, 0.55, 0.58);
const BAND: Color = Color::from_rgb(0.13, 0.13, 0.14);
const PANEL: Color = Color::from_rgb(0.10, 0.10, 0.11);

const NO_ALBUMS: &str = "Albums have no model yet";
const NO_WEB: &str = "grainfold has no web services";

const MENUS: [(MenuId, &str); 5] =
    [(MenuId::File, "File"), (MenuId::Edit, "Edit"), (MenuId::View, "View"), (MenuId::Tools, "Tools"), (MenuId::Help, "Help")];

impl Gallery {
    pub(super) fn view(&self) -> Element<'_, Message> {
        let shell = column![
            self.menu_bar(),
            rule::horizontal(1),
            self.toolbar(),
            rule::horizontal(1),
            self.body(),
            rule::horizontal(1),
            self.bottom_bar(),
        ];
        let mut layers = stack![shell].width(Length::Fill).height(Length::Fill);
        if let Some(lb) = &self.lightbox {
            layers = layers.push(column![space().height(MENU_H), opaque(self.viewer(lb))]);
        }
        if let Some(m) = self.menu {
            let at = MENUS.iter().position(|(id, _)| *id == m).unwrap_or(0) as f32 * MENU_W + MENU_PAD;
            layers = layers
                .push(mouse_area(space().width(Length::Fill).height(Length::Fill)).on_press(Message::Menu(None)))
                .push(column![space().height(MENU_H), row![space().width(at), opaque(self.menu_list(m))]]);
        }
        if self.about {
            layers = layers.push(opaque(
                mouse_area(
                    container(
                        container(
                            column![
                                text("grainfold").size(22),
                                text(format!("Version {}", env!("CARGO_PKG_VERSION"))),
                                text("A photo organiser after Picasa 3.9. Edits live in .picasa.ini beside your photos.")
                                    .size(13),
                                button("Close").on_press(Message::About(false)),
                            ]
                            .spacing(10),
                        )
                        .padding(20)
                        .style(container::bordered_box),
                    )
                    .center(Length::Fill)
                    .style(|_| container::Style::default().background(Color::from_rgba(0.0, 0.0, 0.0, 0.5))),
                )
                .on_press(Message::About(false)),
            ));
        }
        layers.into()
    }

    /// The photo viewer, below the menu bar so Edit > Undo stays reachable.
    fn viewer<'a>(&'a self, lb: &'a Lightbox) -> Element<'a, Message> {
        self.lightbox_view(lb)
    }

    fn menu_bar(&self) -> Element<'_, Message> {
        let titles = MENUS.iter().map(|&(id, name)| {
            button(text(name).size(14).width(Length::Fill).center())
                .width(MENU_W)
                .padding([5, 0])
                .style(if self.menu == Some(id) { button::secondary } else { button::text })
                .on_press(Message::Menu(Some(id)))
                .into()
        });
        band(row(titles).padding([0.0, MENU_PAD]).height(MENU_H).align_y(Alignment::Center), BAND)
    }

    fn menu_list(&self, m: MenuId) -> Element<'_, Message> {
        let n = self.config.entries.len();
        let (undo, redo) = self.history_state();
        let current = self.lightbox.as_ref().map(|lb| lb.index).or(self.selected);
        let items: Vec<Element<'_, Message>> = match m {
            MenuId::File => vec![
                item("New Album...", None, NO_ALBUMS),
                item(
                    &format!("Export Album ({n})"),
                    (!self.album_running && n > 0).then_some(Message::ExportAlbum),
                    if self.album_running { "An export is running" } else { "No photos" },
                ),
                item(
                    &format!("{}Keep Metadata on Export", check(self.keep_metadata)),
                    Some(Message::KeepMetadata(!self.keep_metadata)),
                    "",
                ),
                item("Delete from Disk", None, "Deleting photos is not built yet"),
                separator(),
                item("Exit", Some(Message::Exit), ""),
            ],
            MenuId::Edit => vec![
                item("Undo    Cmd+Z", undo.ok().map(|()| Message::Undo), undo.err().unwrap_or_default()),
                item("Redo    Cmd+Shift+Z", redo.ok().map(|()| Message::Redo), redo.err().unwrap_or_default()),
                separator(),
                match current {
                    Some(i) => item(
                        if self.strip[i] { "Unmark Strip Metadata    M" } else { "Mark to Strip Metadata    M" },
                        Some(Message::MarkStrip(i, !self.strip[i])),
                        "",
                    ),
                    None => item("Mark to Strip Metadata    M", None, "Select a photo first"),
                },
            ],
            MenuId::View => vec![
                item(&format!("{}Folder View", check(true)), None, "Folder View is the only view so far"),
                separator(),
                item(&format!("{}Small Thumbnails", check(self.cell == CELL_MIN)), Some(Message::Zoom(CELL_MIN)), ""),
                item(
                    &format!("{}Medium Thumbnails", check(self.cell == CELL_DEFAULT)),
                    Some(Message::Zoom(CELL_DEFAULT)),
                    "",
                ),
                item(&format!("{}Large Thumbnails", check(self.cell == CELL_MAX)), Some(Message::Zoom(CELL_MAX)), ""),
                separator(),
                item(if self.fullscreen { "Exit Full Screen" } else { "Full Screen" }, Some(Message::FullScreen), ""),
            ],
            MenuId::Tools => vec![
                item("Folder Manager...", None, "No folder manager yet; grainfold shows the folder it was opened on"),
                item("Options...", None, "No options yet"),
            ],
            MenuId::Help => vec![item("About grainfold", Some(Message::About(true)), "")],
        };
        container(column(items).spacing(1))
            .width(MENU_LIST_W)
            .padding(4)
            .style(|t| container::bordered_box(t).background(BAND))
            .into()
    }

    fn toolbar(&self) -> Element<'_, Message> {
        let date = tooltip(
            container(
                row![
                    text("Date").size(12).color(FAINT),
                    container(space().width(110).height(4))
                        .style(|_| container::Style::default().background(Color::from_rgb(0.25, 0.25, 0.27))),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([6, 8]),
            hint("No photo dates are read yet, so there is nothing to filter by"),
            Position::Bottom,
        );
        let bar = row![
            off_tool("Import", "No import engine yet; grainfold reads the folder it was opened on"),
            off_tool("Slideshow", "No slideshow yet"),
            off_tool("Timeline", "No timeline yet"),
            off_tool("Gift CD", "No disc writer yet"),
            space().width(Length::Fill),
            tooltip(
                text_input("Search", &self.search).on_input(Message::Search).width(220).size(14).padding([5, 8]),
                hint("Matches file names and captions. EXIF, keywords and albums are not searched yet"),
                Position::Bottom,
            ),
            off_tool("Starred", "Stars have no model yet"),
            off_tool("Movies", "Movies are not supported yet"),
            date,
            off_tool("Uploaded", NO_WEB),
        ]
        .spacing(6)
        .padding([6, 8])
        .align_y(Alignment::Center);
        band(bar, BAND)
    }

    fn body(&self) -> Element<'_, Message> {
        let divider = mouse_area(
            container(space().width(5).height(Length::Fill))
                .style(|_| container::Style::default().background(Color::from_rgb(0.2, 0.2, 0.22))),
        )
        .on_press(Message::ResizeStart)
        .interaction(mouse::Interaction::ResizingHorizontally);
        row![
            container(self.left_panel()).width(self.panel_w).height(Length::Fill).style(|_| {
                container::Style::default().background(PANEL)
            }),
            divider,
            self.lightbox_area(),
        ]
        .height(Length::Fill)
        .into()
    }

    fn left_panel(&self) -> Element<'_, Message> {
        let collections: [(&str, usize, &str); 4] = [
            ("Folders", self.folders.len(), ""),
            ("Albums", 0, NO_ALBUMS),
            ("People", 0, "No face recognition yet"),
            ("Places", 0, "No places yet; geotags are not read"),
        ];
        let mut col = column![].spacing(2).padding(6);
        for (c, (name, count, why)) in collections.into_iter().enumerate() {
            let arrow = if self.collapsed[c] { "▸" } else { "▾" };
            let header = button(text(format!("{arrow}  {name} ({count})")).size(14))
                .width(Length::Fill)
                .style(button::text)
                .on_press(Message::Collapse(c));
            col = col.push(if why.is_empty() { Element::from(header) } else { with_hint(header, why, Position::Right) });
            if c == 0 && !self.collapsed[0] {
                for (f, folder) in self.folders.iter().enumerate() {
                    let label = column![
                        text(format!("{} ({})", folder.name, folder.range.len())).size(13),
                        text(date_label(folder.date)).size(11).color(FAINT),
                    ];
                    col = col.push(
                        button(label)
                            .width(Length::Fill)
                            .padding([3, 18])
                            .style(if self.folder == Some(f) { button::primary } else { button::text })
                            .on_press(Message::PickFolder(Some(f))),
                    );
                }
            }
        }
        scrollable(col).height(Length::Fill).into()
    }

    fn lightbox_area(&self) -> Element<'_, Message> {
        let mut area = column![];
        if self.folder.is_some() || !self.search.trim().is_empty() {
            let mut what = Vec::new();
            if let Some(f) = self.folder {
                what.push(format!("folder {}", self.folders[f].name));
            }
            if !self.search.trim().is_empty() {
                what.push(format!("matching \"{}\"", self.search.trim()));
            }
            area = area.push(
                row![
                    text(format!("Showing {}: {}", what.join(", "), photos(self.shown.len()))).size(13),
                    button(text("Show all").size(13)).padding([2, 8]).on_press(Message::ShowAll),
                ]
                .spacing(10)
                .padding([4, 10])
                .align_y(Alignment::Center),
            );
        }
        let grid: Element<'_, Message> = if self.shown.is_empty() {
            container(text(if self.config.entries.is_empty() { "No photos in this folder" } else { "No photos match" }))
                .center(Length::Fill)
                .into()
        } else {
            scrollable(
                container(
                    PhotoGrid::new(self.layout(), self)
                        .selected(self.selected.and_then(|i| self.pos_of(i)))
                        .on_press(Message::Press)
                        .on_visible(Message::Visible),
                )
                .padding([0, 10]),
            )
            .id(GRID_ID)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
        };
        let marked = self.strip.iter().filter(|&&s| s).count();
        let metadata = match (self.keep_metadata, marked) {
            (false, _) => "exports strip all metadata".to_owned(),
            (true, 0) => "exports keep metadata".to_owned(),
            (true, m) => format!("{m} marked STRIP"),
        };
        let mut status = vec![
            format!("{}, {} thumbnails ready, {} failed", photos(self.config.entries.len()), self.ready, self.failed),
            metadata,
        ];
        status.extend([self.album_status.clone(), self.status.clone()].into_iter().filter(|s| !s.is_empty()));
        let foot = row![
            text(status.join("  |  ")).size(12).color(FAINT).width(Length::Fill),
            text("-").size(14),
            slider(CELL_MIN..=CELL_MAX, self.cell, Message::Zoom).width(160),
            text("+").size(14),
        ]
        .spacing(8)
        .padding([4, 10])
        .align_y(Alignment::Center);
        area.push(grid).push(foot).width(Length::Fill).height(Length::Fill).into()
    }

    fn bottom_bar(&self) -> Element<'_, Message> {
        let tray = self.tray();
        let thumbs: Element<'_, Message> = if tray.is_empty() {
            container(text("Select a photo, then Hold to keep it here").size(12).color(FAINT))
                .height(TRAY_THUMB)
                .align_y(Alignment::Center)
                .into()
        } else {
            scrollable(row(tray.iter().map(|&i| self.tray_thumb(i))).spacing(4))
                .direction(scrollable::Direction::Horizontal(scrollable::Scrollbar::new().width(3).scroller_width(3)))
                .height(TRAY_THUMB + 6.0)
                .into()
        };
        let can_hold = self.selected.is_some_and(|i| !self.held.contains(&i));
        let tray_box = column![
            thumbs,
            row![
                maybe("Hold", can_hold.then_some(Message::Hold), "Select a photo that is not already held"),
                maybe("Clear", (!self.held.is_empty()).then_some(Message::ClearTray), "Nothing is held"),
                text(if self.held.is_empty() { String::new() } else { format!("{} held", self.held.len()) })
                    .size(12)
                    .color(FAINT),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .spacing(4)
        .width(TRAY_W);
        let export_why = if self.album_running { "An export is running" } else { "The tray is empty" };
        let can_rotate = self.lightbox.is_some() || (self.selected.is_some() && matches!(self.picked, Some(Ok(_))));
        let rotate_why = match self.picked {
            Some(Err(_)) if self.selected.is_some() => "Editing is off for this photo",
            _ => "Select a photo first",
        };
        let bar = row![
            tray_box,
            rule::vertical(1),
            off_tool("Add to", NO_ALBUMS),
            off_tool("Print", "No print engine yet"),
            off_tool("Email", NO_WEB),
            off_tool("Collage", "No collage engine yet"),
            off_tool("BlogThis!", NO_WEB),
            off_tool("Order", NO_WEB),
            tool("Export", (!self.album_running && !tray.is_empty()).then_some(Message::ExportTray), export_why),
            space().width(Length::Fill),
            off_tool("Star", "Stars have no model yet"),
            tool("Rotate Left", can_rotate.then_some(Message::Rotate(RotateDir::Left)), rotate_why),
            tool("Rotate Right", can_rotate.then_some(Message::Rotate(RotateDir::Right)), rotate_why),
        ]
        .spacing(8)
        .padding(8)
        .height(Length::Shrink)
        .align_y(Alignment::Center);
        band(bar, BAND)
    }

    fn tray_thumb(&self, i: usize) -> Element<'_, Message> {
        let held = self.held.contains(&i);
        let inner: Element<'_, Message> = match &self.slots[i] {
            Slot::Ready(t) => image(t.handle.clone())
                .width(TRAY_THUMB)
                .height(TRAY_THUMB)
                .content_fit(ContentFit::Contain)
                .filter_method(FilterMethod::Linear)
                .rotation(Rotation::Solid(Radians(f32::from(self.turns[i]) * std::f32::consts::FRAC_PI_2)))
                .into(),
            _ => space().width(TRAY_THUMB).height(TRAY_THUMB).into(),
        };
        // A held photo is framed; the selection that is not held is not.
        container(inner)
            .padding(1)
            .style(move |_| {
                container::Style::default().background(PANEL).border(iced::Border {
                    color: if held { Color::from_rgb(0.3, 0.75, 0.4) } else { Color::from_rgb(0.3, 0.3, 0.32) },
                    width: if held { 2.0 } else { 1.0 },
                    radius: 2.0.into(),
                })
            })
            .into()
    }
}

fn band<'a>(content: impl Into<Element<'a, Message>>, color: Color) -> Element<'a, Message> {
    container(content).width(Length::Fill).style(move |_| container::Style::default().background(color)).into()
}

fn check(on: bool) -> &'static str {
    if on { "✓  " } else { "    " }
}

fn hint(why: &str) -> Element<'_, Message> {
    container(text(why).size(12)).padding([4, 8]).max_width(320).style(container::bordered_box).into()
}

fn with_hint<'a>(content: impl Into<Element<'a, Message>>, why: &'a str, at: Position) -> Element<'a, Message> {
    tooltip(content, hint(why), at).gap(4).into()
}

/// A toolbar or bottom bar button: enabled with a message, otherwise
/// disabled with `why` on hover.
fn tool<'a>(label: &'a str, on: Option<Message>, why: &'a str) -> Element<'a, Message> {
    let b = button(text(label).size(13)).padding([6, 12]).style(button::secondary).on_press_maybe(on.clone());
    if on.is_some() { b.into() } else { with_hint(b, why, Position::Top) }
}

fn off_tool<'a>(label: &'a str, why: &'a str) -> Element<'a, Message> {
    tool(label, None, why)
}

fn maybe<'a>(label: &'a str, on: Option<Message>, why: &'a str) -> Element<'a, Message> {
    let b = button(text(label).size(12)).padding([3, 10]).style(button::secondary).on_press_maybe(on.clone());
    if on.is_some() { b.into() } else { with_hint(b, why, Position::Top) }
}

/// A menu item: picks `on` and closes the menu, or is disabled with `why`.
fn item<'a>(label: &str, on: Option<Message>, why: &'a str) -> Element<'a, Message> {
    let enabled = on.is_some();
    let b = button(text(label.to_owned()).size(13))
        .width(Length::Fill)
        .padding([4, 10])
        .style(button::text)
        .on_press_maybe(on.map(|m| Message::Pick(Box::new(m))));
    if enabled { b.into() } else { with_hint(b, why, Position::Right) }
}

fn separator<'a>() -> Element<'a, Message> {
    container(rule::horizontal(1)).padding([3, 6]).into()
}
