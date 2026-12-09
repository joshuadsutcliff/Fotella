//! Every size the shell and the Edit screen draw with, computed once per
//! resize from the window and the display.
//!
//! The reference geometry is the legacy app 3.9 at 2560x1440, measured off the
//! captures in the reverse-engineering dossier in the vault. Each band is a
//! share of the window, clamped so a small laptop window never collapses a
//! band and a large display never makes one cartoonish. Type comes in four
//! discrete steps rather than scaling continuously, so it stays crisp.
//!
//! iced lays out in logical pixels, so the operating system's display scale
//! is already applied to the window size this receives. The scale factor is
//! kept only to snap type and hairlines to whole device pixels; nothing here
//! multiplies by it a second time.
//!
//! Where the layout spec's table and the captures disagree the captures win,
//! as the spec itself says; the round 9a report lists both numbers.

use iced::Size;

/// The four type sizes, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Type {
    /// Hints, the facts strip, tile names, camera fields.
    pub small: f32,
    /// Menus, rail rows, buttons.
    pub body: f32,
    /// Section labels: the rail header, the histogram box title.
    pub header: f32,
    /// The folder title in each grid header.
    pub title: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    pub window: Size,
    pub scale_factor: f32,
    /// 0 to 3: which type step the window gets.
    pub step: usize,
    pub text: Type,
    /// The menu bar; the legacy app's is 19 px at 1440, ours floors at 1.7 lines of body type.
    pub menu_h: f32,
    /// The toolbar under it; the legacy app's is 39 px at 1440, ours floors at its icon, pads and caption.
    pub toolbar_h: f32,
    /// The folder rail, 9.6 percent of the width (245 of 2560).
    pub rail_w: f32,
    /// How far a drag may resize the rail.
    pub rail_min: f32,
    pub rail_max: f32,
    /// A folder header in the grid: title, date, actions, prompt.
    pub header_h: f32,
    /// The blue facts strip.
    pub strip_h: f32,
    /// The selection tray and photo actions under it.
    pub tray_h: f32,
    /// The one left gutter: rail rows, folder titles, the first thumbnail
    /// column and the facts text all start this far in.
    pub gutter: f32,
    /// The vertical rhythm: a rail row, a menu item.
    pub row_h: f32,
    /// An icon's edge, and the padding round it in a button.
    pub icon: f32,
    pub pad: f32,
    /// A menu title's width, and an open menu's.
    pub menu_w: f32,
    pub menu_list_w: f32,
    /// The Edit screen's left sidebar, 11 percent of the width per
    /// `edit-basic-fixes.png` (282 of 2560), wide enough for three tiles.
    pub side_w: f32,
    /// The caption field under the Edit screen's photo.
    pub caption_h: f32,
    /// A thumbnail in the selection tray.
    pub tray_thumb: f32,
    /// A hairline: one device pixel, in logical pixels.
    pub hairline: f32,
}

/// The window the gallery opens at, until the first resize reports one.
pub const DEFAULT_WINDOW: Size = Size::new(1760.0, 1100.0);

/// A share of `of`, clamped and rounded to a whole logical pixel.
fn share(of: f32, ratio: f32, lo: f32, hi: f32) -> f32 {
    (of * ratio).clamp(lo, hi).round()
}

impl Metrics {
    pub fn new(window: Size, scale_factor: f32) -> Metrics {
        let sf = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor
        } else {
            1.0
        };
        let (w, h) = (window.width.max(1.0), window.height.max(1.0));
        // The step follows the shorter dimension against the 1440 reference,
        // with a narrow window held to the smallest step whatever its height.
        let short = h.min(w * 0.5625);
        let step = if w < 1100.0 || short < 900.0 {
            0
        } else if short < 1250.0 {
            1
        } else if short < 1650.0 {
            2
        } else {
            3
        };
        // Whole device pixels, so text renders on the pixel grid.
        let snap = |px: f32| (px * sf).round() / sf;
        let body = [12.0, 13.0, 14.0, 16.0][step];
        // Below 12 px a 1x display smears small text; a 2x one can go to 11.
        let small_floor = if sf >= 1.5 { 11.0 } else { 12.0 };
        let text = Type {
            small: snap((body - 1.0_f32).max(small_floor)),
            body: snap(body),
            header: snap(body + 1.0),
            title: snap(body + 5.0),
        };
        let icon: f32 = [16.0, 16.0, 20.0, 24.0][step];
        let pad = (icon / 4.0).round();
        let row_h = (text.body * 1.7).round();
        let tray_h = share(h, 0.066, 72.0, 124.0);
        // Title, date, an action row and the prompt, with a gap round each:
        // the least a folder header can be and still hold its four lines.
        let header_min = (text.title * 1.3
            + text.small * 1.4
            + Self::action_h(icon, pad)
            + text.body * 1.4
            + 4.0 * pad)
            .ceil();
        Metrics {
            window,
            scale_factor: sf,
            step,
            text,
            menu_h: share(h, 0.0135, 18.0, 30.0).max((text.body * 1.7).round()),
            toolbar_h: share(h, 0.031, 38.0, 60.0)
                .max((icon + 2.0 * pad + text.small * 1.4).ceil()),
            // the legacy app's rail holds about 30 characters of its 11 px type; ours
            // is larger on smaller windows, so the rail keeps room for about
            // 28 of whichever type the step gives, within the same clamp.
            rail_w: (w * 0.096)
                .max(text.body * 16.5)
                .clamp(180.0, 360.0)
                .round(),
            rail_min: 180.0,
            rail_max: (w * 0.3).max(360.0),
            header_h: share(h, 0.087, 96.0, 160.0).max(header_min),
            strip_h: share(h, 0.012, 18.0, 26.0).max((text.small * 1.5).round()),
            tray_h,
            gutter: share(w, 0.0047, 8.0, 16.0),
            row_h,
            icon,
            pad,
            menu_w: (text.body * 4.6).round(),
            menu_list_w: (text.body * 24.0).round(),
            side_w: share(w, 0.11, 240.0, 420.0),
            caption_h: (text.body * 2.2).round(),
            tray_thumb: (tray_h * 0.6).round(),
            hairline: 1.0 / sf,
        }
    }

    /// A folder header's action button: the icon, half a pad above and
    /// below, and its border.
    fn action_h(icon: f32, pad: f32) -> f32 {
        icon + pad + 2.0
    }

    /// The main canvas: the window less a rail of `rail` px (dragged or not).
    pub fn canvas_w(&self, rail: f32) -> f32 {
        (self.window.width - rail).max(0.0)
    }

    /// The header action buttons' height at these metrics.
    pub fn header_action_h(&self) -> f32 {
        Self::action_h(self.icon, self.pad)
    }

    /// The height of the bands above the body: the menu bar, the toolbar or
    /// the Edit screen's navigation, and their rules.
    pub fn top_h(&self) -> f32 {
        self.menu_h + self.toolbar_h + 2.0
    }

    /// The status bar under the body: the facts strip and the tray.
    pub fn bottom_h(&self) -> f32 {
        self.strip_h + self.tray_h
    }

    /// A label's width at `size`, estimated per character. iced 0.14 cannot
    /// measure text from `view`, so this errs a little wide: a label it
    /// keeps fits, and one it cuts would at worst have just fitted.
    pub fn text_width(s: &str, size: f32) -> f32 {
        s.chars()
            .map(|c| match c {
                'i' | 'l' | 'j' | '.' | ',' | '\'' | '|' | '!' | ':' | ';' | 'I' | ' ' => 0.30,
                'f' | 't' | 'r' | '(' | ')' | '[' | ']' | '-' => 0.40,
                'm' | 'w' | 'M' | 'W' | '@' => 0.88,
                c if c.is_ascii_uppercase() => 0.68,
                c if c.is_ascii_digit() => 0.58,
                c if c.is_ascii() => 0.56,
                _ => 0.9,
            })
            .sum::<f32>()
            * size
    }

    /// `s` cut to fit `width` at `size`, ending in an ellipsis, or `None`
    /// if it fits whole. The caller shows the full text on hover.
    pub fn ellipsize(s: &str, width: f32, size: f32) -> Option<String> {
        if Self::text_width(s, size) <= width {
            return None;
        }
        let room = width - Self::text_width("\u{2026}", size);
        let mut out = String::new();
        for c in s.chars() {
            let mut next = out.clone();
            next.push(c);
            if Self::text_width(&next, size) > room {
                break;
            }
            out = next;
        }
        Some(format!("{}\u{2026}", out.trim_end()))
    }

    /// `s` cut in the middle to fit `width` at `size`, keeping both the start
    /// and end around an ellipsis, or `None` if it fits whole.
    pub fn middle_ellipsize(s: &str, width: f32, size: f32) -> Option<String> {
        if Self::text_width(s, size) <= width {
            return None;
        }
        let ellipsis = "\u{2026}";
        let room = (width - Self::text_width(ellipsis, size)).max(0.0);
        let chars: Vec<char> = s.chars().collect();
        let mut lo = 0;
        let mut hi = chars.len();
        let mut used = 0.0;
        let mut take_front = true;
        while lo < hi {
            let idx = if take_front { lo } else { hi - 1 };
            let mut buf = [0u8; 4];
            let ch_str = chars[idx].encode_utf8(&mut buf);
            let cw = Self::text_width(ch_str, size);
            if used + cw > room {
                if take_front {
                    take_front = false;
                    let idx = hi - 1;
                    let cw_back = Self::text_width(chars[idx].encode_utf8(&mut buf), size);
                    if lo < hi && used + cw_back <= room {
                        used += cw_back;
                        hi -= 1;
                        continue;
                    }
                }
                break;
            }
            used += cw;
            if take_front {
                lo += 1;
            } else {
                hi -= 1;
            }
            take_front = !take_front;
        }
        let prefix: String = chars[..lo].iter().collect();
        let suffix: String = chars[hi..].iter().collect();
        Some(format!(
            "{}{}{}",
            prefix.trim_end(),
            ellipsis,
            suffix.trim_start()
        ))
    }
}

impl Default for Metrics {
    fn default() -> Self {
        Metrics::new(DEFAULT_WINDOW, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(w: f32, h: f32) -> Metrics {
        Metrics::new(Size::new(w, h), 1.0)
    }

    #[test]
    fn the_reference_window_lands_on_the_measured_legacy_bands() {
        let m = at(2560.0, 1440.0);
        assert_eq!(
            m.rail_w, 246.0,
            "9.6 percent of 2560; the legacy app's is 245"
        );
        assert_eq!(m.tray_h, 95.0, "6.6 percent of 1440");
        assert_eq!(m.header_h, 125.0, "8.7 percent of 1440");
        assert_eq!(
            m.strip_h, 20.0,
            "held up by its 13 px text; the legacy app's is 16"
        );
        assert_eq!(m.bottom_h(), 115.0, "the spec's 8.0 percent bottom");
        assert_eq!(m.step, 2);
    }

    #[test]
    fn a_small_window_holds_every_band_at_its_floor() {
        let m = at(1280.0, 800.0);
        assert_eq!(m.step, 0);
        assert_eq!(m.rail_w, 198.0, "held up by its type: 16.5 of 12 px");
        assert_eq!(m.tray_h, 72.0);
        assert_eq!(m.header_h, 96.0);
        assert!(m.menu_h >= 18.0 && m.toolbar_h >= 38.0);
        // The body keeps most of the window.
        let body = 800.0 - m.top_h() - m.bottom_h();
        assert!(body > 560.0, "{body}");
        // The header floor holds its four lines at this step.
        assert!(m.header_h >= m.text.title + m.text.small + m.icon + m.text.body);
    }

    #[test]
    fn the_reference_window_pins_menu_and_toolbar() {
        let m = at(2560.0, 1440.0);
        assert_eq!(
            (m.menu_h, m.toolbar_h),
            (24.0, 49.0),
            "spec measures 19 and 39; ours are held up by 14 px body type against the legacy app's ~11"
        );
    }

    #[test]
    fn every_band_respects_its_spec_clamp() {
        for (w, h) in [
            (800.0, 600.0),
            (1280.0, 800.0),
            (1760.0, 1100.0),
            (2560.0, 1440.0),
            (6144.0, 3456.0),
        ] {
            let m = at(w, h);
            let ok = |v: f32, lo: f32, hi: f32| v >= lo && v <= hi;
            let at_ = format!("{w}x{h}");
            assert!(m.menu_h >= 18.0, "menu {at_}");
            assert!(m.toolbar_h >= 38.0, "toolbar {at_}");
            assert!(ok(m.rail_w, 180.0, 360.0), "rail {at_}");
            assert!(m.header_h >= 96.0, "header {at_}");
            assert!(ok(m.strip_h, 18.0, 26.0), "strip {at_}");
            assert!(ok(m.tray_h, 72.0, 124.0), "tray {at_}");
            assert!(ok(m.side_w, 240.0, 420.0), "side {at_}");
            assert!(ok(m.gutter, 8.0, 16.0), "gutter {at_}");
            assert_eq!(m.tray_thumb, (m.tray_h * 0.6).round(), "thumb {at_}");
            assert_eq!(m.canvas_w(m.rail_w), w - m.rail_w, "canvas {at_}");
        }
    }

    #[test]
    fn metrics_respond_to_resizing() {
        let (small, big) = (at(1280.0, 800.0), at(2560.0, 1440.0));
        assert_ne!(small, big);
        assert_ne!(
            (small.tray_h, small.header_h, small.rail_w),
            (big.tray_h, big.header_h, big.rail_w)
        );
        assert_eq!(at(1760.0, 1100.0), at(1760.0, 1100.0));
    }

    #[test]
    fn type_steps_are_discrete_and_grow_with_the_window() {
        let sizes: Vec<f32> = [
            (1280.0, 800.0),
            (1760.0, 1100.0),
            (2560.0, 1440.0),
            (3840.0, 2160.0),
        ]
        .map(|(w, h)| at(w, h).text.body)
        .into();
        assert_eq!(sizes, [12.0, 13.0, 14.0, 16.0]);
        // A tall but narrow window stays at the smallest step.
        assert_eq!(at(1000.0, 1400.0).step, 0);
        // Between two steps the size does not move.
        assert_eq!(at(1760.0, 1000.0).text.body, at(1760.0, 1200.0).text.body);
    }

    #[test]
    fn bands_never_exceed_their_ceilings_on_a_huge_display() {
        let m = at(6144.0, 3456.0);
        assert_eq!(
            (m.rail_w, m.header_h, m.tray_h, m.strip_h),
            (360.0, 160.0, 124.0, 26.0)
        );
        assert_eq!(m.text.body, 16.0);
    }

    #[test]
    fn the_scale_factor_snaps_but_does_not_rescale() {
        let one = Metrics::new(Size::new(1760.0, 1100.0), 1.0);
        let two = Metrics::new(Size::new(1760.0, 1100.0), 2.0);
        assert_eq!(one.rail_w, two.rail_w, "logical sizes are already scaled");
        assert_eq!(one.text.body, two.text.body);
        assert_eq!(two.hairline, 0.5);
        let odd = Metrics::new(Size::new(1760.0, 1100.0), 1.25);
        assert_eq!(
            (odd.text.body * 1.25).fract(),
            0.0,
            "type lands on device pixels"
        );
    }

    #[test]
    fn long_labels_ellipsise_and_short_ones_do_not() {
        assert_eq!(Metrics::ellipsize("Year 1", 200.0, 12.0), None);
        let cut = Metrics::ellipsize(
            "Year 12 (Grand War Period) and a great deal more",
            120.0,
            12.0,
        )
        .unwrap();
        assert!(cut.ends_with('\u{2026}'), "{cut}");
        assert!(Metrics::text_width(&cut, 12.0) <= 120.0, "{cut}");
        assert!(cut.starts_with("Year 12"), "{cut}");
    }

    #[test]
    fn long_labels_middle_ellipsise_and_short_ones_do_not() {
        assert_eq!(Metrics::middle_ellipsize("Screenshots", 200.0, 12.0), None);
        let cut = Metrics::middle_ellipsize(
            "Screenshot-Archive-2026-Desktop",
            120.0,
            12.0,
        )
        .unwrap();
        assert!(cut.contains('\u{2026}'), "{cut}");
        assert!(Metrics::text_width(&cut, 12.0) <= 120.0, "{cut}");
        assert!(cut.starts_with("Screen"), "{cut}");
        assert!(cut.ends_with("top"), "{cut}");
    }
}
