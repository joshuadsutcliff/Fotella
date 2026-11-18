//! The edits that land as one undo step or draw over the stage for one: I'm
//! Feeling Lucky, Reset All, copy and paste of adjustments and text, the text
//! handles, the crop presets and the straighten grid. Every group goes through
//! [`Gallery::commit_group`], so a failed save holds the whole candidate.

use iced::widget::{container, space, Stack};
use iced::{Element, Length, Padding, Task};

use super::viewport::Layout;
use super::{crop_rect, neutral_op, text_of, Gallery, Lightbox, Message, UNSAVED_REFUSES};
use crate::theme;
use fotella_edit::{CropRect, Levels, NeutralBalance, Op, OpKind, TextBox};

/// Copied edits, held by the gallery so they survive moving between photos.
/// Not the photo clipboard and not the operating system's.
#[derive(Debug, Clone, Default)]
pub(super) struct HeldEdits {
    adjustments: Option<Vec<Op>>,
    text: Option<TextBox>,
}

const NO_PHOTO: &str = "Open a photo on the Edit screen first";
const OFF: &str = "Editing is off for this photo";

/// Whether paste adjustments carries this kind. The seven left out are tied to
/// one photo's geometry or content (contract section 10).
fn is_adjustment(kind: OpKind) -> bool {
    !matches!(
        kind,
        OpKind::Rotate
            | OpKind::Flip
            | OpKind::Crop
            | OpKind::Straighten
            | OpKind::RedEye
            | OpKind::Retouch
            | OpKind::Text
    )
}

/// Whether a pasted adjustment of `kind` may land on a record of this render
/// version. Version 1 takes every adjustment. Versions 2 and 3 take only a kind
/// whose whole value a live control on that record can set (contract section 8):
///
/// - Version 2 draws `op_slider` for Fill Light and the `TUNING` sliders. Its
///   Effects tiles are off, so the effect sliders behind them never open.
/// - Version 3 also opens the Effects tiles, which adds the amount sliders.
///   Since WI-14a the colour swatches and shape sliders of Tint, Filtered B&W,
///   Focal B&W, Soft Focus, Glow and Graduated Tint gate on
///   `Lightbox::op_editable`, which is on for version 3, so those paste too.
/// - Film Grain's seed has no control on any record, so a version 2 or 3
///   paste would set a seed no control shows. Levels, Neutral Balance,
///   Exposure, Contrast and White Balance have no `op_slider` at all.
///
/// A test below holds this to `TUNING`, `EFFECTS` and the `op_slider` call sites.
fn pastable(version: u32, kind: OpKind) -> bool {
    let tuning = matches!(
        kind,
        OpKind::FillLight | OpKind::Highlights | OpKind::Shadows | OpKind::ColorTemperature
    );
    match version {
        1 => true,
        2 => tuning,
        _ => {
            tuning
                || (fotella_edit::op_capable(fotella_edit::RenderVersion::V3, kind)
                    && matches!(
                        kind,
                        OpKind::Sharpen
                            | OpKind::Sepia
                            | OpKind::Warmify
                            | OpKind::Saturation
                            | OpKind::Tint
                            | OpKind::FilteredBw
                            | OpKind::FocalBw
                            | OpKind::SoftFocus
                            | OpKind::Glow
                            | OpKind::GraduatedTint
                    ))
        }
    }
}

/// The op that puts `kind` back to neutral, including the three `neutral_op`
/// has no slider for (contract section 9).
fn identity_op(lb: &Lightbox, kind: OpKind) -> Option<Op> {
    match kind {
        OpKind::Rotate => Some(Op::Rotate(fotella_edit::Rotate::None)),
        OpKind::Flip => Some(Op::Flip(fotella_edit::Flip::NONE)),
        OpKind::Crop => Some(Op::Crop(CropRect::FULL)),
        OpKind::Contrast => Some(Op::Contrast(1.0)),
        _ => neutral_op(lb, kind),
    }
}

impl Lightbox {
    /// The render version of the live record.
    fn record_version(&self) -> u32 {
        match (&self.stack, self.float()) {
            (Ok(_), _) => 1,
            (Err(_), Some(_)) => 2,
            _ => 3,
        }
    }

    /// The ops of the record shown: the unsaved candidate's while there is one.
    fn shown_ops(&self) -> Vec<Op> {
        if let Some(u) = &self.unsaved {
            return u.candidate.ops();
        }
        match (&self.stack, self.float(), self.v3()) {
            (Ok(s), _, _) => s.ops(),
            (Err(_), Some(f), _) => f.ops(),
            (Err(_), _, Some(f)) => f.ops(),
            _ => Vec::new(),
        }
    }
}

impl Gallery {
    /// Land `ops` as one undo step, by the route `commit` uses for one op. When
    /// no member changes anything, nothing is written and no step is added.
    fn commit_group(
        &mut self,
        ops: Vec<Op>,
        done: String,
        nothing: &str,
        failed: &str,
    ) -> Task<Message> {
        self.commit();
        let Some(lb) = self.lightbox.as_mut() else {
            return Task::none();
        };
        if lb.unsaved.is_some() {
            lb.status = UNSAVED_REFUSES.into();
            return Task::none();
        }
        let Some(mut candidate) = lb.live_candidate() else {
            return Task::none();
        };
        let path = self.config.entries[lb.index].path.clone();
        match candidate.set_group(ops) {
            Err(e) => {
                lb.status = format!("Could not apply {failed}: {e}");
                Task::none()
            }
            Ok(false) => {
                lb.status = nothing.into();
                Task::none()
            }
            Ok(true) => {
                lb.land(self.config.edits.as_ref(), path, candidate, done, failed);
                self.sync_controls();
                self.render()
            }
        }
    }

    /// I'm Feeling Lucky: Auto Contrast and Auto Color from the kept pixels, as
    /// one step. It stores the resolved values, so a reopen never reruns them.
    pub(super) fn lucky(&mut self) -> Task<Message> {
        self.commit();
        if !self.lightbox.as_ref().is_some_and(|lb| {
            lb.op_editable(OpKind::Levels) && lb.op_editable(OpKind::NeutralBalance)
        }) {
            return Task::none();
        }
        let Some(px) = self.kept_pixels() else {
            return Task::none();
        };
        let r = |v: f32| (v * 1e4).round() / 1e4;
        let levels = fotella_edit::auto_levels(&px).map(|l| {
            let tidy = Levels::new(r(l.black()), r(l.white())).unwrap_or(l);
            Op::Levels(tidy)
        });
        let parity = self.lightbox.as_ref().is_some_and(|lb| lb.tile_parity());
        let scale = self.analysis_scale();
        // A version 6 record keeps the version 6 estimator.
        let v6 = self.lightbox.as_ref().is_some_and(|lb| {
            lb.live_candidate().is_some_and(|c| {
                matches!(&c, super::Candidate::V3(f) if f.render_version() == fotella_edit::RenderVersion::V6)
            })
        });
        let found = if v6 {
            fotella_edit::auto_color_v6(&px, scale)
        } else {
            fotella_edit::auto_color_sampled(&px, parity, scale)
        };
        let balance = found.map(|b| {
            Op::NeutralBalance(NeutralBalance {
                l: r(b.l),
                m: r(b.m),
                s: r(b.s),
            })
        });
        drop(px);
        let ops: Vec<Op> = levels.into_iter().chain(balance).collect();
        const NOTHING: &str =
            "This photo already uses its full range and is neutral; nothing changed";
        if ops.is_empty() {
            if let Some(lb) = self.lightbox.as_mut() {
                lb.status = NOTHING.into();
            }
            return Task::none();
        }
        self.commit_group(
            ops,
            "Saved I'm Feeling Lucky".into(),
            NOTHING,
            "I'm Feeling Lucky",
        )
    }

    /// Reset All and File > Revert: is it offered, and why not if it is not.
    pub(super) fn reset_all_offer(&self) -> (Option<Message>, &'static str) {
        let Some(lb) = &self.lightbox else {
            return (None, NO_PHOTO);
        };
        if !lb.editable() {
            (None, OFF)
        } else if lb.unsaved.is_some() {
            (None, UNSAVED_REFUSES)
        } else if lb.shown_ops().is_empty() {
            (None, "This photo has no edits to reset")
        } else {
            (Some(Message::ResetAll), "")
        }
    }

    /// One group of identity sets over the kinds the record holds. Ops only:
    /// the RAW recipe, the strip mark and the other sections stay (section 9).
    pub(super) fn reset_all(&mut self) -> Task<Message> {
        self.commit();
        let Some(lb) = self.lightbox.as_mut().filter(|lb| lb.editable()) else {
            return Task::none();
        };
        if lb.unsaved.is_some() {
            lb.status = UNSAVED_REFUSES.into();
            return Task::none();
        }
        let mut ops = Vec::new();
        for held in lb.shown_ops() {
            let Some(op) = identity_op(lb, held.kind()) else {
                lb.status = format!("Could not reset {}", held.kind().key());
                return Task::none();
            };
            ops.push(op);
        }
        self.commit_group(
            ops,
            "Reset all edits".into(),
            "This photo has no edits to reset",
            "the reset",
        )
    }

    pub(super) fn copy_adjustments_offer(&self) -> (Option<Message>, &'static str) {
        match &self.lightbox {
            None => (None, NO_PHOTO),
            Some(lb) if lb.shown_ops().iter().any(|o| is_adjustment(o.kind())) => {
                (Some(Message::CopyAdjustments), "")
            }
            Some(_) => (None, "This photo has no adjustments to copy"),
        }
    }

    pub(super) fn copy_adjustments(&mut self) -> Task<Message> {
        self.commit();
        let Some(lb) = self.lightbox.as_mut() else {
            return Task::none();
        };
        let ops: Vec<Op> = lb
            .shown_ops()
            .into_iter()
            .filter(|o| is_adjustment(o.kind()))
            .collect();
        if ops.is_empty() {
            lb.status = "This photo has no adjustments to copy".into();
        } else {
            lb.status = format!("Copied {} adjustments", ops.len());
            self.held_edits.adjustments = Some(ops);
        }
        Task::none()
    }

    /// The gate is the sliders' (`editable`), and at least one copied kind must
    /// be one this record can take.
    pub(super) fn paste_adjustments_offer(&self) -> (Option<Message>, &'static str) {
        let Some(lb) = &self.lightbox else {
            return (None, NO_PHOTO);
        };
        if self.held_edits.adjustments.is_none() {
            (None, "No adjustments have been copied")
        } else if !lb.editable() {
            (None, OFF)
        } else if lb.unsaved.is_some() {
            (None, UNSAVED_REFUSES)
        } else if !self
            .held_edits
            .adjustments
            .iter()
            .flatten()
            .any(|o| pastable(lb.record_version(), o.kind()))
        {
            (None, "The copied adjustments are off for this record")
        } else {
            (Some(Message::PasteAdjustments), "")
        }
    }

    /// Set the copied kinds and leave the rest, as one step.
    pub(super) fn paste_adjustments(&mut self) -> Task<Message> {
        let Some(ops) = self.held_edits.adjustments.clone() else {
            return Task::none();
        };
        if !self.lightbox.as_ref().is_some_and(Lightbox::editable) {
            return Task::none();
        }
        self.commit();
        let Some(lb) = self.lightbox.as_ref() else {
            return Task::none();
        };
        let version = lb.record_version();
        let total = ops.len();
        let ops: Vec<Op> = ops
            .into_iter()
            .filter(|o| pastable(version, o.kind()))
            .collect();
        let skipped = total - ops.len();
        // What the status counts: a member already at its value is not pasted.
        let changes = ops
            .iter()
            .filter(|o| match lb.shown_get(o.kind()) {
                Some(now) => now != **o,
                None => !o.is_identity(),
            })
            .count();
        let (done, nothing) = if skipped == 0 {
            (
                "Pasted the adjustments".to_owned(),
                "This photo already has these adjustments; nothing changed".to_owned(),
            )
        } else {
            (
                format!("Pasted {changes} adjustments; {skipped} are off for this record"),
                format!(
                    "Nothing pasted; {skipped} adjustments are off for this record and nothing else changed"
                ),
            )
        };
        self.commit_group(ops, done, &nothing, "the pasted adjustments")
    }

    pub(super) fn copy_text_offer(&self) -> (Option<Message>, &'static str) {
        match &self.lightbox {
            None => (None, NO_PHOTO),
            Some(lb) if text_of(lb).is_some() => (Some(Message::CopyText), ""),
            Some(_) => (None, "This photo has no text to copy"),
        }
    }

    pub(super) fn copy_text(&mut self) -> Task<Message> {
        self.commit();
        let Some(lb) = self.lightbox.as_mut() else {
            return Task::none();
        };
        match text_of(lb) {
            Some(t) => {
                lb.status = "Copied the text".into();
                self.held_edits.text = Some(t);
            }
            None => lb.status = "This photo has no text to copy".into(),
        }
        Task::none()
    }

    pub(super) fn paste_text_offer(&self) -> (Option<Message>, &'static str) {
        let Some(lb) = &self.lightbox else {
            return (None, NO_PHOTO);
        };
        if self.held_edits.text.is_none() {
            (None, "No text has been copied")
        } else if !lb.final_frame_editable() {
            (None, OFF)
        } else if lb.unsaved.is_some() {
            (None, UNSAVED_REFUSES)
        } else {
            (Some(Message::PasteText), "")
        }
    }

    /// The copied text as one plain entry; `edit_now` holds the gate.
    pub(super) fn paste_text(&mut self) -> Task<Message> {
        let Some(t) = self.held_edits.text.clone() else {
            return Task::none();
        };
        self.commit();
        if let Some(lb) = self.lightbox.as_mut() {
            if lb.unsaved.is_none() && lb.shown_get(OpKind::Text) == Some(Op::Text(t.clone())) {
                lb.status = "This photo already has this text; nothing changed".into();
                return Task::none();
            }
        }
        self.edit_now(Op::Text(t))
    }

    /// A press with the Text tool open: a handle starts a grab, anywhere else
    /// places the text as it always has.
    pub(super) fn text_press(&mut self) -> Task<Message> {
        self.commit();
        let Some(lb) = self.lightbox.as_mut().filter(|lb| lb.text_tool) else {
            return Task::none();
        };
        lb.text_grab = None;
        if lb.unsaved.is_some() {
            lb.status = UNSAVED_REFUSES.into();
            return Task::none();
        }
        if let (Some(p), Some(t)) = (lb.hover, handle_text(lb)) {
            if let Some(grab) = TextGrab::press(&t, p) {
                lb.text_grab = Some(grab);
                return Task::none();
            }
        }
        self.update(Message::TextPlace)
    }

    /// The pointer moved during a grab: the preview follows through `lb.drag`.
    pub(super) fn text_grab_moved(&mut self, p: (f32, f32)) -> Task<Message> {
        let Some(lb) = self.lightbox.as_mut() else {
            return Task::none();
        };
        let Some(grab) = lb.text_grab else {
            return Task::none();
        };
        if !lb.text_tool || !lb.final_frame_editable() || lb.unsaved.is_some() {
            lb.text_grab = None;
            return Task::none();
        }
        self.text_change(false, |t| grab.apply(t, p))
    }

    /// The grab ended: what it previewed is stored once, as one undo step.
    pub(super) fn text_release(&mut self) -> Task<Message> {
        let Some(lb) = self.lightbox.as_mut() else {
            return Task::none();
        };
        if lb.text_grab.take().is_none() {
            return Task::none();
        }
        self.commit();
        self.render()
    }

    /// Shape the open crop tool's rectangle to a preset. Only Apply stores it.
    /// A later corner drag is free: nothing holds the aspect after this.
    pub(super) fn crop_preset(&mut self, preset: CropPreset) -> Task<Message> {
        let frame = self
            .lightbox
            .as_ref()
            .and_then(|lb| self.stage_space(lb))
            .map(|space| space.frame);
        let Some(lb) = self.lightbox.as_mut().filter(|lb| lb.crop.is_some()) else {
            return Task::none();
        };
        if preset == CropPreset::Free {
            return Task::none();
        }
        // Until the render lands the stage still holds the cropped frame.
        if lb.rendering || lb.dirty {
            lb.status = "The photo is still rendering; try the preset again".into();
            return Task::none();
        }
        if let Some(rect) = frame.and_then(|f| preset_rect(preset, f)) {
            lb.crop = Some(rect);
            lb.crop_grab = None;
            lb.status = format!("{}: Apply keeps it", preset.label());
        }
        Task::none()
    }

    /// One thin box per grid line, placed through the viewport's transform.
    pub(super) fn straighten_grid<'a>(&self, layout: &Layout) -> Element<'a, Message> {
        let (at, vis) = layout.visible();
        let line = |w: f32, h: f32| -> Element<'a, Message> {
            container(space().width(w).height(h))
                .style(|_| {
                    container::Style::default()
                        .background(theme::tokens().straighten_grid.scale_alpha(0.4))
                })
                .into()
        };
        let mut children = Vec::new();
        for f in grid_lines() {
            let (x, y) = layout.project((f, f));
            let (x, y) = (x - at.0, y - at.1);
            if (0.0..vis.0).contains(&x) {
                children.push(pinned(line(1.0, vis.1), x, 0.0, vis));
            }
            if (0.0..vis.1).contains(&y) {
                children.push(pinned(line(vis.0, 1.0), 0.0, y, vis));
            }
        }
        Stack::with_children(children)
            .width(vis.0)
            .height(vis.1)
            .into()
    }

    /// A square on each text handle the room shows.
    pub(super) fn text_handles<'a>(
        &self,
        points: ((f32, f32), (f32, f32)),
        layout: &Layout,
    ) -> Element<'a, Message> {
        const SIDE: f32 = 8.0;
        let (at, vis) = layout.visible();
        let children = [points.0, points.1].into_iter().filter_map(|p| {
            let q = layout.project(p);
            let (x, y) = (q.0 - at.0 - SIDE / 2.0, q.1 - at.1 - SIDE / 2.0);
            (x >= 0.0 && y >= 0.0 && x + SIDE <= vis.0 && y + SIDE <= vis.1).then(|| {
                let square: Element<'a, Message> = container(space().width(SIDE).height(SIDE))
                    .style(|_| {
                        container::Style::default()
                            .background(theme::tokens().selection_inner)
                            .border(iced::Border {
                                color: theme::tokens().photo_ink,
                                width: 1.0,
                                radius: 0.0.into(),
                            })
                    })
                    .into();
                pinned(square, x, y, vis)
            })
        });
        Stack::with_children(children.collect::<Vec<_>>())
            .width(vis.0)
            .height(vis.1)
            .into()
    }
}

/// `child` with its top left at `(x, y)` of a `vis` sized layer.
fn pinned<'a>(
    child: Element<'a, Message>,
    x: f32,
    y: f32,
    vis: (f32, f32),
) -> Element<'a, Message> {
    container(child)
        .padding(Padding {
            top: y,
            left: x,
            right: 0.0,
            bottom: 0.0,
        })
        .width(Length::Fixed(vis.0))
        .height(Length::Fixed(vis.1))
        .into()
}

/// How many equal parts the straighten grid cuts each side into.
const GRID_PARTS: u8 = 6;

/// The straighten grid's lines as fractions of the frame, the same on each axis.
pub(super) fn grid_lines() -> Vec<f32> {
    (1..GRID_PARTS)
        .map(|i| f32::from(i) / f32::from(GRID_PARTS))
        .collect()
}

/// How near a text handle, per axis as a fraction of the side, a press grabs it.
const TEXT_GRAB: f32 = 0.04;
/// The size handle's distance from the centre: a floor that keeps it clear of
/// the move handle, plus a share of the width across the size range.
const SIZE_FLOOR: f32 = 0.06;
const SIZE_SPAN: f32 = 0.3;

/// The stored text the handles show, when the tool can edit it. No text on the
/// record means no handles.
fn handle_text(lb: &Lightbox) -> Option<TextBox> {
    if !lb.text_tool || !lb.final_frame_editable() {
        return None;
    }
    text_of(lb).filter(|t| !t.text().is_empty())
}

/// The move and size handles of `lb`'s text, as frame fractions.
pub(super) fn handles_of(lb: &Lightbox) -> Option<((f32, f32), (f32, f32))> {
    handle_text(lb).map(|t| handle_points(t.position(), t.size()))
}

/// The move handle at the stored centre and the size handle beside it, on the
/// left when the right would leave the frame.
fn handle_points(pos: [f32; 2], size: f32) -> ((f32, f32), (f32, f32)) {
    let range = TextBox::SIZE_BOUNDS.max - TextBox::SIZE_BOUNDS.min;
    let off = SIZE_FLOOR + SIZE_SPAN * (size - TextBox::SIZE_BOUNDS.min) / range;
    let x = if pos[0] + off > 1.0 {
        pos[0] - off
    } else {
        pos[0] + off
    };
    ((pos[0], pos[1]), (x, pos[1]))
}

/// What a press on the text took hold of.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum TextGrab {
    /// The centre: it moves, keeping where it was held.
    Move { dx: f32, dy: f32 },
    /// The size handle: the distance from the centre sets the size.
    Size,
}

impl TextGrab {
    /// The handle under `p`, the nearer of the two when both are in reach. A
    /// pure test over the stored final-frame fractions (contract section 8).
    fn press(t: &TextBox, p: (f32, f32)) -> Option<TextGrab> {
        let (centre, sizer) = handle_points(t.position(), t.size());
        let reach = |h: (f32, f32)| {
            ((p.0 - h.0).abs() <= TEXT_GRAB && (p.1 - h.1).abs() <= TEXT_GRAB)
                .then(|| (p.0 - h.0).powi(2) + (p.1 - h.1).powi(2))
        };
        let moves = Some(TextGrab::Move {
            dx: p.0 - centre.0,
            dy: p.1 - centre.1,
        });
        match (reach(centre), reach(sizer)) {
            (Some(a), Some(b)) if b < a => Some(TextGrab::Size),
            (Some(_), _) => moves,
            (None, Some(_)) => Some(TextGrab::Size),
            (None, None) => None,
        }
    }

    /// `t` with the pointer at `p`, inside the op's bounds and rounded short.
    fn apply(self, t: TextBox, p: (f32, f32)) -> fotella_edit::Result<TextBox> {
        match self {
            TextGrab::Move { dx, dy } => {
                let b = TextBox::POSITION_BOUNDS;
                let at = |v: f32| ((v * 1e4).round() / 1e4).clamp(b.min, b.max);
                t.with_position(at(p.0 - dx), at(p.1 - dy))
            }
            TextGrab::Size => {
                let b = TextBox::SIZE_BOUNDS;
                let off = (p.0 - t.position()[0]).abs();
                let size = b.min + (off - SIZE_FLOOR) / SIZE_SPAN * (b.max - b.min);
                t.with_size(size.round().clamp(b.min, b.max))
            }
        }
    }
}

/// A crop panel preset.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CropPreset {
    Free,
    Original,
    Square,
    ThreeTwo,
    FourThree,
    SixteenNine,
}

impl CropPreset {
    pub(super) const ALL: [CropPreset; 6] = [
        CropPreset::Free,
        CropPreset::Original,
        CropPreset::Square,
        CropPreset::ThreeTwo,
        CropPreset::FourThree,
        CropPreset::SixteenNine,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            CropPreset::Free => "Free",
            CropPreset::Original => "Original",
            CropPreset::Square => "1:1",
            CropPreset::ThreeTwo => "3:2",
            CropPreset::FourThree => "4:3",
            CropPreset::SixteenNine => "16:9",
        }
    }
}

/// The largest centred rectangle of `preset`'s pixel aspect in a `frame` of
/// that many pixels, its long side along the frame's. `None` for Free, which
/// leaves the rectangle as it is, and for an empty frame.
#[doc(hidden)]
pub fn preset_rect(preset: CropPreset, frame: (f32, f32)) -> Option<CropRect> {
    let (fw, fh) = frame;
    if !(fw > 0.0 && fh > 0.0) {
        return None;
    }
    let long_over_short = match preset {
        CropPreset::Free => return None,
        CropPreset::Original => return Some(CropRect::FULL),
        CropPreset::Square => 1.0,
        CropPreset::ThreeTwo => 3.0 / 2.0,
        CropPreset::FourThree => 4.0 / 3.0,
        CropPreset::SixteenNine => 16.0 / 9.0,
    };
    let aspect = if fw >= fh {
        long_over_short
    } else {
        1.0 / long_over_short
    };
    let frame_aspect = fw / fh;
    let (w, h) = if frame_aspect > aspect {
        (aspect / frame_aspect, 1.0)
    } else {
        (1.0, frame_aspect / aspect)
    };
    Some(crop_rect((1.0 - w) / 2.0, (1.0 - h) / 2.0, w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_lines_cut_the_frame_evenly_and_stay_inside_it() {
        let lines = grid_lines();
        assert_eq!(lines.len(), usize::from(GRID_PARTS) - 1);
        for (i, f) in lines.iter().enumerate() {
            assert!((f - (i + 1) as f32 / f32::from(GRID_PARTS)).abs() < 1e-6);
            assert!(*f > 0.0 && *f < 1.0);
        }
    }

    #[test]
    fn presets_are_the_largest_centred_rectangle_of_their_pixel_aspect() {
        for frame in [(200.0, 150.0), (150.0, 200.0), (1000.0, 1000.0)] {
            for preset in CropPreset::ALL {
                let Some(r) = preset_rect(preset, frame) else {
                    assert_eq!(preset, CropPreset::Free);
                    continue;
                };
                assert!(r.w == 1.0 || r.h == 1.0, "{preset:?} is not the largest");
                assert!(((r.x * 2.0 + r.w) - 1.0).abs() < 1e-3, "centred across");
                assert!(((r.y * 2.0 + r.h) - 1.0).abs() < 1e-3, "centred down");
                let (pw, ph) = (r.w * frame.0, r.h * frame.1);
                let want = match preset {
                    CropPreset::Original => frame.0 / frame.1,
                    CropPreset::Square => 1.0,
                    CropPreset::ThreeTwo => 1.5,
                    CropPreset::FourThree => 4.0 / 3.0,
                    CropPreset::SixteenNine => 16.0 / 9.0,
                    CropPreset::Free => unreachable!(),
                };
                let want = if frame.0 >= frame.1 || preset == CropPreset::Original {
                    want
                } else {
                    1.0 / want
                };
                assert!((pw / ph - want).abs() < 0.01, "{preset:?} on {frame:?}");
            }
        }
    }

    #[test]
    fn a_handle_press_is_a_pure_test_on_the_stored_fractions() {
        let t = TextBox::new("Hi", "Arial")
            .unwrap()
            .with_position(0.25, 0.75)
            .unwrap();
        let (centre, sizer) = handle_points(t.position(), t.size());
        assert_eq!(centre, (0.25, 0.75));
        assert!(matches!(
            TextGrab::press(&t, centre),
            Some(TextGrab::Move { .. })
        ));
        assert_eq!(TextGrab::press(&t, sizer), Some(TextGrab::Size));
        assert_eq!(TextGrab::press(&t, (0.8, 0.2)), None);
    }

    #[test]
    fn the_size_handle_round_trips_and_flips_at_the_right_edge() {
        let t = TextBox::new("Hi", "Arial")
            .unwrap()
            .with_size(100.0)
            .unwrap();
        let (_, sizer) = handle_points(t.position(), t.size());
        let back = TextGrab::Size.apply(t.clone(), sizer).unwrap();
        assert_eq!(back.size(), 100.0);
        let edge = t.with_position(0.95, 0.5).unwrap();
        let (_, flipped) = handle_points(edge.position(), edge.size());
        assert!(flipped.0 < 0.95);
    }

    /// `pastable` agrees with what the Edit screen draws, without a GPU: the
    /// slider tables are data, and the call sites are counted in the source.
    #[test]
    fn pastable_kinds_agree_with_the_kinds_op_slider_draws() {
        use super::super::edit_screen::TUNING;
        use super::super::{Effect, EFFECTS};
        let source = include_str!("edit_screen.rs");
        assert_eq!(
            source.matches("self.op_slider(").count(),
            3,
            "Fill Light, TUNING and the effect amounts: a new site needs a ruling here"
        );
        let mut tuning = vec![OpKind::FillLight];
        tuning.extend(TUNING.map(|(_, kind)| kind));
        let amounts: Vec<OpKind> = EFFECTS
            .iter()
            .filter_map(|(_, effect)| match effect {
                Effect::Slider(kind) => Some(*kind),
                // Sepia's tile applies at once and has no amount slider, but
                // a pasted Sepia still lands: the tile's Reset takes it off.
                Effect::Apply(op) if op.kind() == OpKind::Sepia => Some(OpKind::Sepia),
                Effect::Apply(op) if op.kind() == OpKind::Warmify => Some(OpKind::Warmify),
                Effect::Apply(_) => None,
            })
            .collect();
        // The one kind whose seed has no control on version 2 or 3.
        let shaped = [OpKind::FilmGrain];
        for kind in OpKind::ALL {
            assert!(pastable(1, kind));
            assert_eq!(pastable(2, kind), tuning.contains(&kind), "{kind:?} on V2");
            let on_v3 =
                tuning.contains(&kind) || (amounts.contains(&kind) && !shaped.contains(&kind));
            assert_eq!(pastable(3, kind), on_v3, "{kind:?} on V3");
        }
    }

    #[test]
    fn exactly_seven_kinds_are_not_adjustments() {
        let left_out = OpKind::ALL.iter().filter(|k| !is_adjustment(**k)).count();
        assert_eq!(left_out, 7);
    }
}
