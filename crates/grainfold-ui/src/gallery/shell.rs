//! The window's bands, top to bottom, as Picasa 3.9 draws them in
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
    button, column, container, image, mouse_area, opaque, row, scrollable, slider, space, stack,
    text, text_input, tooltip,
};
use iced::{mouse, Alignment, Color, ContentFit, Element, Length, Radians, Rotation};

use super::{
    date_label, file_name, photos, Gallery, MenuId, Message, Slot, CELL_DEFAULT, CELL_MAX,
    CELL_MIN, GRID_ID,
};
use crate::edit::RotateDir;
use crate::icons::{icon, Glyph};
use crate::metrics::Metrics;
use crate::photo_grid::{HeaderStyle, PhotoGrid};
use crate::theme;

/// The selection tray's share of the status bar, per `library-photo-tray.png`.
const TRAY_SHARE: f32 = 0.3;

pub(super) const NO_ALBUMS: &str = "Albums have no model yet";
pub(super) const NO_WEB: &str = "grainfold has no web services";
const NO_STARS: &str = "Stars have no model yet";
const NO_PEOPLE: &str = "No face recognition yet";
const NO_PLACES: &str = "No places yet; geotags are not read";
const NO_TAGS: &str = "Tags have no model yet";
const NO_INFO: &str = "The properties panel is not built yet";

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
    pub(super) fn m(&self) -> &Metrics {
        &self.metrics
    }

    pub(super) fn view(&self) -> Element<'_, Message> {
        let m = self.m();
        let (top, body) = match &self.lightbox {
            Some(lb) => (self.edit_nav(lb), self.edit_body(lb)),
            None => (self.toolbar(), self.body()),
        };
        let shell = column![
            self.menu_bar(),
            self.rule(),
            top,
            self.rule(),
            body,
            self.status_bar()
        ];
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
            } else {
                let at = MENUS.iter().position(|(id, _)| *id == menu).unwrap_or(0) as f32
                    * m.menu_w
                    + m.gutter;
                column![space().height(m.menu_h), row![space().width(at), list]].into()
            };
            layers = layers
                .push(
                    mouse_area(space().width(Length::Fill).height(Length::Fill))
                        .on_press(Message::Menu(None)),
                )
                .push(placed);
        }
        if let Some(focus) = self.panel {
            layers = layers.push(self.settings_panel(focus));
        }
        if self.about {
            layers = layers.push(opaque(
                mouse_area(
                    container(
                        container(
                            column![
                                text("grainfold").size(m.text.title + 4.0),
                                text(format!("Version {}", env!("CARGO_PKG_VERSION"))).size(m.text.body),
                                text("A photo organiser after Picasa 3.9. Edits live in .picasa.ini beside your photos.")
                                    .size(m.text.small),
                                button(text("Close").size(m.text.body))
                                    .style(theme::raised)
                                    .padding([m.pad * 0.5, m.pad * 2.0])
                                    .on_press(Message::About(false)),
                            ]
                            .spacing(m.pad * 2.0),
                        )
                        .padding(m.gutter * 2.0)
                        .style(theme::popup),
                    )
                    .center(Length::Fill)
                    .style(|_| container::Style::default().background(Color::from_rgba(0.0, 0.0, 0.0, 0.35))),
                )
                .on_press(Message::About(false)),
            ));
        }
        layers.into()
    }

    /// A one-pixel line in Picasa's rule grey.
    pub(super) fn rule(&self) -> Element<'_, Message> {
        container(space().width(Length::Fill).height(self.m().hairline))
            .style(theme::fill(theme::RULE))
            .into()
    }

    fn menu_bar(&self) -> Element<'_, Message> {
        let m = self.m();
        let titles = MENUS.iter().map(|&(id, name)| {
            button(text(name).size(m.text.body).width(Length::Fill).center())
                .width(m.menu_w)
                .height(Length::Fill)
                .padding(0)
                .style(if self.menu == Some(id) {
                    theme::tool_on
                } else {
                    theme::tool
                })
                .on_press(Message::Menu(Some(id)))
                .into()
        });
        band(
            row(titles)
                .padding([0.0, m.gutter])
                .height(m.menu_h)
                .align_y(Alignment::Center),
            theme::MENU_BAR,
        )
    }

    /// Each menu's items in the order the menu captures show them. Folder,
    /// Picture and Create were not captured; theirs follow Picasa 3.9's
    /// context menu and are marked so in the layout spec. grainfold's own
    /// additions (album export, the metadata choice, undo and redo, full
    /// screen) sit with the group they belong to.
    fn menu_list(&self, menu: MenuId) -> Element<'_, Message> {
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
        let rotate = |dir| {
            (if in_edit {
                editable
            } else {
                matches!(self.picked, Some(Ok(_)))
            })
            .then_some(Message::Rotate(dir))
        };
        let item = |label: &str, on: Option<Message>, why: &'static str| self.item(label, on, why);
        let sep = || self.separator();
        let items: Vec<Element<'_, Message>> = match menu {
            MenuId::File => vec![
                item("New Album...    Ctrl+N", None, NO_ALBUMS),
                sep(),
                item("Add Folder to Picasa...", None, "grainfold shows the folder it was opened on"),
                item("Add File to Picasa...    Ctrl+O", None, "grainfold shows the folder it was opened on"),
                item("Import From...    Ctrl+M", None, "No import engine yet"),
                item("Import from Picasa Web Albums...", None, NO_WEB),
                sep(),
                item("Open File(s) in an Editor    Ctrl+Shift+O", None, "No external editor hand-off yet"),
                sep(),
                item("Move to New Folder...", None, "Moving photos is not built yet"),
                item("Rename...    F2", None, "Renaming photos is not built yet"),
                sep(),
                item("Save    Ctrl+S", None, "Edits save themselves to .picasa.ini as you make them"),
                item("Revert", None, "No revert yet; Undo walks back one edit at a time"),
                sep(),
                item("Save As...", None, "Use Export Picture to Folder"),
                item("Save a Copy", None, "Use Export Picture to Folder"),
                item(
                    "Export Picture to Folder...",
                    export_one,
                    if in_edit { "Editing is off for this photo" } else { no_pick },
                ),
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
                sep(),
                item("Locate on Disk    Ctrl+Enter", None, "Revealing files is not built yet"),
                item("Delete from Disk    Delete", None, "Deleting photos is not built yet"),
                sep(),
                item("Print...    Ctrl+P", None, "No print engine yet"),
                item("E-Mail...    Ctrl+E", None, NO_WEB),
                item("Order Prints...", None, NO_WEB),
                sep(),
                item("Exit", Some(Message::Exit), ""),
            ],
            MenuId::Edit => vec![
                item("Undo    Cmd+Z", undo.ok().map(|()| Message::Undo), undo.err().unwrap_or_default()),
                item("Redo    Cmd+Shift+Z", redo.ok().map(|()| Message::Redo), redo.err().unwrap_or_default()),
                sep(),
                item("Cut    Ctrl+X", None, "Moving photos is not built yet"),
                item("Copy    Ctrl+C", None, "No clipboard support yet"),
                item("Paste    Ctrl+V", None, "No clipboard support yet"),
                sep(),
                item("Copy All Effects", None, "Copying edits between photos is not built yet"),
                item("Paste All Effects", None, "Copying edits between photos is not built yet"),
                sep(),
                item("Copy Text", None, "Captions are not stored yet"),
                item("Paste Text", None, "Captions are not stored yet"),
                sep(),
                item("Select All    Ctrl+A", None, "Selecting several photos is not built yet"),
                item("Select Starred", None, NO_STARS),
                item("Invert Selection    Ctrl+I", None, "Selecting several photos is not built yet"),
                item(
                    "Clear Selection",
                    (!in_edit && self.selected.is_some()).then_some(Message::Deselect),
                    if in_edit { "Go back to the library first" } else { "Nothing is selected" },
                ),
                sep(),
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
                item(&format!("{}Library View", check(!in_edit)), in_edit.then_some(Message::Close), "The library is showing"),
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
                sep(),
                item("Properties", None, NO_INFO),
                item("Tags    Ctrl+T", None, NO_TAGS),
                item("People", None, NO_PEOPLE),
                item("Places", None, NO_PLACES),
                item("Show Edit Controls", None, "The Edit screen always shows its controls"),
                sep(),
                item("Slideshow    Ctrl+4", None, "No slideshow yet"),
                item("Timeline    Ctrl+5", None, "No timeline yet"),
                sep(),
                item("Search Options", None, "Search matches file names and captions only"),
                item("Small Pictures", None, "No small-picture filter yet"),
                item("Hidden Pictures", None, "Hiding photos is not built yet"),
                sep(),
                item("Use Color Management", None, "No display colour management yet"),
                item(
                    if self.fullscreen { "Display Mode: Exit Full Screen" } else { "Display Mode: Full Screen" },
                    Some(Message::FullScreen),
                    "",
                ),
                sep(),
                item(
                    &format!("{}Thumbnail Caption: File Name", check(self.prefs.captions)),
                    Some(Message::Captions(!self.prefs.captions)),
                    "",
                ),
                item("Folder View", None, "The flat folder list is the only folder view"),
            ],
            MenuId::Folder => vec![
                item("Add a Description...", None, "Folder descriptions are not stored yet"),
                sep(),
                item("Refresh Thumbnails", None, "Thumbnails refresh when a photo's file changes"),
                item("Sort by", None, "Folders sort by date only"),
                item("Hide Folder", None, "Hiding folders is not built yet"),
                item("Locate on Disk", None, "Revealing files is not built yet"),
                sep(),
                item("Remove from Picasa", None, "grainfold shows the folder it was opened on"),
                item("Move Folder...", None, "Moving folders is not built yet"),
                item("Delete Folder", None, "Deleting folders is not built yet"),
                sep(),
                item("Upload to Web Albums...", None, NO_WEB),
                item("Export as HTML Page...", None, "No HTML export yet"),
            ],
            MenuId::Picture => vec![
                item(
                    "Edit Picture",
                    current.filter(|_| !in_edit).map(Message::Edit),
                    if in_edit { "The photo is open" } else { no_pick },
                ),
                sep(),
                item("Rotate Clockwise", rotate(RotateDir::Right), "Select an editable photo first"),
                item("Rotate Counter-Clockwise", rotate(RotateDir::Left), "Select an editable photo first"),
                sep(),
                item("Batch Edit", None, "Selecting several photos is not built yet"),
                item("Star", None, NO_STARS),
                item("Picture Properties...", None, NO_INFO),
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
                sep(),
                item("Configure Photo Viewer...", None, "No photo viewer yet"),
                item("Configure Screensaver...", None, "No screensaver yet"),
                sep(),
                item("Back Up Pictures...", None, "No backup engine yet"),
                item("Batch Upload...", None, NO_WEB),
                item("Adjust Date and Time...", None, "Photo dates are not read yet"),
                item("Download Name Tags from Picasa Web Albums", None, NO_WEB),
                sep(),
                item("Upload", None, NO_WEB),
                item("Geotag", None, NO_PLACES),
                item("Experimental", None, "No experimental features"),
                sep(),
                item("Configure Buttons...", Some(Message::Menu(Some(MenuId::Settings))), ""),
                item("Options...", None, "No options dialog yet; the toolbar settings menu's Performance... panel holds the settings"),
            ],
            MenuId::Help => vec![
                item("Help Contents and Index    F1", None, "No help pages yet"),
                item("Keyboard Shortcuts", None, "No shortcut list yet"),
                sep(),
                item("Picasa Forums", None, NO_WEB),
                item("Online ReadMe", None, NO_WEB),
                item("Release Notes", None, NO_WEB),
                item("Privacy Policy", None, NO_WEB),
                item("Terms", None, NO_WEB),
                sep(),
                item("Check for Updates", None, NO_WEB),
                sep(),
                item("About grainfold", Some(Message::About(true)), ""),
            ],
            MenuId::Settings => vec![
                item(
                    &format!("{}Show Button Labels", check(self.prefs.labels)),
                    Some(Message::Labels(!self.prefs.labels)),
                    "",
                ),
                item(
                    &format!("{}Show File Names Under Thumbnails", check(self.prefs.captions)),
                    Some(Message::Captions(!self.prefs.captions)),
                    "",
                ),
                sep(),
                item("Performance...    Cmd+,", Some(Message::Panel(true)), ""),
            ],
        };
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

    /// Per `library-toolbar.png`: Import, add to album, the two folder view
    /// modes, a view dropdown and a people button on the left; the Filters
    /// group and its slider in the centre; the long search field on the
    /// right; and the gear for the toolbar settings menu at the end.
    fn toolbar(&self) -> Element<'_, Message> {
        let m = self.m();
        let views = row![
            self.icon_on(Glyph::Flat, "The flat folder list, the only view so far"),
            self.icon_button(Glyph::Tree, None, "No tree view yet"),
        ]
        .spacing(0);
        let filters = column![
            text("Filters").size(m.text.small).color(theme::FAINT),
            row![
                self.icon_button(Glyph::Star, None, NO_STARS),
                self.text_tool("\u{2191}", "Uploaded", None, NO_WEB),
                self.icon_button(Glyph::People, None, NO_PEOPLE),
                self.text_tool("\u{25a4}", "Movies", None, "Movies are not supported yet"),
                self.icon_button(Glyph::Places, None, NO_PLACES),
                self.hint(
                    off_slider(0.0, m.icon * 5.5, m),
                    "Date filter: no photo dates are read yet, so there is nothing to filter by",
                    Position::Bottom
                ),
            ]
            .spacing(m.hairline)
            .align_y(Alignment::Center),
        ]
        .spacing(0)
        .align_x(Alignment::Center);
        let settings_open = self.menu == Some(MenuId::Settings);
        let gear = self.hint(
            button(self.glyph_label(Glyph::Settings, false))
                .padding(m.pad * 0.5)
                .style(if settings_open {
                    theme::tool_on
                } else {
                    theme::tool
                })
                .on_press(Message::Menu(Some(MenuId::Settings))),
            "Toolbar settings: button labels, file-name captions and performance (Cmd+comma)",
            Position::Bottom,
        );
        let search = container(
            row![
                self.hint(
                    icon(Glyph::Zoom, m.icon, false),
                    "Search matches file names and captions. EXIF, keywords and albums are not searched yet",
                    Position::Bottom
                ),
                text_input("", &self.search)
                    .on_input(Message::Search)
                    .size(m.text.body)
                    .padding([m.pad * 0.5, m.pad]),
            ]
            .spacing(m.pad)
            .align_y(Alignment::Center),
        )
        .width(Length::FillPortion(5));
        let bar = row![
            self.icon_button(
                Glyph::Import,
                None,
                "No import engine yet; grainfold reads the folder it was opened on"
            ),
            self.icon_button(Glyph::AddToAlbum, None, NO_ALBUMS),
            views,
            self.text_tool("\u{25be}", "View Options", None, "No view options yet"),
            self.icon_button(Glyph::People, None, NO_PEOPLE),
            space().width(Length::FillPortion(2)),
            filters,
            space().width(m.gutter),
            search,
            gear,
        ]
        .spacing(m.pad)
        .padding([0.0, m.gutter])
        .height(m.toolbar_h)
        .align_y(Alignment::Center);
        band(bar, theme::TOOLBAR)
    }

    fn body(&self) -> Element<'_, Message> {
        let m = self.m();
        let divider = mouse_area(
            row![
                container(space().width(3.0).height(Length::Fill)).style(theme::fill(theme::RAIL)),
                container(space().width(m.hairline).height(Length::Fill))
                    .style(theme::fill(theme::RULE)),
            ]
            .height(Length::Fill),
        )
        .on_press(Message::ResizeStart)
        .interaction(mouse::Interaction::ResizingHorizontally);
        row![
            container(self.left_panel())
                .width(self.rail_width())
                .height(Length::Fill)
                .style(theme::fill(theme::RAIL)),
            divider,
            self.grid_area(),
        ]
        .height(Length::Fill)
        .into()
    }

    /// Per `library-left-panel.png`: a `Folders (N)` header over a flat list
    /// of `name (count)` rows, newest first, each led by its folder icon as
    /// `library-full.png` shows. Albums, People and Places follow beneath, at
    /// zero, with the reason. A name too long for the rail is cut with an
    /// ellipsis and shown whole on hover.
    fn left_panel(&self) -> Element<'_, Message> {
        let m = self.m();
        let folder_icon = (m.row_h * 0.7).round();
        let room = self.rail_width() - 2.0 * m.gutter - folder_icon - m.pad;
        let header = |label: String, on: Option<Message>| {
            button(text(label).size(m.text.header).color(theme::RAIL_TEXT))
                .width(Length::Fill)
                .height(m.row_h)
                .padding([0.0, m.gutter * 0.5])
                .style(|_, _| button::Style {
                    background: Some(theme::RAIL_HEADER.into()),
                    border: iced::Border {
                        color: theme::RAIL_HEADER_SHADE,
                        width: 1.0,
                        radius: 0.0.into(),
                    },
                    ..button::Style::default()
                })
                .on_press_maybe(on)
        };
        let arrow = if self.collapsed[0] {
            "\u{25b8}"
        } else {
            "\u{25be}"
        };
        let mut col = column![header(
            format!("{arrow} Folders ({})", self.folders.len()),
            Some(Message::Collapse(0))
        )]
        .spacing(0);
        if !self.collapsed[0] {
            for (f, folder) in self.folders.iter().enumerate() {
                // The count always shows; only the name is cut to make room.
                let count = format!(" ({})", folder.range.len());
                let full = format!("{}{count}", folder.name);
                let cut = Metrics::ellipsize(
                    &folder.name,
                    room - Metrics::text_width(&count, m.text.body),
                    m.text.body,
                )
                .map(|name| format!("{name}{count}"));
                let row_button = button(
                    container(
                        row![
                            icon(Glyph::Folder, folder_icon, false),
                            text(cut.clone().unwrap_or_else(|| full.clone()))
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
                .style(theme::rail_row(self.folder == Some(f)))
                .on_press(Message::PickFolder(Some(f)));
                col = col.push(if cut.is_some() {
                    self.hint(row_button, full, Position::Right)
                } else {
                    row_button.into()
                });
            }
        }
        for (name, why) in [
            ("Albums", NO_ALBUMS),
            ("People", NO_PEOPLE),
            ("Places", NO_PLACES),
        ] {
            col = col.push(
                self.hint(
                    container(
                        text(format!("\u{25b8} {name} (0)"))
                            .size(m.text.header)
                            .color(theme::DISABLED),
                    )
                    .padding([0.0, m.gutter * 0.5])
                    .height(m.row_h)
                    .align_y(Alignment::Center)
                    .width(Length::Fill),
                    why,
                    Position::Right,
                ),
            );
        }
        scrollable(col).height(Length::Fill).into()
    }

    fn grid_area(&self) -> Element<'_, Message> {
        let m = self.m();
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
                container(
                    row![
                        text(format!(
                            "Showing {}: {}",
                            what.join(", "),
                            photos(self.shown.len())
                        ))
                        .size(m.text.body),
                        button(text("Show all").size(m.text.body))
                            .padding([m.pad * 0.25, m.pad])
                            .style(theme::raised)
                            .on_press(Message::ShowAll),
                    ]
                    .spacing(m.pad * 2.0)
                    .align_y(Alignment::Center),
                )
                .padding([m.pad * 0.5, m.gutter])
                .width(Length::Fill)
                .style(theme::fill(theme::TOOLBAR)),
            );
        }
        let grid: Element<'_, Message> = if self.shown.is_empty() {
            container(
                text(if self.config.entries.is_empty() {
                    "No photos in this folder"
                } else {
                    "No photos match"
                })
                .size(m.text.body),
            )
            .center(Length::Fill)
            .style(theme::fill(theme::CANVAS))
            .into()
        } else {
            // The scrollable's padding is the gutter, so the folder icon and
            // the first thumbnail column share it; the header is inset by 0.
            let style = HeaderStyle {
                gutter: 0.0,
                ..HeaderStyle::new(m, self.prefs.labels)
            };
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
                st.container = st.container.background(theme::CANVAS);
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
    fn facts_line(&self) -> String {
        let Some(i) = self.current() else {
            return format!(
                "{}, {} thumbnails ready, {} failed",
                photos(self.config.entries.len()),
                self.ready,
                self.failed
            );
        };
        let mut parts = vec![format!(
            "{} > {}",
            self.folders[self.folder_of[i]].name,
            file_name(&self.config.entries[i].path)
        )];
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

    /// The left edge the status bar's text lines up on: the first thumbnail
    /// column in the library, the photo stage in the Edit screen.
    fn content_x(&self) -> f32 {
        let m = self.m();
        match self.lightbox {
            Some(_) => m.side_w + m.hairline + m.gutter,
            None => self.rail_width() + 3.0 + m.hairline + m.gutter,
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
            (false, _) => "exports strip all metadata".to_owned(),
            (true, 0) => "exports keep metadata".to_owned(),
            (true, n) => format!("{n} marked STRIP"),
        };
        let action = self
            .lightbox
            .as_ref()
            .map_or(self.status.as_str(), |lb| lb.status.as_str());
        let notes: Vec<&str> = [self.album_status.as_str(), action, metadata.as_str()]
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
                    theme::STRIP_TEXT
                ),
                space().width(Length::Fill),
                self.fitted(
                    notes,
                    notes_w,
                    m.text.small,
                    Color::from_rgb8(0xe4, 0xee, 0xf6)
                ),
            ]
            .spacing(m.gutter)
            .padding([0.0, m.gutter])
            .height(m.strip_h)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .style(theme::fill(theme::STRIP));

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
        let can_hold = self.selected.is_some_and(|i| !self.held.contains(&i));
        let tray_box = container(
            row![
                thumbs,
                container(text(label).size(m.text.body).color(theme::TRAY_LABEL))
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
                    self.icon_button(Glyph::Album, None, NO_ALBUMS),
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
        .style(theme::fill(theme::TRAY));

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
        // Picasa's Share is the widest button in the row, 110 of 2560 px.
        let share = self.hint(
            button(container(self.glyph_label(Glyph::Share, false)).center_x(Length::Fill))
                .width(
                    (m.icon * 5.5)
                        .max(self.window.width * 0.043)
                        .min(m.icon * 8.0),
                )
                .padding([m.pad * 0.5, m.pad])
                .style(theme::share),
            format!("Share: {NO_WEB}"),
            Position::Top,
        );
        let actions = column![
            row![
                self.icon_button(Glyph::Star, None, NO_STARS),
                self.icon_button(
                    Glyph::RotateLeft,
                    can_rotate.then_some(Message::Rotate(RotateDir::Left)),
                    rotate_why
                ),
                self.icon_button(
                    Glyph::RotateRight,
                    can_rotate.then_some(Message::Rotate(RotateDir::Right)),
                    rotate_why
                ),
            ]
            .spacing(m.hairline),
            row![
                share,
                self.icon_button(Glyph::Email, None, NO_WEB),
                self.icon_button(Glyph::Print, None, "No print engine yet"),
                self.icon_button(Glyph::Export, export, export_why),
            ]
            .spacing(m.pad)
            .align_y(Alignment::Center),
        ]
        .spacing(m.pad * 0.5);

        let mut right = row![].spacing(m.pad).align_y(Alignment::Center);
        if in_edit {
            right = right
                .push(self.text_tool(
                    "\u{25a2}",
                    "Single View",
                    None,
                    "Single view is the only view; there is no other to switch to",
                ))
                .push(self.text_tool(
                    "1:1",
                    "Actual Size",
                    None,
                    "Zooming the photo is not built yet",
                ));
        }
        let slider_w = m.icon * 6.0;
        let zoom: Element<'_, Message> = if in_edit {
            self.hint(
                row![
                    icon(Glyph::Zoom, m.icon, true),
                    off_slider(0.0, slider_w, m)
                ]
                .spacing(m.pad)
                .align_y(Alignment::Center),
                "Zoom: zooming the photo is not built yet",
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
            .push(self.icon_button(Glyph::People, None, NO_PEOPLE))
            .push(self.icon_button(Glyph::Places, None, NO_PLACES))
            .push(self.icon_button(Glyph::Tags, None, NO_TAGS))
            .push(self.icon_button(Glyph::Info, None, NO_INFO));

        let tray_row = row![
            tray_box,
            container(space().width(m.hairline).height(Length::Fill))
                .style(theme::fill(theme::RULE)),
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
        column![strip, band(tray_row, theme::TRAY_ACTIONS)].into()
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
                .rotation(Rotation::Solid(Radians(
                    f32::from(self.turns[i]) * std::f32::consts::FRAC_PI_2,
                )))
                .into(),
            _ => space().width(edge).height(edge).into(),
        };
        // A held photo is framed in green; the selection that is not held is not.
        container(inner)
            .padding(1)
            .style(move |_| {
                container::Style::default()
                    .background(theme::TRAY)
                    .border(iced::Border {
                        color: if held { theme::HELD } else { theme::RULE },
                        width: if held { 2.0 } else { 1.0 },
                        radius: 2.0.into(),
                    })
            })
            .into()
    }

    /// `content` with `why` in a box on hover.
    pub(super) fn hint<'a>(
        &self,
        content: impl Into<Element<'a, Message>>,
        why: impl Into<String>,
        at: Position,
    ) -> Element<'a, Message> {
        let m = self.m();
        let tip = container(text(why.into()).size(m.text.small).color(theme::INK))
            .padding([m.pad * 0.5, m.pad])
            .max_width(m.text.small * 30.0)
            .style(theme::popup);
        tooltip(content, tip, at).gap(4).into()
    }

    /// An icon, and its name beside it when labels are on.
    pub(super) fn glyph_label<'a>(&self, g: Glyph, dim: bool) -> Element<'a, Message> {
        let m = self.m();
        let colour = if g == Glyph::Share {
            Color::WHITE
        } else if dim {
            theme::DISABLED
        } else {
            theme::INK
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
        let m = self.m();
        let enabled = on.is_some();
        let b = button(self.glyph_label(g, !enabled))
            .padding(m.pad * 0.5)
            .style(theme::tool)
            .on_press_maybe(on);
        let tip = if enabled {
            g.name().to_owned()
        } else {
            format!("{}: {why}", g.name())
        };
        self.hint(b, tip, Position::Bottom)
    }

    /// An icon button shown pressed: the one folder view there is.
    fn icon_on<'a>(&self, g: Glyph, why: &'a str) -> Element<'a, Message> {
        let m = self.m();
        self.hint(
            container(self.glyph_label(g, false))
                .padding(m.pad * 0.5)
                .style(|t| {
                    let b = theme::tool_on(t, button::Status::Active);
                    container::Style::default()
                        .background(b.background.unwrap_or(Color::TRANSPARENT.into()))
                        .border(b.border)
                }),
            format!("{}: {why}", g.name()),
            Position::Bottom,
        )
    }

    /// A button with no icon in the set: a text glyph standing for Picasa's
    /// icon, its name on hover, and with labels on, the name too.
    pub(super) fn text_tool<'a>(
        &self,
        glyph: &'a str,
        name: &'a str,
        on: Option<Message>,
        why: &'a str,
    ) -> Element<'a, Message> {
        let m = self.m();
        let enabled = on.is_some();
        let colour = if enabled { theme::INK } else { theme::DISABLED };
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
            .style(theme::tool)
            .on_press_maybe(on);
        self.hint(
            b,
            if enabled {
                name.to_owned()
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
    fn item<'a>(&self, label: &str, on: Option<Message>, why: &'a str) -> Element<'a, Message> {
        let m = self.m();
        let enabled = on.is_some();
        let b = button(
            text(label.to_owned())
                .size(m.text.body)
                .wrapping(text::Wrapping::None),
        )
        .width(Length::Fill)
        .padding([(m.row_h - m.text.body * 1.3) / 2.0, m.gutter])
        .style(theme::menu_item)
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
                .style(theme::fill(theme::RULE_SOFT)),
        )
        .padding([m.pad * 0.5, m.pad])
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

pub(super) fn band<'a>(
    content: impl Into<Element<'a, Message>>,
    color: Color,
) -> Element<'a, Message> {
    container(content)
        .width(Length::Fill)
        .style(theme::fill(color))
        .into()
}

fn check(on: bool) -> &'static str {
    if on {
        "\u{2713}  "
    } else {
        "     "
    }
}

/// A slider drawn disabled: a track and a knob at `at` (0 to 1), no input.
pub(super) fn off_slider<'a>(at: f32, width: f32, m: &Metrics) -> Element<'a, Message> {
    let knob_w = (m.icon * 0.6).round();
    let track = container(space().width(width).height(3)).style(theme::fill(theme::RULE));
    let knob = container(space().width(knob_w).height(m.icon * 0.85)).style(|_| {
        container::Style::default()
            .background(theme::TRAY)
            .border(iced::Border {
                color: theme::RULE,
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
