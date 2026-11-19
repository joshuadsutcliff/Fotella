//! Shape and rasterise a [`TextBox`] with the font stack iced already ships.
//!
//! Fotella registers its bundled Liberation faces before it scans the host.
//! `cosmic-text` shapes the string and `swash` rasterises each glyph. This
//! module turns that into two coverage masks (fill and outline) and hands them
//! to the pure
//! [`composite_text`](fotella_image::composite_text) kernel, which turns and
//! blends them over the finished photo.
//!
//! # Missing fonts
//!
//! Arial and Liberation Sans always use bundled Liberation Sans. Courier New,
//! Andale Mono and Liberation Mono always use bundled Liberation Mono. A
//! family absent from both the bundle and the host uses bundled Liberation
//! Sans, and [`resolve_family`] reports the substitution so the edit screen can
//! flag it. The stored family is never touched: the [`TextBox`] is read-only
//! here, so moving the library to a host with the named face restores it.
//!
//! # Determinism
//!
//! For bundled faces and the bundled missing-family fallback, shaping does not
//! depend on host hinting, host substitution or system fallback order. The
//! database selects an exact embedded family and `swash` rasterises those
//! embedded bytes in-process. The host database is consulted only for a family
//! that the record explicitly names and Fotella does not bundle. Tests render
//! against both an empty host database and the populated host database and
//! require byte-identical pixels for the portable paths.

use std::sync::{Mutex, OnceLock};

use cosmic_text::{
    fontdb, Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Weight, Wrap,
};
use fotella_image::{composite_text, outline_coverage, TextLayer};

use crate::op::{TextAlign, TextBox};

/// Line height as a multiple of the font size.
const LINE_SPACING: f32 = 1.2;

const LIBERATION_SANS: &str = "Liberation Sans";
const LIBERATION_MONO: &str = "Liberation Mono";
const BUNDLED_FONTS: [&[u8]; 4] = [
    include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/assets/fonts/liberation-2.1.5/LiberationSans-Regular.ttf"
    )),
    include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/assets/fonts/liberation-2.1.5/LiberationSans-Bold.ttf"
    )),
    include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/assets/fonts/liberation-2.1.5/LiberationMono-Regular.ttf"
    )),
    include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/assets/fonts/liberation-2.1.5/LiberationMono-Bold.ttf"
    )),
];

/// The process-wide font database and glyph cache. Loading the host's fonts
/// takes a noticeable moment, so it happens once, on the first text render or
/// font query, never per render.
struct Fonts {
    system: FontSystem,
    cache: SwashCache,
}

struct RasterizedText {
    width: u32,
    height: u32,
    fill: Vec<u8>,
    origin: [f32; 2],
    anchor: [f32; 2],
    rotation: f32,
    fill_argb: u32,
    outline_argb: u32,
    outline_px: f32,
}

impl Fonts {
    fn new(load_host_fonts: bool) -> Self {
        let mut db = fontdb::Database::new();
        for bytes in BUNDLED_FONTS {
            db.load_font_data(bytes.to_vec());
        }
        if load_host_fonts {
            db.load_system_fonts();
        }
        db.set_sans_serif_family(LIBERATION_SANS);
        db.set_monospace_family(LIBERATION_MONO);
        Self {
            // A fixed locale keeps cosmic-text's fallback setup independent of
            // the operating system. Exact bundled families cover every
            // portable render path before that fallback can be consulted.
            system: FontSystem::new_with_locale_and_db("en-US".to_string(), db),
            cache: SwashCache::new(),
        }
    }
}

fn fonts() -> &'static Mutex<Fonts> {
    static FONTS: OnceLock<Mutex<Fonts>> = OnceLock::new();
    FONTS.get_or_init(|| Mutex::new(Fonts::new(true)))
}

fn lock() -> std::sync::MutexGuard<'static, Fonts> {
    // A panic while holding the lock leaves only a glyph cache behind, which
    // is safe to keep using.
    fonts().lock().unwrap_or_else(|e| e.into_inner())
}

/// The bundled-only font database: the four Liberation faces and nothing
/// from the host, so a render does not depend on the operating system.
fn bundled_fonts() -> &'static Mutex<Fonts> {
    static FONTS: OnceLock<Mutex<Fonts>> = OnceLock::new();
    FONTS.get_or_init(|| Mutex::new(Fonts::new(false)))
}

/// How a requested font family resolves on this host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontResolution {
    /// The family the box asks for, as stored.
    pub requested: String,
    /// The family the render actually uses.
    pub used: String,
    /// Whether `used` is a fallback because `requested` is not installed.
    /// Stable aliases such as Arial are mapped to the bundle without setting
    /// this flag.
    pub substituted: bool,
}

/// Resolve `family` against the bundle, then the host. A family absent from
/// both resolves to bundled Liberation Sans with `substituted` set.
pub fn resolve_family(family: &str) -> FontResolution {
    let fonts = lock();
    resolve(fonts.system.db(), family)
}

fn resolve(db: &fontdb::Database, family: &str) -> FontResolution {
    if let Some(bundled) = bundled_family(family) {
        return FontResolution {
            requested: family.to_string(),
            used: bundled.to_string(),
            substituted: false,
        };
    }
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
            LIBERATION_SANS.to_string()
        },
        substituted: !available,
    }
}

fn bundled_family(family: &str) -> Option<&'static str> {
    if family.eq_ignore_ascii_case("Arial") || family.eq_ignore_ascii_case(LIBERATION_SANS) {
        Some(LIBERATION_SANS)
    } else if family.eq_ignore_ascii_case("Courier New")
        || family.eq_ignore_ascii_case("Andale Mono")
        || family.eq_ignore_ascii_case(LIBERATION_MONO)
    {
        Some(LIBERATION_MONO)
    } else {
        None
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
    // Keep stable aliases selectable even on hosts that do not install them.
    names.extend(["Arial".to_string(), "Andale Mono".to_string()]);
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    names
}

/// Draw `text` over the whole RGBA8 buffer and report how its family resolved.
/// An empty string draws nothing. A degenerate buffer is left untouched.
pub fn render_text(buf: &mut [u8], width: u32, height: u32, text: &TextBox) -> FontResolution {
    let (resolution, rasterized) = {
        let mut fonts = lock();
        rasterize_text(buf.len(), width, height, text, &mut fonts)
    };
    if let Some(rasterized) = rasterized {
        composite_rasterized(buf, width, height, rasterized);
    }
    resolution
}

/// Draw an export watermark: `text` at the bottom right of an RGBA8 buffer,
/// semi-transparent white over a dark shadow offset down and right.
///
/// The text is Liberation Sans (through the family `Arial`), an em of 3% of
/// the longer side, shrunk if the string would take more than nine tenths of
/// the width. Its ink ends `2%` of the longer side (at least 4 px) from the
/// right and bottom edges. The extent is measured by drawing the string once
/// into a transparent scratch buffer of the same size and taking the box of
/// the pixels it touched, so placement uses the real glyph extents, not an
/// estimate. A degenerate buffer or an empty string leaves the buffer as it
/// was. Picasa's own watermark position, size and opacity are unverified.
pub fn paint_watermark(buf: &mut [u8], width: u32, height: u32, text: &str) {
    let (w, h) = (width as usize, height as usize);
    if text.is_empty() || w == 0 || h == 0 || buf.len() != w * h * 4 {
        return;
    }
    let long = width.max(height) as f32;
    let margin = (long * 0.02).max(4.0);
    let make = |size: f32, x: f32, y: f32, fill: u32| {
        TextBox::new(text, TextBox::DEFAULT_FAMILY)
            .and_then(|t| t.with_size(size))
            .and_then(|t| t.with_fill(fill))
            .and_then(|t| t.with_outline_width(0.0))
            .and_then(|t| t.with_position(x, y))
    };
    // The ink box of the string drawn at the centre, as `[x0, y0, x1, y1)`.
    let measure = |size: f32| -> Option<[usize; 4]> {
        let mut scratch = vec![0u8; buf.len()];
        render_text(
            &mut scratch,
            width,
            height,
            &make(size, 0.5, 0.5, 0xFFFF_FFFF).ok()?,
        );
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
        for (i, px) in scratch.as_chunks::<4>().0.iter().enumerate() {
            if px[3] > 0 {
                let (x, y) = (i % w, i / w);
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
        (x1 > x0 && y1 > y0).then_some([x0, y0, x1, y1])
    };
    let mut size = 0.03_f32 * 360.0;
    let Some(mut ink) = measure(size) else {
        return;
    };
    // A string wider than the frame is clipped by the scratch buffer, so its
    // measured width understates it. Shrink and measure again until the ink
    // fits and touches neither side.
    let room = (w as f32 - 2.0 * margin).max(1.0) * 0.9;
    for _ in 0..8 {
        let ink_w = (ink[2] - ink[0]) as f32;
        let clipped = ink[0] == 0 || ink[2] == w;
        if ink_w <= room && !clipped {
            break;
        }
        let ratio = if clipped {
            0.5 * room / ink_w
        } else {
            room / ink_w
        };
        size = (size * ratio).clamp(1.0, 400.0);
        match measure(size) {
            Some(shrunk) => ink = shrunk,
            None => return,
        }
    }
    // Move the box from the centre so its far corner sits `margin` in.
    let (bw, bh) = ((ink[2] - ink[0]) as f32, (ink[3] - ink[1]) as f32);
    let dx = (w as f32 - margin - bw / 2.0) - (ink[0] + ink[2]) as f32 / 2.0;
    let dy = (h as f32 - margin - bh / 2.0) - (ink[1] + ink[3]) as f32 / 2.0;
    let (px, py) = (0.5 + dx / w as f32, 0.5 + dy / h as f32);
    let shadow = (size / 360.0 * long * 0.07).max(1.0);
    for (ox, oy, fill) in [(shadow, shadow, 0xA000_0000), (0.0, 0.0, 0xC8FF_FFFF)] {
        if let Ok(t) = make(size, px + ox / w as f32, py + oy / h as f32, fill) {
            render_text(buf, width, height, &t);
        }
    }
}

/// Draw the same glyph masks as v1 directly over linear float pixels.
///
/// This is public so render-v2 acceptance tests can call the text operation
/// directly, alongside the other float kernels.
#[doc(hidden)]
pub fn render_text_float(image: &mut fotella_image::linear::LinearImage, text: &TextBox) {
    let (_, rasterized) = {
        let mut fonts = lock();
        rasterize_text(
            image.pixels().len() * 4,
            image.width(),
            image.height(),
            text,
            &mut fonts,
        )
    };
    if let Some(rasterized) = rasterized {
        let outline = outline_coverage(
            &rasterized.fill,
            rasterized.width,
            rasterized.height,
            rasterized.outline_px,
        );
        fotella_image::float::composite::composite_text(
            image,
            &TextLayer {
                width: rasterized.width,
                height: rasterized.height,
                fill: &rasterized.fill,
                outline: &outline,
                origin: rasterized.origin,
                anchor: rasterized.anchor,
                rotation: rasterized.rotation,
                fill_argb: rasterized.fill_argb,
                outline_argb: rasterized.outline_argb,
            },
        );
    }
}

/// [`render_text_float`] with its masks leased: the fill, distance and
/// outline masks are admitted by `governor` before the fill mask is
/// allocated, and the lease shrinks to the two finished masks once the
/// outline is built. The pixels are the same as the unleased call.
#[doc(hidden)]
pub fn render_text_float_governed(
    image: &mut fotella_image::linear::LinearImage,
    text: &TextBox,
    governor: &fotella_core::MemoryGovernor,
) -> Result<(), fotella_core::MemoryError> {
    let (width, height) = (image.width(), image.height());
    if let Some((rasterized, outline, _lease)) = rasterize_leased(width, height, text, governor)? {
        fotella_image::float::composite::composite_text(image, &rasterized.layer(&outline));
    }
    Ok(())
}

/// [`render_text_float_governed`] against the bundled Liberation faces only.
/// No host font is loaded or consulted, so the pixels are the same on every
/// operating system; a code point the bundle lacks draws as the font's
/// `.notdef`. Print captions use this.
pub fn render_text_float_governed_bundled(
    image: &mut fotella_image::linear::LinearImage,
    text: &TextBox,
    governor: &fotella_core::MemoryGovernor,
) -> Result<(), fotella_core::MemoryError> {
    let (width, height) = (image.width(), image.height());
    let guard = bundled_fonts().lock().unwrap_or_else(|e| e.into_inner());
    if let Some((rasterized, outline, _lease)) =
        rasterize_leased_in(guard, width, height, text, governor)?
    {
        fotella_image::float::composite::composite_text(image, &rasterized.layer(&outline));
    }
    Ok(())
}

/// Draw the same glyph masks as [`render_text_float`] over a
/// [`fotella_image::tiled::TiledImage`], with the masks leased as in
/// [`render_text_float_governed`].
#[doc(hidden)]
pub fn render_text_tiled(
    image: &mut fotella_image::tiled::TiledImage,
    text: &TextBox,
    governor: &fotella_core::MemoryGovernor,
) -> std::result::Result<(), fotella_image::tiled::TiledImageError> {
    let (width, height) = (image.width(), image.height());
    if let Some((rasterized, outline, _lease)) = rasterize_leased(width, height, text, governor)? {
        fotella_image::tiled::composite_text_tiled(image, &rasterized.layer(&outline), governor)?;
    }
    Ok(())
}

/// Bytes the text masks of a `ww` by `wh` window hold: while the outline is
/// built, then once both masks are finished. Read from
/// [`fotella_image::outline_coverage`]: the fill mask, its `f64` distance
/// plane, two `f64` lines of the longer side, and then either the two 1-D
/// transform buffers (`usize` and `f64`, one longer than the side) or the
/// finished outline mask.
fn mask_bytes(ww: usize, wh: usize, outline_px: f32) -> (u64, u64) {
    let n = (ww as u64) * (wh as u64);
    if outline_px <= 0.0 {
        return (n, n);
    }
    let m = ww.max(wh) as u64;
    let build = n + 8 * n + 16 * m + (16 * m + 8).max(n);
    (build, 2 * n)
}

/// The mask bytes `text` needs on a `width` by `height` frame, as
/// `(while building, once built)`, or `None` when it draws nothing. This lays
/// the text out but rasterises nothing, so the planner can admit the masks
/// before any is allocated.
pub(crate) fn text_mask_bytes(width: u32, height: u32, text: &TextBox) -> Option<(u64, u64)> {
    let buffer_len = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    let (_, prepared) = {
        let mut fonts = lock();
        prepare_text(buffer_len, width, height, text, &mut fonts)
    };
    prepared.map(|p| {
        let [wx0, wy0, wx1, wy1] = p.window;
        mask_bytes(wx1 - wx0, wy1 - wy0, p.outline_px)
    })
}

/// Lay out and rasterise `text` with its masks leased before allocation.
fn rasterize_leased(
    width: u32,
    height: u32,
    text: &TextBox,
    governor: &fotella_core::MemoryGovernor,
) -> Result<Option<(RasterizedText, Vec<u8>, fotella_core::MemoryLease)>, fotella_core::MemoryError>
{
    rasterize_leased_in(lock(), width, height, text, governor)
}

/// [`rasterize_leased`] over the font database `fonts` already holds.
fn rasterize_leased_in(
    mut fonts: std::sync::MutexGuard<'static, Fonts>,
    width: u32,
    height: u32,
    text: &TextBox,
    governor: &fotella_core::MemoryGovernor,
) -> Result<Option<(RasterizedText, Vec<u8>, fotella_core::MemoryLease)>, fotella_core::MemoryError>
{
    let buffer_len = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    let (_, prepared) = prepare_text(buffer_len, width, height, text, &mut fonts);
    let Some(prepared) = prepared else {
        return Ok(None);
    };
    let [wx0, wy0, wx1, wy1] = prepared.window;
    let (build, kept) = mask_bytes(wx1 - wx0, wy1 - wy0, prepared.outline_px);
    let mut lease = governor.try_acquire(fotella_core::MemoryKind::CpuScratch, build)?;
    let rasterized = draw_text(prepared, text, &mut fonts);
    drop(fonts);
    let outline = outline_coverage(
        &rasterized.fill,
        rasterized.width,
        rasterized.height,
        rasterized.outline_px,
    );
    lease.shrink_to(kept);
    Ok(Some((rasterized, outline, lease)))
}

impl RasterizedText {
    fn layer<'a>(&'a self, outline: &'a [u8]) -> TextLayer<'a> {
        TextLayer {
            width: self.width,
            height: self.height,
            fill: &self.fill,
            outline,
            origin: self.origin,
            anchor: self.anchor,
            rotation: self.rotation,
            fill_argb: self.fill_argb,
            outline_argb: self.outline_argb,
        }
    }
}

/// A text layout and the part of its layer that can land on the photo.
struct Prepared {
    layout: Buffer,
    runs: Vec<(f32, f32, f32)>,
    block_w: f32,
    margin: f32,
    window: [usize; 4],
    origin: [f32; 2],
    anchor: [f32; 2],
    outline_px: f32,
}

fn rasterize_text(
    buffer_len: usize,
    width: u32,
    height: u32,
    text: &TextBox,
    fonts: &mut Fonts,
) -> (FontResolution, Option<RasterizedText>) {
    let (resolution, prepared) = prepare_text(buffer_len, width, height, text, fonts);
    (resolution, prepared.map(|p| draw_text(p, text, fonts)))
}

fn prepare_text(
    buffer_len: usize,
    width: u32,
    height: u32,
    text: &TextBox,
    fonts: &mut Fonts,
) -> (FontResolution, Option<Prepared>) {
    let Fonts { system, .. } = &mut *fonts;
    let resolution = resolve(system.db(), text.family());
    if text.is_identity()
        || width == 0
        || height == 0
        || (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4)
            != buffer_len
    {
        return (resolution, None);
    }

    // An em of `size / 360` of an image side, the scale the decoded legacy app
    // record uses, so a preview and a full-size export draw the same shape. The
    // reference app sizes a left-aligned box from the image height (a 1024x768
    // photo and its 768x1024 rotation draw widths in the ratio 88 : 118 px, the
    // height ratio, not the shorter-side ratio). Centre and Right boxes are not
    // measured and keep the longer side.
    let left = text.align() == TextAlign::Left;
    let basis = if left { height } else { width.max(height) };
    let px = (text.size() / 360.0 * basis as f32).max(1.0);
    let mut layout = Buffer::new(system, Metrics::new(px, px * LINE_SPACING));
    layout.set_wrap(system, Wrap::None);
    layout.set_size(system, None, None);
    let family = Family::Name(&resolution.used);
    let attrs = Attrs::new().family(family).weight(Weight(text.weight()));
    layout.set_text(system, text.text(), &attrs, Shaping::Advanced, None);

    let runs: Vec<_> = layout
        .layout_runs()
        .map(|run| (run.line_w, run.line_y, run.line_top + run.line_height))
        .collect();
    let block_w = runs.iter().map(|r| r.0).fold(0.0f32, f32::max);
    let block_h = runs.iter().map(|r| r.2).fold(0.0f32, f32::max);
    if block_w <= 0.0 || block_h <= 0.0 {
        return (resolution, None);
    }

    // A margin wide enough for the outline and the glyphs' own overhang.
    let outline_px = text.outline_width() * px;
    let margin = (outline_px.ceil() + px * 0.25).ceil();
    let layer_w = block_w + 2.0 * margin;
    let layer_h = block_h + 2.0 * margin;
    // A left-aligned box hangs from its anchor: the block starts at the anchor
    // in x, and the first baseline sits one em below the anchor in y. That is
    // the reference app's placement (baseline - anchor = 0.98 em on the
    // landscape photo, 1.02 em on its rotation; Andale Mono's ascender is
    // 0.907 em and does not fit). The other alignments pivot on the centre.
    let origin = if left {
        [margin, margin + runs.first().map_or(0.0, |r| r.1) - px]
    } else {
        [layer_w / 2.0, layer_h / 2.0]
    };
    let anchor = [
        text.position()[0] * width as f32,
        text.position()[1] * height as f32,
    ];

    // Rasterise only the part of the layer that can land on the photo, so a
    // huge box hanging off the frame never allocates its whole extent.
    let Some(window) = visible_window(
        [layer_w, layer_h],
        origin,
        anchor,
        text.rotation(),
        [width, height],
        outline_px.ceil() + 2.0,
    ) else {
        return (resolution, None);
    };
    (
        resolution,
        Some(Prepared {
            layout,
            runs,
            block_w,
            margin,
            window,
            origin,
            anchor,
            outline_px,
        }),
    )
}

fn draw_text(prepared: Prepared, text: &TextBox, fonts: &mut Fonts) -> RasterizedText {
    let Fonts { system, cache } = &mut *fonts;
    let Prepared {
        layout,
        runs,
        block_w,
        margin,
        window: [wx0, wy0, wx1, wy1],
        origin,
        anchor,
        outline_px,
    } = prepared;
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
    RasterizedText {
        width: ww as u32,
        height: wh as u32,
        fill,
        origin: [origin[0] - wx0 as f32, origin[1] - wy0 as f32],
        anchor,
        rotation: text.rotation(),
        fill_argb: text.fill(),
        outline_argb: text.outline(),
        outline_px,
    }
}

fn composite_rasterized(buf: &mut [u8], width: u32, height: u32, rasterized: RasterizedText) {
    let outline = outline_coverage(
        &rasterized.fill,
        rasterized.width,
        rasterized.height,
        rasterized.outline_px,
    );
    composite_text(
        buf,
        width,
        height,
        &TextLayer {
            width: rasterized.width,
            height: rasterized.height,
            fill: &rasterized.fill,
            outline: &outline,
            origin: rasterized.origin,
            anchor: rasterized.anchor,
            rotation: rasterized.rotation,
            fill_argb: rasterized.fill_argb,
            outline_argb: rasterized.outline_argb,
        },
    );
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

#[cfg(test)]
mod tests {
    use super::*;

    const UNKNOWN_FAMILY: &str = "Fotella Missing Family 4815162342";

    fn grey(width: u32, height: u32) -> Vec<u8> {
        let mut pixels = vec![96; (width * height * 4) as usize];
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
        pixels
    }

    fn box_for(family: &str) -> TextBox {
        TextBox::new("Portable text 123", family)
            .and_then(|text| text.with_size(48.0))
            .and_then(|text| text.with_position(0.5, 0.5))
            .and_then(|text| text.with_weight(700))
            .unwrap()
    }

    fn render_with(fonts: &mut Fonts, family: &str) -> (Vec<u8>, FontResolution) {
        let (width, height) = (240, 160);
        let mut pixels = grey(width, height);
        let original = pixels.clone();
        let (resolution, rasterized) =
            rasterize_text(pixels.len(), width, height, &box_for(family), fonts);
        composite_rasterized(
            &mut pixels,
            width,
            height,
            rasterized.expect("the portable sample must rasterise"),
        );
        assert_ne!(pixels, original, "the selected bundled face must draw");
        (pixels, resolution)
    }

    fn assert_embedded_face(db: &fontdb::Database, family: &str, weight: u16) {
        let id = db
            .query(&fontdb::Query {
                families: &[Family::Name(family)],
                weight: fontdb::Weight(weight),
                ..fontdb::Query::default()
            })
            .unwrap_or_else(|| panic!("missing bundled {family} weight {weight}"));
        assert!(
            matches!(db.face(id).unwrap().source, fontdb::Source::Binary(_)),
            "{family} weight {weight} resolved outside the embedded bytes"
        );
    }

    /// Ink bounding box (any channel more than 30 levels from the background)
    /// of `text` drawn on white, as `[x0, y0, x1, y1]`.
    fn ink_bbox(width: u32, height: u32, text: &TextBox) -> [u32; 4] {
        let mut pixels = vec![255u8; (width * height * 4) as usize];
        render_text(&mut pixels, width, height, text);
        let mut bbox = [u32::MAX, u32::MAX, 0, 0];
        for (i, px) in pixels.as_chunks::<4>().0.iter().enumerate() {
            if px[0] < 225 {
                let (x, y) = (i as u32 % width, i as u32 / width);
                bbox = [
                    bbox[0].min(x),
                    bbox[1].min(y),
                    bbox[2].max(x),
                    bbox[3].max(y),
                ];
            }
        }
        bbox
    }

    /// Ink bounding box of a left-aligned "PICASA" record drawn on white.
    fn picasa_left_ink(width: u32, height: u32) -> [u32; 4] {
        let text = TextBox::new("PICASA", "Andale Mono")
            .and_then(|t| t.with_size(12.0))
            .and_then(|t| t.with_position(0.500977, 0.501302))
            .and_then(|t| t.with_fill(0xFF00_0000))
            .and_then(|t| t.with_outline_width(0.0))
            .and_then(|t| t.with_align(TextAlign::Left))
            .unwrap();
        ink_bbox(width, height, &text)
    }

    fn assert_within(got: [u32; 4], reference: [u32; 4], tolerance: u32) {
        for (g, r) in got.iter().zip(&reference) {
            assert!(
                g.abs_diff(*r) <= tolerance,
                "ink box {got:?} is more than {tolerance} px from the reference {reference:?}"
            );
        }
    }

    // The reference boxes are the ink of the same record exported by the
    // reference app: a left-aligned box sized from the image height and hung
    // from its anchor (x 513.0, y 385.0 on the landscape photo; x 384.75,
    // y 513.33 on its 90 degree rotation).
    #[test]
    fn left_text_matches_the_reference_ink_box_on_a_landscape_photo() {
        assert_within(picasa_left_ink(1024, 768), [516, 393, 603, 409], 2);
    }

    #[test]
    fn left_text_sizes_from_the_height_not_the_shorter_side_on_a_portrait_photo() {
        let ink = picasa_left_ink(768, 1024);
        assert_within(ink, [389, 523, 506, 547], 2);
        // The shorter-side rule would give the landscape width (88 px) here.
        assert!(ink[2] - ink[0] >= 115, "ink width {}", ink[2] - ink[0]);
    }

    #[test]
    fn legacy_record_decodes_as_left_aligned_and_renders_height_scaled() {
        let record = "1;120;6;PICASA;Andale Mono;0.500977,0.501302,0.03333333,0.0;v1,4278190080,4278190080,128.0,1.0,0.0,0.0,400,0,49152;;";
        let decoded = TextBox::from_legacy_record(record).unwrap();
        assert_eq!(decoded.align(), TextAlign::Left);
        // Clear the default outline width so the ink box matches the unoutlined reference.
        let text = decoded.with_outline_width(0.0).unwrap();
        assert_within(ink_bbox(1024, 768, &text), [516, 393, 603, 409], 2);
        let portrait = ink_bbox(768, 1024, &text);
        assert_within(portrait, [389, 523, 506, 547], 2);
        assert!(
            portrait[2] - portrait[0] >= 115,
            "ink width {}",
            portrait[2] - portrait[0]
        );
    }

    #[test]
    fn bundled_assets_are_complete_and_selected_ahead_of_the_host() {
        assert_eq!(
            BUNDLED_FONTS.map(<[u8]>::len),
            [410_712, 414_456, 319_508, 307_996]
        );
        let license = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/fonts/liberation-2.1.5/LICENSE"
        ));
        assert!(license.contains("SIL OPEN FONT LICENSE Version 1.1"));

        let empty_host = Fonts::new(false);
        assert_eq!(empty_host.system.db().len(), 4);
        for (family, weight) in [
            (LIBERATION_SANS, 400),
            (LIBERATION_SANS, 700),
            (LIBERATION_MONO, 400),
            (LIBERATION_MONO, 700),
        ] {
            assert_embedded_face(empty_host.system.db(), family, weight);
        }

        let populated_host = Fonts::new(true);
        assert!(
            populated_host.system.db().len() > 4,
            "portability test requires a populated host font database"
        );
        for (family, weight) in [
            (LIBERATION_SANS, 400),
            (LIBERATION_SANS, 700),
            (LIBERATION_MONO, 400),
            (LIBERATION_MONO, 700),
        ] {
            assert_embedded_face(populated_host.system.db(), family, weight);
        }
    }

    #[test]
    fn portable_paths_ignore_host_fonts_and_system_fallback_order() {
        let mut empty_host = Fonts::new(false);
        let mut populated_host = Fonts::new(true);
        assert!(
            populated_host.system.db().len() > empty_host.system.db().len(),
            "portability test requires host fonts and must not be skipped"
        );

        for (requested, used, substituted) in [
            ("Arial", LIBERATION_SANS, false),
            ("Liberation Sans", LIBERATION_SANS, false),
            ("Andale Mono", LIBERATION_MONO, false),
            (UNKNOWN_FAMILY, LIBERATION_SANS, true),
        ] {
            let (without_host, empty_resolution) = render_with(&mut empty_host, requested);
            let (with_host, host_resolution) = render_with(&mut populated_host, requested);
            assert_eq!(
                empty_resolution, host_resolution,
                "resolution for {requested}"
            );
            assert_eq!(host_resolution.requested, requested);
            assert_eq!(host_resolution.used, used);
            assert_eq!(host_resolution.substituted, substituted);
            assert_eq!(
                without_host, with_host,
                "host fonts changed pixels for {requested}"
            );
        }
    }
}
