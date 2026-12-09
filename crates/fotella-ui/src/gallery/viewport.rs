//! The Edit stage's viewport model: how a frame is scaled, centred, panned
//! and zoomed inside the room the stage leaves it, and the projection between
//! a point of the frame and a point of the room (contract Q20).
//!
//! The module is plain numbers. A frame point is a fraction of the frame
//! (0 to 1 on each axis, the coordinates every pointer tool stores). A room
//! point is a logical point measured from the room's top left. Neither
//! projection depends on the size of the proxy the stage image was rendered
//! from, so a render at another edge moves no stored coordinate.

/// The least `relative` scale: the mode's own base scale, with no zoom out.
pub const RELATIVE_MIN: f32 = 1.0;
/// The greatest `relative` scale, a sixteen fold zoom on the mode's base.
pub const RELATIVE_MAX: f32 = 16.0;
/// The factor one wheel line applies to `relative`.
pub const WHEEL_STEP: f32 = 1.1;
/// The smallest scale the Fit mode returns, as the stage has always clamped it.
const FIT_FLOOR: f32 = 0.01;
/// Logical points by which a frame must exceed the room before an axis counts
/// as overflowing. The Fit scale is a quotient, so the product back can pass
/// the room by an ulp; half a point is far below anything a user can see.
pub const OVERFLOW_TOLERANCE: f32 = 0.5;

/// Whether a frame shown `shown` points wide on an axis overflows a room of
/// `room` points. The one place the answer is given, for the layout, the pan
/// and the stage's cursor.
pub fn overflows(shown: f32, room: f32) -> bool {
    shown > room + OVERFLOW_TOLERANCE
}

/// What the viewport's scale is measured from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScaleMode {
    /// The whole frame inside the room, never above 1.0 (the stage's own fit).
    #[default]
    Fit,
    /// The room covered by the frame, so one axis overflows.
    Fill,
    /// One frame pixel is one device pixel.
    Pixel1To1,
}

/// Where the stage looks at the frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    /// The frame fraction at the room's centre.
    pub centre: (f32, f32),
    pub mode: ScaleMode,
    /// A multiplier on the mode's base scale, within
    /// [`RELATIVE_MIN`] and [`RELATIVE_MAX`].
    pub relative: f32,
}

impl Default for Viewport {
    fn default() -> Viewport {
        Viewport {
            centre: (0.5, 0.5),
            mode: ScaleMode::Fit,
            relative: 1.0,
        }
    }
}

/// Everything a layout depends on besides the viewport.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Space {
    /// The room, logical width and height.
    pub room: (f32, f32),
    /// The frame in pixels: its sides swap under a quarter turn, and it is the
    /// cropped size once a crop is applied.
    pub frame: (f32, f32),
    /// Device pixels per logical point.
    pub scale_factor: f32,
    /// Source pixels one frame pixel stands for, 1.0 when the frame is in
    /// source pixels. Only `Pixel1To1` reads it.
    pub px_ratio: f32,
}

impl Space {
    pub fn new(room: (f32, f32), frame: (u32, u32), scale_factor: f32) -> Space {
        Space {
            room,
            frame: (frame.0 as f32, frame.1 as f32),
            scale_factor,
            px_ratio: 1.0,
        }
    }

    /// The scale of `mode` before the relative multiplier: logical points
    /// per frame pixel.
    pub(super) fn base_scale(&self, mode: ScaleMode) -> f32 {
        let (fw, fh) = (self.frame.0.max(1.0), self.frame.1.max(1.0));
        match mode {
            ScaleMode::Fit => (self.room.0 / fw)
                .min(self.room.1 / fh)
                .clamp(FIT_FLOOR, 1.0),
            ScaleMode::Fill => (self.room.0 / fw).max(self.room.1 / fh),
            ScaleMode::Pixel1To1 => self.px_ratio / self.scale_factor.max(0.01),
        }
    }
}

/// Where the frame sits in the room.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    pub room: (f32, f32),
    /// The frame's size in logical points.
    pub shown: (f32, f32),
    /// The frame's top left in the room. Negative on an axis that overflows.
    pub origin: (f32, f32),
    /// The frame fraction at the room's centre, after clamping.
    pub centre: (f32, f32),
}

impl Layout {
    /// The room point a frame fraction lands on.
    pub fn project(&self, frac: (f32, f32)) -> (f32, f32) {
        (
            self.origin.0 + frac.0 * self.shown.0,
            self.origin.1 + frac.1 * self.shown.1,
        )
    }

    /// The room point a box point is, for a point measured from the top left
    /// of the box that wraps the visible frame (what the stage's mouse area
    /// delivers). The one place the box offset is added.
    pub fn room_point(&self, box_point: (f32, f32)) -> (f32, f32) {
        let (at, _) = self.visible();
        (box_point.0 + at.0, box_point.1 + at.1)
    }

    /// Whether the frame overflows the room on each axis.
    pub fn overflow(&self) -> (bool, bool) {
        (
            overflows(self.shown.0, self.room.0),
            overflows(self.shown.1, self.room.1),
        )
    }

    /// The frame fraction under a room point, clamped to the frame.
    pub fn unproject(&self, pt: (f32, f32)) -> (f32, f32) {
        let f = |p: f32, o: f32, s: f32| {
            if s > 0.0 {
                ((p - o) / s).clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        (
            f(pt.0, self.origin.0, self.shown.0),
            f(pt.1, self.origin.1, self.shown.1),
        )
    }

    /// The part of the room the frame covers: its top left and size. It is
    /// always centred in the room, since an axis either fits (centred) or
    /// overflows (and the frame then covers the whole axis).
    pub fn visible(&self) -> ((f32, f32), (f32, f32)) {
        let size = (self.shown.0.min(self.room.0), self.shown.1.min(self.room.1));
        (
            ((self.room.0 - size.0) / 2.0, (self.room.1 - size.1) / 2.0),
            size,
        )
    }

    /// The visible part of the frame, as fractions: top left and size.
    pub fn visible_fractions(&self) -> ((f32, f32), (f32, f32)) {
        let (at, size) = self.visible();
        let a = self.unproject(at);
        let b = self.unproject((at.0 + size.0, at.1 + size.1));
        (a, (b.0 - a.0, b.1 - a.1))
    }
}

/// One axis: the frame's origin and the clamped centre. On an axis where the
/// shown size exceeds the room the centre is held so no gap shows; on an axis
/// where it fits, the frame is centred.
fn axis(room: f32, shown: f32, centre: f32) -> (f32, f32) {
    if !overflows(shown, room) {
        ((room - shown) / 2.0, 0.5)
    } else {
        let half = room / (2.0 * shown);
        let c = centre.clamp(half, 1.0 - half);
        (room / 2.0 - c * shown, c)
    }
}

impl Viewport {
    /// Whether this is the default Fit view.
    pub fn is_default(&self) -> bool {
        *self == Viewport::default()
    }

    /// The layout of a `frame` (pixels) in `room` (logical points) on a
    /// display of `scale_factor`, with `px_ratio` of 1.0.
    pub fn layout(&self, room: (f32, f32), frame: (u32, u32), scale_factor: f32) -> Layout {
        self.layout_in(&Space::new(room, frame, scale_factor))
    }

    /// The layout in `space`.
    pub fn layout_in(&self, space: &Space) -> Layout {
        let s = space.base_scale(self.mode) * self.relative.clamp(RELATIVE_MIN, RELATIVE_MAX);
        let shown = (space.frame.0 * s, space.frame.1 * s);
        let (ox, cx) = axis(space.room.0, shown.0, self.centre.0);
        let (oy, cy) = axis(space.room.1, shown.1, self.centre.1);
        Layout {
            room: space.room,
            shown,
            origin: (ox, oy),
            centre: (cx, cy),
        }
    }

    /// Change the mode. The relative scale returns to 1.0 and the centre is
    /// kept, so the view stays where it was looking.
    pub fn set_mode(&mut self, mode: ScaleMode) {
        self.mode = mode;
        self.relative = 1.0;
    }

    /// Set the relative scale, held within its range.
    pub fn set_relative(&mut self, relative: f32) {
        self.relative = relative.clamp(RELATIVE_MIN, RELATIVE_MAX);
    }

    /// Move the photo by `delta` logical points (a drag to the right moves it
    /// right). Only an axis that overflows moves, and the centre stays clamped.
    pub fn pan_by(&mut self, delta: (f32, f32), at: &Layout) {
        let mut c = at.centre;
        let (over_x, over_y) = at.overflow();
        if over_x {
            c.0 -= delta.0 / at.shown.0;
        }
        if over_y {
            c.1 -= delta.1 / at.shown.1;
        }
        self.centre = (
            axis(at.room.0, at.shown.0, c.0).1,
            axis(at.room.1, at.shown.1, c.1).1,
        );
    }

    /// Multiply the relative scale by `factor` and keep the photo point under
    /// `pt` where it was, as far as the clamp allows.
    pub fn zoom_about(&mut self, pt: (f32, f32), factor: f32, space: &Space) {
        let before = self.layout_in(space);
        let frac = before.unproject(pt);
        self.set_relative(self.relative * factor);
        let after = self.layout_in(space);
        let c = |room: f32, shown: f32, p: f32, f: f32, old: f32| {
            if overflows(shown, room) {
                (room / 2.0 - p) / shown + f
            } else {
                old
            }
        };
        self.centre = (
            c(space.room.0, after.shown.0, pt.0, frac.0, before.centre.0),
            c(space.room.1, after.shown.1, pt.1, frac.1, before.centre.1),
        );
        self.centre = self.layout_in(space).centre;
    }
}

/// The relative scale a zoom slider position (0 to 1) stands for. The slider
/// is geometric, so each step is the same zoom factor.
pub fn relative_at(t: f32) -> f32 {
    RELATIVE_MIN * (RELATIVE_MAX / RELATIVE_MIN).powf(t.clamp(0.0, 1.0))
}

/// The slider position (0 to 1) of a relative scale.
pub fn slider_pos(relative: f32) -> f32 {
    let r = relative.clamp(RELATIVE_MIN, RELATIVE_MAX);
    (r / RELATIVE_MIN).ln() / (RELATIVE_MAX / RELATIVE_MIN).ln()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: (f32, f32) = (800.0, 600.0);

    fn near(a: (f32, f32), b: (f32, f32)) {
        assert!(
            (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3,
            "{a:?} != {b:?}"
        );
    }

    fn views() -> Vec<Viewport> {
        let mut out = Vec::new();
        for mode in [ScaleMode::Fit, ScaleMode::Fill, ScaleMode::Pixel1To1] {
            for relative in [1.0, 2.5] {
                out.push(Viewport {
                    centre: (0.3, 0.6),
                    mode,
                    relative,
                });
            }
        }
        out
    }

    #[test]
    fn default_is_fit_centred_at_one() {
        let v = Viewport::default();
        assert_eq!(v.mode, ScaleMode::Fit);
        assert_eq!(v.centre, (0.5, 0.5));
        assert_eq!(v.relative, 1.0);
        assert!(v.is_default());
    }

    #[test]
    fn default_layout_equals_the_stage_fit() {
        for frame in [(4000, 3000), (300, 200), (800, 600), (3000, 4000), (1, 1)] {
            let l = Viewport::default().layout(ROOM, frame, 1.0);
            let want = crate::gallery::stage_fit(ROOM, frame, (0, 0));
            assert_eq!(l.shown, want, "{frame:?}");
        }
    }

    #[test]
    fn a_drag_frame_is_laid_out_as_the_settled_frame_is() {
        let drag = crate::gallery::settled_frame((768, 512), (768, 2304));
        let l = Viewport::default().layout_in(&Space {
            room: ROOM,
            frame: drag,
            scale_factor: 1.0,
            px_ratio: 1.0,
        });
        assert_eq!(
            l.shown,
            crate::gallery::stage_fit(ROOM, (768, 512), (768, 2304))
        );
    }

    #[test]
    fn round_trip_in_every_mode() {
        for v in views() {
            let l = v.layout(ROOM, (4000, 3000), 1.0);
            for f in [(0.0, 0.0), (0.25, 0.75), (0.5, 0.5), (1.0, 1.0)] {
                near(l.unproject(l.project(f)), f);
            }
        }
    }

    #[test]
    fn project_ignores_how_the_frame_was_rendered() {
        // The same viewport over frames of one aspect at two pixel sizes
        // shows the same logical size, so fractions land on the same points.
        let v = Viewport {
            mode: ScaleMode::Fill,
            relative: 2.0,
            ..Viewport::default()
        };
        let a = v.layout(ROOM, (2000, 1500), 1.0);
        let b = v.layout(ROOM, (1000, 750), 1.0);
        near(a.project((0.4, 0.6)), b.project((0.4, 0.6)));
    }

    #[test]
    fn zoom_about_keeps_the_photo_point_under_the_pointer() {
        let space = Space::new(ROOM, (4000, 3000), 1.0);
        for mode in [ScaleMode::Fill, ScaleMode::Pixel1To1] {
            let mut v = Viewport {
                mode,
                relative: 1.5,
                ..Viewport::default()
            };
            let pt = (300.0, 250.0);
            let before = v.layout_in(&space).unproject(pt);
            v.zoom_about(pt, 1.3, &space);
            assert!((v.relative - 1.95).abs() < 1e-4);
            near(v.layout_in(&space).unproject(pt), before);
        }
    }

    #[test]
    fn zoom_about_from_fit_keeps_the_point_too() {
        let space = Space::new(ROOM, (4000, 3000), 1.0);
        let mut v = Viewport::default();
        let pt = (500.0, 200.0);
        let before = v.layout_in(&space).unproject(pt);
        v.zoom_about(pt, 3.0, &space);
        near(v.layout_in(&space).unproject(pt), before);
    }

    #[test]
    fn relative_scale_is_held_in_range() {
        let mut v = Viewport::default();
        v.set_relative(1000.0);
        assert_eq!(v.relative, RELATIVE_MAX);
        v.set_relative(0.001);
        assert_eq!(v.relative, RELATIVE_MIN);
        let space = Space::new(ROOM, (4000, 3000), 1.0);
        v.zoom_about((10.0, 10.0), 1e6, &space);
        assert_eq!(v.relative, RELATIVE_MAX);
    }

    #[test]
    fn an_overflowing_axis_never_shows_a_gap_and_a_fitting_one_is_centred() {
        let mut v = Viewport {
            mode: ScaleMode::Fill,
            ..Viewport::default()
        };
        // 4:3 frame, 4:3 room: Fill covers exactly. A tall frame overflows y.
        let space = Space::new(ROOM, (1000, 3000), 1.0);
        let at = v.layout_in(&space);
        assert!(at.shown.1 > ROOM.1);
        v.pan_by((0.0, 1e6), &at);
        let l = v.layout_in(&space);
        assert!(l.origin.1 <= 0.0 && l.origin.1 + l.shown.1 >= ROOM.1 - 1e-3);
        assert_eq!(l.origin.1, 0.0);
        v.pan_by((0.0, -1e6), &l);
        let l = v.layout_in(&space);
        assert!((l.origin.1 + l.shown.1 - ROOM.1).abs() < 1e-2);
        // The x axis exactly fills the room here; a narrower frame is centred.
        let narrow = Space::new(ROOM, (100, 3000), 1.0);
        let n = Viewport::default().layout_in(&narrow);
        assert!((n.origin.0 - (ROOM.0 - n.shown.0) / 2.0).abs() < 1e-3);
        assert_eq!(n.centre.0, 0.5);
    }

    #[test]
    fn a_stored_centre_off_the_frame_is_clamped_by_the_layout() {
        let v = Viewport {
            centre: (9.0, -9.0),
            mode: ScaleMode::Fill,
            relative: 4.0,
        };
        let l = v.layout(ROOM, (4000, 3000), 1.0);
        assert!(l.origin.0 <= 0.0 && l.origin.0 + l.shown.0 >= ROOM.0 - 1e-3);
        assert!(l.origin.1 <= 0.0 && l.origin.1 + l.shown.1 >= ROOM.1 - 1e-3);
    }

    #[test]
    fn a_quarter_turn_swaps_the_frame() {
        let v = Viewport {
            mode: ScaleMode::Fill,
            ..Viewport::default()
        };
        let wide = v.layout(ROOM, (4000, 3000), 1.0);
        let tall = v.layout(ROOM, (3000, 4000), 1.0);
        assert!(tall.shown.1 > wide.shown.1);
        assert!((tall.shown.0 - ROOM.0).abs() < 1e-3);
        assert!((wide.shown.0 - ROOM.0).abs() < 1e-3);
    }

    #[test]
    fn a_cropped_frame_is_laid_out_as_its_own_size() {
        let full = Viewport::default().layout(ROOM, (4000, 3000), 1.0);
        let cropped = Viewport::default().layout(ROOM, (1000, 3000), 1.0);
        assert!((full.shown.0 / full.shown.1 - 4.0 / 3.0).abs() < 1e-3);
        assert!((cropped.shown.0 / cropped.shown.1 - 1.0 / 3.0).abs() < 1e-3);
    }

    #[test]
    fn one_to_one_is_one_frame_pixel_per_device_pixel() {
        let v = Viewport {
            mode: ScaleMode::Pixel1To1,
            ..Viewport::default()
        };
        let one = v.layout(ROOM, (4000, 3000), 1.0);
        let two = v.layout(ROOM, (4000, 3000), 2.0);
        assert_eq!(one.shown, (4000.0, 3000.0));
        assert_eq!(two.shown, (2000.0, 1500.0));
    }

    #[test]
    fn one_to_one_counts_source_pixels_through_the_ratio() {
        let v = Viewport {
            mode: ScaleMode::Pixel1To1,
            ..Viewport::default()
        };
        let mut space = Space::new(ROOM, (2000, 1500), 1.0);
        space.px_ratio = 2.0;
        assert_eq!(v.layout_in(&space).shown, (4000.0, 3000.0));
    }

    #[test]
    fn the_default_fit_never_overflows_and_a_pan_leaves_the_centre() {
        let mut tested = 0;
        for rw in (300..1500).step_by(7) {
            for rh in (200..1100).step_by(13) {
                for frame in [
                    (4000, 3000),
                    (3000, 2000),
                    (6016, 4000),
                    (5472, 3648),
                    (1920, 1080),
                    (4032, 3024),
                    (7680, 4320),
                    (123, 457),
                ] {
                    // Logical room sizes are not whole numbers on a scaled display.
                    let room = (rw as f32 + 0.37, rh as f32 + 0.71);
                    let mut v = Viewport::default();
                    let l = v.layout(room, frame, 1.0);
                    assert_eq!(l.overflow(), (false, false), "{room:?} {frame:?}");
                    v.pan_by((37.0, -21.0), &l);
                    assert_eq!(v.centre, (0.5, 0.5), "{room:?} {frame:?}");
                    tested += 1;
                }
            }
        }
        assert!(tested > 10_000);
    }

    #[test]
    fn an_axis_overflows_only_past_half_a_point() {
        assert!(!overflows(800.0, 800.0));
        assert!(!overflows(800.4, 800.0));
        assert!(overflows(800.6, 800.0));
    }

    #[test]
    fn a_box_point_is_a_room_point_less_the_box_offset() {
        // Room 1000x600, frame shown 400x300 and centred: the box wraps the
        // frame, its top left is the room point (300, 150).
        let l = Layout {
            room: (1000.0, 600.0),
            shown: (400.0, 300.0),
            origin: (300.0, 150.0),
            centre: (0.5, 0.5),
        };
        assert_eq!(l.room_point((10.0, 20.0)), (310.0, 170.0));
        // An overflowing axis starts the box at the room's edge.
        let o = Layout {
            room: (1000.0, 600.0),
            shown: (2000.0, 300.0),
            origin: (-500.0, 150.0),
            centre: (0.5, 0.5),
        };
        assert_eq!(o.room_point((10.0, 20.0)), (10.0, 170.0));
    }

    #[test]
    fn the_slider_maps_both_ways() {
        assert_eq!(relative_at(0.0), RELATIVE_MIN);
        assert!((relative_at(1.0) - RELATIVE_MAX).abs() < 1e-3);
        for r in [1.0, 2.0, 7.5, 16.0] {
            assert!((relative_at(slider_pos(r)) - r).abs() < 1e-3);
        }
    }
}
