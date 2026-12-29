//! The Edit screen, as the legacy app 3.9 draws it in `edit-basic-fixes.png`,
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
//! Fill Light drives the fill light op from both the Basic Fixes and the
//! Tuning tab: one op, so the two sliders always agree. Tuning's Highlights,
//! Shadows and Color Temperature sliders and its neutral colour picker drive
//! their own ops, and seven of the twelve effect tiles drive theirs. Every
//! slider shows its value and has a reset back to the op's neutral; every
//! change is one undoable edit. Everything without an engine is drawn
//! disabled with its reason, from the same table [`Gallery::edit_controls`]
//! reports to the `edit` script step.

use iced::widget::tooltip::Position;
use iced::widget::{
    button, column, container, image, mouse_area, pick_list, row, scrollable, slider, space, stack,
    text, text_input,
};
use iced::{mouse, Alignment, ContentFit, Element, Length};

use super::batch::{self, CropPreset};
use super::compare::{visible_image, CompareMode, PaneRole};
use super::shell::{band, off_slider};
use super::viewport::{Layout, Viewport};
use super::{
    retouch_list, text_of, value_of, Effect, FocalField, Gallery, GradField, Lightbox, Message,
    RetouchField, ShapeReset, Slot, TextField, EFFECTS, EFFECT_TABS, FILTER_SWATCHES, HIST_BINS,
    TEXT_SWATCHES, TINT_SWATCHES,
};
use crate::edit::EditTab;
use crate::icons::{icon, Glyph};
use crate::metrics::Metrics;
use crate::theme;
use fotella_edit::{
    Bounds, Coverage, FocalBw, Glow, GraduatedTint, Op, OpKind, Patch, SoftFocus, TextAlign,
    TextBox, MAX_RETOUCH_PATCHES,
};

/// The Basic Fixes tools other than Fill Light, in capture order, with why
/// each is disabled.
pub(super) const BASIC: [(&str, &str); 8] = [
    ("Crop", NO_PICK),
    ("Straighten", NO_PICK),
    ("Redeye", NO_PICK),
    ("I'm Feeling Lucky", NO_PICK),
    ("Auto Contrast", NO_PICK),
    ("Auto Color", NO_PICK),
    ("Retouch", NO_PICK),
    ("Text", NO_PICK),
];

/// The Tuning tab's sliders under Fill Light, top to bottom.
pub(super) const TUNING: [(&str, OpKind); 4] = [
    ("Exposure", OpKind::Exposure),
    ("Highlights", OpKind::Highlights),
    ("Shadows", OpKind::Shadows),
    ("Color Temperature", OpKind::ColorTemperature),
];
const PICKER: &str = "Neutral Color Picker";

const NO_COMPARE: &str = "Close the open tool, or wait for the photo to render, to compare";
const NO_EDIT: &str = "Editing is off for this photo";
const NO_PICK: &str = "Editing is off for this photo, or it has not loaded yet";
const AT_NEUTRAL: &str = "Already at neutral";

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
        // Version 2 keeps these listed off, as its tiles are.
        let editable = lb.final_frame_editable();
        let (prev, next) = self.neighbours(lb);
        let mut c = vec![
            on("Back to Library"),
            on("Play"),
            maybe("Previous", prev.is_some(), "This is the first photo shown"),
            on("Filmstrip"),
            maybe("Next", next.is_some(), "This is the last photo shown"),
            maybe("Compare (AB)", lb.compare_offered(), NO_COMPARE),
            maybe("Compare (AA)", lb.compare_offered(), NO_COMPARE),
            maybe("Hold Before", lb.compare_offered(), NO_COMPARE),
        ];
        c.extend(EditTab::ALL.map(|t| on(t.label())));
        c.extend(BASIC.map(|(n, why)| {
            // The tiles `basic_fixes` gives a press, live under the same
            // condition it draws them with; keep the two lists in step.
            if matches!(
                n,
                "Crop"
                    | "Straighten"
                    | "Redeye"
                    | "Retouch"
                    | "Text"
                    | "I'm Feeling Lucky"
                    | "Auto Contrast"
                    | "Auto Color"
            ) {
                maybe(n, lb.base.is_some() && tool_editable(lb, n), why)
            } else {
                off(n, why)
            }
        }));
        c.push(maybe("Fill Light", editable, NO_EDIT));
        c.extend(TUNING.map(|(n, _)| maybe(n, editable, NO_EDIT)));
        c.push(maybe(
            PICKER,
            lb.op_editable(OpKind::NeutralBalance) && lb.base.is_some(),
            NO_PICK,
        ));
        c.extend(EFFECTS.map(|(n, _)| maybe(n, editable, NO_EDIT)));
        let (reset, reset_why) = self.reset_all_offer();
        c.push(maybe("Reset All", reset.is_some(), reset_why));
        c.push(Control {
            name: "Undo",
            why: undo.err(),
        });
        c.push(Control {
            name: "Redo",
            why: redo.err(),
        });
        c.push(Control {
            name: "Make a caption!",
            why: None,
        });
        c
    }

    /// What the Play button sends: the command's own message, one start path.
    pub(super) fn edit_play(&self) -> Option<Message> {
        self.command(super::commands::Cmd::Slideshow).1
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
        let view = |label: &'static str, mode: CompareMode, why: &'static str| {
            let offered = mode == CompareMode::Off || lb.compare_offered();
            let on = lb.compare == mode;
            self.hint(
                button(text(label).size(m.text.small).color(if offered {
                    theme::tokens().ink
                } else {
                    theme::tokens().disabled
                }))
                .padding([m.pad * 0.25, m.pad])
                .style(move |t, s| {
                    if on {
                        theme::tool_on(t, button::Status::Active)
                    } else {
                        theme::raised(t, s)
                    }
                })
                .on_press_maybe(offered.then_some(Message::CompareTo(mode))),
                if offered { why } else { NO_COMPARE },
                Position::Bottom,
            )
        };
        // Held, not clicked: the pointer leaving and the button's release both
        // end it, and so does the window losing focus (the subscription).
        let hold_face = button(text("Hold Before").size(m.text.small).color(
            if lb.compare_offered() {
                theme::tokens().ink
            } else {
                theme::tokens().disabled
            },
        ))
        .padding([m.pad * 0.25, m.pad])
        .style(move |t, s| {
            // The control has no press of its own (the mouse area holds it), so
            // iced calls it disabled: it is drawn from whether it is offered.
            if lb.hold {
                theme::tool_on(t, button::Status::Active)
            } else if lb.compare_offered() {
                theme::raised(t, button::Status::Active)
            } else {
                theme::raised(t, s)
            }
        });
        let hold: Element<'_, Message> = if lb.compare_offered() {
            self.hint(
                mouse_area(hold_face)
                    .on_press(Message::HoldBefore(true))
                    .on_release(Message::HoldBefore(false))
                    .on_exit(Message::HoldBefore(false)),
                "Press and hold (or hold \\) to see the photo before its edits",
                Position::Bottom,
            )
        } else {
            self.hint(hold_face, NO_COMPARE, Position::Bottom)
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
                .style(theme::raised)
                .on_press_maybe(self.edit_play()),
            "Play: a slideshow from this photo",
            Position::Bottom,
        );
        let info_btn = self.toggle_icon(
            Glyph::Info,
            self.props.is_some(),
            Message::Properties(self.props.is_none()),
            "Inspector: show or hide photo details",
        );
        let mut bar = row![
            back,
            space().width(Length::FillPortion(2)),
            play,
            space().width(m.pad),
            arrow(Glyph::Back, prev, "This is the first photo shown"),
            self.filmstrip(lb),
            arrow(Glyph::Next, next, "This is the last photo shown"),
            space().width(m.pad),
            row![
                view("A", CompareMode::Off, "One view of the edited photo"),
                view(
                    "A B",
                    CompareMode::AB,
                    "Before on the left, After on the right"
                ),
                view("A A", CompareMode::AA, "The edited photo in both views"),
                hold,
            ]
            .spacing(m.hairline * 2.0),
            space().width(Length::FillPortion(2)),
        ]
        .spacing(m.pad)
        .padding([0.0, m.gutter])
        .height(if theme::is_modern() {
            m.toolbar_h.clamp(42.0, 48.0)
        } else {
            m.toolbar_h
        })
        .align_y(Alignment::Center);
        if theme::is_modern() {
            bar = bar.push(info_btn);
            container(bar)
                .width(Length::Fill)
                .style(theme::chrome_fill(theme::tokens().toolbar))
                .into()
        } else {
            band(bar, theme::tokens().toolbar)
        }
    }

    /// How many filmstrip thumbnails fit cleanly in the Edit nav bar for the
    /// current window width.
    pub(super) fn filmstrip_count(&self) -> usize {
        let m = self.m();
        let h = (m.toolbar_h - m.pad * 2.0).max(m.icon);
        let w = (h * 1.4).round();
        let step = w + 2.0 + m.pad * 0.5;
        let label_room = if self.prefs.labels {
            Metrics::text_width("Previous", m.text.small)
                + Metrics::text_width("Next", m.text.small)
                + Metrics::text_width("Play", m.text.small)
                + Metrics::text_width("Info", m.text.small)
                + m.pad * 4.0
        } else {
            0.0
        };
        let back_w = m.icon + Metrics::text_width("Back to Library", m.text.body) + m.pad * 4.0;
        let play_w = m.icon + m.pad * 6.0;
        let arrows_w = (m.icon + m.pad) * 2.0;
        let compare_w = Metrics::text_width("A", m.text.small)
            + Metrics::text_width("A B", m.text.small)
            + Metrics::text_width("A A", m.text.small)
            + Metrics::text_width("Hold Before", m.text.small)
            + m.pad * 8.0
            + m.hairline * 6.0;
        let info_w = m.icon + m.pad;
        let chrome = back_w
            + play_w
            + arrows_w
            + compare_w
            + info_w
            + label_room
            + m.gutter * 8.0
            + m.pad * 8.0;
        let avail = (self.window.width - chrome).max(step * 3.0);
        ((avail / step).floor() as usize).clamp(3, 15)
    }

    /// Which shown photo positions the filmstrip displays around `pos`.
    pub(super) fn filmstrip_window(&self, pos: usize) -> std::ops::Range<usize> {
        let n = self.shown.len();
        let count = self.filmstrip_count().min(n);
        if count == 0 {
            return 0..0;
        }
        let start = pos.saturating_sub(count / 2).min(n.saturating_sub(count));
        start..(start + count).min(n)
    }

    /// Shown photos around the open one, dynamically sized to the bar width,
    /// with the open one outlined.
    fn filmstrip(&self, lb: &Lightbox) -> Element<'_, Message> {
        let m = self.m();
        let Some(p) = self.pos_of(lb.index) else {
            return space().into();
        };
        // The thumbnails fill the band as `edit-filmstrip.png` shows them.
        let h = (m.toolbar_h - m.pad * 2.0).max(m.icon);
        let w = (h * 1.4).round();
        let range = self.filmstrip_window(p);
        let cells = self.shown[range].iter().map(|&i| {
            let thumb: Element<'_, Message> = match self.strip_thumb(lb, i) {
                Some(t) => image(t.handle.clone())
                    .width(w)
                    .height(h)
                    .content_fit(ContentFit::Cover)
                    .into(),
                None => space().width(w).height(h).into(),
            };
            let current = i == lb.index;
            button(thumb)
                .padding(1)
                .style(move |_, _| button::Style {
                    border: iced::Border {
                        color: if current {
                            theme::tokens().selection
                        } else {
                            theme::tokens().rule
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
        let (reset, reset_why) = self.reset_all_offer();
        let reset_why = reset.is_none().then_some(reset_why);
        let history = row![
            self.history_button("Reset All", reset, reset_why),
            self.history_button("Undo", undo.ok().map(|()| Message::Undo), undo.err()),
            self.history_button("Redo", redo.ok().map(|()| Message::Redo), redo.err()),
        ]
        .spacing(m.pad);
        let hist_section: Element<'_, Message> = if theme::is_modern() {
            container(
                container(self.histogram_box(lb))
                    .padding(m.pad * 1.5)
                    .style(theme::card),
            )
            .padding(m.gutter)
            .into()
        } else {
            container(self.histogram_box(lb)).padding(m.gutter).into()
        };
        let sidebar = column![
            self.tab_row(lb),
            scrollable(
                container(
                    column![
                        tab,
                        history,
                        text(lb.status.clone())
                            .size(m.text.small)
                            .color(theme::tokens().hist_text)
                    ]
                    .extend(self.unsaved_choice(lb))
                    .spacing(m.pad * 3.0)
                )
                .padding(m.gutter),
            )
            .height(Length::Fill),
            hist_section,
        ]
        .width(m.side_w)
        .height(Length::Fill);
        let stage = column![self.stage(lb), self.caption_row()]
            .width(Length::Fill)
            .height(Length::Fill);
        let mut r = row![
            container(sidebar)
                .height(Length::Fill)
                .style(theme::fill(theme::tokens().toolbar)),
            container(space().width(m.hairline).height(Length::Fill))
                .style(theme::fill(theme::tokens().rule)),
            stage,
        ]
        .height(Length::Fill);
        if let Some(p) = &self.props {
            r = r.push(self.inspector_drawer(p));
        }
        r.into()
    }

    /// The Edit sidebar's three tabs (`EditTab::ALL`: Basic Fixes, Tuning,
    /// Effects). They are icons alone, named on hover; with button labels on,
    /// each also carries its name beneath, cut with an ellipsis if it does
    /// not fit.
    fn tab_row(&self, lb: &Lightbox) -> Element<'_, Message> {
        let m = self.m();
        if theme::is_modern() {
            let short_label = |t: EditTab| match t {
                EditTab::BasicFixes => "Basic",
                EditTab::Tuning => "Tone",
                EditTab::Effects => "Effects",
            };
            let mut segs = row![].spacing(m.hairline * 2.0);
            for t in EditTab::ALL {
                let selected = lb.tab == t;
                let focused = self.shell_focus == Some(super::ShellFocus::EditTab(t));
                segs = segs.push(
                    self.hint(
                        button(
                            container(
                                text(short_label(t))
                                    .size(m.text.small)
                                    .wrapping(text::Wrapping::None),
                            )
                            .center_x(Length::Fill),
                        )
                        .width(Length::Fill)
                        .padding([m.pad * 0.75, m.pad * 0.5])
                        .style(theme::segmented(selected, focused))
                        .on_press(Message::Tab(t)),
                        t.label(),
                        Position::Bottom,
                    ),
                );
            }
            return container(container(segs).padding(m.pad * 0.5).style(theme::card))
                .padding([m.gutter, m.gutter])
                .into();
        }
        let room = (m.side_w - m.pad * 2.0) / (EditTab::ALL.len() as f32) - m.hairline * 4.0 - 2.0;
        let tab = |g: Glyph, on: Option<Message>, selected: bool, focused: bool| {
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
                .style(theme::tab_focused(selected, focused))
                .on_press_maybe(on)
        };
        let mut r = row![].spacing(m.hairline * 2.0);
        for t in EditTab::ALL {
            let g = tab_glyph(t);
            debug_assert_eq!(g.name(), t.label());
            let focused = self.shell_focus == Some(super::ShellFocus::EditTab(t));
            r = r.push(self.hint(
                tab(g, Some(Message::Tab(t)), lb.tab == t, focused),
                t.label(),
                Position::Bottom,
            ));
        }
        container(r).padding([m.pad, m.pad]).into()
    }

    /// The tool icon size: two tiles to a row across the sidebar.
    fn tile_icon(&self) -> (f32, f32) {
        let m = self.m();
        let w = ((m.side_w - m.gutter * 2.0) / 2.0 - m.pad * 2.0)
            .min(m.icon * 4.5)
            .round()
            .max(m.icon);
        (w, (w * 0.66).round())
    }

    /// A tool tile that works when `press` is `Some`, and is otherwise drawn
    /// disabled with `why` on hover. The red-eye tile shows as armed.
    fn live_tile<'a>(
        &'a self,
        lb: &'a Lightbox,
        name: &'a str,
        why: &'a str,
        press: Option<Message>,
    ) -> Element<'a, Message> {
        let Some(press) = press else {
            return self.tile(lb, name, why);
        };
        let m = self.m();
        let (w, _) = self.tile_icon();
        let icon_h = (m.icon * 2.25).round();
        let glyph_edge = (m.icon * 1.75).round();
        let armed = match name {
            "Redeye" => lb.red_eye,
            "Crop" => lb.crop.is_some(),
            "Straighten" => lb.straighten,
            "Text" => lb.text_tool,
            "Retouch" => lb.retouch_tool,
            _ => false,
        };
        let tile_glyph: Element<'_, Message> =
            container(icon(basic_glyph(name), glyph_edge, false))
                .center_x(w)
                .center_y(icon_h)
                .into();
        let tip = match name {
            "Redeye" if armed => "Redeye: click to stop; drag a box around each red eye",
            "Redeye" => "Redeye: click, then drag a box around each red eye",
            "Crop" if armed => "Crop: click to cancel",
            "Crop" => "Crop: drag a rectangle to keep, then Apply",
            "Straighten" if armed => "Straighten: click to close the panel",
            "Straighten" => "Straighten: level a tilted horizon",
            "Retouch" if armed => "Retouch: click to close the panel",
            "Retouch" => "Retouch: click a blemish, then the clean area to copy from",
            "Text" if armed => "Text: click to close the panel",
            "Text" => "Text: type a caption and click the photo to place it",
            "I'm Feeling Lucky" => {
                "I'm Feeling Lucky: Auto Contrast and Auto Color as one undoable step"
            }
            "Auto Contrast" => "Auto Contrast: stretch the photo to its full tonal range",
            _ => "Auto Color: remove the overall colour cast",
        };
        self.hint(
            button(
                container(
                    column![
                        container(tile_glyph).style(move |_| container::Style::default().border(
                            iced::Border {
                                width: if armed { 2.0 } else { 0.0 },
                                color: theme::tokens().selection,
                                radius: 2.0.into(),
                            }
                        )),
                        text(name)
                            .size(m.text.small)
                            .color(theme::tokens().tool_text)
                            .center()
                    ]
                    .spacing(m.pad * 0.5)
                    .align_x(Alignment::Center),
                )
                .center_x(Length::Fill),
            )
            .on_press(press)
            .width(Length::Fill)
            .padding([m.pad, m.pad])
            .style(theme::tool),
            tip.to_string(),
            Position::Right,
        )
    }

    /// A disabled tool tile: the tool's icon dimmed, and the tool's name,
    /// with the reason on hover.
    fn tile<'a>(&'a self, _lb: &'a Lightbox, name: &'a str, why: &'a str) -> Element<'a, Message> {
        let m = self.m();
        let (w, _) = self.tile_icon();
        let icon_h = (m.icon * 2.25).round();
        let glyph_edge = (m.icon * 1.75).round();
        let tile_glyph: Element<'_, Message> = container(icon(basic_glyph(name), glyph_edge, true))
            .center_x(w)
            .center_y(icon_h)
            .into();
        self.hint(
            button(
                container(
                    column![
                        tile_glyph,
                        text(name)
                            .size(m.text.small)
                            .color(theme::tokens().disabled)
                            .center()
                    ]
                    .spacing(m.pad * 0.5)
                    .align_x(Alignment::Center),
                )
                .center_x(Length::Fill),
            )
            .width(Length::Fill)
            .padding([m.pad, m.pad])
            .style(theme::tool),
            format!("{name}: {why}"),
            Position::Right,
        )
    }

    /// A small text button, or the same drawn disabled with why on hover.
    fn small_button<'a>(
        &self,
        label: &'a str,
        on: Option<Message>,
        why: &'a str,
    ) -> Element<'a, Message> {
        let m = self.m();
        let enabled = on.is_some();
        let b = button(text(label).size(m.text.small).color(if enabled {
            theme::tokens().ink
        } else {
            theme::tokens().disabled
        }))
        .padding([m.pad * 0.25, m.pad])
        .style(theme::raised)
        .on_press_maybe(on);
        if enabled {
            b.into()
        } else {
            self.hint(b, format!("{label}: {why}"), Position::Top)
        }
    }

    /// One op's slider: its name, its value, a reset back to the op's
    /// neutral, and the slider over the op's bounds. Every slider of the same
    /// op reads the same value, so Fill Light on two tabs is one control.
    fn op_slider<'a>(
        &'a self,
        lb: &'a Lightbox,
        name: &'a str,
        kind: OpKind,
    ) -> Element<'a, Message> {
        let m = self.m();
        let b = kind.bounds().expect("every slider's op is a scalar op");
        let v = value_of(lb, kind);
        let shown = if kind == OpKind::Exposure {
            format!("{v:+.2} EV")
        } else if b.min < 0.0 {
            format!("{v:+.2}")
        } else {
            format!("{v:.2}")
        };
        let control: Element<'_, Message> = if lb.editable() {
            slider(b.min..=b.max, v, move |v| Message::Slide(kind, v))
                .step(0.01f32)
                .on_release(Message::Commit)
                .into()
        } else {
            self.hint(
                off_slider(
                    (b.identity - b.min) / (b.max - b.min),
                    m.side_w - m.gutter * 2.0,
                    m,
                ),
                format!("{name}: {NO_EDIT}"),
                Position::Top,
            )
        };
        let reset =
            (lb.editable() && (v - b.identity).abs() > 1e-4).then_some(Message::Reset(kind));
        column![
            row![
                text(name).size(m.text.body),
                space().width(Length::Fill),
                text(shown)
                    .size(m.text.small)
                    .color(theme::tokens().hist_text),
                self.small_button(
                    "Reset",
                    reset,
                    if lb.editable() { AT_NEUTRAL } else { NO_EDIT }
                ),
            ]
            .spacing(m.pad)
            .align_y(Alignment::Center),
            control,
        ]
        .spacing(m.pad)
        .into()
    }

    /// One effect shape slider over 0 to 1: its name left, its value and a
    /// reset to its default right, the slider under; off, with the reason on
    /// hover, when editing is off.
    #[allow(clippy::too_many_arguments)]
    fn shape_slider<'a>(
        &'a self,
        lb: &'a Lightbox,
        kind: OpKind,
        name: &'a str,
        v: f32,
        default: f32,
        on_move: impl Fn(f32) -> Message + 'a,
        on_reset: Message,
    ) -> Element<'a, Message> {
        let m = self.m();
        let editable = lb.op_editable(kind);
        let control: Element<'_, Message> = if editable {
            slider(0.0..=1.0, v, on_move)
                .step(0.01f32)
                .on_release(Message::Commit)
                .into()
        } else {
            self.hint(
                off_slider(v, m.side_w - m.gutter * 2.0, m),
                format!("{name}: {NO_EDIT}"),
                Position::Top,
            )
        };
        let reset = (editable && (v - default).abs() > 1e-4).then_some(on_reset);
        column![
            row![
                text(name).size(m.text.body),
                space().width(Length::Fill),
                text(format!("{v:.2}"))
                    .size(m.text.small)
                    .color(theme::tokens().hist_text),
                self.small_button("Reset", reset, if editable { AT_NEUTRAL } else { NO_EDIT }),
            ]
            .spacing(m.pad)
            .align_y(Alignment::Center),
            control,
        ]
        .spacing(m.pad)
        .into()
    }

    fn fill_light<'a>(&'a self, lb: &'a Lightbox) -> Element<'a, Message> {
        self.op_slider(lb, "Fill Light", OpKind::FillLight)
    }

    fn basic_fixes<'a>(&'a self, lb: &'a Lightbox) -> Element<'a, Message> {
        let m = self.m();
        let grid = column(BASIC.chunks(2).map(|pair| {
            row(pair.iter().map(|&(name, why)| {
                let live = lb.base.is_some() && tool_editable(lb, name);
                let press = match name {
                    "Crop" => Some(Message::CropTool(lb.crop.is_none())),
                    "Straighten" => Some(Message::StraightenPanel(!lb.straighten)),
                    "Redeye" => Some(Message::RedEyeTool(!lb.red_eye)),
                    "Text" => Some(Message::TextTool(!lb.text_tool)),
                    "Retouch" => Some(Message::RetouchTool(!lb.retouch_tool)),
                    "I'm Feeling Lucky" => Some(Message::Lucky),
                    "Auto Contrast" => Some(Message::AutoContrast),
                    "Auto Color" => Some(Message::AutoColor),
                    _ => None,
                };
                match press {
                    Some(msg) => self.live_tile(lb, name, why, live.then_some(msg)),
                    None => self.tile(lb, name, why),
                }
            }))
            .spacing(m.pad * 1.5)
            .into()
        }))
        .spacing(m.pad * 1.5);
        let (w, h) = self.tile_icon();
        let icon: Element<'_, Message> = match &lb.small {
            Some(t) => image(t.handle.clone())
                .width(w)
                .height(h)
                .content_fit(ContentFit::Cover)
                .into(),
            None => space().width(w).height(h).into(),
        };
        let mut col = column![grid].spacing(m.pad * 3.0);
        if let Some(r) = lb.crop {
            col = col.push(self.crop_panel(lb, r));
        }
        if lb.straighten {
            col = col.push(self.straighten_panel(lb));
        }
        if lb.red_eye {
            col = col.push(self.red_eye_panel(lb));
        }
        if lb.text_tool {
            col = col.push(self.text_panel(lb));
        }
        if lb.retouch_tool {
            col = col.push(self.retouch_panel(lb));
        }
        col.push(
            row![icon, self.fill_light(lb)]
                .spacing(m.pad * 2.0)
                .align_y(Alignment::Center),
        )
        .into()
    }

    /// The Text panel: the string, family, size, rotation, outline width,
    /// fill and outline swatches, Bold, alignment and Remove.
    fn text_panel<'a>(&'a self, lb: &'a Lightbox) -> Element<'a, Message> {
        let m = self.m();
        let t = text_of(lb);
        let editable = lb.final_frame_editable();
        let string = t.as_ref().map_or("", |t| t.text());
        let family = t.as_ref().map_or(TextBox::DEFAULT_FAMILY, |t| t.family());
        let size = t.as_ref().map_or(TextBox::DEFAULT_SIZE, |t| t.size());
        let rotation = t.as_ref().map_or(0.0, |t| t.rotation().to_degrees());
        let outline_width = t.as_ref().map_or(0.06, |t| t.outline_width());
        let fill = t.as_ref().map_or(0xFFFF_FFFF, |t| t.fill());
        let outline = t.as_ref().map_or(0xFF00_0000, |t| t.outline());
        let bold = t.as_ref().is_some_and(|t| t.weight() >= 700);
        let align = t.as_ref().map_or(TextAlign::Center, |t| t.align());
        let field = text_input("Type text", string)
            .size(m.text.body)
            .on_input_maybe(editable.then_some(Message::TextInput))
            .on_submit(Message::TextSubmit);
        let fonts = self.fonts.as_deref().unwrap_or_default();
        let picker = pick_list(fonts, Some(family.to_string()), Message::TextFamily)
            .text_size(m.text.small)
            .placeholder(family);
        let mut col = column![text("Text").size(m.text.body), field, picker].spacing(m.pad);
        let used = fotella_edit::resolve_family(family);
        if t.is_some() && used.substituted {
            col = col.push(
                text(format!(
                    "{} is not installed here; showing {}",
                    used.requested, used.used
                ))
                .size(m.text.small)
                .color(theme::tokens().hist_text),
            );
        }
        let has_text = t.is_some();
        let slide =
            |name: &'a str, shown: String, range, v: f32, default: f32, step: f32, f: TextField| {
                let reset = (editable && has_text && (v - default).abs() > 1e-4)
                    .then_some(Message::ResetTextField(f));
                column![
                    row![
                        text(name).size(m.text.body),
                        space().width(Length::Fill),
                        text(shown)
                            .size(m.text.small)
                            .color(theme::tokens().hist_text),
                        self.small_button(
                            "Reset",
                            reset,
                            if editable { AT_NEUTRAL } else { NO_EDIT }
                        ),
                    ]
                    .spacing(m.pad)
                    .align_y(Alignment::Center),
                    slider(range, v, move |v| Message::TextSlide(f, v))
                        .step(step)
                        .on_release(Message::Commit),
                ]
                .spacing(m.pad)
            };
        col = col
            .push(slide(
                "Size",
                format!("{size:.0} pt"),
                6.0..=200.0,
                size,
                TextBox::DEFAULT_SIZE,
                1.0,
                TextField::Size,
            ))
            .push(slide(
                "Rotation",
                format!("{rotation:+.0} deg"),
                -180.0..=180.0,
                rotation,
                0.0,
                1.0,
                TextField::Rotation,
            ))
            .push(slide(
                "Outline",
                format!("{outline_width:.2}"),
                0.0..=0.25,
                outline_width,
                0.06,
                0.01,
                TextField::Outline,
            ));
        let size = (m.icon * 1.1).round();
        let swatches = |name: &'a str, current: u32, on: fn(u32) -> Message| {
            let wells = TEXT_SWATCHES.map(|c| -> Element<'a, Message> {
                let [_, r, g, b] = c.to_be_bytes();
                button(self.well([r, g, b], size, c == current))
                    .padding(0)
                    .style(|_, _| button::Style::default())
                    .on_press_maybe(editable.then_some(on(c)))
                    .into()
            });
            column![text(name).size(m.text.body), row(wells).spacing(m.pad)].spacing(m.pad)
        };
        col = col
            .push(swatches("Fill", fill, Message::TextFill))
            .push(swatches("Outline colour", outline, Message::TextOutline));
        let pick = |label: &'a str, a: TextAlign| {
            let label = if align == a {
                format!("[{label}]")
            } else {
                label.to_string()
            };
            self.small_button_owned(label, editable.then_some(Message::TextAlignTo(a)))
        };
        let bold_label = if bold { "[Bold]" } else { "Bold" };
        col.push(
            row![
                self.small_button_owned(
                    bold_label.to_string(),
                    editable.then_some(Message::TextBold(!bold))
                ),
                pick("Left", TextAlign::Left),
                pick("Center", TextAlign::Center),
                pick("Right", TextAlign::Right),
            ]
            .spacing(m.pad),
        )
        .push(
            self.small_button(
                "Remove",
                (editable && t.is_some_and(|t| !t.is_identity()))
                    .then_some(Message::Reset(OpKind::Text)),
                "No text on this photo",
            ),
        )
        .into()
    }

    /// The Retouch panel: the step, the next patch's radius, feather and
    /// opacity, the patches placed so far, and what undo does with them.
    fn retouch_panel<'a>(&'a self, lb: &'a Lightbox) -> Element<'a, Message> {
        let m = self.m();
        let editable = lb.op_editable(OpKind::Retouch);
        let list = retouch_list(lb).unwrap_or_default();
        let step = if lb.retouch_target.is_some() {
            "Now click the area to copy from"
        } else {
            "Click the blemish"
        };
        let slide = |name: &'a str, b: Bounds, v: f32, f: RetouchField| {
            let reset = ((v - b.identity).abs() > 1e-4).then_some(Message::ResetRetouchField(f));
            column![
                row![
                    text(name).size(m.text.body),
                    space().width(Length::Fill),
                    text(format!("{v:.2}"))
                        .size(m.text.small)
                        .color(theme::tokens().hist_text),
                    self.small_button("Reset", reset, AT_NEUTRAL),
                ]
                .spacing(m.pad)
                .align_y(Alignment::Center),
                slider(b.min..=b.max, v, move |v| Message::RetouchSlide(f, v)).step(0.001f32),
            ]
            .spacing(m.pad)
        };
        let mut col = column![
            text("Retouch").size(m.text.body),
            text(step).size(m.text.small),
            slide(
                "Radius",
                Patch::RADIUS_BOUNDS,
                lb.retouch_radius,
                RetouchField::Radius
            ),
            slide(
                "Feather",
                Patch::FEATHER_BOUNDS,
                lb.retouch_feather,
                RetouchField::Feather
            ),
            slide(
                "Opacity",
                Patch::OPACITY_BOUNDS,
                lb.retouch_opacity,
                RetouchField::Opacity
            ),
        ]
        .spacing(m.pad);
        let status = lb
            .base
            .as_ref()
            .map(|b| {
                fotella_edit::retouch_status(
                    &lb.stack.clone().unwrap_or_default(),
                    b.width,
                    b.height,
                )
            })
            .unwrap_or_default();
        for i in 0..list.len() {
            let mut label = format!("Patch {}", i + 1);
            if let Some(s) = status.get(i) {
                let note = if s.source == Coverage::None {
                    Some("source cropped away, not healed")
                } else if s.target == Coverage::None {
                    Some("off the photo")
                } else if s.source == Coverage::Partial {
                    Some("source partly off the photo")
                } else {
                    None
                };
                if let Some(note) = note {
                    label = format!("{label}: {note}");
                }
            }
            col = col.push(
                row![
                    text(label).size(m.text.small),
                    space().width(Length::Fill),
                    self.small_button(
                        "Remove",
                        editable.then_some(Message::RetouchRemove(i)),
                        NO_EDIT
                    ),
                ]
                .spacing(m.pad)
                .align_y(Alignment::Center),
            );
        }
        col.push(
            text(format!("{} of {MAX_RETOUCH_PATCHES} patches", list.len()))
                .size(m.text.small)
                .color(theme::tokens().hist_text),
        )
        .push(self.small_button(
            "Remove all",
            (editable && !list.is_empty()).then_some(Message::Reset(OpKind::Retouch)),
            "No patches on this photo",
        ))
        .push(
            text(
                "Each patch you add or remove is one undo step, and undo survives closing \
                 Fotella. A placed patch cannot be adjusted: remove it and place it again. \
                 Other programs show the photo without retouching.",
            )
            .size(m.text.small)
            .color(theme::tokens().hist_text),
        )
        .into()
    }

    /// A small text button whose label is built at run time.
    fn small_button_owned<'a>(&self, label: String, on: Option<Message>) -> Element<'a, Message> {
        let m = self.m();
        button(text(label).size(m.text.small).color(if on.is_some() {
            theme::tokens().ink
        } else {
            theme::tokens().disabled
        }))
        .padding([m.pad * 0.25, m.pad])
        .style(theme::raised)
        .on_press_maybe(on)
        .into()
    }

    /// The crop tool's panel: the rectangle as percentages of the photo, and
    /// Apply, Reset and Cancel.
    fn crop_panel<'a>(&'a self, lb: &Lightbox, r: fotella_edit::CropRect) -> Element<'a, Message> {
        let m = self.m();
        let pct = |v: f32| (v * 100.0).round();
        let settled = !lb.rendering && !lb.dirty;
        let presets = row(CropPreset::ALL.map(|preset| {
            self.small_button(
                preset.label(),
                (settled || preset == CropPreset::Free).then_some(Message::CropPresetPick(preset)),
                "The photo is still rendering",
            )
        }))
        .spacing(m.pad)
        .wrap();
        column![
            text("Crop").size(m.text.body),
            text(format!(
                "Keeping {}% x {}% of the photo, from {}% across and {}% down",
                pct(r.w),
                pct(r.h),
                pct(r.x),
                pct(r.y)
            ))
            .size(m.text.small)
            .color(theme::tokens().hist_text),
            presets,
            row![
                self.small_button("Apply", Some(Message::CropApply), ""),
                self.small_button(
                    "Reset",
                    (!r.is_full()).then_some(Message::CropReset),
                    "The crop already keeps the whole photo"
                ),
                self.small_button("Cancel", Some(Message::CropTool(false)), ""),
            ]
            .spacing(m.pad),
        ]
        .spacing(m.pad)
        .into()
    }

    /// The Straighten panel: degrees from -45 to 45 in tenths, and a reset.
    /// The Redeye panel: the manual box hint and the Auto button, which
    /// finds red eyes by a heuristic and stores them as one edit.
    fn red_eye_panel<'a>(&'a self, lb: &'a Lightbox) -> Element<'a, Message> {
        let m = self.m();
        row![
            text("Redeye").size(m.text.body),
            space().width(Length::Fill),
            self.small_button(
                "Auto",
                (lb.base.is_some() && lb.final_frame_editable()).then_some(Message::AutoRedEye),
                NO_PICK
            ),
        ]
        .spacing(m.pad)
        .align_y(Alignment::Center)
        .into()
    }

    fn straighten_panel<'a>(&'a self, lb: &'a Lightbox) -> Element<'a, Message> {
        let m = self.m();
        let b = OpKind::Straighten
            .bounds()
            .expect("straighten is a scalar op");
        let v = value_of(lb, OpKind::Straighten);
        column![
            row![
                text("Straighten").size(m.text.body),
                space().width(Length::Fill),
                text(format!("{v:+.1} deg"))
                    .size(m.text.small)
                    .color(theme::tokens().hist_text),
                self.small_button(
                    "Reset",
                    (v != b.identity).then_some(Message::Reset(OpKind::Straighten)),
                    AT_NEUTRAL
                ),
            ]
            .spacing(m.pad)
            .align_y(Alignment::Center),
            slider(b.min..=b.max, v, |v| Message::Slide(OpKind::Straighten, v))
                .step(0.1f32)
                .on_release(Message::Commit),
        ]
        .spacing(m.pad)
        .into()
    }

    /// The crop rectangle over the `w` by `h` photo: the outside dimmed, the
    /// box outlined, a square on each corner.
    fn crop_overlay<'a>(&self, r: fotella_edit::CropRect, layout: &Layout) -> Element<'a, Message> {
        use iced::alignment::{Horizontal, Vertical};
        let dim = |w: f32, h: f32| {
            container(space())
                .width(w.max(0.0))
                .height(h.max(0.0))
                .style(|_| {
                    container::Style::default()
                        .background(theme::tokens().photo_ink.scale_alpha(0.55))
                })
        };
        // The rectangle goes through the same transform as the photo, then is
        // cut to the part of the frame the room shows.
        let (at, vis) = layout.visible();
        let (w, h) = vis;
        let tl = layout.project((r.x, r.y));
        let br = layout.project((r.x + r.w, r.y + r.h));
        let cut = |v: f32, edge: f32| v.clamp(0.0, edge);
        let (x0, y0) = (cut(tl.0 - at.0, w), cut(tl.1 - at.1, h));
        let (x1, y1) = (cut(br.0 - at.0, w), cut(br.1 - at.1, h));
        let (x, y, bw, bh) = (x0, y0, x1 - x0, y1 - y0);
        let grip = |hx: Horizontal, vy: Vertical| {
            container(container(space().width(8.0).height(8.0)).style(|_| {
                container::Style::default()
                    .background(theme::tokens().selection_inner)
                    .border(iced::Border {
                        color: theme::tokens().photo_ink,
                        width: 1.0,
                        radius: 0.0.into(),
                    })
            }))
            .width(bw)
            .height(bh)
            .align_x(hx)
            .align_y(vy)
        };
        let frame = stack![
            container(space().width(bw).height(bh)).style(|_| container::Style::default().border(
                iced::Border {
                    color: theme::tokens().selection_inner,
                    width: 1.0,
                    radius: 0.0.into(),
                }
            )),
            grip(Horizontal::Left, Vertical::Top),
            grip(Horizontal::Right, Vertical::Top),
            grip(Horizontal::Left, Vertical::Bottom),
            grip(Horizontal::Right, Vertical::Bottom),
        ]
        .width(bw)
        .height(bh);
        column![
            dim(w, y),
            row![dim(x, bh), frame, dim(w - x - bw, bh)],
            dim(w, h - y - bh),
        ]
        .width(w)
        .height(h)
        .into()
    }

    /// A colour well: a round swatch of `c`.
    fn well<'a>(&self, c: [u8; 3], size: f32, ring: bool) -> Element<'a, Message> {
        container(space().width(size).height(size))
            .style(move |_| {
                container::Style::default()
                    .background(theme::swatch(c))
                    .border(iced::Border {
                        radius: (size / 2.0).into(),
                        width: if ring { 2.0 } else { 1.0 },
                        color: if ring {
                            theme::tokens().selection
                        } else {
                            theme::tokens().rule
                        },
                    })
            })
            .into()
    }

    fn tuning<'a>(&'a self, lb: &'a Lightbox) -> Element<'a, Message> {
        let m = self.m();
        let dot = (m.icon * 1.4).round();
        let editable = lb.op_editable(OpKind::NeutralBalance);
        let balanced = lb
            .stack
            .as_ref()
            .is_ok_and(|s| s.get(OpKind::NeutralBalance).is_some());
        let pick = match (editable && lb.base.is_some(), lb.picking) {
            (false, _) => None,
            (true, false) => Some(Message::NeutralPick(true)),
            (true, true) => Some(Message::NeutralPick(false)),
        };
        let picker = column![
            text(PICKER).size(m.text.body),
            row![
                self.hint(
                    self.well(lb.sampled.unwrap_or([0, 0, 0]), dot, lb.picking),
                    match lb.sampled {
                        Some([r, g, b]) => format!("Last sampled colour: rgb({r}, {g}, {b})"),
                        None => "Pick, then click a spot in the photo that should be grey or white"
                            .into(),
                    },
                    Position::Right,
                ),
                self.small_button(if lb.picking { "Cancel" } else { "Pick" }, pick, NO_PICK),
                self.small_button(
                    "Reset",
                    (editable && balanced).then_some(Message::Reset(OpKind::NeutralBalance)),
                    if editable { AT_NEUTRAL } else { NO_EDIT },
                ),
            ]
            .spacing(m.pad * 2.0)
            .align_y(Alignment::Center),
        ]
        .spacing(m.pad);
        let mut col = column![self.fill_light(lb)].spacing(m.pad * 3.0);
        for (name, kind) in TUNING {
            col = col.push(self.op_slider(lb, name, kind));
        }
        col.push(picker).into()
    }

    /// The effects of the chosen tab in a three-column grid, each showing its render of
    /// the current photo, and under the grid the controls of the effect last
    /// pressed.
    fn effects<'a>(&'a self, lb: &'a Lightbox) -> Element<'a, Message> {
        let m = self.m();
        let (_, h) = self.tile_icon();
        let editable = lb.final_frame_editable();
        let tile = |e: usize| -> Element<'a, Message> {
            let (name, effect) = EFFECTS[e].clone();
            let preview: Element<'_, Message> = match lb.effects.iter().find(|(i, _)| *i == e) {
                Some((_, t)) => image(t.handle.clone())
                    .width(Length::Fill)
                    .height(h)
                    .content_fit(ContentFit::Cover)
                    .into(),
                None => space().height(h).into(),
            };
            let live = editable;
            let b = button(
                column![
                    preview,
                    text(name)
                        .size(m.text.small)
                        .color(if live {
                            theme::tokens().tool_text
                        } else {
                            theme::tokens().disabled
                        })
                        .center()
                ]
                .spacing(m.pad * 0.5)
                .align_x(Alignment::Center),
            )
            .width(Length::Fill)
            .padding(m.pad * 0.5)
            .style(theme::tab(lb.effect == Some(e)))
            .on_press_maybe(live.then_some(Message::Effect(e)));
            let tip = match effect {
                _ if !editable => format!("{name}: {NO_EDIT}"),
                Effect::Apply(_) => format!("{name}: applies at once; Undo takes it off"),
                Effect::Slider(_) => format!("{name}: opens its controls below"),
            };
            self.hint(b, tip, Position::Right)
        };
        let shown = EFFECT_TABS[lb.effect_tab.min(EFFECT_TABS.len() - 1)]
            .1
            .clone();
        let tabs = row(EFFECT_TABS.iter().enumerate().map(|(t, (label, _))| {
            button(text(*label).size(m.text.small).center())
                .width(Length::Fill)
                .padding(m.pad * 0.5)
                .style(theme::tab(lb.effect_tab == t))
                .on_press(Message::EffectTab(t))
                .into()
        }))
        .spacing(m.pad);
        let tiles: Vec<usize> = shown.collect();
        let grid = column(
            tiles
                .chunks(3)
                .map(|r| {
                    row((0..3).map(|c| match r.get(c) {
                        Some(&e) => tile(e),
                        None => space().width(Length::Fill).into(),
                    }))
                    .spacing(m.pad)
                    .into()
                })
                .collect::<Vec<Element<'a, Message>>>(),
        )
        .spacing(m.pad);
        column![tabs, grid, self.effect_controls(lb)]
            .spacing(m.pad * 3.0)
            .into()
    }

    /// The controls of the effect last pressed: its amount slider, Tint's
    /// colour swatches, Filtered B&W's filter swatches, Focal B&W's and Soft
    /// Focus's four shape sliders, Glow's radius, Film Grain's seed, or
    /// for B&W and Warmify, whether the photo has it and a reset.
    fn effect_controls<'a>(&'a self, lb: &'a Lightbox) -> Element<'a, Message> {
        let m = self.m();
        let Some(e) = lb.effect else {
            return space().into();
        };
        let (name, effect) = EFFECTS[e].clone();
        match effect {
            Effect::Apply(op) => {
                let kind = op.kind();
                let held = match &lb.stack {
                    Ok(s) => s.get(kind),
                    Err(_) => lb.v3().and_then(|f| f.get(kind)),
                };
                let on = held == Some(op);
                row![
                    text(if on {
                        format!("{name} is applied")
                    } else {
                        format!("{name} is not applied")
                    })
                    .size(m.text.body),
                    space().width(Length::Fill),
                    self.small_button("Reset", on.then_some(Message::Reset(kind)), "Not applied"),
                ]
                .align_y(Alignment::Center)
                .into()
            }
            Effect::Slider(kind) => {
                let mut col = column![self.op_slider(lb, name, kind)].spacing(m.pad * 1.5);
                if kind == OpKind::Tint {
                    let size = (m.icon * 1.1).round();
                    let swatches = TINT_SWATCHES.map(|c| -> Element<'a, Message> {
                        button(self.well(c, size, c == lb.tint))
                            .padding(0)
                            .style(|_, _| button::Style::default())
                            .on_press_maybe(
                                lb.op_editable(OpKind::Tint)
                                    .then_some(Message::TintColour(c)),
                            )
                            .into()
                    });
                    col = col.push(row(swatches).spacing(m.pad));
                }
                if kind == OpKind::FilteredBw {
                    let size = (m.icon * 1.1).round();
                    let swatches = FILTER_SWATCHES.map(|c| -> Element<'a, Message> {
                        button(self.well(c, size, c == lb.filter))
                            .padding(0)
                            .style(|_, _| button::Style::default())
                            .on_press_maybe(
                                lb.op_editable(OpKind::FilteredBw)
                                    .then_some(Message::FilterColour(c)),
                            )
                            .into()
                    });
                    col = col.push(row(swatches).spacing(m.pad));
                }
                if kind == OpKind::FocalBw {
                    let [cx, cy] = lb.focal.centre();
                    let [dx, dy] = FocalBw::DEFAULT.centre();
                    for (name, field, v, def) in [
                        (
                            "Size",
                            FocalField::Size,
                            lb.focal.size(),
                            FocalBw::DEFAULT.size(),
                        ),
                        (
                            "Sharpness",
                            FocalField::Sharpness,
                            lb.focal.sharpness(),
                            FocalBw::DEFAULT.sharpness(),
                        ),
                        ("Centre X", FocalField::CentreX, cx, dx),
                        ("Centre Y", FocalField::CentreY, cy, dy),
                    ] {
                        col = col.push(self.shape_slider(
                            lb,
                            OpKind::FocalBw,
                            name,
                            v,
                            def,
                            move |v| Message::FocalShape(field, v),
                            Message::ResetShape(ShapeReset::Focal(field)),
                        ));
                    }
                }
                if kind == OpKind::SoftFocus {
                    let [cx, cy] = lb.soft.centre();
                    let [dx, dy] = SoftFocus::DEFAULT.centre();
                    for (name, field, v, def) in [
                        (
                            "Size",
                            FocalField::Size,
                            lb.soft.size(),
                            SoftFocus::DEFAULT.size(),
                        ),
                        (
                            "Sharpness",
                            FocalField::Sharpness,
                            lb.soft.sharpness(),
                            SoftFocus::DEFAULT.sharpness(),
                        ),
                        ("Centre X", FocalField::CentreX, cx, dx),
                        ("Centre Y", FocalField::CentreY, cy, dy),
                    ] {
                        col = col.push(self.shape_slider(
                            lb,
                            OpKind::SoftFocus,
                            name,
                            v,
                            def,
                            move |v| Message::SoftShape(field, v),
                            Message::ResetShape(ShapeReset::Soft(field)),
                        ));
                    }
                }
                if kind == OpKind::Glow {
                    col = col.push(self.shape_slider(
                        lb,
                        OpKind::Glow,
                        "Radius",
                        lb.glow.radius(),
                        Glow::DEFAULT.radius(),
                        Message::GlowRadius,
                        Message::ResetShape(ShapeReset::GlowRadius),
                    ));
                }
                if kind == OpKind::GraduatedTint {
                    let size = (m.icon * 1.1).round();
                    let swatches = TINT_SWATCHES.map(|c| -> Element<'a, Message> {
                        button(self.well(c, size, c == lb.grad_colour))
                            .padding(0)
                            .style(|_, _| button::Style::default())
                            .on_press_maybe(
                                lb.op_editable(OpKind::GraduatedTint)
                                    .then_some(Message::GradColour(c)),
                            )
                            .into()
                    });
                    col = col.push(row(swatches).spacing(m.pad));
                    for (name, field, v, def) in [
                        (
                            "Shade",
                            GradField::Shade,
                            lb.grad.shade(),
                            GraduatedTint::DEFAULT.shade(),
                        ),
                        (
                            "Feather",
                            GradField::Feather,
                            lb.grad.feather(),
                            GraduatedTint::DEFAULT.feather(),
                        ),
                        (
                            "Split",
                            GradField::Split,
                            lb.grad.split(),
                            GraduatedTint::DEFAULT.split(),
                        ),
                    ] {
                        col = col.push(self.shape_slider(
                            lb,
                            OpKind::GraduatedTint,
                            name,
                            v,
                            def,
                            move |v| Message::GradShape(field, v),
                            Message::ResetShape(ShapeReset::Grad(field)),
                        ));
                    }
                }
                if kind == OpKind::FilmGrain {
                    let stored = lb.stack.as_ref().is_ok_and(|s| {
                        matches!(s.get(OpKind::FilmGrain), Some(Op::FilmGrain(g)) if g.seed() == lb.grain_seed)
                    });
                    col = col.push(
                        text(format!(
                            "Seed {:016x}, {}",
                            lb.grain_seed,
                            if stored {
                                "saved with the photo"
                            } else {
                                "kept while this photo is open"
                            }
                        ))
                        .size(m.text.small)
                        .color(theme::tokens().hist_text),
                    );
                }
                col.into()
            }
        }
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
                    theme::tokens().hist_red,
                    theme::tokens().hist_green,
                    theme::tokens().hist_blue,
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
        let line = |s: String| {
            text(s)
                .size(m.text.small)
                .color(theme::tokens().hist_text)
                .into()
        };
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
                .background(theme::tokens().toolbar)
                .border(iced::Border {
                    color: theme::tokens().rule,
                    width: 1.0,
                    radius: 2.0.into(),
                })
        })
        .into()
    }

    /// The photo on the legacy app's flat grey stage, fitted to the room the bands
    /// leave it, with a thin border.
    /// The room the stage gives the photo, logical width and height.
    pub(super) fn stage_room(&self) -> (f32, f32) {
        let m = self.m();
        (
            (self.window.width - m.side_w - m.gutter * 4.0).max(1.0),
            (self.window.height - m.top_h() - m.bottom_h() - m.caption_h - m.gutter * 4.0).max(1.0),
        )
    }

    /// The photo on the legacy app's flat grey stage, fitted to the room the bands
    /// leave it, with a thin border. While the neutral picker is armed the
    /// photo takes a crosshair and its next click picks the neutral point.
    fn stage<'a>(&'a self, lb: &'a Lightbox) -> Element<'a, Message> {
        let m = self.m();
        let room = self.stage_room();
        let photo: Element<'_, Message> = match (&lb.image, &self.slots[lb.index]) {
            (Some(Ok(t)), _) | (None, Slot::Ready(t)) => {
                // The viewport lays the frame out: a drag frame is rendered
                // smaller than the settled one and is shown at the settled
                // frame's size, stretched to fill.
                let layout = match self.stage_space(lb) {
                    Some(space) => lb.viewport.layout_in(&space),
                    None => Viewport::default().layout(
                        room,
                        (t.width, t.height),
                        self.metrics.scale_factor,
                    ),
                };
                if lb.compare_on() {
                    return container(self.compare_stage(lb, layout))
                        .center(Length::Fill)
                        .style(theme::fill(theme::tokens().stage))
                        .into();
                }
                let (_, vis) = layout.visible();
                // Held, the one pane shows Before once it has landed. A frame
                // larger than the room shows the part of the texture the room
                // covers.
                let shown = lb
                    .pane_roles()
                    .first()
                    .and_then(|role| (*role == PaneRole::Before).then(|| lb.pane_thumb(*role)))
                    .flatten()
                    .unwrap_or(t);
                let img = visible_image(shown, &layout);
                // The grid is drawn inside whichever mouse area the stage uses,
                // so a drag on it still pans.
                let img: Element<'_, Message> = if lb.straighten {
                    stack![img, self.straighten_grid(&layout)]
                        .width(vis.0)
                        .height(vis.1)
                        .into()
                } else {
                    img.into()
                };
                // Every pointer tool reads the pointer through the viewport:
                // the area wraps the visible frame, so its point is made
                // room relative before it is unprojected.
                let hover =
                    move |p: iced::Point| stage_hover(&layout, layout.room_point((p.x, p.y)));
                let img: Element<'_, Message> = if let Some(r) = lb.crop {
                    mouse_area(
                        stack![img, self.crop_overlay(r, &layout)]
                            .width(vis.0)
                            .height(vis.1),
                    )
                    .interaction(mouse::Interaction::Crosshair)
                    .on_move(hover)
                    .on_press(Message::CropPress)
                    .on_release(Message::CropRelease)
                    // Leaving the stage ends the grab, so a release off
                    // the stage cannot leave the rectangle following.
                    .on_exit(Message::CropRelease)
                    .on_scroll(wheel)
                    .into()
                } else if lb.picking {
                    mouse_area(img)
                        .interaction(mouse::Interaction::Crosshair)
                        .on_move(hover)
                        .on_press(Message::StageClick)
                        .on_scroll(wheel)
                        .into()
                } else if lb.text_tool {
                    let face: Element<'_, Message> = match batch::handles_of(lb) {
                        Some(points) => stack![img, self.text_handles(points, &layout)]
                            .width(vis.0)
                            .height(vis.1)
                            .into(),
                        None => img,
                    };
                    mouse_area(face)
                        .interaction(mouse::Interaction::Crosshair)
                        .on_move(hover)
                        .on_press(Message::TextPress)
                        .on_release(Message::TextRelease)
                        // Leaving the stage ends a handle drag, as it does a crop's.
                        .on_exit(Message::TextRelease)
                        .on_scroll(wheel)
                        .into()
                } else if lb.retouch_tool {
                    mouse_area(img)
                        .interaction(mouse::Interaction::Crosshair)
                        .on_move(hover)
                        .on_press(Message::RetouchPlace)
                        .on_scroll(wheel)
                        .into()
                } else if lb.red_eye {
                    mouse_area(img)
                        .interaction(mouse::Interaction::Crosshair)
                        .on_move(hover)
                        .on_press(Message::RedEyePress)
                        .on_release(Message::RedEyeRelease)
                        .on_scroll(wheel)
                        .into()
                } else {
                    // No pointer tool: a drag pans the photo.
                    let (over_x, over_y) = layout.overflow();
                    let overflow = over_x || over_y;
                    mouse_area(img)
                        .interaction(match (overflow, lb.view_grab.is_some()) {
                            (false, _) => mouse::Interaction::None,
                            (true, false) => mouse::Interaction::Grab,
                            (true, true) => mouse::Interaction::Grabbing,
                        })
                        .on_move(move |p| {
                            let r = layout.room_point((p.x, p.y));
                            Message::ViewDrag(r.0, r.1)
                        })
                        .on_press(Message::ViewGrab(true))
                        .on_release(Message::ViewGrab(false))
                        .on_exit(Message::ViewGrab(false))
                        .on_scroll(wheel)
                        .into()
                };
                let framed = container(img)
                    .padding(1)
                    .style(theme::fill(theme::tokens().rule));
                if lb.hold {
                    let badge = container(
                        text("Before (Original)")
                            .size(m.text.small)
                            .color(theme::tokens().on_accent),
                    )
                    .padding([m.pad * 0.4, m.pad * 1.2])
                    .style(|_| container::Style {
                        background: Some(theme::tokens().photo_ink.scale_alpha(0.72).into()),
                        border: iced::Border {
                            color: theme::tokens().selection,
                            width: 1.0,
                            radius: 3.0.into(),
                        },
                        ..container::Style::default()
                    });
                    stack![
                        framed,
                        container(badge)
                            .padding(m.pad * 1.5)
                            .align_x(iced::alignment::Horizontal::Left)
                            .align_y(iced::alignment::Vertical::Top),
                    ]
                    .into()
                } else {
                    framed.into()
                }
            }
            (Some(Err(e)), _) => text(format!("Could not open this photo: {e}"))
                .size(m.text.body)
                .color(theme::tokens().stage_text)
                .into(),
            (None, _) => text("Loading")
                .size(m.text.body)
                .color(theme::tokens().stage_text)
                .into(),
        };
        container(photo)
            .center(Length::Fill)
            .style(theme::fill(theme::tokens().stage))
            .into()
    }

    /// Per `edit-caption.png`: the caption field across the stage.
    fn caption_row(&self) -> Element<'_, Message> {
        let m = self.m();
        let field = |t: &iced::Theme, s: text_input::Status| {
            let mut st = text_input::default(t, s);
            st.background = theme::tokens().caption_field.into();
            st
        };
        let caption = self.hint(
            text_input("Make a caption!", &self.caption_draft)
                .on_input(Message::CaptionInput)
                .on_submit(Message::CaptionSubmit)
                .size(m.text.body)
                .padding([m.pad * 0.5, m.pad])
                .width(Length::FillPortion(3))
                .style(field),
            "Make a caption!: Enter saves it, and so does moving to another photo",
            Position::Top,
        );
        // The photo's keywords as chips, each removed by its own button.
        let chips = self.open_keywords().iter().enumerate().map(|(k, word)| {
            self.hint(
                button(text(format!("{word} \u{d7}")).size(m.text.small))
                    .padding([m.pad * 0.25, m.pad * 0.5])
                    .style(theme::raised)
                    .on_press(Message::KeywordRemove(k)),
                format!("Remove the keyword \"{word}\""),
                Position::Top,
            )
        });
        let add = self.hint(
            text_input("Add keyword", &self.keyword_draft)
                .on_input(Message::KeywordInput)
                .on_submit(Message::KeywordAdd)
                .size(m.text.body)
                .padding([m.pad * 0.5, m.pad])
                .width(Length::FillPortion(1))
                .style(field),
            "Add keyword: Enter adds it; separate several with commas",
            Position::Top,
        );
        container(
            row![caption]
                .extend(chips)
                .push(add)
                .spacing(m.pad)
                .align_y(Alignment::Center),
        )
        .padding([m.pad * 0.5, m.gutter])
        .height(m.caption_h)
        .align_y(Alignment::Center)
        .style(theme::fill(theme::tokens().toolbar))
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

/// The message a pointer over the stage sends for the room point `pt`, the one
/// place a stage point becomes a frame fraction (contract Q20). The view's five
/// mouse areas and the test harness both build their hovers here.
pub(super) fn stage_hover(layout: &Layout, pt: (f32, f32)) -> Message {
    let (x, y) = layout.unproject(pt);
    Message::Hover(x, y)
}

/// The wheel over the stage, in lines.
pub(super) fn wheel(delta: mouse::ScrollDelta) -> Message {
    Message::ViewWheel(match delta {
        mouse::ScrollDelta::Lines { y, .. } => y,
        mouse::ScrollDelta::Pixels { y, .. } => y / WHEEL_PIXELS_PER_LINE,
    })
}

/// Pixels of a smooth scroll that count as one wheel line.
const WHEEL_PIXELS_PER_LINE: f32 = 40.0;

/// Each tab's icon. Its [`Glyph::name`] is the tab's label.
fn tab_glyph(t: EditTab) -> Glyph {
    match t {
        EditTab::BasicFixes => Glyph::Wrench,
        EditTab::Tuning => Glyph::Sun,
        EditTab::Effects => Glyph::Brush,
    }
}

/// Each Basic Fixes tool's distinct icon.
pub(super) fn basic_glyph(name: &str) -> Glyph {
    match name {
        "Crop" => Glyph::ToolCrop,
        "Straighten" => Glyph::ToolStraighten,
        "Redeye" => Glyph::ToolRedeye,
        "I'm Feeling Lucky" => Glyph::ToolLucky,
        "Auto Contrast" => Glyph::ToolAutoContrast,
        "Auto Color" => Glyph::ToolAutoColor,
        "Retouch" => Glyph::ToolRetouch,
        "Text" => Glyph::ToolText,
        _ => Glyph::Wrench,
    }
}

/// WI-14a: whether the Basic Fixes tile `name` may edit this photo. A tile
/// that writes one op asks the engine for that op (`Lightbox::op_editable`).
/// The auto fixes write Levels and a neutral balance. The other tiles take
/// the version 1 and 3 on list.
fn tool_editable(lb: &Lightbox, name: &str) -> bool {
    match name {
        "Retouch" => lb.op_editable(OpKind::Retouch),
        "Auto Contrast" => lb.op_editable(OpKind::Levels),
        "Auto Color" => lb.op_editable(OpKind::NeutralBalance),
        "I'm Feeling Lucky" => {
            lb.op_editable(OpKind::Levels) && lb.op_editable(OpKind::NeutralBalance)
        }
        _ => lb.final_frame_editable(),
    }
}
