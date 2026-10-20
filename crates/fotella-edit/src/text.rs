//! Shape and rasterise a [`TextBox`] with the font stack iced already ships.
//!
//! `cosmic-text` finds the host's fonts through `fontdb`, shapes the string and
//! rasterises each glyph through `swash`. This module turns that into two
//! coverage masks (fill and outline) and hands them to the pure
//! [`composite_text`](fotella_image::composite_text) kernel, which turns and
//! blends them over the finished photo.
//!
//! # Missing fonts
//!
//! A sidecar can name a family this host does not have. The render then falls
//! back to the host's sans-serif face, and [`resolve_family`] reports the
//! substitution so the edit screen can flag it. The stored family is never
//! touched: the [`TextBox`] is read-only here, so moving the library back to a
//! host with the font restores the intended face.
//!
//! # Determinism
//!
//! The font database is loaded once per process and the glyph rasteriser is
//! deterministic, so the same box over the same pixels on the same host renders
//! the same bytes every time.

use std::sync::{Mutex, OnceLock};

use cosmic_text::{
    fontdb, Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Weight, Wrap,
};
use fotella_image::{composite_text, outline_coverage, TextLayer};

use crate::op::{TextAlign, TextBox};

/// Line height as a multiple of the font size.
const LINE_SPACING: f32 = 1.2;

/// The process-wide font database and glyph cache. Loading the host's fonts
/// takes a noticeable moment, so it happens once, on the first text render or
/// font query, never per render.
struct Fonts {
    system: FontSystem,
    cache: SwashCache,
}

fn fonts() -> &'static Mutex<Fonts> {
    static FONTS: OnceLock<Mutex<Fonts>> = OnceLock::new();
    FONTS.get_or_init(|| {
        Mutex::new(Fonts {
            system: FontSystem::new(),
            cache: SwashCache::new(),
        })
    })
}

fn lock() -> std::sync::MutexGuard<'static, Fonts> {
    // A panic while holding the lock leaves only a glyph cache behind, which
    // is safe to keep using.
    fonts().lock().unwrap_or_else(|e| e.into_inner())
}

/// How a requested font family resolves on this host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontResolution {
    /// The family the box asks for, as stored.
    pub requested: String,
    /// The family the render actually uses.
    pub used: String,
    /// Whether `used` is a fallback because `requested` is not installed.
    pub substituted: bool,
}

/// Resolve `family` against the host's fonts. A family that is not installed
/// resolves to the host's sans-serif face with `substituted` set.
pub fn resolve_family(family: &str) -> FontResolution {
    let fonts = lock();
    resolve(fonts.system.db(), family)
}

fn resolve(db: &fontdb::Database, family: &str) -> FontResolution {
    let query = fontdb::Query {
        families: &[Family::Name(family)],
        ..fontdb::Query::default()
    };
    let available = db.query(&query).is_some();
    FontResolution {
        requested: family.to_string(),
        used: if available {
            family.to_string()
        } else {
            db.family_name(&Family::SansSerif).to_string()
        },
        substituted: !available,
    }
}

/// Every font family installed on this host, sorted and without duplicates,
/// for the edit screen's family picker.
pub fn font_families() -> Vec<String> {
    let fonts = lock();
    let mut names: Vec<String> = fonts
        .system
        .db()
        .faces()
        .filter_map(|face| face.families.first().map(|(name, _)| name.clone()))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    names
}

/// Draw `text` over the whole RGBA8 buffer and report how its family resolved.
/// An empty string draws nothing. A degenerate buffer is left untouched.
pub fn render_text(buf: &mut [u8], width: u32, height: u32, text: &TextBox) -> FontResolution {
    let mut fonts = lock();
    let Fonts { system, cache } = &mut *fonts;
    let resolution = resolve(system.db(), text.family());
    if text.is_identity()
        || width == 0
        || height == 0
        || (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4)
            != buf.len()
    {
        return resolution;
    }

    // An em of `size / 360` of the longer side, the scale the decoded Picasa
    // record uses, so a preview and a full-size export draw the same shape.
    let px = (text.size() / 360.0 * width.max(height) as f32).max(1.0);
    let mut layout = Buffer::new(system, Metrics::new(px, px * LINE_SPACING));
    layout.set_wrap(system, Wrap::None);
    layout.set_size(system, None, None);
    let family = if resolution.substituted {
        Family::SansSerif
    } else {
        Family::Name(text.family())
    };
    let attrs = Attrs::new().family(family).weight(Weight(text.weight()));
    layout.set_text(system, text.text(), &attrs, Shaping::Advanced, None);

    let runs: Vec<_> = layout
        .layout_runs()
        .map(|run| (run.line_w, run.line_y, run.line_top + run.line_height))
        .collect();
    let block_w = runs.iter().map(|r| r.0).fold(0.0f32, f32::max);
    let block_h = runs.iter().map(|r| r.2).fold(0.0f32, f32::max);
    if block_w <= 0.0 || block_h <= 0.0 {
        return resolution;
    }

    // A margin wide enough for the outline and the glyphs' own overhang.
    let outline_px = text.outline_width() * px;
    let margin = (outline_px.ceil() + px * 0.25).ceil();
    let layer_w = block_w + 2.0 * margin;
    let layer_h = block_h + 2.0 * margin;
    let origin = [layer_w / 2.0, layer_h / 2.0];
    let anchor = [
        text.position()[0] * width as f32,
        text.position()[1] * height as f32,
    ];

    // Rasterise only the part of the layer that can land on the photo, so a
    // huge box hanging off the frame never allocates its whole extent.
    let Some([wx0, wy0, wx1, wy1]) = visible_window(
        [layer_w, layer_h],
        origin,
        anchor,
        text.rotation(),
        [width, height],
        outline_px.ceil() + 2.0,
    ) else {
        return resolution;
    };
    let (ww, wh) = (wx1 - wx0, wy1 - wy0);
    let mut fill = vec![0u8; ww * wh];
    let align = match text.align() {
        TextAlign::Left => 0.0,
        TextAlign::Center => 0.5,
        TextAlign::Right => 1.0,
    };
    for (run, &(line_w, line_y, _)) in layout.layout_runs().zip(&runs) {
        let dx = margin + (block_w - line_w) * align;
        for glyph in run.glyphs {
            let physical = glyph.physical((dx, margin + line_y), 1.0);
            cache.with_pixels(
                system,
                physical.cache_key,
                Color::rgb(0xFF, 0xFF, 0xFF),
                |x, y, colour| {
                    let lx = physical.x + x - wx0 as i32;
                    let ly = physical.y + y - wy0 as i32;
                    if lx >= 0 && ly >= 0 && (lx as usize) < ww && (ly as usize) < wh {
                        let slot = &mut fill[ly as usize * ww + lx as usize];
                        *slot = (*slot).max(colour.a());
                    }
                },
            );
        }
    }
    // The masks are built; the outline and the blend need no fonts, so let a
    // font query from the UI in while they run.
    drop(fonts);
    let outline = outline_coverage(&fill, ww as u32, wh as u32, outline_px);
    composite_text(
        buf,
        width,
        height,
        &TextLayer {
            width: ww as u32,
            height: wh as u32,
            fill: &fill,
            outline: &outline,
            origin: [origin[0] - wx0 as f32, origin[1] - wy0 as f32],
            anchor,
            rotation: text.rotation(),
            fill_argb: text.fill(),
            outline_argb: text.outline(),
        },
    );
    resolution
}

/// The part of a `layer` that, turned by `rotation` about `origin` and placed
/// at `anchor`, can land on an `image`, as layer pixel bounds `[x0, y0, x1,
/// y1)` grown by `pad` and clipped to the layer. `None` when nothing lands.
fn visible_window(
    layer: [f32; 2],
    origin: [f32; 2],
    anchor: [f32; 2],
    rotation: f32,
    image: [u32; 2],
    pad: f32,
) -> Option<[usize; 4]> {
    let (sin, cos) = rotation.sin_cos();
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (ix, iy) in [
        (0.0, 0.0),
        (image[0] as f32, 0.0),
        (0.0, image[1] as f32),
        (image[0] as f32, image[1] as f32),
    ] {
        let (rx, ry) = (ix - anchor[0], iy - anchor[1]);
        let u = rx * cos + ry * sin + origin[0];
        let v = -rx * sin + ry * cos + origin[1];
        x0 = x0.min(u);
        y0 = y0.min(v);
        x1 = x1.max(u);
        y1 = y1.max(v);
    }
    let clip = |v: f32, max: f32| v.clamp(0.0, max.ceil()) as usize;
    let window = [
        clip((x0 - pad).floor(), layer[0]),
        clip((y0 - pad).floor(), layer[1]),
        clip((x1 + pad).ceil(), layer[0]),
        clip((y1 + pad).ceil(), layer[1]),
    ];
    (window[2] > window[0] && window[3] > window[1]).then_some(window)
}
