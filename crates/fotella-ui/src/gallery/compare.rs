//! Compare and hold on the Edit stage (P4-I5): which photo each pane shows, the
//! Before record, and how a pane is drawn.
//!
//! Before is the live record with every non-geometry op removed. It keeps
//! Rotate, Flip, Crop and Straighten and stays in the record's render version, so
//! Before and After have one frame, and one normalised centre names one photo
//! point in both. Both panes are laid out by the lightbox's one `Viewport`, each
//! in half the stage's room, so a pan or zoom from either moves both.
//!
//! The Before frame is made inside the stage's one render job and lands in the
//! same `Message::Rendered`. There is no second serial or in-flight mark to race:
//! the two frames land together or not at all, each in its own field.

use std::sync::Arc;

use iced::widget::{container, image, mouse_area, row, stack, text};
use iced::{mouse, Element, Length, Task};

use super::edit_screen::wheel;
use super::viewport::Layout;
use super::{
    fnv1a, render_banded, render_v2_preview, to_thumb, Candidate, Gallery, Lightbox, Message,
};
use crate::display::Handoff;
use crate::loader::Decoded;
use crate::photo_grid::Thumb;
use crate::theme;
use fotella_edit::{EditStack, FinalCropStack, FloatStack, Op, OpKind, StackRecord};

/// What the stage compares.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CompareMode {
    /// One pane.
    #[default]
    Off,
    /// Left Before, right After.
    AB,
    /// After in both panes.
    AA,
}

/// The photo a pane shows.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneRole {
    Before,
    After,
}

/// The ops a Before frame keeps: the ones that decide the frame.
fn is_geometry(kind: OpKind) -> bool {
    matches!(
        kind,
        OpKind::Rotate | OpKind::Flip | OpKind::Crop | OpKind::Straighten
    )
}

fn geometry_of(ops: Vec<Op>) -> impl Iterator<Item = Op> {
    ops.into_iter().filter(|op| is_geometry(op.kind()))
}

/// A Before record, in the render version of the record it came from.
#[derive(Debug, Clone)]
pub(super) enum BeforeRecord {
    Byte(EditStack),
    Float(StackRecord),
}

impl BeforeRecord {
    fn of_float(record: &StackRecord) -> Option<BeforeRecord> {
        Some(BeforeRecord::Float(match record {
            StackRecord::V1(stack) => {
                return EditStack::from_ops(geometry_of(stack.ops()))
                    .ok()
                    .map(BeforeRecord::Byte);
            }
            StackRecord::V2(stack) => {
                StackRecord::V2(FloatStack::from_ops(geometry_of(stack.ops())).ok()?)
            }
            StackRecord::V3(stack) => {
                StackRecord::V3(FinalCropStack::from_ops(geometry_of(stack.ops())).ok()?)
            }
        }))
    }

    fn describe(&self) -> String {
        format!("{self:?}")
    }
}

/// A Before frame to make, and what it is derived from.
pub(super) struct BeforeJob {
    key: u64,
    record: BeforeRecord,
}

/// A made Before frame.
#[derive(Debug)]
pub(super) struct BeforeFrame {
    /// What it was derived from: the Before ops, the edge and the source pixels.
    pub key: u64,
    pub shown: Result<Thumb, String>,
    /// A copy before the display transform, kept only for the headless preview.
    pub stage: Option<Decoded>,
    /// The executor run that made it. The version 1 byte kernels have none.
    pub run: Option<u64>,
}

impl BeforeJob {
    pub(super) fn run(
        &self,
        proxy: &Decoded,
        source_id: u64,
        governor: Option<&fotella_core::MemoryGovernor>,
        backends: &fotella_edit::Backends<'_>,
        keep: bool,
        handoff: Option<&Handoff>,
    ) -> BeforeFrame {
        let done = match &self.record {
            BeforeRecord::Byte(stack) => {
                let (width, height, rgba) = render_banded(stack, proxy, source_id);
                Ok((width, height, rgba, None))
            }
            BeforeRecord::Float(record) => governor
                .ok_or_else(|| "no application memory governor is configured".to_string())
                .and_then(|g| render_v2_preview(record, proxy, source_id, g, backends))
                .map(|(w, h, rgba, nodes)| (w, h, rgba, nodes.run)),
        };
        match done {
            Ok((width, height, rgba, run)) => {
                let image = Decoded {
                    width,
                    height,
                    rgba,
                    source: None,
                };
                let stage = keep.then(|| image.clone());
                let shown = match handoff {
                    Some(h) => h.thumb(image),
                    None => Ok(to_thumb(image)),
                };
                BeforeFrame {
                    key: self.key,
                    shown,
                    stage,
                    run,
                }
            }
            Err(e) => BeforeFrame {
                key: self.key,
                shown: Err(format!("the Before frame was not rendered: {e}")),
                stage: None,
                run: None,
            },
        }
    }
}

/// A rectangle of a texture: x, y, width and height.
pub type TextureRect = (u32, u32, u32, u32);

/// The part of a `tw` by `th` texture a layout shows, as x, y, width and height,
/// or `None` when it shows the whole texture. Each pane's image draws through
/// this, over its own texture.
pub(super) fn texture_rect(layout: &Layout, (tw, th): (u32, u32)) -> Option<TextureRect> {
    let (from, span) = layout.visible_fractions();
    if span.0 >= 1.0 && span.1 >= 1.0 {
        return None;
    }
    let (tw, th) = (tw.max(1), th.max(1));
    let x = ((from.0 * tw as f32).round() as u32).min(tw - 1);
    let y = ((from.1 * th as f32).round() as u32).min(th - 1);
    let w = ((span.0 * tw as f32).round() as u32).clamp(1, tw - x);
    let h = ((span.1 * th as f32).round() as u32).clamp(1, th - y);
    Some((x, y, w, h))
}

/// A frame's image at the size and crop `layout` shows it.
pub(super) fn visible_image(t: &Thumb, layout: &Layout) -> image::Image<image::Handle> {
    let (_, vis) = layout.visible();
    let mut img = image(t.handle.clone())
        .width(vis.0)
        .height(vis.1)
        .content_fit(iced::ContentFit::Fill);
    if let Some((x, y, width, height)) = texture_rect(layout, (t.width, t.height)) {
        img = img.crop(iced::Rectangle::<u32> {
            x,
            y,
            width,
            height,
        });
    }
    img
}

impl Lightbox {
    /// A stage pointer tool is open.
    pub(super) fn stage_tool_open(&self) -> bool {
        self.crop.is_some()
            || self.straighten
            || self.red_eye
            || self.text_tool
            || self.retouch_tool
            || self.picking
    }

    /// Whether compare and hold can be used now.
    pub(super) fn compare_offered(&self) -> bool {
        self.base.is_some() && matches!(self.image, Some(Ok(_))) && !self.stage_tool_open()
    }

    /// The stage is split into two panes.
    pub(super) fn compare_on(&self) -> bool {
        self.compare != CompareMode::Off && !self.stage_tool_open()
    }

    /// A stage tool is opening: end compare and hold. Whether the stage changed
    /// and so must render at the single pane's size.
    pub(super) fn leave_compare(&mut self) -> bool {
        let split = self.compare != CompareMode::Off;
        self.compare = CompareMode::Off;
        self.hold = false;
        split
    }

    /// What each pane shows, left to right. Hold shows Before in every pane.
    pub(super) fn pane_roles(&self) -> Vec<PaneRole> {
        let split = self.compare_on();
        match (self.hold, split, self.compare) {
            (true, true, _) => vec![PaneRole::Before, PaneRole::Before],
            (true, false, _) => vec![PaneRole::Before],
            (false, true, CompareMode::AB) => vec![PaneRole::Before, PaneRole::After],
            (false, true, _) => vec![PaneRole::After, PaneRole::After],
            (false, false, _) => vec![PaneRole::After],
        }
    }

    /// The frame a role shows, once it has landed.
    pub(super) fn pane_thumb(&self, role: PaneRole) -> Option<&Thumb> {
        match role {
            PaneRole::Before => self.before.as_ref().and_then(|b| b.shown.as_ref().ok()),
            PaneRole::After => self.image.as_ref().and_then(|i| i.as_ref().ok()),
        }
    }

    /// The Before record of the live record: the unsaved candidate while there
    /// is one, as the After preview shows it.
    fn before_record(&self) -> Option<BeforeRecord> {
        match self.unsaved.as_ref().map(|u| &u.candidate) {
            Some(Candidate::V1(stack)) => EditStack::from_ops(geometry_of(stack.ops()))
                .ok()
                .map(BeforeRecord::Byte),
            Some(Candidate::V2(stack)) => BeforeRecord::of_float(&StackRecord::V2(stack.clone())),
            Some(Candidate::V3(stack)) => BeforeRecord::of_float(&StackRecord::V3(stack.clone())),
            None => match &self.v2 {
                Some(record) => BeforeRecord::of_float(record),
                None => {
                    EditStack::from_ops(geometry_of(self.stack.clone().unwrap_or_default().ops()))
                        .ok()
                        .map(BeforeRecord::Byte)
                }
            },
        }
    }

    /// The Before frame the next render must make: `None` when none is wanted,
    /// or when the one held already answers this record, edge and source.
    pub(super) fn before_job(&self, settled: u32, source: usize) -> Option<BeforeJob> {
        let wanted = self.hold || (self.compare == CompareMode::AB && self.compare_on());
        if !wanted {
            return None;
        }
        let record = self.before_record()?;
        let key = fnv1a(format!("{}|{settled}|{source}", record.describe()).as_bytes());
        if self.before.as_ref().is_some_and(|b| b.key == key) {
            return None;
        }
        Some(BeforeJob { key, record })
    }
}

impl Gallery {
    /// The room one pane has: half the stage's while the stage is split, less
    /// the gutter between them, else all of it.
    pub(super) fn pane_room(&self, lb: &Lightbox) -> (f32, f32) {
        let room = self.stage_room();
        if lb.compare_on() {
            (((room.0 - self.m().gutter) / 2.0).max(1.0), room.1)
        } else {
            room
        }
    }

    /// A compare control was pressed. Off is always honoured; the others wait
    /// for a rendered photo and no open stage tool. The frame's size changes
    /// with the room, so the stage renders again.
    pub(super) fn compare_to(&mut self, mode: CompareMode) -> Task<Message> {
        let Some(lb) = self.lightbox.as_mut() else {
            return Task::none();
        };
        if lb.compare == mode || (mode != CompareMode::Off && !lb.compare_offered()) {
            return Task::none();
        }
        lb.compare = mode;
        self.render()
    }

    /// The hold control changed. It writes nothing and changes no After pixel;
    /// a press renders only when no current Before frame is held.
    pub(super) fn hold_before(&mut self, on: bool) -> Task<Message> {
        let Some(lb) = self.lightbox.as_mut() else {
            return Task::none();
        };
        if !on {
            lb.hold = false;
            return Task::none();
        }
        if !lb.compare_offered() {
            return Task::none();
        }
        lb.hold = true;
        let Some(lb) = self.lightbox.as_ref() else {
            return Task::none();
        };
        let Some(source) = self.render_source(lb) else {
            return Task::none();
        };
        let settled = self.proxy_edge(&source);
        if lb
            .before_job(settled, Arc::as_ptr(&source) as usize)
            .is_some()
        {
            self.render()
        } else {
            Task::none()
        }
    }

    /// The stage split in two, both panes drawn by `layout`.
    pub(super) fn compare_stage<'a>(
        &'a self,
        lb: &'a Lightbox,
        layout: Layout,
    ) -> Element<'a, Message> {
        let m = self.m();
        let (over_x, over_y) = layout.overflow();
        let overflow = over_x || over_y;
        let grabbing = lb.view_grab.is_some();
        let pane = |role: PaneRole| -> Element<'a, Message> {
            let label = match role {
                PaneRole::Before => "Before",
                PaneRole::After => "After",
            };
            let body: Element<'a, Message> = match lb.pane_thumb(role) {
                Some(t) => {
                    let area = mouse_area(visible_image(t, &layout))
                        .interaction(match (overflow, grabbing) {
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
                        .on_scroll(wheel);
                    container(area)
                        .padding(1)
                        .style(theme::fill(theme::tokens().rule))
                        .into()
                }
                None => {
                    let words = match lb.before.as_ref().map(|b| &b.shown) {
                        Some(Err(e)) if role == PaneRole::Before => e.clone(),
                        _ => "Rendering".to_string(),
                    };
                    text(words)
                        .size(m.text.body)
                        .color(theme::tokens().stage_text)
                        .into()
                }
            };
            stack![
                container(body).center(Length::Fill),
                container(
                    text(label)
                        .size(m.text.small)
                        .color(theme::tokens().stage_text)
                )
                .padding(m.pad),
            ]
            .width(Length::FillPortion(1))
            .height(Length::Fill)
            .into()
        };
        row(lb.pane_roles().into_iter().map(pane))
            .spacing(m.gutter)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_geometry_survives_into_before() {
        let ops = vec![
            Op::Rotate(fotella_edit::Rotate::Cw90),
            Op::Exposure(1.0),
            Op::Straighten(2.0),
        ];
        let kept: Vec<OpKind> = geometry_of(ops).map(|op| op.kind()).collect();
        assert_eq!(kept, [OpKind::Rotate, OpKind::Straighten]);
    }
}
