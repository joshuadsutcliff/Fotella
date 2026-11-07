//! P6A-I1 golden: the page the composer produces is compared with an image
//! computed from the fixture specification by this file's own geometry and
//! resampling routine. It shares no code with `layout.rs` or the composer.
//! A one-pixel shift of the expected image must fail the check.

mod common;

use common::*;
use fotella_core::cancel::AdmissionRequest;
use fotella_core::{CancelToken, MemoryGovernor};
use fotella_print::layout::*;
use fotella_print::*;

// ---- the fixture specification, restated for the reference ------------

#[derive(Clone, Copy)]
struct Pic {
    w: u32,
    h: u32,
    seed: u32,
}

fn lin(u: u8) -> f64 {
    let c = f64::from(u) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn enc(v: f64) -> u8 {
    let c = v.clamp(0.0, 1.0);
    let e = if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (e * 255.0 + 0.5).floor() as u8
}

impl Pic {
    fn linear_px(&self, x: u32, y: u32) -> [f64; 3] {
        let p = fixture_pixel(self.w, self.h, self.seed, x, y);
        [lin(p[0]), lin(p[1]), lin(p[2])]
    }

    /// The picture after `turns` clockwise quarter turns, at `(rx, ry)`.
    fn turned(&self, turns: u8, rx: u32, ry: u32) -> [f64; 3] {
        let (w, h) = (self.w, self.h);
        let (x, y) = match turns {
            0 => (rx, ry),
            1 => (ry, h - 1 - rx),
            2 => (w - 1 - rx, h - 1 - ry),
            _ => (w - 1 - ry, rx),
        };
        self.linear_px(x, y)
    }
}

/// Source weights for destination pixel `i` of `dst` pixels over `src`.
fn axis(src: u32, dst: i64, i: i64) -> Vec<(u32, f64)> {
    let s = f64::from(src) / dst as f64;
    let mut out = Vec::new();
    if s > 1.0 {
        let (a, b) = (i as f64 * s, i as f64 * s + s);
        for k in (a.floor() as i64)..(b.ceil() as i64).min(i64::from(src)) {
            let overlap = b.min(k as f64 + 1.0) - a.max(k as f64);
            if overlap > 0.0 {
                out.push((k as u32, overlap / s));
            }
        }
    } else {
        let c = (i as f64 + 0.5) * s - 0.5;
        let f = c.floor();
        let t = c - f;
        let last = i64::from(src) - 1;
        out.push(((f as i64).clamp(0, last) as u32, 1.0 - t));
        out.push((((f as i64) + 1).clamp(0, last) as u32, t));
    }
    out
}

/// The expected `slot_w` by `slot_h` slot raster: white where the picture is
/// not, the picture fitted by the documented rule elsewhere.
fn expected_slot(slot_w: u32, slot_h: u32, pic: Pic, turns: u8, cover: bool) -> Vec<[u8; 3]> {
    let (rw, rh) = if turns % 2 == 1 {
        (pic.h, pic.w)
    } else {
        (pic.w, pic.h)
    };
    let (sx, sy) = (
        f64::from(slot_w) / f64::from(rw),
        f64::from(slot_h) / f64::from(rh),
    );
    let scale = if cover { sx.max(sy) } else { sx.min(sy) };
    let fw = ((f64::from(rw) * scale).round() as i64).max(1);
    let fh = ((f64::from(rh) * scale).round() as i64).max(1);
    let ox = (i64::from(slot_w) - fw).div_euclid(2);
    let oy = (i64::from(slot_h) - fh).div_euclid(2);
    let mut out = vec![[255u8; 3]; slot_w as usize * slot_h as usize];
    for j in 0..fh {
        let y = oy + j;
        if y < 0 || y >= i64::from(slot_h) {
            continue;
        }
        let wy = axis(rh, fh, j);
        for i in 0..fw {
            let x = ox + i;
            if x < 0 || x >= i64::from(slot_w) {
                continue;
            }
            let wx = axis(rw, fw, i);
            let mut acc = [0.0f64; 3];
            for &(ky, vy) in &wy {
                for &(kx, vx) in &wx {
                    let p = pic.turned(turns, kx, ky);
                    for c in 0..3 {
                        acc[c] += vx * vy * p[c];
                    }
                }
            }
            out[y as usize * slot_w as usize + x as usize] =
                [enc(acc[0]), enc(acc[1]), enc(acc[2])];
        }
    }
    out
}

// ---- the page geometry, restated from the fixture specification -------

/// Pixel edge of a position in points: `round(pt * dpi / 72)`.
fn px(pt: f64, dpi: f64) -> i64 {
    (pt * dpi / 72.0).round() as i64
}

/// Letter, 100 DPI, margins 36 pt, spacing 12 pt, 2 x 2: the four slot
/// rectangles `(x, y, w, h)` in pixels.
fn slot_rects() -> [(u32, u32, u32, u32); 4] {
    let cell_w = (612.0 - 72.0 - 12.0) / 2.0;
    let cell_h = (792.0 - 72.0 - 12.0) / 2.0;
    let mut out = [(0, 0, 0, 0); 4];
    for (k, rect) in out.iter_mut().enumerate() {
        let (col, row) = ((k % 2) as f64, (k / 2) as f64);
        let x0 = 36.0 + col * (cell_w + 12.0);
        let y0 = 36.0 + row * (cell_h + 12.0);
        let (px0, px1) = (px(x0, 100.0), px(x0 + cell_w, 100.0));
        let (py0, py1) = (px(y0, 100.0), px(y0 + cell_h, 100.0));
        *rect = (
            px0 as u32,
            py0 as u32,
            (px1 - px0) as u32,
            (py1 - py0) as u32,
        );
    }
    out
}

// ---- the check ---------------------------------------------------------

type Region = Vec<[u8; 3]>;

fn shifted(r: &Region, w: usize, h: usize, dx: i64, dy: i64) -> Region {
    let mut out = vec![[255u8; 3]; w * h];
    for y in 0..h as i64 {
        for x in 0..w as i64 {
            let (sx, sy) = (x + dx, y + dy);
            if sx >= 0 && sy >= 0 && sx < w as i64 && sy < h as i64 {
                out[y as usize * w + x as usize] = r[sy as usize * w + sx as usize];
            }
        }
    }
    out
}

fn mean_abs(a: &Region, b: &Region, w: usize, h: usize, dx: i64, dy: i64) -> f64 {
    let (mut sum, mut n) = (0u64, 0u64);
    for y in 4..h - 4 {
        for x in 4..w - 4 {
            let (sx, sy) = ((x as i64 + dx) as usize, (y as i64 + dy) as usize);
            for c in 0..3 {
                sum += u64::from(a[y * w + x][c].abs_diff(b[sy * w + sx][c]));
                n += 1;
            }
        }
    }
    sum as f64 / n as f64
}

/// `Ok` when `actual` matches `expected`: no pixel off by more than 3 levels,
/// and the best alignment over shifts of -2..=2 is exactly (0, 0).
fn golden_check(actual: &Region, expected: &Region, w: usize, h: usize) -> Result<(), String> {
    let mut worst = 0u8;
    for (a, e) in actual.iter().zip(expected) {
        for c in 0..3 {
            worst = worst.max(a[c].abs_diff(e[c]));
        }
    }
    if worst > 3 {
        return Err(format!("max pixel difference {worst} exceeds 3"));
    }
    let mut best = (f64::MAX, (9, 9));
    for dy in -2..=2 {
        for dx in -2..=2 {
            let m = mean_abs(actual, expected, w, h, dx, dy);
            if m < best.0 {
                best = (m, (dx, dy));
            }
        }
    }
    if best.1 != (0, 0) {
        return Err(format!("best shift is {:?}", best.1));
    }
    Ok(())
}

fn region(rgb: &[u8], page_w: usize, rect: (u32, u32, u32, u32)) -> Region {
    let (x, y, w, h) = rect;
    let mut out = Vec::with_capacity(w as usize * h as usize);
    for row in y..y + h {
        for col in x..x + w {
            let at = (row as usize * page_w + col as usize) * 3;
            out.push([rgb[at], rgb[at + 1], rgb[at + 2]]);
        }
    }
    out
}

#[test]
fn golden_page_matches_the_independent_reference_and_a_one_pixel_shift_fails() {
    let dir = TempDir::new("golden");
    let specs = [
        Pic {
            w: 1000,
            h: 750,
            seed: 3,
        }, // wide, shrunk, contain
        Pic {
            w: 600,
            h: 900,
            seed: 4,
        }, // tall, shrunk, contain
        Pic {
            w: 200,
            h: 150,
            seed: 5,
        }, // small, enlarged, contain
        Pic {
            w: 800,
            h: 600,
            seed: 6,
        }, // cover, turned a quarter
    ];
    let mut paths = Vec::new();
    for (i, pic) in specs.iter().enumerate() {
        let p = dir.path(&format!("golden-{i}.png"));
        write_fixture(&p, pic.w, pic.h, pic.seed);
        paths.push(p);
    }
    let sources = sources_of(&paths);
    let mut doc = small_doc(100, PrintTemplate::MultiUp { rows: 2, cols: 2 }, 4);
    doc.pages[0].slots[3].fit = FitMode::Cover;
    doc.pages[0].slots[3].rotation_quarter_turns = 1;

    let plan = plan_document(&doc, &sources, 64 * (1 << 20)).unwrap();
    let governor = MemoryGovernor::new(64 << 20).unwrap();
    let cancel = CancelToken::new();
    let page_bytes = 850u64 * 1100 * 3;
    let permit = governor
        .admit(
            AdmissionRequest {
                peak_bytes: plan.peak_bytes + page_bytes,
                mode: plan.mode,
            },
            &cancel,
        )
        .unwrap();
    let mut composer = BandComposer::new(&doc, &sources, &permit).unwrap();
    let mut page = Vec::new();
    while let Some(band) = composer.next_band(&cancel).unwrap() {
        page.extend_from_slice(band.rgb());
    }
    composer.finish(&cancel).unwrap();
    assert_eq!(page.len() as u64, page_bytes);

    // Nothing outside the four slots is touched.
    let rects = slot_rects();
    for y in 0..1100u32 {
        for x in 0..850u32 {
            let inside = rects
                .iter()
                .any(|&(rx, ry, rw, rh)| x >= rx && x < rx + rw && y >= ry && y < ry + rh);
            if !inside {
                let at = (y as usize * 850 + x as usize) * 3;
                assert_eq!(
                    &page[at..at + 3],
                    &[255, 255, 255],
                    "margin pixel ({x},{y})"
                );
            }
        }
    }

    for (k, pic) in specs.iter().enumerate() {
        let rect = rects[k];
        let (w, h) = (rect.2 as usize, rect.3 as usize);
        let turns = if k == 3 { 1 } else { 0 };
        let expected = expected_slot(rect.2, rect.3, *pic, turns, k == 3);
        let actual = region(&page, 850, rect);

        // The area under test has hard edges and gradients, so a shift shows.
        let strong_edges = (1..w)
            .flat_map(|x| (0..h).map(move |y| (x, y)))
            .filter(|&(x, y)| {
                let (a, b) = (expected[y * w + x], expected[y * w + x - 1]);
                a != [255; 3] && b != [255; 3] && (0..3).any(|c| a[c].abs_diff(b[c]) > 60)
            })
            .count();
        assert!(
            strong_edges > 100,
            "slot {k} has {strong_edges} edge pixels"
        );

        golden_check(&actual, &expected, w, h).unwrap_or_else(|e| panic!("slot {k}: {e}"));

        // Negative controls: the same reference moved one pixel must fail.
        for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let moved = shifted(&expected, w, h, dx, dy);
            assert!(
                golden_check(&actual, &moved, w, h).is_err(),
                "slot {k}: a shift of ({dx},{dy}) passed the golden"
            );
        }
        eprintln!("slot {k}: golden ok, {strong_edges} edge pixels, one-pixel shifts rejected");
    }
}
