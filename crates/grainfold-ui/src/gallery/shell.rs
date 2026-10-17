//! The window's bands, top to bottom, as Picasa 3.9 draws them in
//! `library-full.png`: the menu bar, the toolbar, the body (folder rail
//! beside the grid) and the status bar (a blue facts strip over the selection
//! tray and the photo actions). The Edit screen swaps the toolbar and the
//! body for its own (see [`super::edit_screen`]); the menu bar and the status
//! bar stay. An open menu and the About box are layers over the bands.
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
    date_label, file_name, photos, Gallery, MenuId, Message, Slot, CELL_DEFAULT, CELL_MAX, CELL_MIN, GRID_ID,
};
use crate::edit::RotateDir;
use crate::photo_grid::PhotoGrid;

/// The menu bar's height; an open menu drops from below it.
const MENU_H: f32 = 26.0;
/// Each menu title's width, so an open menu can drop from under its title.
const MENU_W: f32 = 58.0;
const MENU_PAD: f32 = 6.0;
const MENU_LIST_W: f32 = 300.0;
const TRAY_THUMB: f32 = 44.0;
/// The tray row's height; its vertical rule would otherwise fill the window.
const TRAY_H: f32 = 76.0;
/// The selection tray's share of the status bar, per `library-photo-tray.png`.
const TRAY_SHARE: f32 = 0.3;

pub(super) const FAINT: Color = Color::from_rgb(0.55, 0.55, 0.58);
pub(super) const BAND: Color = Color::from_rgb(0.13, 0.13, 0.14);
pub(super) const PANEL: Color = Color::from_rgb(0.10, 0.10, 0.11);
/// The muted blue of Picasa's facts strip.
const STRIP: Color = Color::from_rgb(0.24, 0.38, 0.52);

pub(super) const NO_ALBUMS: &str = "Albums have no model yet";
pub(super) const NO_WEB: &str = "grainfold has no web services";
const NO_STARS: &str = "Stars have no model yet";
const NO_PEOPLE: &str = "No face recognition yet";
const NO_PLACES: &str = "No places yet; geotags are not read";

const MENUS: [(MenuId, &str); 8] = [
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
    pub(super) fn view(&self) -> Element<'_, Message> {
        let (top, body) = match &self.lightbox {
            Some(lb) => (self.edit_nav(lb), self.edit_body(lb)),
            None => (self.toolbar(), self.body()),
        };
        let shell = column![
            self.menu_bar(),
            rule::horizontal(1),
            top,
            rule::horizontal(1),
            body,
            self.status_bar()
        ];
        let mut layers = stack![shell].width(Length::Fill).height(Length::Fill);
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

    fn menu_bar(&self) -> Element<'_, Message> {
        let titles = MENUS.iter().map(|&(id, name)| {
            button(text(name).size(13).width(Length::Fill).center())
                .width(MENU_W)
                .padding([4, 0])
                .style(if self.menu == Some(id) { button::secondary } else { button::text })
                .on_press(Message::Menu(Some(id)))
                .into()
        });
        band(row(titles).padding([0.0, MENU_PAD]).height(MENU_H).align_y(Alignment::Center), BAND)
    }

    /// Each menu's items in the order the menu captures show them. Folder,
    /// Picture and Create were not captured; theirs follow Picasa 3.9's
    /// context menu and are marked so in the layout spec. grainfold's own
    /// additions (album export, the metadata choice, undo and redo, full
    /// screen) sit with the group they belong to.
    fn menu_list(&self, m: MenuId) -> Element<'_, Message> {
        let n = self.config.entries.len();
        let (undo, redo) = self.history_state();
        let current = self.current();
        let in_edit = self.lightbox.is_some();
        let no_pick = "Select a photo first";
        let editable = self.lightbox.as_ref().is_some_and(|lb| lb.stack.is_ok());
        let export_one = match (in_edit, current) {
            (true, _) => editable.then_some(Message::Export),
            (false, Some(_)) => (!self.album_running).then_some(Message::ExportTray),
            (false, None) => None,
        };
        let rotate = |dir| (if in_edit { editable } else { matches!(self.picked, Some(Ok(_))) }).then_some(Message::Rotate(dir));
        let items: Vec<Element<'_, Message>> = match m {
            MenuId::File => vec![
                item("New Album...    Ctrl+N", None, NO_ALBUMS),
                separator(),
                item("Add Folder to Picasa...", None, "grainfold shows the folder it was opened on"),
                item("Add File to Picasa...    Ctrl+O", None, "grainfold shows the folder it was opened on"),
                item("Import From...    Ctrl+M", None, "No import engine yet"),
                item("Import from Picasa Web Albums...", None, NO_WEB),
                separator(),
                item("Open File(s) in an Editor    Ctrl+Shift+O", None, "No external editor hand-off yet"),
                separator(),
                item("Move to New Folder...", None, "Moving photos is not built yet"),
                item("Rename...    F2", None, "Renaming photos is not built yet"),
                separator(),
                item("Save    Ctrl+S", None, "Edits save themselves to .picasa.ini as you make them"),
                item("Revert", None, "No revert yet; Undo walks back one edit at a time"),
                separator(),
                item("Save As...", None, "Use Export Picture to Folder"),
                item("Save a Copy", None, "Use Export Picture to Folder"),
                item("Export Picture to Folder...", export_one, if in_edit { "Editing is off for this photo" } else { no_pick }),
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
                separator(),
                item("Locate on Disk    Ctrl+Enter", None, "Revealing files is not built yet"),
                item("Delete from Disk    Delete", None, "Deleting photos is not built yet"),
                separator(),
                item("Print...    Ctrl+P", None, "No print engine yet"),
                item("E-Mail...    Ctrl+E", None, NO_WEB),
                item("Order Prints...", None, NO_WEB),
                separator(),
                item("Exit", Some(Message::Exit), ""),
            ],
            MenuId::Edit => vec![
                item("Undo    Cmd+Z", undo.ok().map(|()| Message::Undo), undo.err().unwrap_or_default()),
                item("Redo    Cmd+Shift+Z", redo.ok().map(|()| Message::Redo), redo.err().unwrap_or_default()),
                separator(),
                item("Cut    Ctrl+X", None, "Moving photos is not built yet"),
                item("Copy    Ctrl+C", None, "No clipboard support yet"),
                item("Paste    Ctrl+V", None, "No clipboard support yet"),
                separator(),
                item("Copy All Effects", None, "Copying edits between photos is not built yet"),
                item("Paste All Effects", None, "Copying edits between photos is not built yet"),
                separator(),
                item("Copy Text", None, "Captions are not stored yet"),
                item("Paste Text", None, "Captions are not stored yet"),
                separator(),
                item("Select All    Ctrl+A", None, "Selecting several photos is not built yet"),
                item("Select Starred", None, NO_STARS),
                item("Invert Selection    Ctrl+I", None, "Selecting several photos is not built yet"),
                item(
                    "Clear Selection",
                    (!in_edit && self.selected.is_some()).then_some(Message::Deselect),
                    if in_edit { "Go back to the library first" } else { "Nothing is selected" },
                ),
                separator(),
                match current {
                    Some(i) => item(
                        if self.strip[i] { "Unmark Strip Metadata    M" } else { "Mark to Strip Metadata    M" },
                        Some(Message::MarkStrip(i, !self.strip[i])),
                        "",
                    ),
                    None => item("Mark to Strip Metadata    M", None, no_pick),
                },
            ],
            MenuId::View => vec![
                item(
                    &format!("{}Library View", check(!in_edit)),
                    in_edit.then_some(Message::Close),
                    "The library is showing",
                ),
                item(&format!("{}Small Thumbnails", check(self.cell == CELL_MIN)), Some(Message::Zoom(CELL_MIN)), ""),
                item(
                    &format!("{}Normal Thumbnails", check(self.cell == CELL_DEFAULT)),
                    Some(Message::Zoom(CELL_DEFAULT)),
                    "",
                ),
                item(
                    &format!("{}Edit View    Enter", check(in_edit)),
                    current.filter(|_| !in_edit).map(Message::Edit),
                    if in_edit { "The Edit screen is showing" } else { no_pick },
                ),
                separator(),
                item("Properties", None, "The properties panel is not built yet"),
                item("Tags    Ctrl+T", None, "Tags have no model yet"),
                item("People", None, NO_PEOPLE),
                item("Places", None, NO_PLACES),
                item("Show Edit Controls", None, "The Edit screen always shows its controls"),
                separator(),
                item("Slideshow    Ctrl+4", None, "No slideshow yet"),
                item("Timeline    Ctrl+5", None, "No timeline yet"),
                separator(),
                item("Search Options", None, "Search matches file names and captions only"),
                item("Small Pictures", None, "No small-picture filter yet"),
                item("Hidden Pictures", None, "Hiding photos is not built yet"),
                separator(),
                item("Use Color Management", None, "No display colour management yet"),
                item(if self.fullscreen { "Display Mode: Exit Full Screen" } else { "Display Mode: Full Screen" }, Some(Message::FullScreen), ""),
                separator(),
                item("Thumbnail Caption", None, "Thumbnails always show the file name"),
                item("Folder View", None, "The flat folder list is the only folder view"),
            ],
            MenuId::Folder => vec![
                item("Add a Description...", None, "Folder descriptions are not stored yet"),
                separator(),
                item("Refresh Thumbnails", None, "Thumbnails refresh when a photo's file changes"),
                item("Sort by", None, "Folders sort by date only"),
                item("Hide Folder", None, "Hiding folders is not built yet"),
                item("Locate on Disk", None, "Revealing files is not built yet"),
                separator(),
                item("Remove from Picasa", None, "grainfold shows the folder it was opened on"),
                item("Move Folder...", None, "Moving folders is not built yet"),
                item("Delete Folder", None, "Deleting folders is not built yet"),
                separator(),
                item("Upload to Web Albums...", None, NO_WEB),
                item("Export as HTML Page...", None, "No HTML export yet"),
            ],
            MenuId::Picture => vec![
                item("Edit Picture", current.filter(|_| !in_edit).map(Message::Edit), if in_edit { "The photo is open" } else { no_pick }),
                separator(),
                item("Rotate Clockwise", rotate(RotateDir::Right), "Select an editable photo first"),
                item("Rotate Counter-Clockwise", rotate(RotateDir::Left), "Select an editable photo first"),
                separator(),
                item("Batch Edit", None, "Selecting several photos is not built yet"),
                item("Star", None, NO_STARS),
                item("Picture Properties...", None, "The properties panel is not built yet"),
            ],
            MenuId::Create => vec![
                item("Make a Gift CD...", None, "No disc writer yet"),
                item("Picture Collage...", None, "No collage engine yet"),
                item("Movie", None, "No movie maker yet"),
                item("Make a Poster...", None, "No poster engine yet"),
                item("Set as Desktop", None, "Setting the desktop is not built yet"),
                item("Screensaver", None, "No screensaver yet"),
            ],
            MenuId::Tools => vec![
                item("Folder Manager...", None, "grainfold shows the folder it was opened on"),
                item("Upload Manager...", None, NO_WEB),
                item("People Manager...", None, NO_PEOPLE),
                separator(),
                item("Configure Photo Viewer...", None, "No photo viewer yet"),
                item("Configure Screensaver...", None, "No screensaver yet"),
                separator(),
                item("Back Up Pictures...", None, "No backup engine yet"),
                item("Batch Upload...", None, NO_WEB),
                item("Adjust Date and Time...", None, "Photo dates are not read yet"),
                item("Download Name Tags from Picasa Web Albums", None, NO_WEB),
                separator(),
                item("Upload", None, NO_WEB),
                item("Geotag", None, NO_PLACES),
                item("Experimental", None, "No experimental features"),
                separator(),
                item("Configure Buttons...", None, "The buttons are fixed"),
                item("Options...", None, "No options yet"),
            ],
            MenuId::Help => vec![
                item("Help Contents and Index    F1", None, "No help pages yet"),
                item("Keyboard Shortcuts", None, "No shortcut list yet"),
                separator(),
                item("Picasa Forums", None, NO_WEB),
                item("Online ReadMe", None, NO_WEB),
                item("Release Notes", None, NO_WEB),
                item("Privacy Policy", None, NO_WEB),
                item("Terms", None, NO_WEB),
                separator(),
                item("Check for Updates", None, NO_WEB),
                separator(),
                item("About grainfold", Some(Message::About(true)), ""),
            ],
        };
        container(scrollable(column(items).spacing(0)))
            .width(MENU_LIST_W)
            .padding(4)
            .style(|t| container::bordered_box(t).background(BAND))
            .into()
    }

    /// Per `library-toolbar.png`: Import, add to album, the two folder view
    /// modes, a view dropdown and a people button on the left; the Filters
    /// group and its slider in the centre; the long search field on the right.
    fn toolbar(&self) -> Element<'_, Message> {
        let selected_view = with_hint(
            container(text("Flat").size(12)).padding([5, 10]).style(|t| {
                container::Style::default()
                    .background(Color::from_rgb(0.25, 0.35, 0.48))
                    .border(iced::Border { color: FAINT, width: 1.0, radius: 3.0.into() })
                    .color(iced::Theme::palette(t).text)
            }),
            "The flat folder list, the only view so far",
            Position::Bottom,
        );
        let filters = column![
            text("Filters").size(10).color(FAINT),
            row![
                icon_tool("★", NO_STARS),
                icon_tool("↑", NO_WEB),
                icon_tool("☺", NO_PEOPLE),
                icon_tool("▤", "Movies are not supported yet"),
                icon_tool("⚲", NO_PLACES),
                with_hint(off_slider(0.0, 110.0), "No photo dates are read yet, so there is nothing to filter by", Position::Bottom),
            ]
            .spacing(2)
            .align_y(Alignment::Center),
        ]
        .spacing(1);
        let bar = row![
            off_tool("Import", "No import engine yet; grainfold reads the folder it was opened on"),
            icon_tool("+▣", NO_ALBUMS),
            row![selected_view, icon_tool("Tree", "No tree view yet")].spacing(0),
            icon_tool("▾", "No view options yet"),
            icon_tool("☺▸", NO_PEOPLE),
            space().width(Length::FillPortion(2)),
            filters,
            space().width(12),
            with_hint(
                container(text("⌕").size(16)).padding([2, 6]),
                "Matches file names and captions. EXIF, keywords and albums are not searched yet",
                Position::Bottom,
            ),
            text_input("", &self.search).on_input(Message::Search).width(Length::FillPortion(5)).size(13).padding([4, 8]),
        ]
        .spacing(6)
        .padding([4, 8])
        .align_y(Alignment::Center);
        band(bar, BAND)
    }

    fn body(&self) -> Element<'_, Message> {
        let divider = mouse_area(
            container(space().width(4).height(Length::Fill))
                .style(|_| container::Style::default().background(Color::from_rgb(0.2, 0.2, 0.22))),
        )
        .on_press(Message::ResizeStart)
        .interaction(mouse::Interaction::ResizingHorizontally);
        row![
            container(self.left_panel()).width(self.rail_width()).height(Length::Fill).style(|_| {
                container::Style::default().background(PANEL)
            }),
            divider,
            self.grid_area(),
        ]
        .height(Length::Fill)
        .into()
    }

    /// Per `library-left-panel.png`: a `Folders (N)` header over a flat list
    /// of `name (count)` rows, newest first. Albums, People and Places follow
    /// beneath, at zero, with the reason.
    fn left_panel(&self) -> Element<'_, Message> {
        let arrow = if self.collapsed[0] { "▸" } else { "▾" };
        let mut col = column![button(text(format!("{arrow} Folders ({})", self.folders.len())).size(13))
            .width(Length::Fill)
            .padding([4, 6])
            .style(button::secondary)
            .on_press(Message::Collapse(0))]
        .spacing(0);
        if !self.collapsed[0] {
            for (f, folder) in self.folders.iter().enumerate() {
                col = col.push(
                    button(text(format!("{} ({})", folder.name, folder.range.len())).size(12).wrapping(text::Wrapping::None))
                        .width(Length::Fill)
                        .padding([3, 14])
                        .style(if self.folder == Some(f) { button::primary } else { button::text })
                        .on_press(Message::PickFolder(Some(f))),
                );
            }
        }
        for (name, why) in [("Albums", NO_ALBUMS), ("People", NO_PEOPLE), ("Places", NO_PLACES)] {
            col = col.push(with_hint(
                container(text(format!("▸ {name} (0)")).size(13).color(FAINT)).padding([4, 6]).width(Length::Fill),
                why,
                Position::Right,
            ));
        }
        scrollable(col).height(Length::Fill).into()
    }

    fn grid_area(&self) -> Element<'_, Message> {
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
        area.push(grid).width(Length::Fill).height(Length::Fill).into()
    }

    /// The facts strip's text: `Folder > file`, date, pixel size, file size,
    /// and the photo's place among those shown. Facts not read yet are left
    /// out rather than guessed.
    fn facts_line(&self) -> String {
        let Some(i) = self.current() else {
            return format!("{}, {} thumbnails ready, {} failed", photos(self.config.entries.len()), self.ready, self.failed);
        };
        let mut parts = vec![format!("{} > {}", self.folders[self.folder_of[i]].name, file_name(&self.config.entries[i].path))];
        if let Some((_, f)) = self.facts.as_ref().filter(|(f, _)| *f == i) {
            parts.extend(f.modified.map(|m| date_label(Some(m))));
            parts.extend(f.info.dimensions.map(|(w, h)| format!("{w}x{h} pixels")));
            parts.extend(f.bytes.map(size_label));
        }
        if let Some(p) = self.pos_of(i) {
            parts.push(format!("({} of {})", p + 1, self.shown.len()));
        }
        parts.join("     ")
    }

    /// Per `library-photo-tray.png` and `edit-caption.png`: the blue facts
    /// strip, then the selection tray on the left, the star, rotate and
    /// output buttons in the middle, and the zoom slider and the people,
    /// places, tags and info buttons on the right.
    pub(super) fn status_bar(&self) -> Element<'_, Message> {
        let in_edit = self.lightbox.is_some();
        let marked = self.strip.iter().filter(|&&s| s).count();
        let metadata = match (self.keep_metadata, marked) {
            (false, _) => "exports strip all metadata".to_owned(),
            (true, 0) => "exports keep metadata".to_owned(),
            (true, m) => format!("{m} marked STRIP"),
        };
        let action = self.lightbox.as_ref().map_or(self.status.as_str(), |lb| lb.status.as_str());
        let notes: Vec<&str> =
            [self.album_status.as_str(), action, metadata.as_str()].into_iter().filter(|s| !s.is_empty()).collect();
        let strip = container(
            row![
                space().width(Length::Fill),
                text(self.facts_line()).size(12).color(Color::WHITE),
                space().width(Length::Fill),
                text(notes.join("  |  ")).size(11).color(Color::from_rgb(0.82, 0.88, 0.95)),
            ]
            .spacing(10)
            .padding([2, 10])
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .style(|_| container::Style::default().background(STRIP));

        let tray = self.tray();
        let thumbs: Element<'_, Message> = if tray.is_empty() {
            space().width(TRAY_THUMB).height(TRAY_THUMB).into()
        } else {
            scrollable(row(tray.iter().map(|&i| self.tray_thumb(i))).spacing(4))
                .direction(scrollable::Direction::Horizontal(scrollable::Scrollbar::new().width(3).scroller_width(3)))
                .height(TRAY_THUMB + 6.0)
                .into()
        };
        let label = if self.held.is_empty() { "Selection".to_owned() } else { format!("Selection, {} held", self.held.len()) };
        let can_hold = self.selected.is_some_and(|i| !self.held.contains(&i));
        let tray_box = row![
            thumbs,
            container(text(label).size(12).color(FAINT)).center_x(Length::Fill),
            column![
                small_tool("Hold", can_hold.then_some(Message::Hold), "Select a photo that is not already held"),
                small_tool("Clear", (!self.held.is_empty()).then_some(Message::ClearTray), "Nothing is held"),
                small_tool("Album", None, NO_ALBUMS),
            ]
            .spacing(2),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .width(self.window.width * TRAY_SHARE);

        let can_rotate = match &self.lightbox {
            Some(lb) => lb.stack.is_ok(),
            None => self.selected.is_some() && matches!(self.picked, Some(Ok(_))),
        };
        let rotate_why = match (&self.lightbox, &self.picked) {
            (Some(_), _) => "Editing is off for this photo",
            (None, Some(Err(_))) if self.selected.is_some() => "Editing is off for this photo",
            _ => "Select a photo first",
        };
        let (export, export_why) = if in_edit {
            let lb = self.lightbox.as_ref();
            let ready = lb.is_some_and(|lb| !lb.exporting && lb.base.is_some() && lb.stack.is_ok());
            (ready.then_some(Message::Export), "The photo is still opening, exporting, or not editable")
        } else {
            (
                (!self.album_running && !tray.is_empty()).then_some(Message::ExportTray),
                if self.album_running { "An export is running" } else { "Select or hold a photo first" },
            )
        };
        let actions = column![
            row![
                icon_tool("☆", NO_STARS),
                tool("⟲", can_rotate.then_some(Message::Rotate(RotateDir::Left)), rotate_why),
                tool("⟳", can_rotate.then_some(Message::Rotate(RotateDir::Right)), rotate_why),
            ]
            .spacing(4),
            row![
                with_hint(
                    button(text("Share").size(13).width(Length::Fill).center()).width(110).padding([6, 0]).style(button::success),
                    NO_WEB,
                    Position::Top,
                ),
                off_tool("Email", NO_WEB),
                off_tool("Print", "No print engine yet"),
                tool("Export", export, export_why),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .spacing(4);

        let mut right = row![].spacing(6).align_y(Alignment::Center);
        if in_edit {
            right = right
                .push(icon_tool("▢", "Single view is the only view; there is no other to switch to"))
                .push(icon_tool("1:1", "Zooming the photo is not built yet"));
        }
        let zoom: Element<'_, Message> = if in_edit {
            with_hint(off_slider(0.0, 120.0), "Zooming the photo is not built yet", Position::Top)
        } else {
            row![
                text("-").size(14),
                slider(CELL_MIN..=CELL_MAX, self.cell, Message::Zoom).width(120),
                text("+").size(14),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .into()
        };
        right = right
            .push(zoom)
            .push(space().width(12))
            .push(icon_tool("☺", NO_PEOPLE))
            .push(icon_tool("⚲", NO_PLACES))
            .push(icon_tool("⌗", "Tags have no model yet"))
            .push(icon_tool("i", "The properties panel is not built yet"));

        let tray_row = row![tray_box, rule::vertical(1), actions, space().width(Length::Fill), right]
            .height(TRAY_H)
            .spacing(10)
            .padding([4, 8])
            .align_y(Alignment::Center);
        column![strip, band(tray_row, BAND)].into()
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

/// A file size as Picasa writes it: `427KB`, or `3.1MB` past a megabyte.
pub(super) fn size_label(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1}MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{}KB", bytes.div_ceil(1024))
    }
}

pub(super) fn band<'a>(content: impl Into<Element<'a, Message>>, color: Color) -> Element<'a, Message> {
    container(content).width(Length::Fill).style(move |_| container::Style::default().background(color)).into()
}

fn check(on: bool) -> &'static str {
    if on { "✓  " } else { "    " }
}

fn hint(why: &str) -> Element<'_, Message> {
    container(text(why).size(12)).padding([4, 8]).max_width(320).style(container::bordered_box).into()
}

pub(super) fn with_hint<'a>(content: impl Into<Element<'a, Message>>, why: &'a str, at: Position) -> Element<'a, Message> {
    tooltip(content, hint(why), at).gap(4).into()
}

/// A button: enabled with a message, otherwise disabled with `why` on hover.
pub(super) fn tool<'a>(label: &'a str, on: Option<Message>, why: &'a str) -> Element<'a, Message> {
    let b = button(text(label).size(13)).padding([5, 10]).style(button::secondary).on_press_maybe(on.clone());
    if on.is_some() { b.into() } else { with_hint(b, why, Position::Top) }
}

pub(super) fn off_tool<'a>(label: &'a str, why: &'a str) -> Element<'a, Message> {
    tool(label, None, why)
}

/// A compact disabled button standing in for one of Picasa's icon buttons.
pub(super) fn icon_tool<'a>(glyph: &'a str, why: &'a str) -> Element<'a, Message> {
    with_hint(button(text(glyph).size(13)).padding([4, 8]).style(button::secondary), why, Position::Bottom)
}

fn small_tool<'a>(label: &'a str, on: Option<Message>, why: &'a str) -> Element<'a, Message> {
    let b = button(text(label).size(11)).width(54).padding([2, 6]).style(button::secondary).on_press_maybe(on.clone());
    if on.is_some() { b.into() } else { with_hint(b, why, Position::Top) }
}

/// A slider drawn disabled: a track and a knob at `at` (0 to 1), no input.
pub(super) fn off_slider<'a>(at: f32, width: f32) -> Element<'a, Message> {
    let off = Color::from_rgb(0.3, 0.3, 0.33);
    let track = container(space().width(width).height(4)).style(move |_| container::Style::default().background(off));
    let knob = container(space().width(10).height(14)).style(move |_| {
        container::Style::default().background(Color::from_rgb(0.4, 0.4, 0.43)).border(iced::Border {
            radius: 2.0.into(),
            ..iced::Border::default()
        })
    });
    stack![
        container(track).height(16).align_y(Alignment::Center),
        row![space().width((width - 10.0) * at.clamp(0.0, 1.0)), knob],
    ]
    .into()
}

/// A menu item: picks `on` and closes the menu, or is disabled with `why`.
fn item<'a>(label: &str, on: Option<Message>, why: &'a str) -> Element<'a, Message> {
    let enabled = on.is_some();
    let b = button(text(label.to_owned()).size(13))
        .width(Length::Fill)
        .padding([3, 10])
        .style(button::text)
        .on_press_maybe(on.map(|m| Message::Pick(Box::new(m))));
    if enabled { b.into() } else { with_hint(b, why, Position::Right) }
}

fn separator<'a>() -> Element<'a, Message> {
    container(rule::horizontal(1)).padding([2, 6]).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_as_picasa_writes_them() {
        assert_eq!(size_label(12 * 1024), "12KB");
        assert_eq!(size_label(437_000), "427KB");
        assert_eq!(size_label(1), "1KB");
        assert_eq!(size_label(3_250_000), "3.1MB");
    }
}
