//! The Edit screen, as Picasa 3.9 draws it in `edit-basic-fixes.png`,
//! `edit-tuning.png`, `edit-effects.png` and `edit-filmstrip.png`.
//!
//! The navigation band replaces the toolbar: Back to Library on the left, then
//! the upload shortcut, Play, the previous arrow, a filmstrip of neighbouring
//! photos, the next arrow and the three view buttons. The body is the left
//! sidebar of editing tabs over the histogram box, beside the photo on a flat
//! field with the caption field under it. The status bar is the library's.
//!
//! Every size is the gallery's [`Metrics`](crate::metrics::Metrics), every
//! colour [`theme`]'s, as in the library shell.
//!
//! Fill Light is the one adjustment with an engine: it drives the exposure op
//! on both the Basic Fixes and the Tuning tab. Everything else is drawn
//! disabled with its reason, from the same table [`Gallery::edit_controls`]
//! reports to the `edit` script step.

use iced::widget::tooltip::Position;
use iced::widget::{button, column, container, image, row, slider, space, stack, text, text_input};
use iced::{Alignment, Color, ContentFit, Element, Length};

use super::shell::{band, off_slider, NO_WEB};
use super::{Gallery, Lightbox, Message, Slot, EFFECTS, HIST_BINS};
use crate::edit::EditTab;
use crate::icons::{icon, Glyph};
use crate::metrics::Metrics;
use crate::theme;
use grainfold_edit::OpKind;

/// The Basic Fixes tools other than Fill Light, in capture order, with why
/// each is disabled.
const BASIC: [(&str, &str); 9] = [
    (
        "Crop",
        "The engine has a crop op; the crop rectangle tool is not built yet",
    ),
    (
        "Straighten",
        "The engine has a straighten op; its slider panel is not built yet",
    ),
    ("Redeye", "No redeye engine yet"),
    ("I'm Feeling Lucky", "No automatic fix engine yet"),
    ("Auto Contrast", "No automatic contrast analysis yet"),
    ("Auto Color", "No automatic colour analysis yet"),
    ("Retouch", "No retouch engine yet"),
    ("Text", "No text overlay engine yet"),
    (
        "Edit in Picnik",
        "grainfold has no web services; Picnik closed in 2012",
    ),
];

/// The Tuning tab's controls other than Fill Light.
const TUNING: [(&str, &str); 5] = [
    ("Highlights", "No highlights engine yet"),
    ("Shadows", "No shadows engine yet"),
    (
        "Color Temperature",
        "The engine has a white balance op; this slider is not wired to it yet",
    ),
    ("Neutral Color Picker", "No neutral point picker yet"),
    ("Auto Tuning", "No automatic tuning analysis yet"),
];

/// Picasa 3.9's fourth and fifth tabs: two more pages of effects.
const MORE_TABS: [(&str, &str, Glyph); 2] = [
    (
        "Effects 2",
        "Picasa's second effects page; no engine for its effects yet",
        Glyph::BrushGreen,
    ),
    (
        "Effects 3",
        "Picasa's third effects page; no engine for its effects yet",
        Glyph::BrushBlue,
    ),
];

const EFFECT_OFF: &str = "Applying effects is not built yet";
const EFFECT_PREVIEW: &str =
    "The preview is the engine's saturation or white balance op; applying effects is not built yet";
const NO_SLIDESHOW: &str = "No slideshow yet";
const NO_COMPARE: &str = "No side by side comparison yet";
const NO_EDIT: &str = "Editing is off for this photo";

/// One Edit screen control and why it is disabled, if it is.
pub(super) struct Control {
    pub name: &'static str,
    pub why: Option<&'static str>,
}

impl Gallery {
    /// Every Edit screen control, enabled or disabled with its reason.
    pub(super) fn edit_controls(&self, lb: &Lightbox) -> Vec<Control> {
        let on = |name| Control { name, why: None };
        let off = |name, why| Control {
            name,
            why: Some(why),
        };
        let maybe = |name, ok: bool, why| Control {
            name,
            why: (!ok).then_some(why),
        };
        let (undo, redo) = self.history_state();
        let editable = lb.stack.is_ok();
        let (prev, next) = self.neighbours(lb);
        let mut c = vec![
            on("Back to Library"),
            off("Upload", NO_WEB),
            off("Play", NO_SLIDESHOW),
            maybe("Previous", prev.is_some(), "This is the first photo shown"),
            on("Filmstrip"),
            maybe("Next", next.is_some(), "This is the last photo shown"),
            off("Compare (AB)", NO_COMPARE),
            off("Compare (AA)", NO_COMPARE),
        ];
        c.extend(EditTab::ALL.map(|t| on(t.label())));
        c.extend(MORE_TABS.map(|(n, why, _)| off(n, why)));
        c.extend(BASIC.map(|(n, why)| off(n, why)));
        c.push(maybe("Fill Light", editable, NO_EDIT));
        c.extend(TUNING.map(|(n, why)| off(n, why)));
        c.extend(EFFECTS.map(|(n, op)| {
            off(
                n,
                if op.is_some() {
                    EFFECT_PREVIEW
                } else {
                    EFFECT_OFF
                },
            )
        }));
        c.push(Control {
            name: "Undo",
            why: undo.err(),
        });
        c.push(Control {
            name: "Redo",
            why: redo.err(),
        });
        c.push(off("Make a caption!", "Captions are not stored yet"));
        c
    }

    /// The shown photos either side of the open one.
    fn neighbours(&self, lb: &Lightbox) -> (Option<usize>, Option<usize>) {
        let Some(p) = self.pos_of(lb.index) else {
            return (None, None);
        };
        (
            p.checked_sub(1).map(|q| self.shown[q]),
            self.shown.get(p + 1).copied(),
        )
    }

    pub(super) fn edit_nav<'a>(&'a self, lb: &'a Lightbox) -> Element<'a, Message> {
        let m = self.m();
        let (prev, next) = self.neighbours(lb);
        let arrow = |g: Glyph, to: Option<usize>, why: &'static str| {
            self.icon_button(g, to.map(Message::Edit), why)
        };
        let view = |label: &'static str, on: bool, why: &'static str| {
            self.hint(
                container(text(label).size(m.text.small).color(if on {
                    theme::INK
                } else {
                    theme::DISABLED
                }))
                .padding([m.pad * 0.25, m.pad])
                .style(move |t| {
                    let b = if on {
                        theme::tool_on(t, button::Status::Active)
                    } else {
                        theme::raised(t, button::Status::Disabled)
                    };
                    container::Style::default()
                        .background(b.background.unwrap_or(Color::TRANSPARENT.into()))
                        .border(b.border)
                }),
                why,
                Position::Bottom,
            )
        };
        let back = button(
            row![
                crate::icons::icon(Glyph::Back, m.icon, false),
                text("Back to Library")
                    .size(m.text.body)
                    .wrapping(text::Wrapping::None)
            ]
            .spacing(m.pad)
            .align_y(Alignment::Center),
        )
        .padding([m.pad * 0.5, m.pad * 1.5])
        .style(theme::raised)
        .on_press(Message::Close);
        let play = self.hint(
            button(self.glyph_label(Glyph::Play, false))
                .padding([m.pad * 0.5, m.pad * 3.0])
                .style(theme::raised),
            format!("Play: {NO_SLIDESHOW}"),
            Position::Bottom,
        );
        let bar = row![
            back,
            space().width(Length::FillPortion(3)),
            self.text_tool("\u{21ea}", "Upload", None, NO_WEB),
            space().width(m.gutter * 2.0),
            play,
            space().width(m.gutter),
            arrow(Glyph::Back, prev, "This is the first photo shown"),
            self.filmstrip(lb),
            arrow(Glyph::Next, next, "This is the last photo shown"),
            space().width(m.gutter),
            row![
                view("A", true, "Single view, the only view so far"),
                view("A B", false, NO_COMPARE),
                view("A A", false, NO_COMPARE)
            ]
            .spacing(m.hairline * 2.0),
            space().width(Length::FillPortion(4)),
        ]
        .spacing(m.pad)
        .padding([0.0, m.gutter])
        .height(m.toolbar_h)
        .align_y(Alignment::Center);
        band(bar, theme::TOOLBAR)
    }

    /// Four shown photos around the open one, the open one outlined.
    fn filmstrip(&self, lb: &Lightbox) -> Element<'_, Message> {
        let m = self.m();
        let Some(p) = self.pos_of(lb.index) else {
            return space().into();
        };
        // The thumbnails fill the band as `edit-filmstrip.png` shows them.
        let h = (m.toolbar_h - m.pad * 2.0).max(m.icon);
        let w = (h * 1.4).round();
        let start = p.saturating_sub(1).min(self.shown.len().saturating_sub(4));
        let cells = self.shown[start..(start + 4).min(self.shown.len())]
            .iter()
            .map(|&i| {
                let thumb: Element<'_, Message> = match &self.slots[i] {
                    Slot::Ready(t) => image(t.handle.clone())
                        .width(w)
                        .height(h)
                        .content_fit(ContentFit::Cover)
                        .into(),
                    _ => space().width(w).height(h).into(),
                };
                let current = i == lb.index;
                button(thumb)
                    .padding(1)
                    .style(move |_, _| button::Style {
                        border: iced::Border {
                            color: if current {
                                theme::SELECTION
                            } else {
                                theme::RULE
                            },
                            width: if current { 2.0 } else { 1.0 },
                            radius: 1.0.into(),
                        },
                        ..button::Style::default()
                    })
                    .on_press(Message::Edit(i))
                    .into()
            });
        row(cells).spacing(m.pad * 0.5).into()
    }

    pub(super) fn edit_body<'a>(&'a self, lb: &'a Lightbox) -> Element<'a, Message> {
        let m = self.m();
        let tab: Element<'_, Message> = match lb.tab {
            EditTab::BasicFixes => self.basic_fixes(lb),
            EditTab::Tuning => self.tuning(lb),
            EditTab::Effects => self.effects(lb),
        };
        let (undo, redo) = self.history_state();
        let history = row![
            self.history_button("Undo", undo.ok().map(|()| Message::Undo), undo.err()),
            self.history_button("Redo", redo.ok().map(|()| Message::Redo), redo.err()),
        ]
        .spacing(m.pad);
        let sidebar = column![
            self.tab_row(lb),
            container(
                column![
                    tab,
                    history,
                    text(lb.status.clone())
                        .size(m.text.small)
                        .color(theme::HIST_TEXT)
                ]
                .spacing(m.pad * 3.0)
            )
            .padding(m.gutter),
            space().height(Length::Fill),
            container(self.histogram_box(lb)).padding(m.gutter),
        ]
        .width(m.side_w)
        .height(Length::Fill);
        let stage = column![self.stage(lb), self.caption_row()]
            .width(Length::Fill)
            .height(Length::Fill);
        row![
            container(sidebar)
                .height(Length::Fill)
                .style(theme::fill(theme::TOOLBAR)),
            container(space().width(m.hairline).height(Length::Fill))
                .style(theme::fill(theme::RULE)),
            stage,
        ]
        .height(Length::Fill)
        .into()
    }

    /// Picasa's five tabs: three with content, two drawn disabled. Per
    /// `edit-basic-fixes.png` they are icons alone (a wrench, a half-lit sun,
    /// a brush, and the brush over a green and a blue picture), named on
    /// hover. With button labels on, each also carries its name beneath,
    /// cut with an ellipsis if it does not fit.
    fn tab_row(&self, lb: &Lightbox) -> Element<'_, Message> {
        let m = self.m();
        let room = (m.side_w - m.pad * 2.0) / 5.0 - m.hairline * 4.0 - 2.0;
        let tab = |g: Glyph, on: Option<Message>, selected: bool| {
            let mut face = column![icon(g, m.icon, on.is_none())]
                .align_x(Alignment::Center)
                .spacing(m.hairline * 2.0);
            if self.prefs.labels {
                let shown = Metrics::ellipsize(g.name(), room, m.text.small)
                    .unwrap_or_else(|| g.name().to_owned());
                face = face.push(
                    text(shown)
                        .size(m.text.small)
                        .center()
                        .wrapping(text::Wrapping::None),
                );
            }
            button(container(face).center_x(Length::Fill))
                .width(Length::Fill)
                .padding([m.pad * 0.75, m.hairline])
                .style(theme::tab(selected))
                .on_press_maybe(on)
        };
        let mut r = row![].spacing(m.hairline * 2.0);
        for t in EditTab::ALL {
            let g = tab_glyph(t);
            debug_assert_eq!(g.name(), t.label());
            r = r.push(self.hint(
                tab(g, Some(Message::Tab(t)), lb.tab == t),
                t.label(),
                Position::Bottom,
            ));
        }
        for (name, why, g) in MORE_TABS {
            r = r.push(self.hint(
                tab(g, None, false),
                format!("{name}: {why}"),
                Position::Bottom,
            ));
        }
        container(r).padding([m.pad, m.pad]).into()
    }

    /// The tool icon size: three tiles to a row across the sidebar.
    fn tile_icon(&self) -> (f32, f32) {
        let m = self.m();
        let w = ((m.side_w - m.gutter * 2.0) / 3.0 - m.pad * 2.0)
            .min(m.icon * 3.0)
            .round();
        (w, (w * 0.66).round())
    }

    /// A disabled tool tile: the current photo as its icon, dimmed, and the
    /// tool's name, with the reason on hover.
    fn tile<'a>(&'a self, lb: &'a Lightbox, name: &'a str, why: &'a str) -> Element<'a, Message> {
        let m = self.m();
        let (w, h) = self.tile_icon();
        let icon: Element<'_, Message> = match &lb.small {
            Some(t) => image(t.handle.clone())
                .width(w)
                .height(h)
                .content_fit(ContentFit::Cover)
                .opacity(0.4_f32)
                .into(),
            None => space().width(w).height(h).into(),
        };
        self.hint(
            button(
                column![
                    icon,
                    text(name)
                        .size(m.text.small)
                        .color(theme::TOOL_TEXT)
                        .center()
                ]
                .spacing(m.pad * 0.5)
                .align_x(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([m.pad, m.hairline])
            .style(theme::tool),
            format!("{name}: {why}"),
            Position::Right,
        )
    }

    fn fill_light<'a>(&'a self, lb: &'a Lightbox) -> Element<'a, Message> {
        let m = self.m();
        let control: Element<'_, Message> = if lb.stack.is_ok() {
            let b = OpKind::Exposure.bounds().expect("exposure is a scalar op");
            self.hint(
                slider(b.min..=b.max, lb.exposure, Message::Exposure)
                    .step(0.05f32)
                    .on_release(Message::CommitExposure),
                "Fill Light drives grainfold's exposure op, in stops",
                Position::Top,
            )
        } else {
            self.hint(
                off_slider(0.5, m.side_w * 0.6, m),
                format!("Fill Light: {NO_EDIT}"),
                Position::Top,
            )
        };
        column![
            row![
                text("Fill Light").size(m.text.body),
                space().width(Length::Fill),
                text(format!("{:+.2} EV", lb.exposure))
                    .size(m.text.small)
                    .color(theme::HIST_TEXT)
            ],
            control,
        ]
        .spacing(m.pad)
        .into()
    }

    fn basic_fixes<'a>(&'a self, lb: &'a Lightbox) -> Element<'a, Message> {
        let m = self.m();
        let grid = column(BASIC.chunks(3).map(|three| {
            row(three.iter().map(|&(name, why)| self.tile(lb, name, why)))
                .spacing(m.pad)
                .into()
        }))
        .spacing(m.pad * 2.0);
        let (w, h) = self.tile_icon();
        let icon: Element<'_, Message> = match &lb.small {
            Some(t) => image(t.handle.clone())
                .width(w)
                .height(h)
                .content_fit(ContentFit::Cover)
                .into(),
            None => space().width(w).height(h).into(),
        };
        column![
            grid,
            row![icon, self.fill_light(lb)]
                .spacing(m.pad * 2.0)
                .align_y(Alignment::Center)
        ]
        .spacing(m.pad * 3.0)
        .into()
    }

    fn tuning<'a>(&'a self, lb: &'a Lightbox) -> Element<'a, Message> {
        let m = self.m();
        let track = m.side_w - m.gutter * 2.0;
        let off = |(name, why): (&'a str, &'a str), at: f32| -> Element<'a, Message> {
            column![
                text(name).size(m.text.body).color(theme::DISABLED),
                self.hint(
                    off_slider(at, track, m),
                    format!("{name}: {why}"),
                    Position::Right
                )
            ]
            .spacing(m.pad)
            .into()
        };
        let dot = (m.icon * 1.4).round();
        let picker = self.hint(
            column![
                text(TUNING[3].0).size(m.text.body).color(theme::DISABLED),
                row![
                    container(space().width(dot).height(dot)).style(move |_| {
                        container::Style::default()
                            .background(Color::BLACK)
                            .border(iced::Border {
                                radius: (dot / 2.0).into(),
                                ..iced::Border::default()
                            })
                    }),
                    button(text("Pick").size(m.text.small))
                        .padding([m.pad * 0.5, m.pad * 1.5])
                        .style(theme::raised),
                ]
                .spacing(m.pad * 2.0)
                .align_y(Alignment::Center),
            ]
            .spacing(m.pad),
            format!("{}: {}", TUNING[3].0, TUNING[3].1),
            Position::Right,
        );
        column![
            self.fill_light(lb),
            off(TUNING[0], 0.0),
            off(TUNING[1], 0.0),
            off(TUNING[2], 0.5),
            row![
                picker,
                space().width(Length::Fill),
                self.text_tool("Auto", TUNING[4].0, None, TUNING[4].1)
            ]
            .align_y(Alignment::End),
        ]
        .spacing(m.pad * 3.0)
        .into()
    }

    /// The twelve effects in a three-column grid. A tile whose effect an
    /// existing op renders shows that render of the current photo; the rest
    /// show only their name.
    fn effects<'a>(&'a self, lb: &'a Lightbox) -> Element<'a, Message> {
        let m = self.m();
        let (_, h) = self.tile_icon();
        let tile = |e: usize| -> Element<'a, Message> {
            let (name, op) = EFFECTS[e];
            let preview: Element<'_, Message> = match lb.effects.iter().find(|(i, _)| *i == e) {
                Some((_, t)) => image(t.handle.clone())
                    .width(Length::Fill)
                    .height(h)
                    .content_fit(ContentFit::Cover)
                    .into(),
                None => space().height(h).into(),
            };
            self.hint(
                button(
                    column![
                        preview,
                        text(name)
                            .size(m.text.small)
                            .color(theme::TOOL_TEXT)
                            .center()
                    ]
                    .spacing(m.pad * 0.5)
                    .align_x(Alignment::Center),
                )
                .width(Length::Fill)
                .padding(m.pad * 0.5)
                .style(theme::raised),
                format!(
                    "{name}: {}",
                    if op.is_some() {
                        EFFECT_PREVIEW
                    } else {
                        EFFECT_OFF
                    }
                ),
                Position::Right,
            )
        };
        column((0..4).map(|r| row((0..3).map(|c| tile(r * 3 + c))).spacing(m.pad).into()))
            .spacing(m.pad)
            .into()
    }

    /// The histogram of the rendered preview and the photo's camera fields.
    fn histogram_box(&self, lb: &Lightbox) -> Element<'_, Message> {
        let m = self.m();
        let hist_h = (m.icon * 3.25).round();
        let bars: Element<'_, Message> = match &lb.histogram {
            Some(h) => {
                let max = h
                    .iter()
                    .flat_map(|c| c.iter())
                    .copied()
                    .max()
                    .unwrap_or(1)
                    .max(1) as f32;
                let colours = [
                    Color::from_rgba(0.9, 0.3, 0.3, 0.6),
                    Color::from_rgba(0.3, 0.75, 0.3, 0.6),
                    Color::from_rgba(0.35, 0.5, 1.0, 0.6),
                ];
                let layers = (0..3).map(|c| {
                    let colour = colours[c];
                    row((0..HIST_BINS).map(|b| {
                        let height = (h[c][b] as f32 / max * hist_h).max(0.0);
                        container(space().width(Length::Fill).height(height))
                            .style(move |_| container::Style::default().background(colour))
                            .into()
                    }))
                    .height(hist_h)
                    .align_y(Alignment::End)
                    .into()
                });
                stack(layers).width(Length::Fill).height(hist_h).into()
            }
            None => space().height(hist_h).into(),
        };
        let line = |s: String| text(s).size(m.text.small).color(theme::HIST_TEXT).into();
        let camera: Vec<Element<'_, Message>> =
            match self.facts.as_ref().filter(|(i, _)| *i == lb.index) {
                None => vec![line("Reading camera information".into())],
                Some((_, f)) => match &f.info.camera {
                    None => vec![line("No EXIF data available.".into())],
                    Some(fields) if fields.is_empty() => {
                        vec![line("EXIF present, with no camera fields.".into())]
                    }
                    Some(fields) => fields
                        .iter()
                        .map(|(k, v)| line(format!("{k}: {v}")))
                        .collect(),
                },
            };
        container(
            column![
                text("Histogram & Camera Information").size(m.text.header),
                bars,
                column(camera).spacing(1)
            ]
            .spacing(m.pad * 1.5),
        )
        .padding(m.pad * 2.0)
        .width(Length::Fill)
        .style(|_| {
            container::Style::default()
                .background(theme::TOOLBAR)
                .border(iced::Border {
                    color: theme::RULE,
                    width: 1.0,
                    radius: 2.0.into(),
                })
        })
        .into()
    }

    /// The photo on Picasa's flat grey stage, fitted to the room the bands
    /// leave it, with a thin border.
    fn stage<'a>(&'a self, lb: &'a Lightbox) -> Element<'a, Message> {
        let m = self.m();
        let room = (
            self.window.width - m.side_w - m.gutter * 4.0,
            self.window.height - m.top_h() - m.bottom_h() - m.caption_h - m.gutter * 4.0,
        );
        let photo: Element<'_, Message> = match (&lb.image, &self.slots[lb.index]) {
            (Some(Ok(t)), _) | (None, Slot::Ready(t)) => {
                let s = (room.0 / t.width.max(1) as f32)
                    .min(room.1 / t.height.max(1) as f32)
                    .clamp(0.01, 1.0);
                container(
                    image(t.handle.clone())
                        .width(t.width as f32 * s)
                        .height(t.height as f32 * s),
                )
                .padding(1)
                .style(theme::fill(theme::RULE))
                .into()
            }
            (Some(Err(e)), _) => text(format!("Could not open this photo: {e}"))
                .size(m.text.body)
                .color(Color::WHITE)
                .into(),
            (None, _) => text("Loading").size(m.text.body).color(Color::WHITE).into(),
        };
        container(photo)
            .center(Length::Fill)
            .style(theme::fill(theme::STAGE))
            .into()
    }

    /// Per `edit-caption.png`: the caption field across the stage.
    fn caption_row(&self) -> Element<'_, Message> {
        let m = self.m();
        container(
            self.hint(
                text_input("Make a caption!", "")
                    .size(m.text.body)
                    .padding([m.pad * 0.5, m.pad])
                    .width(Length::Fill)
                    .style(|t, s| {
                        let mut st = text_input::default(t, s);
                        st.background = theme::CAPTION_FIELD.into();
                        st
                    }),
                "Make a caption!: captions are not stored yet",
                Position::Top,
            ),
        )
        .padding([m.pad * 0.5, m.gutter])
        .height(m.caption_h)
        .align_y(Alignment::Center)
        .style(theme::fill(theme::TOOLBAR))
        .into()
    }

    fn history_button<'a>(
        &self,
        label: &'a str,
        on: Option<Message>,
        why: Option<&'a str>,
    ) -> Element<'a, Message> {
        let m = self.m();
        let b = button(text(label).size(m.text.body).width(Length::Fill).center())
            .width(Length::Fill)
            .padding([m.pad, 0.0])
            .style(theme::raised)
            .on_press_maybe(on);
        match why {
            Some(why) => self.hint(b, format!("{label}: {why}"), Position::Top),
            None => b.into(),
        }
    }
}

/// Each tab's icon. Its [`Glyph::name`] is the tab's label.
fn tab_glyph(t: EditTab) -> Glyph {
    match t {
        EditTab::BasicFixes => Glyph::Wrench,
        EditTab::Tuning => Glyph::Sun,
        EditTab::Effects => Glyph::Brush,
    }
}
