//! The Edit screen, as Picasa 3.9 draws it in `edit-basic-fixes.png`,
//! `edit-tuning.png`, `edit-effects.png` and `edit-filmstrip.png`.
//!
//! The navigation band replaces the toolbar: Back to Library on the left, then
//! the upload shortcut, Play, the previous arrow, a filmstrip of neighbouring
//! photos, the next arrow and the three view buttons. The body is the left
//! sidebar of editing tabs over the histogram box, beside the photo on a flat
//! field with the caption field under it. The status bar is the library's.
//!
//! Fill Light is the one adjustment with an engine: it drives the exposure op
//! on both the Basic Fixes and the Tuning tab. Everything else is drawn
//! disabled with its reason, from the same table [`Gallery::edit_controls`]
//! reports to the `edit` script step.

use iced::widget::tooltip::Position;
use iced::widget::{button, column, container, image, row, rule, slider, space, stack, text, text_input};
use iced::{Alignment, Color, ContentFit, Element, Length};

use super::shell::{band, icon_tool, off_slider, with_hint, BAND, FAINT, NO_WEB, PANEL};
use super::{Gallery, Lightbox, Message, Slot, EFFECTS, HIST_BINS};
use crate::edit::EditTab;
use grainfold_edit::OpKind;

/// The sidebar's share of the window, measured off `edit-basic-fixes.png`
/// (about 11 percent), and its floor, wide enough for three effect tiles.
const SIDEBAR_SHARE: f32 = 0.125;
const SIDEBAR_MIN: f32 = 240.0;
const STAGE: Color = Color::from_rgb(0.2, 0.2, 0.21);
/// Height the window's other bands take from the stage, for fitting the photo.
const CHROME_H: f32 = 236.0;
const STRIP_THUMB: (f32, f32) = (44.0, 32.0);

/// The Basic Fixes tools other than Fill Light, in capture order, with why
/// each is disabled.
const BASIC: [(&str, &str); 9] = [
    ("Crop", "The engine has a crop op; the crop rectangle tool is not built yet"),
    ("Straighten", "The engine has a straighten op; its slider panel is not built yet"),
    ("Redeye", "No redeye engine yet"),
    ("I'm Feeling Lucky", "No automatic fix engine yet"),
    ("Auto Contrast", "No automatic contrast analysis yet"),
    ("Auto Color", "No automatic colour analysis yet"),
    ("Retouch", "No retouch engine yet"),
    ("Text", "No text overlay engine yet"),
    ("Edit in Picnik", "grainfold has no web services; Picnik closed in 2012"),
];

/// The Tuning tab's controls other than Fill Light.
const TUNING: [(&str, &str); 5] = [
    ("Highlights", "No highlights engine yet"),
    ("Shadows", "No shadows engine yet"),
    ("Color Temperature", "The engine has a white balance op; this slider is not wired to it yet"),
    ("Neutral Color Picker", "No neutral point picker yet"),
    ("Auto Tuning", "No automatic tuning analysis yet"),
];

/// Picasa 3.9's fourth and fifth tabs: two more pages of effects.
const MORE_TABS: [(&str, &str); 2] = [
    ("Effects 2", "Picasa's second effects page; no engine for its effects yet"),
    ("Effects 3", "Picasa's third effects page; no engine for its effects yet"),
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
        let off = |name, why| Control { name, why: Some(why) };
        let maybe = |name, ok: bool, why| Control { name, why: (!ok).then_some(why) };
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
        c.extend(MORE_TABS.map(|(n, why)| off(n, why)));
        c.extend(BASIC.map(|(n, why)| off(n, why)));
        c.push(maybe("Fill Light", editable, NO_EDIT));
        c.extend(TUNING.map(|(n, why)| off(n, why)));
        c.extend(EFFECTS.map(|(n, op)| off(n, if op.is_some() { EFFECT_PREVIEW } else { EFFECT_OFF })));
        c.push(Control { name: "Undo", why: undo.err() });
        c.push(Control { name: "Redo", why: redo.err() });
        c.push(off("Make a caption!", "Captions are not stored yet"));
        c
    }

    /// The shown photos either side of the open one.
    fn neighbours(&self, lb: &Lightbox) -> (Option<usize>, Option<usize>) {
        let Some(p) = self.pos_of(lb.index) else { return (None, None) };
        (p.checked_sub(1).map(|q| self.shown[q]), self.shown.get(p + 1).copied())
    }

    pub(super) fn edit_nav<'a>(&'a self, lb: &'a Lightbox) -> Element<'a, Message> {
        let (prev, next) = self.neighbours(lb);
        let arrow = |glyph, to: Option<usize>, why| {
            let b = button(text(glyph).size(14)).padding([4, 10]).style(button::secondary).on_press_maybe(to.map(Message::Edit));
            if to.is_some() { b.into() } else { with_hint(b, why, Position::Bottom) }
        };
        let view_a = with_hint(
            container(text("A").size(12)).padding([4, 10]).style(selected_box),
            "Single view, the only view so far",
            Position::Bottom,
        );
        let bar = row![
            button(text("← Back to Library").size(13)).padding([5, 12]).style(button::secondary).on_press(Message::Close),
            space().width(Length::FillPortion(3)),
            icon_tool("⇪", NO_WEB),
            space().width(24),
            with_hint(
                button(text("▶  Play").size(13)).width(90).padding([5, 12]).style(button::success),
                NO_SLIDESHOW,
                Position::Bottom,
            ),
            space().width(12),
            arrow("◀", prev, "This is the first photo shown"),
            self.filmstrip(lb),
            arrow("▶", next, "This is the last photo shown"),
            space().width(12),
            row![view_a, icon_tool("A B", NO_COMPARE), icon_tool("A A", NO_COMPARE)].spacing(2),
            space().width(Length::FillPortion(4)),
        ]
        .spacing(4)
        .padding([4, 8])
        .align_y(Alignment::Center);
        band(bar, BAND)
    }

    /// Four shown photos around the open one, the open one outlined.
    fn filmstrip(&self, lb: &Lightbox) -> Element<'_, Message> {
        let Some(p) = self.pos_of(lb.index) else { return space().into() };
        let start = p.saturating_sub(1).min(self.shown.len().saturating_sub(4));
        let cells = self.shown[start..(start + 4).min(self.shown.len())].iter().map(|&i| {
            let thumb: Element<'_, Message> = match &self.slots[i] {
                Slot::Ready(t) => image(t.handle.clone())
                    .width(STRIP_THUMB.0)
                    .height(STRIP_THUMB.1)
                    .content_fit(ContentFit::Cover)
                    .into(),
                _ => space().width(STRIP_THUMB.0).height(STRIP_THUMB.1).into(),
            };
            let current = i == lb.index;
            button(thumb)
                .padding(2)
                .style(move |t, s| {
                    let mut st = button::secondary(t, s);
                    if current {
                        st.border = iced::Border { color: Color::from_rgb(0.3, 0.6, 1.0), width: 2.0, radius: 2.0.into() };
                    }
                    st
                })
                .on_press(Message::Edit(i))
                .into()
        });
        row(cells).spacing(3).into()
    }

    pub(super) fn edit_body<'a>(&'a self, lb: &'a Lightbox) -> Element<'a, Message> {
        let side_w = (self.window.width * SIDEBAR_SHARE).max(SIDEBAR_MIN);
        let tab: Element<'_, Message> = match lb.tab {
            EditTab::BasicFixes => self.basic_fixes(lb),
            EditTab::Tuning => self.tuning(lb),
            EditTab::Effects => self.effects(lb),
        };
        let (undo, redo) = self.history_state();
        let history = row![
            history_button("Undo", undo.ok().map(|()| Message::Undo), undo.err()),
            history_button("Redo", redo.ok().map(|()| Message::Redo), redo.err()),
        ]
        .spacing(6);
        let sidebar = column![
            self.tab_row(lb),
            container(column![tab, history, text(lb.status.clone()).size(11).color(FAINT)].spacing(12)).padding(8),
            space().height(Length::Fill),
            container(self.histogram_box(lb)).padding(8),
        ]
        .width(side_w)
        .height(Length::Fill);
        let stage = column![self.stage(lb, side_w), self.caption_row()].width(Length::Fill).height(Length::Fill);
        row![
            container(sidebar).height(Length::Fill).style(|_| container::Style::default().background(PANEL)),
            rule::vertical(1),
            stage,
        ]
        .height(Length::Fill)
        .into()
    }

    /// Picasa's five tabs: three with content, two drawn disabled.
    fn tab_row(&self, lb: &Lightbox) -> Element<'_, Message> {
        let tab = |label: &'static str, on: Option<Message>, selected: bool| {
            button(text(label).size(11).width(Length::Fill).center())
                .width(Length::Fill)
                .padding([6, 2])
                .style(if selected { button::primary } else { button::secondary })
                .on_press_maybe(on)
        };
        let mut r = row![].spacing(2);
        for t in EditTab::ALL {
            r = r.push(tab(t.label(), Some(Message::Tab(t)), lb.tab == t));
        }
        for (name, why) in MORE_TABS {
            r = r.push(with_hint(tab(name, None, false), why, Position::Bottom));
        }
        container(r).padding([6, 4]).into()
    }

    /// A disabled tool tile: the current photo as its icon, dimmed, and the
    /// tool's name, with the reason on hover.
    fn tile<'a>(&'a self, lb: &'a Lightbox, name: &'a str, why: &'a str) -> Element<'a, Message> {
        let icon: Element<'_, Message> = match &lb.small {
            Some(t) => image(t.handle.clone()).width(48).height(32).content_fit(ContentFit::Cover).opacity(0.4_f32).into(),
            None => space().width(48).height(32).into(),
        };
        with_hint(
            button(column![icon, text(name).size(11).center()].spacing(3).align_x(Alignment::Center))
                .width(Length::Fill)
                .padding([4, 2])
                .style(button::text),
            why,
            Position::Right,
        )
    }

    fn fill_light<'a>(&'a self, lb: &'a Lightbox) -> Element<'a, Message> {
        let control: Element<'_, Message> = if lb.stack.is_ok() {
            let b = OpKind::Exposure.bounds().expect("exposure is a scalar op");
            with_hint(
                slider(b.min..=b.max, lb.exposure, Message::Exposure).step(0.05f32).on_release(Message::CommitExposure),
                "Fill Light drives grainfold's exposure op, in stops",
                Position::Top,
            )
        } else {
            with_hint(off_slider(0.5, 150.0), NO_EDIT, Position::Top)
        };
        column![
            row![text("Fill Light").size(12), space().width(Length::Fill), text(format!("{:+.2} EV", lb.exposure)).size(11).color(FAINT)],
            control,
        ]
        .spacing(4)
        .into()
    }

    fn basic_fixes<'a>(&'a self, lb: &'a Lightbox) -> Element<'a, Message> {
        let grid = column(BASIC.chunks(3).map(|three| {
            row(three.iter().map(|&(name, why)| self.tile(lb, name, why))).spacing(4).into()
        }))
        .spacing(8);
        let icon: Element<'_, Message> = match &lb.small {
            Some(t) => image(t.handle.clone()).width(48).height(32).content_fit(ContentFit::Cover).into(),
            None => space().width(48).height(32).into(),
        };
        column![grid, row![icon, self.fill_light(lb)].spacing(10).align_y(Alignment::Center)].spacing(14).into()
    }

    fn tuning<'a>(&'a self, lb: &'a Lightbox) -> Element<'a, Message> {
        let off = |(name, why): (&'a str, &'a str), at: f32| -> Element<'a, Message> {
            column![text(name).size(12), with_hint(off_slider(at, 160.0), why, Position::Right)].spacing(4).into()
        };
        let picker = with_hint(
            column![
                text(TUNING[3].0).size(12),
                row![
                    container(space().width(22).height(22)).style(|_| {
                        container::Style::default().background(Color::BLACK).border(iced::Border {
                            radius: 11.0.into(),
                            ..iced::Border::default()
                        })
                    }),
                    button(text("Pick").size(11)).padding([3, 8]).style(button::secondary),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(4),
            TUNING[3].1,
            Position::Right,
        );
        column![
            self.fill_light(lb),
            off(TUNING[0], 0.0),
            off(TUNING[1], 0.0),
            off(TUNING[2], 0.5),
            row![picker, space().width(Length::Fill), icon_tool("Auto", TUNING[4].1)].align_y(Alignment::End),
        ]
        .spacing(12)
        .into()
    }

    /// The twelve effects in a three-column grid. A tile whose effect an
    /// existing op renders shows that render of the current photo; the rest
    /// show only their name.
    fn effects<'a>(&'a self, lb: &'a Lightbox) -> Element<'a, Message> {
        let tile = |e: usize| -> Element<'a, Message> {
            let (name, op) = EFFECTS[e];
            let preview: Element<'_, Message> = match lb.effects.iter().find(|(i, _)| *i == e) {
                Some((_, t)) => image(t.handle.clone()).width(Length::Fill).height(44).content_fit(ContentFit::Cover).into(),
                None => space().height(44).into(),
            };
            with_hint(
                button(column![preview, text(name).size(11).center()].spacing(3).align_x(Alignment::Center))
                    .width(Length::Fill)
                    .padding(3)
                    .style(button::secondary),
                if op.is_some() { EFFECT_PREVIEW } else { EFFECT_OFF },
                Position::Right,
            )
        };
        column((0..4).map(|r| row((0..3).map(|c| tile(r * 3 + c))).spacing(4).into())).spacing(4).into()
    }

    /// The histogram of the rendered preview and the photo's camera fields.
    fn histogram_box(&self, lb: &Lightbox) -> Element<'_, Message> {
        const H: f32 = 52.0;
        let bars: Element<'_, Message> = match &lb.histogram {
            Some(h) => {
                let max = h.iter().flat_map(|c| c.iter()).copied().max().unwrap_or(1).max(1) as f32;
                let colours = [Color::from_rgba(0.9, 0.3, 0.3, 0.6), Color::from_rgba(0.3, 0.85, 0.3, 0.6), Color::from_rgba(0.35, 0.5, 1.0, 0.6)];
                let layers = (0..3).map(|c| {
                    let colour = colours[c];
                    row((0..HIST_BINS).map(|b| {
                        let height = (h[c][b] as f32 / max * H).max(0.0);
                        container(space().width(Length::Fill).height(height))
                            .style(move |_| container::Style::default().background(colour))
                            .into()
                    }))
                    .height(H)
                    .align_y(Alignment::End)
                    .into()
                });
                stack(layers).width(Length::Fill).height(H).into()
            }
            None => space().height(H).into(),
        };
        let camera: Vec<Element<'_, Message>> = match self.facts.as_ref().filter(|(i, _)| *i == lb.index) {
            None => vec![text("Reading camera information").size(11).color(FAINT).into()],
            Some((_, f)) => match &f.info.camera {
                None => vec![text("No EXIF data available.").size(11).color(FAINT).into()],
                Some(fields) if fields.is_empty() => {
                    vec![text("EXIF present, with no camera fields.").size(11).color(FAINT).into()]
                }
                Some(fields) => {
                    fields.iter().map(|(k, v)| text(format!("{k}: {v}")).size(11).color(FAINT).into()).collect()
                }
            },
        };
        container(column![text("Histogram & Camera Information").size(12), bars, column(camera).spacing(1)].spacing(6))
            .padding(8)
            .width(Length::Fill)
            .style(container::bordered_box)
            .into()
    }

    /// The photo on a flat field with a thin border, fitted to the space.
    fn stage<'a>(&'a self, lb: &'a Lightbox, side_w: f32) -> Element<'a, Message> {
        let room = (self.window.width - side_w - 80.0, self.window.height - CHROME_H - 60.0);
        let photo: Element<'_, Message> = match (&lb.image, &self.slots[lb.index]) {
            (Some(Ok(t)), _) | (None, Slot::Ready(t)) => {
                let s = (room.0 / t.width.max(1) as f32).min(room.1 / t.height.max(1) as f32).clamp(0.01, 1.0);
                container(image(t.handle.clone()).width(t.width as f32 * s).height(t.height as f32 * s))
                    .padding(1)
                    .style(|_| container::Style::default().background(Color::from_rgb(0.75, 0.75, 0.78)))
                    .into()
            }
            (Some(Err(e)), _) => text(format!("Could not open this photo: {e}")).into(),
            (None, _) => text("Loading").color(FAINT).into(),
        };
        container(photo)
            .center(Length::Fill)
            .style(|_| container::Style::default().background(STAGE))
            .into()
    }

    /// Per `edit-caption.png`: the caption field across the stage.
    fn caption_row(&self) -> Element<'_, Message> {
        container(with_hint(
            text_input("Make a caption!", "").size(12).padding([3, 8]).width(Length::Fill),
            "Captions are not stored yet",
            Position::Top,
        ))
        .padding([3, 8])
        .style(|_| container::Style::default().background(BAND))
        .into()
    }
}

fn selected_box(t: &iced::Theme) -> container::Style {
    container::Style::default()
        .background(Color::from_rgb(0.25, 0.35, 0.48))
        .border(iced::Border { color: FAINT, width: 1.0, radius: 3.0.into() })
        .color(t.palette().text)
}

fn history_button<'a>(label: &'a str, on: Option<Message>, why: Option<&'a str>) -> Element<'a, Message> {
    let b = button(text(label).size(12).width(Length::Fill).center()).width(Length::Fill).padding([5, 0]).style(button::secondary).on_press_maybe(on);
    match why {
        Some(why) => with_hint(b, why, Position::Top),
        None => b.into(),
    }
}

