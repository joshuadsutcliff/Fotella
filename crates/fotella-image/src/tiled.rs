//! Tiled storage for the float core.
//!
//! [`TiledImage`] holds the same logical pixels as a [`LinearImage`]: straight
//! linear-light Rec.709 RGBA `f32`, row-major in display order. The storage is
//! a grid of square tiles of a fixed interior edge rather than one contiguous
//! `Vec`. The logical format is identical whichever storage a frame uses, so a
//! kernel sees the same pixels; the difference is that a kernel reads a tile at
//! a time through a typed view and may not assume the whole frame is one
//! contiguous slice.
//!
//! Why tiles exist: a full-resolution export of a hundred-megapixel frame is
//! 1.6 GiB of working pixels, past any sane budget. Tiling bounds the resident
//! working set to a few tiles while a pass streams across the frame. For a
//! multi-pass stack the intermediate frame between passes spills to a temporary
//! file (see [`TileSpill`]) so it is not retained full-frame in RAM.
//!
//! Halo: a neighbourhood kernel (for example [`crate::float::effects::sharpen`],
//! which reads one pixel on each side) needs the ring of pixels just outside a
//! tile. The store carries a declared `halo` and hands a kernel a view padded
//! by that halo, filling the outside-the-frame ring by clamping to the edge
//! pixel, which is exactly what the whole-frame kernel does at the image border.
//! A kernel declaring halo `r` and looping per tile therefore produces the same
//! result as the contiguous kernel.
//!
//! Typed views keep byte kernels and float kernels apart the same way
//! [`LinearImage`] does: a [`TileView`] is `&[[f32; 4]]` of linear pixels with
//! geometry, and there is no byte view, so a byte kernel cannot be handed one.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use fotella_core::{MemoryGovernor, MemoryKind, MemoryLease};

use crate::float::geometry::{straighten_size_with, straighten_zoom, QuarterTurn};
use crate::linear::{LinearImage, LinearImageError};
use crate::ops::{
    lerp3, luminance, retouch_adapt_offset, retouch_ring_width, smoothstep, splitmix64,
    srgb_to_linear, TextLayer, RETOUCH_MIN_FEATHER,
};

/// Default interior tile edge in pixels. A 2560 x 2560 RGBA `f32` tile is
/// 104,857,600 bytes, the tile working-set figure the increment 7 budget review
/// used. Chosen so a 100-megapixel export needs only a handful of resident tiles.
pub const DEFAULT_TILE_EDGE: u32 = 2560;

/// Default halo in pixels when a caller does not need a wider blur window.
pub const DEFAULT_TILE_HALO: u32 = 16;

/// Bytes in one RGBA `f32` pixel.
const PIXEL_BYTES: u64 = 16;

/// Why a tiled operation refused its input.
#[derive(Debug, thiserror::Error)]
pub enum TiledImageError {
    /// A dimension, tile edge or halo was zero, or the halo was not smaller
    /// than the tile edge (a halo at least the tile edge would need more than
    /// the four neighbour tiles this store gathers from).
    #[error("invalid tile geometry: {width}x{height}, edge {edge}, halo {halo}")]
    Geometry {
        /// Frame width.
        width: u32,
        /// Frame height.
        height: u32,
        /// Interior tile edge.
        edge: u32,
        /// Declared halo.
        halo: u32,
    },

    /// A byte or element count overflowed `u64` or `usize`.
    #[error("tile arithmetic overflowed: {context}")]
    Overflow {
        /// What was being computed.
        context: &'static str,
    },

    /// The backing spill file could not be created, written or read.
    #[error("tile spill io: {context}: {source}")]
    Spill {
        /// What the store was doing.
        context: &'static str,
        /// The underlying filesystem error.
        source: std::io::Error,
    },

    /// A [`LinearImage`] rejected pixels produced by a tiled pass.
    #[error(transparent)]
    Linear(#[from] LinearImageError),

    /// The memory governor refused a tile lease.
    #[error(transparent)]
    Memory(#[from] fotella_core::MemoryError),

    /// A source's colour conversion refused a tile's samples.
    #[error(transparent)]
    Colour(#[from] crate::colour::ColourError),
}

/// Where a tiled frame's pixels live.
enum Storage {
    /// All tiles resident in memory, tile-major.
    Memory(Vec<[f32; 4]>),
    /// Tiles on a temporary file, read one at a time. Multi-pass intermediates
    /// use this so the frame is not retained full-frame in RAM.
    Spilled(TileSpill),
}

/// A temporary file holding a frame's tiles, removed on drop.
///
/// The plan calls for intermediates to "spill to a temporary mapped file". This
/// uses an ordinary temporary file read and written a tile at a time rather than
/// an `mmap`: the access pattern is one whole tile per step, so a mapping buys
/// nothing over a positioned read, and staying in `std` avoids a new dependency
/// and the signal-safety surface a SIGBUS-on-truncate mapping carries. The
/// budget property the plan wants, that the intermediate is not resident
/// full-frame, holds either way.
struct TileSpill {
    file: File,
    path: PathBuf,
    tile_elems: usize,
}

impl Drop for TileSpill {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

static SPILL_COUNTER: AtomicU64 = AtomicU64::new(0);

fn spill_path() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let n = SPILL_COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "fotella-tiles-{}-{nanos}-{n}.spill",
        std::process::id()
    ))
}

/// A producer of a working-space frame one tile at a time: a RAW develop, a
/// decoded sRGB buffer, or a synthetic pattern. The executor builds a
/// [`TiledImage`] from one through [`TiledImage::from_source`], which leases
/// [`TileSource::scratch_bytes`] before the first [`TileSource::fill_tile`], so
/// a source allocates its scratch lazily on that first call and never before
/// its lease exists.
pub trait TileSource {
    /// Output width and height in pixels.
    fn dimensions(&self) -> (u32, u32);

    /// Bytes of scratch the source allocates while it fills tiles of `edge`.
    fn scratch_bytes(&self, edge: u32) -> Result<u64, TiledImageError>;

    /// Write the interior of tile `(tx, ty)` into `tile` (`edge * edge`,
    /// row-major). Pixels outside the interior are already zero.
    fn fill_tile(
        &mut self,
        edge: u32,
        tx: u32,
        ty: u32,
        interior_w: usize,
        interior_h: usize,
        tile: &mut [[f32; 4]],
    ) -> Result<(), TiledImageError>;
}

/// A [`TileSource`] that evaluates a pure function of the pixel position.
pub struct FnTileSource<F> {
    width: u32,
    height: u32,
    pixel: F,
}

impl<F: FnMut(u32, u32) -> [f32; 4]> FnTileSource<F> {
    /// A `width` by `height` frame whose pixel at `(x, y)` is `pixel(x, y)`.
    pub fn new(width: u32, height: u32, pixel: F) -> Self {
        Self {
            width,
            height,
            pixel,
        }
    }
}

impl<F: FnMut(u32, u32) -> [f32; 4]> TileSource for FnTileSource<F> {
    fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn scratch_bytes(&self, _edge: u32) -> Result<u64, TiledImageError> {
        Ok(0)
    }

    fn fill_tile(
        &mut self,
        edge: u32,
        tx: u32,
        ty: u32,
        interior_w: usize,
        interior_h: usize,
        tile: &mut [[f32; 4]],
    ) -> Result<(), TiledImageError> {
        let (x0, y0) = (tx * edge, ty * edge);
        for row in 0..interior_h {
            for col in 0..interior_w {
                tile[row * edge as usize + col] = (self.pixel)(x0 + col as u32, y0 + row as u32);
            }
        }
        Ok(())
    }
}

/// A [`TileSource`] over a decoded sRGB RGBA8 frame. Each tile's rows go
/// through [`LinearImage::from_srgb8`], the same conversion the contiguous
/// path uses, so a tiled render of this source matches one of
/// `LinearImage::from_srgb8` over the whole frame.
pub struct Srgb8TileSource<'a> {
    width: u32,
    height: u32,
    rgba: &'a [u8],
}

impl<'a> Srgb8TileSource<'a> {
    /// A `width` by `height` frame over `rgba` (`width * height * 4` bytes).
    pub fn new(width: u32, height: u32, rgba: &'a [u8]) -> Result<Self, TiledImageError> {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or(TiledImageError::Overflow {
                context: "sRGB8 source length",
            })?;
        if expected != rgba.len() || width == 0 || height == 0 {
            return Err(TiledImageError::Linear(
                LinearImageError::DimensionMismatch {
                    width,
                    height,
                    expected,
                    actual: rgba.len(),
                },
            ));
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }
}

impl TileSource for Srgb8TileSource<'_> {
    fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// One tile's RGBA8 slab and its converted float pixels.
    fn scratch_bytes(&self, edge: u32) -> Result<u64, TiledImageError> {
        Ok(u64::from(edge) * u64::from(edge) * (4 + PIXEL_BYTES))
    }

    fn fill_tile(
        &mut self,
        edge: u32,
        tx: u32,
        ty: u32,
        interior_w: usize,
        interior_h: usize,
        tile: &mut [[f32; 4]],
    ) -> Result<(), TiledImageError> {
        let (w, e) = (self.width as usize, edge as usize);
        let (x0, y0) = (tx as usize * e, ty as usize * e);
        let mut slab = Vec::with_capacity(interior_w * interior_h * 4);
        for row in 0..interior_h {
            let start = ((y0 + row) * w + x0) * 4;
            slab.extend_from_slice(&self.rgba[start..start + interior_w * 4]);
        }
        let linear = LinearImage::from_srgb8(interior_w as u32, interior_h as u32, &slab)?;
        for row in 0..interior_h {
            tile[row * e..row * e + interior_w]
                .copy_from_slice(&linear.pixels()[row * interior_w..(row + 1) * interior_w]);
        }
        Ok(())
    }
}

/// Bytes of one RGBA `f32` tile of interior edge `edge`.
pub fn tile_bytes(edge: u32) -> u64 {
    u64::from(edge) * u64::from(edge) * PIXEL_BYTES
}

/// Tile edges the planner tries, largest first. Each is a multiple of 16, so
/// a 16-row JPEG MCU band never straddles a tile row.
pub const TILE_EDGE_CANDIDATES: [u32; 10] = [2560, 2048, 1536, 1280, 1024, 768, 512, 384, 256, 128];

/// Peak-live lease schedule of every tiled pass, stated beside the leases the
/// passes take so the planner and the kernels read one formula.
///
/// Each function returns the bytes a pass leases on top of its input frame's
/// own lease while the pass runs, for a spilled input and output. The input
/// frame's one-tile lease is the caller's to add. These figures are what
/// [`MemoryGovernor::snapshot`] reports as `peak_bytes`, not an estimate: the
/// `increment7_tiled` schedule test renders each pass and compares.
pub mod schedule {
    use super::{tile_bytes, PIXEL_BYTES};

    /// Scratch of [`super::sharpen_to_tiled`]: a padded tile with a one-pixel
    /// halo, a source tile, and `edge * (edge + 2)` horizontal `[f64; 3]` rows.
    pub fn sharpen_scratch_bytes(edge: u32) -> u64 {
        let e = u64::from(edge);
        ((e + 2) * (e + 2) + e * e) * PIXEL_BYTES + e * (e + 2) * 24
    }

    /// Scratch of [`super::pixelate_tiled`] at `halo` (the block side): a
    /// padded tile and a source tile.
    pub fn pixelate_scratch_bytes(edge: u32, halo: u32) -> u64 {
        let (e, p) = (u64::from(edge), u64::from(edge) + 2 * u64::from(halo));
        (p * p + e * e) * PIXEL_BYTES
    }

    /// A Sobel style pass (Neon, Comic Book) over a spilled frame: a one-pixel
    /// padded tile and a source tile, plus the output tile.
    pub fn sobel_style(edge: u32, amount: f32) -> u64 {
        if amount == 0.0 {
            return copy(edge);
        }
        pixelate_scratch_bytes(edge, 1) + tile_bytes(edge)
    }

    /// A blurred-blend look (Soften, Orton, HDR, Holga) with a box blur of
    /// `radius`: the blurred frame, a sharp tile and the in-place scratch, as
    /// for soft focus; `prepared` when the blur reads a prepared copy of the frame.
    pub fn blur_look(edge: u32, amount: f32, radius: u32, prepared: bool) -> u64 {
        if amount == 0.0 {
            return copy(edge);
        }
        let blur = box_blur_three_pass(edge, radius);
        if prepared {
            // As for glow: the prepared frame stays leased through the blur.
            (tile_bytes(edge) + blur).max(3 * tile_bytes(edge))
        } else {
            blur.max(3 * tile_bytes(edge))
        }
    }

    /// Focal Zoom on a `width` by `height` frame: a padded tile at the zoom
    /// reach and a source tile, plus the output tile.
    pub fn focal_zoom(edge: u32, amount: f32, width: u32, height: u32) -> u64 {
        if amount == 0.0 {
            return copy(edge);
        }
        pixelate_scratch_bytes(edge, crate::looks::zoom_reach(width, height, amount))
            + tile_bytes(edge)
    }

    /// Pencil Sketch on a `width` by `height` frame: the inverse plane stays
    /// leased while the three box passes run over it, as for glow.
    pub fn pencil_sketch(edge: u32, amount: f32, width: u32, height: u32) -> u64 {
        if amount == 0.0 {
            return copy(edge);
        }
        let blur = box_blur_three_pass(edge, crate::ops::sketch_radius(width, height));
        (tile_bytes(edge) + blur).max(3 * tile_bytes(edge))
    }

    /// Scratch of one [`super::box_blur_one_pass_tiled`] pass of `radius`: a
    /// padded tile, a source tile and `edge * (edge + 2 * radius)` `[f32; 3]`
    /// horizontal sums.
    pub fn box_blur_scratch_bytes(edge: u32, radius: u32) -> u64 {
        if radius == 0 {
            return 0;
        }
        let (e, r) = (u64::from(edge), u64::from(radius));
        let padded = e + 2 * r;
        (padded * padded + e * e) * PIXEL_BYTES + e * padded * 12
    }

    /// Scratch of [`super::straighten_tiled`]: one source tile plus a right
    /// column, a bottom row and a corner pixel from its neighbours.
    pub fn straighten_scratch_bytes(edge: u32) -> u64 {
        let e = u64::from(edge);
        (e * e + 2 * e + 1) * PIXEL_BYTES
    }

    /// Box radius of soft focus on a `width` by `height` frame.
    pub fn soft_focus_radius(width: u32, height: u32) -> u32 {
        ((0.02 * width.max(height) as f64).round() as u32).max(1)
    }

    /// Box radius of glow at `radius` on a `width` by `height` frame.
    pub fn glow_radius(radius: f32, width: u32, height: u32) -> u32 {
        let pixels = (1.0 + 24.0 * radius as f64) * width.max(height) as f64 / 1024.0;
        (pixels.round() as u32).max(1)
    }

    /// Pixelate at `fraction` of the long side of a `width` by `height` frame.
    pub fn pixelate(edge: u32, fraction: f32, width: u32, height: u32) -> u64 {
        let block = crate::ops::pixelate_block(fraction, width, height);
        if fraction == 0.0 || block <= 1 {
            return copy(edge);
        }
        pixelate_scratch_bytes(edge, block) + tile_bytes(edge)
    }

    /// Scratch of [`super::frame_resample_tiled`]: a source tile and a square
    /// window of `window_side` source pixels.
    pub fn frame_scratch_bytes(edge: u32, window_side: u32) -> u64 {
        let (e, s) = (u64::from(edge), u64::from(window_side));
        (e * e + s * s) * PIXEL_BYTES
    }

    /// A frame effect that rescales the photo: the scratch above plus the new
    /// frame's output tile.
    pub fn frame_resample(edge: u32, window_side: u32) -> u64 {
        frame_scratch_bytes(edge, window_side) + tile_bytes(edge)
    }

    /// A pass that writes a new frame with no scratch (a zero-amount copy).
    pub fn copy(edge: u32) -> u64 {
        tile_bytes(edge)
    }

    /// Quarter turn or crop: one source tile scratch and the output tile.
    pub fn rotate_or_crop(edge: u32) -> u64 {
        2 * tile_bytes(edge)
    }

    /// Straighten by `deg`.
    pub fn straighten(edge: u32, deg: f32) -> u64 {
        if deg == 0.0 {
            return copy(edge);
        }
        straighten_scratch_bytes(edge) + tile_bytes(edge)
    }

    /// Sharpen by `amount`.
    pub fn sharpen(edge: u32, amount: f32) -> u64 {
        if amount == 0.0 {
            return copy(edge);
        }
        sharpen_scratch_bytes(edge) + tile_bytes(edge)
    }

    /// Three box passes: while the second and third passes build, the
    /// previous pass, the scratch and the new pass are all leased.
    pub fn box_blur_three_pass(edge: u32, radius: u32) -> u64 {
        2 * tile_bytes(edge) + box_blur_scratch_bytes(edge, radius)
    }

    /// Soft focus on a `width` by `height` frame.
    pub fn soft_focus(edge: u32, amount: f32, width: u32, height: u32) -> u64 {
        if amount == 0.0 {
            return copy(edge);
        }
        let blur = box_blur_three_pass(edge, soft_focus_radius(width, height));
        // The blend: the blurred frame, a sharp tile and the in-place scratch.
        blur.max(3 * tile_bytes(edge))
    }

    /// Half-resolution planes of the Picasa-parity soft focus blur on a
    /// `width` by `height` frame.
    pub fn soft_focus_parity_plane_bytes(width: u32, height: u32) -> u64 {
        crate::ops::SoftFocusParityBlur::bytes(width, height)
    }

    /// Picasa-parity soft focus (render version 5), in place: the blur planes
    /// and one scratch tile.
    pub fn soft_focus_parity(edge: u32, amount: f32, width: u32, height: u32) -> u64 {
        if amount == 0.0 {
            return 0;
        }
        soft_focus_parity_plane_bytes(width, height) + in_place(edge)
    }

    /// Glow on a `width` by `height` frame: the bright-pass frame stays
    /// leased while the three box passes run over it.
    pub fn glow(edge: u32, intensity: f32, radius: f32, width: u32, height: u32) -> u64 {
        if intensity == 0.0 {
            return copy(edge);
        }
        let blur = box_blur_three_pass(edge, glow_radius(radius, width, height));
        (tile_bytes(edge) + blur).max(3 * tile_bytes(edge))
    }

    /// An in-place pass over a spilled frame: one scratch tile.
    pub fn in_place(edge: u32) -> u64 {
        tile_bytes(edge)
    }

    /// An in-place pixel-local pass: the scratch tile plus the copy of the
    /// tile's interior rows the contiguous kernel runs on.
    pub fn pixel_local(edge: u32, height: u32) -> u64 {
        let rows = u64::from(height.min(edge));
        in_place(edge) + rows * u64::from(edge) * PIXEL_BYTES
    }

    /// One retouch patch whose frozen source box is `frozen_bytes`: the box
    /// stays leased while a source tile fills it and while the in-place pass
    /// writes the target.
    pub fn retouch_patch(edge: u32, frozen_bytes: Option<u64>) -> u64 {
        match frozen_bytes {
            None => 0,
            Some(frozen) => frozen + tile_bytes(edge),
        }
    }

    /// [`super::linear_from_source`]: the frame plus the source scratch and
    /// one tile while it fills.
    pub fn linear_build(edge: u32, width: u32, height: u32, source_scratch: u64) -> u64 {
        super::linear_bytes(width, height) + source_scratch + tile_bytes(edge)
    }

    /// [`super::proxy_from_source`] for a `width` by `height` proxy: the
    /// accumulators with the source scratch and one tile, then the
    /// accumulators with the finished proxy.
    pub fn proxy_build(edge: u32, width: u32, height: u32, source_scratch: u64) -> u64 {
        let px = u64::from(width) * u64::from(height);
        let sums = px * super::PROXY_SUM_BYTES;
        (sums + source_scratch + tile_bytes(edge)).max(sums + px * PIXEL_BYTES)
    }

    /// The text masks while they are built, `build_bytes`, then the two masks
    /// that remain, `kept_bytes`, beside the in-place scratch tile.
    pub fn text(edge: u32, masks: Option<(u64, u64)>) -> u64 {
        match masks {
            None => 0,
            Some((build_bytes, kept_bytes)) => build_bytes.max(kept_bytes + in_place(edge)),
        }
    }
}

/// The frozen source box of a retouch patch on a `width` by `height` frame,
/// or `None` when the patch does nothing. Shared by the tiled and contiguous
/// retouch kernels' leases and by the planner.
pub fn retouch_frozen_size(
    width: u32,
    height: u32,
    target: [f64; 2],
    source: [f64; 2],
    radius: f64,
    opacity: f32,
) -> Option<(usize, usize)> {
    if radius <= 0.0 || opacity <= 0.0 {
        return None;
    }
    let (w, h) = (i64::from(width), i64::from(height));
    let span = |c: f64, len: i64| {
        let lo = ((c - radius - 0.5).floor() as i64).max(0);
        let hi = ((c + radius - 0.5).ceil() as i64).min(len - 1);
        (lo, hi)
    };
    let (tx0, tx1) = span(target[0], w);
    let (ty0, ty1) = span(target[1], h);
    if tx0 > tx1 || ty0 > ty1 {
        return None;
    }
    let reach = |c: f64, len: i64| {
        let lo = ((c - radius - 2.0).floor() as i64).max(0);
        let hi = ((c + radius + 2.0).ceil() as i64).min(len - 1);
        (lo, hi)
    };
    let (sx0, sx1) = reach(source[0], w);
    let (sy0, sy1) = reach(source[1], h);
    Some((
        (sx1 - sx0 + 1).max(0) as usize,
        (sy1 - sy0 + 1).max(0) as usize,
    ))
}

/// A frame stored as a grid of square tiles, logically equal to a
/// [`LinearImage`] of the same dimensions.
pub struct TiledImage {
    width: u32,
    height: u32,
    edge: u32,
    halo: u32,
    tiles_x: u32,
    tiles_y: u32,
    storage: Storage,
    lease: MemoryLease,
}

impl std::fmt::Debug for TiledImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TiledImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("edge", &self.edge)
            .field("halo", &self.halo)
            .field("tiles_x", &self.tiles_x)
            .field("tiles_y", &self.tiles_y)
            .field("spilled", &matches!(self.storage, Storage::Spilled(_)))
            .field("leased_bytes", &self.lease.bytes())
            .finish()
    }
}

/// Validate geometry and return `(tiles_x, tiles_y, tile_elems)`.
fn checked_geometry(
    width: u32,
    height: u32,
    edge: u32,
    halo: u32,
) -> Result<(u32, u32, usize), TiledImageError> {
    if width == 0 || height == 0 || edge == 0 || halo == 0 || halo >= edge {
        return Err(TiledImageError::Geometry {
            width,
            height,
            edge,
            halo,
        });
    }
    let tiles_x = width.div_ceil(edge);
    let tiles_y = height.div_ceil(edge);
    // One tile stores its full interior edge even on the frame border, so every
    // tile is the same size and tile addressing is a plain multiply.
    let tile_elems =
        (edge as usize)
            .checked_mul(edge as usize)
            .ok_or(TiledImageError::Overflow {
                context: "tile element count",
            })?;
    Ok((tiles_x, tiles_y, tile_elems))
}

impl TiledImage {
    /// Frame width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Frame height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Interior tile edge in pixels.
    pub fn tile_edge(&self) -> u32 {
        self.edge
    }

    /// Declared halo in pixels.
    pub fn halo(&self) -> u32 {
        self.halo
    }

    /// Tiles across and down.
    pub fn tile_grid(&self) -> (u32, u32) {
        (self.tiles_x, self.tiles_y)
    }

    /// Whether the frame is held on a spill file rather than in memory.
    pub fn is_spilled(&self) -> bool {
        matches!(self.storage, Storage::Spilled(_))
    }

    /// Resident pixel bytes owned by this frame right now: the full frame when
    /// memory-backed, and only the bytes of a single tile when spilled (the
    /// spill holds the rest on disk). This is the figure the memory governor
    /// leases against.
    pub fn resident_bytes(&self) -> u64 {
        let tile = (self.edge as u64) * (self.edge as u64) * PIXEL_BYTES;
        match &self.storage {
            Storage::Memory(_) => (self.tiles_x as u64) * (self.tiles_y as u64) * tile,
            Storage::Spilled(_) => tile,
        }
    }

    /// Interior width and height of tile `(tx, ty)`. Border tiles on the right
    /// and bottom edges may be smaller than `self.edge`.
    pub fn tile_interior_size(&self, tx: u32, ty: u32) -> (usize, usize) {
        let edge = self.edge as usize;
        let w = self.width as usize;
        let h = self.height as usize;
        let x0 = (tx as usize * edge).min(w);
        let y0 = (ty as usize * edge).min(h);
        let x1 = ((tx as usize + 1) * edge).min(w);
        let y1 = ((ty as usize + 1) * edge).min(h);
        (x1 - x0, y1 - y0)
    }

    /// Read one tile's `edge * edge` buffer into `out` and return its valid
    /// `(interior_w, interior_h)` dimensions.
    pub fn read_tile_into(
        &self,
        tx: u32,
        ty: u32,
        out: &mut [[f32; 4]],
    ) -> Result<(usize, usize), TiledImageError> {
        self.read_tile(tx, ty, out)?;
        Ok(self.tile_interior_size(tx, ty))
    }

    /// Build a tiled frame from `source`. The source's scratch lease is taken
    /// first and held while every tile is filled; the frame's own tile lease
    /// is taken by [`Self::from_fn`] before its buffer is allocated.
    pub fn from_source(
        source: &mut dyn TileSource,
        edge: u32,
        halo: u32,
        spill: bool,
        governor: &MemoryGovernor,
    ) -> Result<Self, TiledImageError> {
        let (width, height) = source.dimensions();
        checked_geometry(width, height, edge, halo)?;
        let scratch = source.scratch_bytes(edge)?;
        let _scratch_lease = governor.try_acquire(MemoryKind::CpuScratch, scratch)?;
        Self::from_fn(
            width,
            height,
            edge,
            halo,
            spill,
            governor,
            |tx, ty, interior_w, interior_h, tile| {
                source.fill_tile(edge, tx, ty, interior_w, interior_h, tile)
            },
        )
    }

    /// Tile the pixels of `image`, holding every tile in memory. The full
    /// tiled buffer is leased as [`MemoryKind::CpuPixels`] before it is
    /// allocated.
    pub fn from_linear(
        image: &LinearImage,
        edge: u32,
        halo: u32,
        governor: &MemoryGovernor,
    ) -> Result<Self, TiledImageError> {
        Self::copy_linear(image, edge, halo, false, governor)
    }

    /// Build a spilled frame by writing `image`'s tiles to a temporary file and
    /// keeping only one tile resident at a time. The tile lease is taken
    /// before the tile buffer is allocated.
    pub fn spill_from_linear(
        image: &LinearImage,
        edge: u32,
        halo: u32,
        governor: &MemoryGovernor,
    ) -> Result<Self, TiledImageError> {
        Self::copy_linear(image, edge, halo, true, governor)
    }

    fn copy_linear(
        image: &LinearImage,
        edge: u32,
        halo: u32,
        spill: bool,
        governor: &MemoryGovernor,
    ) -> Result<Self, TiledImageError> {
        let src = image.pixels();
        let w = image.width() as usize;
        let edge_us = edge as usize;
        Self::from_fn(
            image.width(),
            image.height(),
            edge,
            halo,
            spill,
            governor,
            |tx, ty, interior_w, interior_h, tile| {
                let x0 = tx as usize * edge_us;
                let y0 = ty as usize * edge_us;
                for row in 0..interior_h {
                    let src_start = (y0 + row) * w + x0;
                    let dst_start = row * edge_us;
                    tile[dst_start..dst_start + interior_w]
                        .copy_from_slice(&src[src_start..src_start + interior_w]);
                }
                Ok(())
            },
        )
    }

    /// Build a spilled frame by generating each tile in place through `fill_tile`
    /// and streaming it to a temporary spill file. When `governor` is supplied,
    /// the single-tile [`MemoryKind::SharedOrMapped`] lease is acquired before
    /// the tile buffer is allocated and remains attached to the returned
    /// [`TiledImage`].
    pub fn spill_from_fn<F>(
        width: u32,
        height: u32,
        edge: u32,
        halo: u32,
        governor: &MemoryGovernor,
        mut fill_tile: F,
    ) -> Result<Self, TiledImageError>
    where
        F: FnMut(u32, u32, usize, usize, &mut [[f32; 4]]) -> Result<(), TiledImageError>,
    {
        let (tiles_x, tiles_y, tile_elems) = checked_geometry(width, height, edge, halo)?;
        let tile_bytes = (tile_elems as u64) * PIXEL_BYTES;
        let lease = governor.try_acquire(MemoryKind::SharedOrMapped, tile_bytes)?;
        let path = spill_path();
        let file = File::options()
            .create_new(true)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|source| TiledImageError::Spill {
                context: "create spill file",
                source,
            })?;
        // The cleanup owner exists from the moment the file does, so every
        // later error path removes the file when `spill` drops. Tiles are
        // written through the owner's own handle.
        let spill = TileSpill {
            file,
            path,
            tile_elems,
        };
        let (w, h) = (width as usize, height as usize);
        let edge_us = edge as usize;
        let mut tile = vec![[0.0f32; 4]; tile_elems];
        for ty in 0..tiles_y {
            let y0 = ty as usize * edge_us;
            let interior_h = (y0 + edge_us).min(h) - y0;
            for tx in 0..tiles_x {
                let x0 = tx as usize * edge_us;
                let interior_w = (x0 + edge_us).min(w) - x0;
                if interior_w < edge_us || interior_h < edge_us {
                    tile.fill([0.0; 4]);
                }
                fill_tile(tx, ty, interior_w, interior_h, &mut tile)?;
                write_tile(&spill.file, &tile).map_err(|source| TiledImageError::Spill {
                    context: "write spill tile",
                    source,
                })?;
            }
        }
        (&spill.file)
            .flush()
            .map_err(|source| TiledImageError::Spill {
                context: "flush spill file",
                source,
            })?;
        Ok(Self {
            width,
            height,
            edge,
            halo,
            tiles_x,
            tiles_y,
            storage: Storage::Spilled(spill),
            lease,
        })
    }

    /// Build a tiled frame (spilled when `spill` is true, memory-backed when
    /// false) by calling `fill_tile(tx, ty, interior_w, interior_h, tile)` for
    /// each tile in grid order.
    pub fn from_fn<F>(
        width: u32,
        height: u32,
        edge: u32,
        halo: u32,
        spill: bool,
        governor: &MemoryGovernor,
        mut fill_tile: F,
    ) -> Result<Self, TiledImageError>
    where
        F: FnMut(u32, u32, usize, usize, &mut [[f32; 4]]) -> Result<(), TiledImageError>,
    {
        if spill {
            return Self::spill_from_fn(width, height, edge, halo, governor, fill_tile);
        }
        let (tiles_x, tiles_y, tile_elems) = checked_geometry(width, height, edge, halo)?;
        let total = (tiles_x as usize)
            .checked_mul(tiles_y as usize)
            .and_then(|tiles| tiles.checked_mul(tile_elems))
            .ok_or(TiledImageError::Overflow {
                context: "memory tile buffer length",
            })?;
        let total_bytes = (total as u64) * PIXEL_BYTES;
        let lease = governor.try_acquire(MemoryKind::CpuPixels, total_bytes)?;
        let mut buffer = vec![[0.0f32; 4]; total];
        let (w, h) = (width as usize, height as usize);
        let edge_us = edge as usize;
        for ty in 0..tiles_y {
            let y0 = ty as usize * edge_us;
            let interior_h = (y0 + edge_us).min(h) - y0;
            for tx in 0..tiles_x {
                let x0 = tx as usize * edge_us;
                let interior_w = (x0 + edge_us).min(w) - x0;
                let tile_index = ty as usize * tiles_x as usize + tx as usize;
                let base = tile_index * tile_elems;
                fill_tile(
                    tx,
                    ty,
                    interior_w,
                    interior_h,
                    &mut buffer[base..base + tile_elems],
                )?;
            }
        }
        Ok(Self {
            width,
            height,
            edge,
            halo,
            tiles_x,
            tiles_y,
            storage: Storage::Memory(buffer),
            lease,
        })
    }

    /// Apply a pixel-local or coordinate-local pass across every tile in place.
    /// When the frame is spilled, only one scratch tile buffer is leased and
    /// each tile is read, transformed, and written back to its existing slot in
    /// the spill file.
    pub fn map_tiles_in_place<F>(
        &mut self,
        governor: &MemoryGovernor,
        mut f: F,
    ) -> Result<(), TiledImageError>
    where
        F: FnMut(u32, u32, usize, usize, &mut [[f32; 4]]) -> Result<(), TiledImageError>,
    {
        let (w, h) = (self.width as usize, self.height as usize);
        let edge_us = self.edge as usize;
        let tile_elems = edge_us * edge_us;
        match &mut self.storage {
            Storage::Memory(buffer) => {
                for ty in 0..self.tiles_y {
                    let y0 = ty as usize * edge_us;
                    let interior_h = (y0 + edge_us).min(h) - y0;
                    for tx in 0..self.tiles_x {
                        let x0 = tx as usize * edge_us;
                        let interior_w = (x0 + edge_us).min(w) - x0;
                        let tile_index = ty as usize * self.tiles_x as usize + tx as usize;
                        let base = tile_index * tile_elems;
                        f(
                            tx,
                            ty,
                            interior_w,
                            interior_h,
                            &mut buffer[base..base + tile_elems],
                        )?;
                    }
                }
                Ok(())
            }
            Storage::Spilled(spill) => {
                let scratch_bytes = (tile_elems as u64) * PIXEL_BYTES;
                let _scratch_lease = governor.try_acquire(MemoryKind::CpuScratch, scratch_bytes)?;
                let mut tile = vec![[0.0f32; 4]; tile_elems];
                for ty in 0..self.tiles_y {
                    let y0 = ty as usize * edge_us;
                    let interior_h = (y0 + edge_us).min(h) - y0;
                    for tx in 0..self.tiles_x {
                        let x0 = tx as usize * edge_us;
                        let interior_w = (x0 + edge_us).min(w) - x0;
                        let tile_index = ty as usize * self.tiles_x as usize + tx as usize;
                        read_tile_at(spill, tile_index, &mut tile).map_err(|source| {
                            TiledImageError::Spill {
                                context: "read spill tile for in-place map",
                                source,
                            }
                        })?;
                        f(tx, ty, interior_w, interior_h, &mut tile)?;
                        write_tile_at(spill, tile_index, &tile).map_err(|source| {
                            TiledImageError::Spill {
                                context: "write spill tile for in-place map",
                                source,
                            }
                        })?;
                    }
                }
                spill
                    .file
                    .flush()
                    .map_err(|source| TiledImageError::Spill {
                        context: "flush spill file after in-place map",
                        source,
                    })?;
                Ok(())
            }
        }
    }

    /// Read one tile's interior into `out`, which must hold `edge * edge`
    /// elements. Pixels outside the frame (border tiles) read as zero.
    fn read_tile(&self, tx: u32, ty: u32, out: &mut [[f32; 4]]) -> Result<(), TiledImageError> {
        let tile_index = (ty as usize) * (self.tiles_x as usize) + (tx as usize);
        match &self.storage {
            Storage::Memory(buffer) => {
                let tile_elems = (self.edge as usize) * (self.edge as usize);
                let base = tile_index * tile_elems;
                out.copy_from_slice(&buffer[base..base + tile_elems]);
                Ok(())
            }
            Storage::Spilled(spill) => {
                read_tile_at(spill, tile_index, out).map_err(|source| TiledImageError::Spill {
                    context: "read spill tile",
                    source,
                })
            }
        }
    }

    /// Gather one tile's interior plus its declared halo into a padded buffer,
    /// clamping the ring outside the frame to the nearest edge pixel exactly as
    /// a whole-frame neighbourhood kernel clamps at the image border. The buffer
    /// is `(edge + 2*halo)` square, row-major, and its logical origin is the
    /// tile's top-left interior pixel minus `(halo, halo)`.
    fn gather_padded(
        &self,
        tx: u32,
        ty: u32,
        tile_scratch: &mut [[f32; 4]],
        padded: &mut [[f32; 4]],
    ) -> Result<(), TiledImageError> {
        self.gather_padded_with_halo(tx, ty, self.halo, tile_scratch, padded)
    }

    /// Gather one tile's interior plus an explicit `halo` into `padded`,
    /// reading each intersecting source tile once.
    fn gather_padded_with_halo(
        &self,
        tx: u32,
        ty: u32,
        halo: u32,
        tile_scratch: &mut [[f32; 4]],
        padded: &mut [[f32; 4]],
    ) -> Result<(), TiledImageError> {
        if halo == 0 {
            return Err(TiledImageError::Geometry {
                width: self.width,
                height: self.height,
                edge: self.edge,
                halo,
            });
        }
        let edge = self.edge as usize;
        let edge_i = self.edge as i64;
        let halo_i = halo as i64;
        let padded_edge = (self.edge + 2 * halo) as usize;
        let w = self.width as i64;
        let h = self.height as i64;
        let origin_x = tx as i64 * edge_i - halo_i;
        let origin_y = ty as i64 * edge_i - halo_i;

        // Clamped frame coordinate for each padded column and row. Both tables
        // are monotonically non-decreasing, so each intersecting tile (ntx, nty)
        // maps to a single contiguous range of `px` and `py`.
        let fx_table: Vec<usize> = (0..padded_edge)
            .map(|px| (origin_x + px as i64).clamp(0, w - 1) as usize)
            .collect();
        let fy_table: Vec<usize> = (0..padded_edge)
            .map(|py| (origin_y + py as i64).clamp(0, h - 1) as usize)
            .collect();

        let ntx_min = fx_table[0] / edge;
        let ntx_max = fx_table[padded_edge - 1] / edge;
        let nty_min = fy_table[0] / edge;
        let nty_max = fy_table[padded_edge - 1] / edge;

        let mut py_start = 0usize;
        for nty in nty_min..=nty_max {
            let mut py_end = py_start;
            while py_end < padded_edge && fy_table[py_end] / edge == nty {
                py_end += 1;
            }
            if py_start == py_end {
                continue;
            }
            let mut px_start = 0usize;
            for ntx in ntx_min..=ntx_max {
                let mut px_end = px_start;
                while px_end < padded_edge && fx_table[px_end] / edge == ntx {
                    px_end += 1;
                }
                if px_start == px_end {
                    continue;
                }
                self.read_tile(ntx as u32, nty as u32, tile_scratch)?;
                for (py, &fy) in fy_table.iter().enumerate().take(py_end).skip(py_start) {
                    let src_row_base = (fy % edge) * edge;
                    let dst_row_base = py * padded_edge;
                    for (px, &fx) in fx_table.iter().enumerate().take(px_end).skip(px_start) {
                        padded[dst_row_base + px] = tile_scratch[src_row_base + (fx % edge)];
                    }
                }
                px_start = px_end;
            }
            py_start = py_end;
        }
        Ok(())
    }

    /// Copy the frame back into a contiguous [`LinearImage`], dropping the tile
    /// padding and the border tiles' outside-the-frame remainder. The result
    /// is logically equal to the frame the tiles represent.
    ///
    /// Diagnostic only: the whole frame is allocated outside the governor.
    /// Tests and oracles use it; no production path may.
    pub fn to_linear_diagnostic(&self) -> Result<LinearImage, TiledImageError> {
        let (w, h) = (self.width as usize, self.height as usize);
        let edge = self.edge as usize;
        let mut pixels = vec![[0.0f32; 4]; w * h];
        let mut tile = vec![[0.0f32; 4]; edge * edge];
        for ty in 0..self.tiles_y {
            let y0 = ty as usize * edge;
            let interior_h = (y0 + edge).min(h) - y0;
            for tx in 0..self.tiles_x {
                let x0 = tx as usize * edge;
                let interior_w = (x0 + edge).min(w) - x0;
                self.read_tile(tx, ty, &mut tile)?;
                for row in 0..interior_h {
                    let fy = y0 + row;
                    let dst_start = fy * w + x0;
                    let src_start = row * edge;
                    pixels[dst_start..dst_start + interior_w]
                        .copy_from_slice(&tile[src_start..src_start + interior_w]);
                }
            }
        }
        Ok(LinearImage::from_linear_rgba(
            self.width,
            self.height,
            pixels,
        )?)
    }

    /// Read logical row `y` into `out[..width]`, touching only that row of
    /// each tile in the tile row. Streaming export reads the frame this way,
    /// so no tile or band buffer is needed beyond the one row.
    pub fn read_row(&self, y: u32, out: &mut [[f32; 4]]) -> Result<(), TiledImageError> {
        let (w, edge) = (self.width as usize, self.edge as usize);
        if y >= self.height || out.len() < w {
            return Err(TiledImageError::Geometry {
                width: self.width,
                height: self.height,
                edge: self.edge,
                halo: self.halo,
            });
        }
        let ty = (y / self.edge) as usize;
        let row = (y % self.edge) as usize;
        let tile_elems = edge * edge;
        for tx in 0..self.tiles_x as usize {
            let x0 = tx * edge;
            let interior_w = (x0 + edge).min(w) - x0;
            let start = (ty * self.tiles_x as usize + tx) * tile_elems + row * edge;
            let dst = &mut out[x0..x0 + interior_w];
            match &self.storage {
                Storage::Memory(buffer) => dst.copy_from_slice(&buffer[start..start + interior_w]),
                Storage::Spilled(spill) => {
                    read_elems_at(spill, start, dst).map_err(|source| TiledImageError::Spill {
                        context: "read spill row",
                        source,
                    })?
                }
            }
        }
        Ok(())
    }
}

/// A contiguous frame together with the lease that admitted its pixels. The
/// lease returns when the value drops.
pub struct LeasedImage {
    image: LinearImage,
    lease: MemoryLease,
}

impl std::fmt::Debug for LeasedImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LeasedImage")
            .field("width", &self.image.width())
            .field("height", &self.image.height())
            .field("leased_bytes", &self.lease.bytes())
            .finish()
    }
}

impl LeasedImage {
    /// Pair `image` with the lease taken before it was allocated.
    pub fn new(image: LinearImage, lease: MemoryLease) -> Self {
        Self { image, lease }
    }

    /// The pixels.
    pub fn image(&self) -> &LinearImage {
        &self.image
    }

    /// The pixels, mutably. Their length cannot change through this.
    pub fn image_mut(&mut self) -> &mut LinearImage {
        &mut self.image
    }

    /// Bytes held by the lease.
    pub fn leased_bytes(&self) -> u64 {
        self.lease.bytes()
    }

    /// Split into the image and its lease. The caller keeps the lease alive
    /// for as long as the image is.
    pub fn into_parts(self) -> (LinearImage, MemoryLease) {
        (self.image, self.lease)
    }
}

/// Bytes of a contiguous RGBA `f32` frame of `width` by `height`.
pub fn linear_bytes(width: u32, height: u32) -> u64 {
    u64::from(width) * u64::from(height) * PIXEL_BYTES
}

/// Build a contiguous frame from `source`, reading it in tiles of `edge`. The
/// frame's lease is taken before its pixels are allocated, and the source
/// scratch and tile leases are returned before this returns.
pub fn linear_from_source(
    source: &mut dyn TileSource,
    edge: u32,
    governor: &MemoryGovernor,
) -> Result<LeasedImage, TiledImageError> {
    let (width, height) = source.dimensions();
    let (tiles_x, tiles_y, tile_elems) = checked_geometry(width, height, edge, 1)?;
    let lease = governor.try_acquire(MemoryKind::CpuPixels, linear_bytes(width, height))?;
    let mut pixels = vec![[0.0f32; 4]; (width as usize) * (height as usize)];
    {
        let _scratch = governor.try_acquire(MemoryKind::CpuScratch, source.scratch_bytes(edge)?)?;
        let _tile_lease = governor.try_acquire(MemoryKind::CpuScratch, tile_bytes(edge))?;
        let mut tile = vec![[0.0f32; 4]; tile_elems];
        let (w, e) = (width as usize, edge as usize);
        for ty in 0..tiles_y {
            for tx in 0..tiles_x {
                let (x0, y0) = (tx as usize * e, ty as usize * e);
                let interior_w = (x0 + e).min(w) - x0;
                let interior_h = (y0 + e).min(height as usize) - y0;
                tile.fill([0.0; 4]);
                source.fill_tile(edge, tx, ty, interior_w, interior_h, &mut tile)?;
                for row in 0..interior_h {
                    let dst = (y0 + row) * w + x0;
                    pixels[dst..dst + interior_w]
                        .copy_from_slice(&tile[row * e..row * e + interior_w]);
                }
            }
        }
    }
    Ok(LeasedImage::new(
        LinearImage::from_linear_rgba(width, height, pixels)?,
        lease,
    ))
}

/// Box-average `source` into a `width` by `height` proxy, reading it in tiles
/// of `edge`. Every buffer is leased before it is allocated; see
/// [`schedule::proxy_build`] for the peak.
pub fn proxy_from_source(
    source: &mut dyn TileSource,
    edge: u32,
    width: u32,
    height: u32,
    governor: &MemoryGovernor,
) -> Result<LeasedImage, TiledImageError> {
    let (src_w, src_h) = source.dimensions();
    let (tiles_x, tiles_y, tile_elems) = checked_geometry(src_w, src_h, edge, 1)?;
    if width == 0 || height == 0 {
        return Err(TiledImageError::Linear(LinearImageError::ZeroDimension {
            width,
            height,
        }));
    }
    let (pw, ph) = (width as usize, height as usize);
    let (w, h, e) = (src_w as usize, src_h as usize, edge as usize);
    let proxy_px = (pw as u64) * (ph as u64);
    let sums_lease = governor.try_acquire(MemoryKind::CpuScratch, proxy_px * PROXY_SUM_BYTES)?;
    let mut sums = vec![[0.0f64; 4]; pw * ph];
    let mut counts = vec![0u32; pw * ph];
    {
        let _scratch = governor.try_acquire(MemoryKind::CpuScratch, source.scratch_bytes(edge)?)?;
        let _tile_lease = governor.try_acquire(MemoryKind::CpuScratch, tile_bytes(edge))?;
        let mut tile = vec![[0.0f32; 4]; tile_elems];
        for ty in 0..tiles_y {
            for tx in 0..tiles_x {
                let (x0, y0) = (tx as usize * e, ty as usize * e);
                let interior_w = (x0 + e).min(w) - x0;
                let interior_h = (y0 + e).min(h) - y0;
                tile.fill([0.0; 4]);
                source.fill_tile(edge, tx, ty, interior_w, interior_h, &mut tile)?;
                for row in 0..interior_h {
                    let py = ((y0 + row) * ph / h).min(ph - 1);
                    for col in 0..interior_w {
                        let px = ((x0 + col) * pw / w).min(pw - 1);
                        let p = tile[row * e + col];
                        let slot = &mut sums[py * pw + px];
                        for c in 0..4 {
                            slot[c] += p[c] as f64;
                        }
                        counts[py * pw + px] += 1;
                    }
                }
            }
        }
    }
    let lease = governor.try_acquire(MemoryKind::CpuPixels, linear_bytes(width, height))?;
    let pixels: Vec<[f32; 4]> = sums
        .iter()
        .zip(&counts)
        .map(|(s, &c)| {
            if c == 0 {
                [0.0, 0.0, 0.0, 1.0]
            } else {
                let inv = 1.0 / c as f64;
                [
                    (s[0] * inv) as f32,
                    (s[1] * inv) as f32,
                    (s[2] * inv) as f32,
                    (s[3] * inv) as f32,
                ]
            }
        })
        .collect();
    drop((sums, counts));
    drop(sums_lease);
    Ok(LeasedImage::new(
        LinearImage::from_linear_rgba(width, height, pixels)?,
        lease,
    ))
}

/// Bytes per proxy pixel of the accumulators: `[f64; 4]` sums and a `u32`
/// count.
const PROXY_SUM_BYTES: u64 = 32 + 4;

/// A typed read-only view of one tile's padded window: linear RGBA `f32` with
/// geometry, no byte access. A neighbourhood kernel reads its halo from here.
pub struct TileView<'a> {
    pixels: &'a [[f32; 4]],
    padded_edge: usize,
    halo: usize,
    interior_w: usize,
    interior_h: usize,
}

impl<'a> TileView<'a> {
    /// Interior width (may be less than the tile edge for a border tile).
    pub fn interior_width(&self) -> usize {
        self.interior_w
    }

    /// Interior height (may be less than the tile edge for a border tile).
    pub fn interior_height(&self) -> usize {
        self.interior_h
    }

    /// The declared halo.
    pub fn halo(&self) -> usize {
        self.halo
    }

    /// Read one padded-window pixel. `(x, y)` is relative to the interior
    /// top-left; `-halo..interior+halo` is in range. Out-of-window reads clamp.
    pub fn at(&self, x: i64, y: i64) -> [f32; 4] {
        let px = (x + self.halo as i64).clamp(0, self.padded_edge as i64 - 1) as usize;
        let py = (y + self.halo as i64).clamp(0, self.padded_edge as i64 - 1) as usize;
        self.pixels[py * self.padded_edge + px]
    }
}

fn write_tile(mut file: &File, tile: &[[f32; 4]]) -> std::io::Result<()> {
    let bytes = tile_as_bytes(tile);
    file.write_all(bytes)
}

fn write_tile_at(spill: &TileSpill, tile_index: usize, tile: &[[f32; 4]]) -> std::io::Result<()> {
    let offset = (tile_index as u64) * (spill.tile_elems as u64) * PIXEL_BYTES;
    let mut file = &spill.file;
    file.seek(SeekFrom::Start(offset))?;
    let bytes = tile_as_bytes(tile);
    file.write_all(bytes)
}

fn read_elems_at(
    spill: &TileSpill,
    elem_index: usize,
    out: &mut [[f32; 4]],
) -> std::io::Result<()> {
    let mut file = &spill.file;
    file.seek(SeekFrom::Start((elem_index as u64) * PIXEL_BYTES))?;
    file.read_exact(tile_as_bytes_mut(out))
}

fn read_tile_at(spill: &TileSpill, tile_index: usize, out: &mut [[f32; 4]]) -> std::io::Result<()> {
    let offset = (tile_index as u64) * (spill.tile_elems as u64) * PIXEL_BYTES;
    let mut file = &spill.file;
    file.seek(SeekFrom::Start(offset))?;
    let bytes = tile_as_bytes_mut(out);
    file.read_exact(bytes)
}

fn tile_as_bytes(tile: &[[f32; 4]]) -> &[u8] {
    // SAFETY: `[f32; 4]` is `Copy`, has no padding, and every bit pattern is a
    // valid `f32`, so viewing the tile as bytes is sound. The length is the
    // element count times 16.
    unsafe { std::slice::from_raw_parts(tile.as_ptr() as *const u8, std::mem::size_of_val(tile)) }
}

fn tile_as_bytes_mut(tile: &mut [[f32; 4]]) -> &mut [u8] {
    // SAFETY: same invariants as `tile_as_bytes`; the mutable view writes whole
    // `f32` lanes read back from a file this process wrote, so no invalid float
    // is synthesised that was not already written as one.
    unsafe {
        std::slice::from_raw_parts_mut(tile.as_mut_ptr() as *mut u8, std::mem::size_of_val(tile))
    }
}

/// Sharpen a single tile's interior from `view` into `out_tile` (`edge * edge`
/// row-major), using the separable `[1, 2, 1] / 4` kernel in `f64`.
fn sharpen_tile_from_view(
    view: &TileView<'_>,
    edge: usize,
    amount: f64,
    horiz_rows: &mut [[f64; 3]],
    out_tile: &mut [[f32; 4]],
) {
    let iw = view.interior_width();
    let ih = view.interior_height();
    // Horizontal pass over rows -1..=ih (ih + 2 rows of width iw).
    for py in 0..(ih + 2) {
        let y = py as i64 - 1;
        let row_base = py * iw;
        for col in 0..iw {
            let x = col as i64;
            let left = view.at(x - 1, y);
            let mid = view.at(x, y);
            let right = view.at(x + 1, y);
            horiz_rows[row_base + col] = [
                (left[0] as f64 + 2.0 * mid[0] as f64 + right[0] as f64) * 0.25,
                (left[1] as f64 + 2.0 * mid[1] as f64 + right[1] as f64) * 0.25,
                (left[2] as f64 + 2.0 * mid[2] as f64 + right[2] as f64) * 0.25,
            ];
        }
    }
    // Vertical pass over rows 0..ih.
    for row in 0..ih {
        let top_base = row * iw;
        let mid_base = (row + 1) * iw;
        let bot_base = (row + 2) * iw;
        let dst_base = row * edge;
        for col in 0..iw {
            let centre = view.at(col as i64, row as i64);
            let top = horiz_rows[top_base + col];
            let mid = horiz_rows[mid_base + col];
            let bot = horiz_rows[bot_base + col];
            let mut p = centre;
            for c in 0..3 {
                let blurred_c = (top[c] + 2.0 * mid[c] + bot[c]) * 0.25;
                let sharp = centre[c] as f64 + amount * (centre[c] as f64 - blurred_c);
                p[c] = crate::float::finite_or_saturate(sharp as f32, centre[c]);
            }
            out_tile[dst_base + col] = p;
        }
    }
}

/// Run a radius-1 separable sharpen over the tiled frame, tile by tile, and
/// return a new [`TiledImage`] matching the storage kind (`Spilled` vs
/// `Memory`) of `frame`.
pub fn sharpen_to_tiled(
    frame: &TiledImage,
    amount: f32,
    governor: &MemoryGovernor,
) -> Result<TiledImage, TiledImageError> {
    if !amount.is_finite() {
        return Err(TiledImageError::Linear(
            LinearImageError::NonFiniteParameter {
                name: "amount",
                value: amount,
            },
        ));
    }
    let edge = frame.edge as usize;
    if amount == 0.0 {
        return TiledImage::from_fn(
            frame.width,
            frame.height,
            frame.edge,
            frame.halo,
            frame.is_spilled(),
            governor,
            |tx, ty, _iw, _ih, out_tile| frame.read_tile(tx, ty, out_tile),
        );
    }
    let halo = 1u32;
    let padded_edge = edge + 2 * halo as usize;
    let scratch_bytes = schedule::sharpen_scratch_bytes(frame.edge);
    let _scratch_lease = governor.try_acquire(MemoryKind::CpuScratch, scratch_bytes)?;
    let mut padded = vec![[0.0f32; 4]; padded_edge * padded_edge];
    let mut tile_scratch = vec![[0.0f32; 4]; edge * edge];
    let mut horiz_rows = vec![[0.0f64; 3]; edge * (edge + 2)];
    let amount_f64 = amount as f64;

    TiledImage::from_fn(
        frame.width,
        frame.height,
        frame.edge,
        frame.halo,
        frame.is_spilled(),
        governor,
        |tx, ty, interior_w, interior_h, out_tile| {
            frame.gather_padded_with_halo(tx, ty, halo, &mut tile_scratch, &mut padded)?;
            let view = TileView {
                pixels: &padded,
                padded_edge,
                halo: halo as usize,
                interior_w,
                interior_h,
            };
            sharpen_tile_from_view(&view, edge, amount_f64, &mut horiz_rows, out_tile);
            Ok(())
        },
    )
}

/// Run a radius-1 separable sharpen over the tiled frame, tile by tile, and
/// return a new contiguous [`LinearImage`]. The result is the same as the
/// whole-frame [`crate::float::effects::sharpen`] within float rounding: both
/// clamp at the frame border, and a tile's halo supplies the neighbour pixels a
/// tile-interior pass would otherwise miss.
///
/// This is the increment-7 proof that a neighbourhood kernel can loop per tile
/// without assuming contiguity. `amount == 0` returns the frame unchanged.
/// Diagnostic only: the contiguous output is allocated outside the governor.
pub fn sharpen_tiled_diagnostic(
    frame: &TiledImage,
    amount: f32,
) -> Result<LinearImage, TiledImageError> {
    if !amount.is_finite() {
        return Err(TiledImageError::Linear(
            LinearImageError::NonFiniteParameter {
                name: "amount",
                value: amount,
            },
        ));
    }
    if amount == 0.0 {
        return frame.to_linear_diagnostic();
    }
    let (w, h) = (frame.width as usize, frame.height as usize);
    let edge = frame.edge as usize;
    let halo = frame.halo as usize;
    let padded_edge = edge + 2 * halo;
    let mut padded = vec![[0.0f32; 4]; padded_edge * padded_edge];
    let mut tile_scratch = vec![[0.0f32; 4]; edge * edge];
    let mut horiz_rows = vec![[0.0f64; 3]; edge * (edge + 2)];
    let mut out_tile = vec![[0.0f32; 4]; edge * edge];
    let mut out = vec![[0.0f32; 4]; w * h];
    let amount = amount as f64;
    for ty in 0..frame.tiles_y {
        for tx in 0..frame.tiles_x {
            frame.gather_padded(tx, ty, &mut tile_scratch, &mut padded)?;
            let (interior_w, interior_h) = frame.tile_interior_size(tx, ty);
            let view = TileView {
                pixels: &padded,
                padded_edge,
                halo,
                interior_w,
                interior_h,
            };
            sharpen_tile_from_view(&view, edge, amount, &mut horiz_rows, &mut out_tile);
            let y0 = ty as usize * edge;
            let x0 = tx as usize * edge;
            for row in 0..interior_h {
                let dst_start = (y0 + row) * w + x0;
                let src_start = row * edge;
                out[dst_start..dst_start + interior_w]
                    .copy_from_slice(&out_tile[src_start..src_start + interior_w]);
            }
        }
    }
    Ok(LinearImage::from_linear_rgba(
        frame.width,
        frame.height,
        out,
    )?)
}

/// Rotate a [`TiledImage`] by a clockwise quarter turn (`Cw90`, `Cw180`, or
/// `Cw270`), streaming tile by tile. Each destination tile intersects at most
/// four source tiles, which are read once each.
pub fn rotate_tiled(
    frame: &TiledImage,
    turn: QuarterTurn,
    governor: &MemoryGovernor,
) -> Result<TiledImage, TiledImageError> {
    let (w, h) = (frame.width as usize, frame.height as usize);
    let (nw, nh) = match turn {
        QuarterTurn::Cw180 => (w, h),
        QuarterTurn::Cw90 | QuarterTurn::Cw270 => (h, w),
    };
    let edge = frame.edge as usize;
    let scratch_bytes = ((edge * edge) as u64) * PIXEL_BYTES;
    let _scratch_lease = governor.try_acquire(MemoryKind::CpuScratch, scratch_bytes)?;
    let mut src_tile = vec![[0.0f32; 4]; edge * edge];

    TiledImage::from_fn(
        nw as u32,
        nh as u32,
        frame.edge,
        frame.halo,
        frame.is_spilled(),
        governor,
        |tx, ty, interior_w, interior_h, dst_tile| {
            let dx0 = tx as usize * edge;
            let dy0 = ty as usize * edge;
            let dx1 = dx0 + interior_w - 1;
            let dy1 = dy0 + interior_h - 1;
            let (sx_min, sx_max, sy_min, sy_max) = match turn {
                QuarterTurn::Cw90 => (dy0, dy1, h - 1 - dx1, h - 1 - dx0),
                QuarterTurn::Cw180 => (w - 1 - dx1, w - 1 - dx0, h - 1 - dy1, h - 1 - dy0),
                QuarterTurn::Cw270 => (w - 1 - dy1, w - 1 - dy0, dx0, dx1),
            };
            let stx_min = sx_min / edge;
            let stx_max = sx_max / edge;
            let sty_min = sy_min / edge;
            let sty_max = sy_max / edge;

            for sty in sty_min..=sty_max {
                let sy_lo = (sty * edge).max(sy_min);
                let sy_hi = ((sty + 1) * edge - 1).min(sy_max);
                for stx in stx_min..=stx_max {
                    let sx_lo = (stx * edge).max(sx_min);
                    let sx_hi = ((stx + 1) * edge - 1).min(sx_max);
                    frame.read_tile(stx as u32, sty as u32, &mut src_tile)?;
                    for sy in sy_lo..=sy_hi {
                        let s_row_base = (sy % edge) * edge;
                        for sx in sx_lo..=sx_hi {
                            let (dx, dy) = match turn {
                                QuarterTurn::Cw90 => (h - 1 - sy, sx),
                                QuarterTurn::Cw180 => (w - 1 - sx, h - 1 - sy),
                                QuarterTurn::Cw270 => (sy, w - 1 - sx),
                            };
                            let ldx = dx - dx0;
                            let ldy = dy - dy0;
                            dst_tile[ldy * edge + ldx] = src_tile[s_row_base + (sx % edge)];
                        }
                    }
                }
            }
            Ok(())
        },
    )
}

/// Mirror a [`TiledImage`] horizontally (`h`) and/or vertically (`v`),
/// streaming tile by tile. Each destination tile intersects at most four
/// source tiles, which are read once each. The size is kept.
pub fn flip_tiled(
    frame: &TiledImage,
    h: bool,
    v: bool,
    governor: &MemoryGovernor,
) -> Result<TiledImage, TiledImageError> {
    let (w, ht) = (frame.width as usize, frame.height as usize);
    let edge = frame.edge as usize;
    let scratch_bytes = ((edge * edge) as u64) * PIXEL_BYTES;
    let _scratch_lease = governor.try_acquire(MemoryKind::CpuScratch, scratch_bytes)?;
    let mut src_tile = vec![[0.0f32; 4]; edge * edge];

    TiledImage::from_fn(
        frame.width,
        frame.height,
        frame.edge,
        frame.halo,
        frame.is_spilled(),
        governor,
        |tx, ty, interior_w, interior_h, dst_tile| {
            let dx0 = tx as usize * edge;
            let dy0 = ty as usize * edge;
            let dx1 = dx0 + interior_w - 1;
            let dy1 = dy0 + interior_h - 1;
            let (sx_min, sx_max) = if h {
                (w - 1 - dx1, w - 1 - dx0)
            } else {
                (dx0, dx1)
            };
            let (sy_min, sy_max) = if v {
                (ht - 1 - dy1, ht - 1 - dy0)
            } else {
                (dy0, dy1)
            };
            for sty in (sy_min / edge)..=(sy_max / edge) {
                let sy_lo = (sty * edge).max(sy_min);
                let sy_hi = ((sty + 1) * edge - 1).min(sy_max);
                for stx in (sx_min / edge)..=(sx_max / edge) {
                    let sx_lo = (stx * edge).max(sx_min);
                    let sx_hi = ((stx + 1) * edge - 1).min(sx_max);
                    frame.read_tile(stx as u32, sty as u32, &mut src_tile)?;
                    for sy in sy_lo..=sy_hi {
                        let s_row_base = (sy % edge) * edge;
                        let dy = if v { ht - 1 - sy } else { sy };
                        for sx in sx_lo..=sx_hi {
                            let dx = if h { w - 1 - sx } else { sx };
                            dst_tile[(dy - dy0) * edge + (dx - dx0)] =
                                src_tile[s_row_base + (sx % edge)];
                        }
                    }
                }
            }
            Ok(())
        },
    )
}

/// Crop a [`TiledImage`] to the `w` by `h` window at `(x0, y0)`, streaming tile
/// by tile and reading each intersecting source tile once per destination tile.
pub fn crop_tiled(
    frame: &TiledImage,
    x0: u32,
    y0: u32,
    w: u32,
    h: u32,
    governor: &MemoryGovernor,
) -> Result<TiledImage, TiledImageError> {
    if w == 0 || h == 0 {
        return Err(TiledImageError::Linear(LinearImageError::ZeroDimension {
            width: w,
            height: h,
        }));
    }
    let (iw, ih) = (frame.width as u64, frame.height as u64);
    if x0 as u64 + w as u64 > iw || y0 as u64 + h as u64 > ih {
        return Err(TiledImageError::Linear(
            LinearImageError::DimensionMismatch {
                width: w,
                height: h,
                expected: (iw as usize) * (ih as usize),
                actual: (x0 as usize)
                    .saturating_add(w as usize)
                    .saturating_mul((y0 as usize).saturating_add(h as usize)),
            },
        ));
    }
    let edge = frame.edge as usize;
    let scratch_bytes = ((edge * edge) as u64) * PIXEL_BYTES;
    let _scratch_lease = governor.try_acquire(MemoryKind::CpuScratch, scratch_bytes)?;
    let mut src_tile = vec![[0.0f32; 4]; edge * edge];
    let (x0_us, y0_us) = (x0 as usize, y0 as usize);

    TiledImage::from_fn(
        w,
        h,
        frame.edge,
        frame.halo,
        frame.is_spilled(),
        governor,
        |tx, ty, interior_w, interior_h, dst_tile| {
            let dx0 = tx as usize * edge;
            let dy0 = ty as usize * edge;
            let sx_min = x0_us + dx0;
            let sx_max = sx_min + interior_w - 1;
            let sy_min = y0_us + dy0;
            let sy_max = sy_min + interior_h - 1;

            let stx_min = sx_min / edge;
            let stx_max = sx_max / edge;
            let sty_min = sy_min / edge;
            let sty_max = sy_max / edge;

            for sty in sty_min..=sty_max {
                let sy_lo = (sty * edge).max(sy_min);
                let sy_hi = ((sty + 1) * edge - 1).min(sy_max);
                for stx in stx_min..=stx_max {
                    let sx_lo = (stx * edge).max(sx_min);
                    let sx_hi = ((stx + 1) * edge - 1).min(sx_max);
                    frame.read_tile(stx as u32, sty as u32, &mut src_tile)?;
                    let span = sx_hi - sx_lo + 1;
                    let ldx = sx_lo - sx_min;
                    let s_col = sx_lo % edge;
                    for sy in sy_lo..=sy_hi {
                        let ldy = sy - sy_min;
                        let s_row = sy % edge;
                        let dst_start = ldy * edge + ldx;
                        let src_start = s_row * edge + s_col;
                        dst_tile[dst_start..dst_start + span]
                            .copy_from_slice(&src_tile[src_start..src_start + span]);
                    }
                }
            }
            Ok(())
        },
    )
}

/// Straighten a [`TiledImage`] by `deg` degrees about its centre, growing the
/// canvas to [`straighten_size`] and streaming tile by tile with premultiplied
/// bilinear interpolation matching [`crate::float::geometry::straighten`].
pub fn straighten_tiled(
    frame: &TiledImage,
    deg: f32,
    governor: &MemoryGovernor,
) -> Result<TiledImage, TiledImageError> {
    straighten_tiled_with(frame, deg, false, governor)
}

/// [`straighten_tiled`], or with `parity` the size-keeping zoom-to-fill
/// straighten matching [`crate::float::geometry::straighten_with`].
pub fn straighten_tiled_with(
    frame: &TiledImage,
    deg: f32,
    parity: bool,
    governor: &MemoryGovernor,
) -> Result<TiledImage, TiledImageError> {
    if !deg.is_finite() {
        return Err(TiledImageError::Linear(
            LinearImageError::NonFiniteParameter {
                name: "deg",
                value: deg,
            },
        ));
    }
    if deg == 0.0 {
        return TiledImage::from_fn(
            frame.width,
            frame.height,
            frame.edge,
            frame.halo,
            frame.is_spilled(),
            governor,
            |tx, ty, _iw, _ih, dst_tile| frame.read_tile(tx, ty, dst_tile),
        );
    }
    let theta = (deg as f64).to_radians();
    let (sin, cos) = theta.sin_cos();
    let (w, h) = (frame.width, frame.height);
    let (nw, nh) = straighten_size_with(w, h, deg, parity);
    let zoom = if parity {
        straighten_zoom(w, h, deg)
    } else {
        1.0
    };
    let (wu, hu) = (w as usize, h as usize);
    let (src_cx, src_cy) = (w as f64 / 2.0, h as f64 / 2.0);
    let (dst_cx, dst_cy) = (nw as f64 / 2.0, nh as f64 / 2.0);
    let edge = frame.edge as usize;

    // One tile scratch buffer plus one 1-pixel seam border (right column,
    // bottom row, and bottom-right corner) so bilinear samples whose (x0, y0)
    // sits on the right or bottom edge of source tile (stx, sty) have their
    // (x1, y1) neighbours available without a second full-tile buffer.
    let scratch_bytes = schedule::straighten_scratch_bytes(frame.edge);
    let _scratch_lease = governor.try_acquire(MemoryKind::CpuScratch, scratch_bytes)?;
    let mut src_tile = vec![[0.0f32; 4]; edge * edge];
    let mut right_col = vec![[0.0f32; 4]; edge];
    let mut bottom_row = vec![[0.0f32; 4]; edge];

    let premul = |p: [f32; 4]| -> [f64; 4] {
        let a = p[3] as f64;
        [p[0] as f64 * a, p[1] as f64 * a, p[2] as f64 * a, a]
    };

    TiledImage::from_fn(
        nw,
        nh,
        frame.edge,
        frame.halo,
        frame.is_spilled(),
        governor,
        |tx, ty, interior_w, interior_h, dst_tile| {
            dst_tile.fill([0.0; 4]);
            let dx0 = tx as usize * edge;
            let dy0 = ty as usize * edge;

            // Compute bounding box in source coordinates from the four corners
            // of this destination tile.
            let corners = [
                (dx0 as f64 + 0.5, dy0 as f64 + 0.5),
                ((dx0 + interior_w - 1) as f64 + 0.5, dy0 as f64 + 0.5),
                (dx0 as f64 + 0.5, (dy0 + interior_h - 1) as f64 + 0.5),
                (
                    (dx0 + interior_w - 1) as f64 + 0.5,
                    (dy0 + interior_h - 1) as f64 + 0.5,
                ),
            ];
            let (mut sx_min_f, mut sx_max_f) = (f64::INFINITY, f64::NEG_INFINITY);
            let (mut sy_min_f, mut sy_max_f) = (f64::INFINITY, f64::NEG_INFINITY);
            for (cx, cy) in corners {
                let rx = cx - dst_cx;
                let ry = cy - dst_cy;
                let sx = (rx * cos + ry * sin) / zoom + src_cx - 0.5;
                let sy = (-rx * sin + ry * cos) / zoom + src_cy - 0.5;
                sx_min_f = sx_min_f.min(sx);
                sx_max_f = sx_max_f.max(sx);
                sy_min_f = sy_min_f.min(sy);
                sy_max_f = sy_max_f.max(sy);
            }
            if sx_max_f < 0.0
                || sy_max_f < 0.0
                || sx_min_f > (wu - 1) as f64
                || sy_min_f > (hu - 1) as f64
            {
                return Ok(());
            }
            let stx_min = (sx_min_f.floor().max(0.0) as usize).min(wu - 1) / edge;
            let stx_max = (sx_max_f.floor().max(0.0) as usize).min(wu - 1) / edge;
            let sty_min = (sy_min_f.floor().max(0.0) as usize).min(hu - 1) / edge;
            let sty_max = (sy_max_f.floor().max(0.0) as usize).min(hu - 1) / edge;

            for sty in sty_min..=sty_max {
                for stx in stx_min..=stx_max {
                    // Load the seam borders from neighbour tiles first, then
                    // load (stx, sty) into src_tile so src_tile holds (stx, sty).
                    let has_right = (stx + 1) < frame.tiles_x as usize;
                    let has_bottom = (sty + 1) < frame.tiles_y as usize;
                    let mut br_corner = [0.0f32; 4];
                    if has_right {
                        frame.read_tile((stx + 1) as u32, sty as u32, &mut src_tile)?;
                        for r in 0..edge {
                            right_col[r] = src_tile[r * edge];
                        }
                    }
                    if has_bottom {
                        frame.read_tile(stx as u32, (sty + 1) as u32, &mut src_tile)?;
                        bottom_row.copy_from_slice(&src_tile[..edge]);
                    }
                    if has_right && has_bottom {
                        frame.read_tile((stx + 1) as u32, (sty + 1) as u32, &mut src_tile)?;
                        br_corner = src_tile[0];
                    }
                    frame.read_tile(stx as u32, sty as u32, &mut src_tile)?;

                    let fetch = |x: usize, y: usize| -> [f64; 4] {
                        let tx_match = x / edge == stx;
                        let ty_match = y / edge == sty;
                        let p = match (tx_match, ty_match) {
                            (true, true) => src_tile[(y % edge) * edge + (x % edge)],
                            (false, true) => right_col[y % edge],
                            (true, false) => bottom_row[x % edge],
                            (false, false) => br_corner,
                        };
                        premul(p)
                    };

                    for ldy in 0..interior_h {
                        let y = dy0 + ldy;
                        let ry = y as f64 + 0.5 - dst_cy;
                        let row_base = ldy * edge;
                        for ldx in 0..interior_w {
                            let x = dx0 + ldx;
                            let rx = x as f64 + 0.5 - dst_cx;
                            let sx = (rx * cos + ry * sin) / zoom + src_cx - 0.5;
                            let sy = (-rx * sin + ry * cos) / zoom + src_cy - 0.5;
                            let (sx, sy) = if parity {
                                (
                                    sx.clamp(0.0, (wu - 1) as f64),
                                    sy.clamp(0.0, (hu - 1) as f64),
                                )
                            } else {
                                (sx, sy)
                            };
                            if sx < 0.0 || sy < 0.0 || sx > (wu - 1) as f64 || sy > (hu - 1) as f64
                            {
                                continue;
                            }
                            let x0 = sx.floor() as usize;
                            let y0 = sy.floor() as usize;
                            if x0 / edge != stx || y0 / edge != sty {
                                continue;
                            }
                            let x1 = (x0 + 1).min(wu - 1);
                            let y1 = (y0 + 1).min(hu - 1);
                            let dx = sx - x0 as f64;
                            let dy = sy - y0 as f64;
                            let (p00, p10, p01, p11) =
                                (fetch(x0, y0), fetch(x1, y0), fetch(x0, y1), fetch(x1, y1));
                            let mut m = [0.0f64; 4];
                            for c in 0..4 {
                                let top = p00[c] * (1.0 - dx) + p10[c] * dx;
                                let bot = p01[c] * (1.0 - dx) + p11[c] * dx;
                                m[c] = top * (1.0 - dy) + bot * dy;
                            }
                            dst_tile[row_base + ldx] = if m[3] <= 0.0 {
                                [0.0; 4]
                            } else {
                                [
                                    (m[0] / m[3]) as f32,
                                    (m[1] / m[3]) as f32,
                                    (m[2] / m[3]) as f32,
                                    m[3].min(1.0) as f32,
                                ]
                            };
                        }
                    }
                }
            }
            Ok(())
        },
    )
}

/// Run one separable box-blur pass of radius `radius` over `frame`, streaming
/// tile by tile using a padded halo of `radius`. Matches one pass of
/// [`crate::ops::box_blur`].
pub fn box_blur_one_pass_tiled(
    frame: &TiledImage,
    radius: u32,
    governor: &MemoryGovernor,
) -> Result<TiledImage, TiledImageError> {
    if radius == 0 {
        return TiledImage::from_fn(
            frame.width,
            frame.height,
            frame.edge,
            frame.halo,
            frame.is_spilled(),
            governor,
            |tx, ty, _iw, _ih, dst_tile| frame.read_tile(tx, ty, dst_tile),
        );
    }
    let edge = frame.edge as usize;
    let r = radius as usize;
    let r_i = radius as i64;
    let padded_edge = edge + 2 * r;
    let window = (2 * r + 1) as f64;
    let scratch_bytes = schedule::box_blur_scratch_bytes(frame.edge, radius);
    let _scratch_lease = governor.try_acquire(MemoryKind::CpuScratch, scratch_bytes)?;
    let mut padded = vec![[0.0f32; 4]; padded_edge * padded_edge];
    let mut tile_scratch = vec![[0.0f32; 4]; edge * edge];
    let mut horiz = vec![[0.0f32; 3]; padded_edge * edge];

    TiledImage::from_fn(
        frame.width,
        frame.height,
        frame.edge,
        frame.halo,
        frame.is_spilled(),
        governor,
        |tx, ty, interior_w, interior_h, dst_tile| {
            frame.gather_padded_with_halo(tx, ty, radius, &mut tile_scratch, &mut padded)?;
            let view = TileView {
                pixels: &padded,
                padded_edge,
                halo: r,
                interior_w,
                interior_h,
            };
            let padded_rows = interior_h + 2 * r;
            // Horizontal pass: for each padded row py in 0..padded_rows (y = py - r),
            // slide window -r..=r across col in 0..interior_w.
            for py in 0..padded_rows {
                let y = py as i64 - r_i;
                let mut sum = [0.0f64; 3];
                for k in -r_i..=r_i {
                    let p = view.at(k, y);
                    sum[0] += p[0] as f64;
                    sum[1] += p[1] as f64;
                    sum[2] += p[2] as f64;
                }
                let h_row_base = py * interior_w;
                for col in 0..interior_w {
                    horiz[h_row_base + col] = [
                        (sum[0] / window) as f32,
                        (sum[1] / window) as f32,
                        (sum[2] / window) as f32,
                    ];
                    let add = view.at(col as i64 + r_i + 1, y);
                    let sub = view.at(col as i64 - r_i, y);
                    sum[0] += add[0] as f64 - sub[0] as f64;
                    sum[1] += add[1] as f64 - sub[1] as f64;
                    sum[2] += add[2] as f64 - sub[2] as f64;
                }
            }
            // Vertical pass: for each col in 0..interior_w, slide window -r..=r
            // across row in 0..interior_h (py = row + r).
            for col in 0..interior_w {
                let mut sum = [0.0f64; 3];
                for py in 0..=(2 * r) {
                    let p = horiz[py * interior_w + col];
                    sum[0] += p[0] as f64;
                    sum[1] += p[1] as f64;
                    sum[2] += p[2] as f64;
                }
                for row in 0..interior_h {
                    let centre = view.at(col as i64, row as i64);
                    dst_tile[row * edge + col] = [
                        (sum[0] / window) as f32,
                        (sum[1] / window) as f32,
                        (sum[2] / window) as f32,
                        centre[3],
                    ];
                    if row + 1 < interior_h {
                        let add = horiz[(row + 2 * r + 1) * interior_w + col];
                        let sub = horiz[row * interior_w + col];
                        sum[0] += add[0] as f64 - sub[0] as f64;
                        sum[1] += add[1] as f64 - sub[1] as f64;
                        sum[2] += add[2] as f64 - sub[2] as f64;
                    }
                }
            }
            Ok(())
        },
    )
}

/// Three passes of [`box_blur_one_pass_tiled`] at `radius`, dropping each
/// intermediate spill before the next pass completes.
pub fn box_blur_three_pass_tiled(
    frame: &TiledImage,
    radius: u32,
    governor: &MemoryGovernor,
) -> Result<TiledImage, TiledImageError> {
    let pass1 = box_blur_one_pass_tiled(frame, radius, governor)?;
    let pass2 = box_blur_one_pass_tiled(&pass1, radius, governor)?;
    drop(pass1);
    let pass3 = box_blur_one_pass_tiled(&pass2, radius, governor)?;
    drop(pass2);
    Ok(pass3)
}

/// Tiled [`crate::float::effects::soft_focus`]: blurs the tiled frame with
/// three box passes at `max(1, round(0.02 * max(W, H)))` and blends the blurred
/// tiles back outside the radial mask.
pub fn soft_focus_tiled(
    frame: &TiledImage,
    amount: f32,
    size: f32,
    sharpness: f32,
    centre: [f32; 2],
    governor: &MemoryGovernor,
) -> Result<TiledImage, TiledImageError> {
    for (name, value) in [
        ("amount", amount),
        ("size", size),
        ("sharpness", sharpness),
        ("centre_x", centre[0]),
        ("centre_y", centre[1]),
    ] {
        if !value.is_finite() {
            return Err(TiledImageError::Linear(
                LinearImageError::NonFiniteParameter { name, value },
            ));
        }
    }
    if amount == 0.0 {
        return TiledImage::from_fn(
            frame.width,
            frame.height,
            frame.edge,
            frame.halo,
            frame.is_spilled(),
            governor,
            |tx, ty, _iw, _ih, dst_tile| frame.read_tile(tx, ty, dst_tile),
        );
    }
    let radius = schedule::soft_focus_radius(frame.width, frame.height);
    let mut blurred = box_blur_three_pass_tiled(frame, radius, governor)?;

    let (wf, hf) = (frame.width as f32, frame.height as f32);
    let cx = centre[0] * wf;
    let cy = centre[1] * hf;
    let half_span = 0.5 * wf.max(hf);
    let delta = (0.60 * (1.0 - sharpness)).max(0.02);
    let edge = frame.edge as usize;

    let scratch_bytes = ((edge * edge) as u64) * PIXEL_BYTES;
    let _scratch_lease = governor.try_acquire(MemoryKind::CpuScratch, scratch_bytes)?;
    let mut sharp_tile = vec![[0.0f32; 4]; edge * edge];

    blurred.map_tiles_in_place(governor, |tx, ty, interior_w, interior_h, blur_tile| {
        frame.read_tile(tx, ty, &mut sharp_tile)?;
        let x0 = tx as usize * edge;
        let y0 = ty as usize * edge;
        for row in 0..interior_h {
            let y = y0 + row;
            let row_base = row * edge;
            for col in 0..interior_w {
                let x = x0 + col;
                let d = (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy) / half_span;
                let m = amount * smoothstep(size, size + delta, d);
                let s = sharp_tile[row_base + col];
                if m == 0.0 {
                    blur_tile[row_base + col] = s;
                    continue;
                }
                let b = blur_tile[row_base + col];
                let mut out = s;
                for c in 0..3 {
                    let (a64, b64) = (s[c] as f64, b[c] as f64);
                    let v = (a64 + (b64 - a64) * m as f64) as f32;
                    out[c] = crate::float::finite_or_saturate(v, s[c]);
                }
                blur_tile[row_base + col] = out;
            }
        }
        Ok(())
    })?;
    Ok(blurred)
}

/// Tiled [`crate::float::effects::soft_focus_parity`] (render version 5): the
/// tiles are read once to build the half-resolution blur of
/// `ops::SoftFocusParityBlur` (it needs no halo), then each tile is blended in
/// place with full-image coordinates, so the result is bit-identical to the
/// contiguous parity kernel. Leases one scratch tile and
/// [`schedule::soft_focus_parity_plane_bytes`].
pub fn soft_focus_parity_tiled(
    frame: &mut TiledImage,
    amount: f32,
    size: f32,
    sharpness: f32,
    centre: [f32; 2],
    governor: &MemoryGovernor,
) -> Result<(), TiledImageError> {
    for (name, value) in [
        ("amount", amount),
        ("size", size),
        ("sharpness", sharpness),
        ("centre_x", centre[0]),
        ("centre_y", centre[1]),
    ] {
        if !value.is_finite() {
            return Err(TiledImageError::Linear(
                LinearImageError::NonFiniteParameter { name, value },
            ));
        }
    }
    if amount == 0.0 {
        return Ok(());
    }
    let (width, height) = (frame.width, frame.height);
    let edge = frame.edge as usize;
    let _plane_lease = governor.try_acquire(
        MemoryKind::CpuScratch,
        schedule::soft_focus_parity_plane_bytes(width, height),
    )?;
    let mut blur = crate::ops::SoftFocusParityBlur::new(width, height);
    {
        let _tile_lease = governor.try_acquire(MemoryKind::CpuScratch, tile_bytes(frame.edge))?;
        let mut tile = vec![[0.0f32; 4]; edge * edge];
        for ty in 0..frame.tiles_y {
            for tx in 0..frame.tiles_x {
                let (iw, ih) = frame.read_tile_into(tx, ty, &mut tile)?;
                let (x0, y0) = (tx as usize * edge, ty as usize * edge);
                for row in 0..ih {
                    for col in 0..iw {
                        let p = tile[row * edge + col];
                        let code = |c: usize| crate::ops::parity_code_of(p[c]);
                        blur.add(x0 + col, y0 + row, [code(0), code(1), code(2)]);
                    }
                }
            }
        }
    }
    blur.finish();
    frame.map_tiles_in_place(governor, |tx, ty, interior_w, interior_h, tile| {
        let (x0, y0) = (tx as usize * edge, ty as usize * edge);
        for row in 0..interior_h {
            for col in 0..interior_w {
                let (x, y) = (x0 + col, y0 + row);
                let m = crate::ops::soft_focus_parity_mask(
                    x, y, width, height, amount, size, sharpness, centre,
                );
                crate::ops::soft_focus_parity_linear(&mut tile[row * edge + col], blur.at(x, y), m);
            }
        }
        Ok(())
    })
}

/// Tiled [`crate::float::effects::glow`]: bright-biases `frame`, blurs with
/// three box passes at `max(1, round((1 + 24 * radius) * max(W, H) / 1024))`,
/// and screens the bloom over the original tiles.
pub fn glow_tiled(
    frame: &TiledImage,
    intensity: f32,
    radius: f32,
    governor: &MemoryGovernor,
) -> Result<TiledImage, TiledImageError> {
    for (name, value) in [("intensity", intensity), ("radius", radius)] {
        if !value.is_finite() {
            return Err(TiledImageError::Linear(
                LinearImageError::NonFiniteParameter { name, value },
            ));
        }
    }
    if intensity == 0.0 {
        return TiledImage::from_fn(
            frame.width,
            frame.height,
            frame.edge,
            frame.halo,
            frame.is_spilled(),
            governor,
            |tx, ty, _iw, _ih, dst_tile| frame.read_tile(tx, ty, dst_tile),
        );
    }
    let edge = frame.edge as usize;
    let frac01 = |x: f32| -> f32 {
        if x.is_nan() {
            0.0
        } else {
            x.clamp(0.0, 1.0)
        }
    };
    let bright = TiledImage::from_fn(
        frame.width,
        frame.height,
        frame.edge,
        frame.halo,
        frame.is_spilled(),
        governor,
        |tx, ty, interior_w, interior_h, tile| {
            frame.read_tile(tx, ty, tile)?;
            for row in 0..interior_h {
                let row_base = row * edge;
                for col in 0..interior_w {
                    let p = &mut tile[row_base + col];
                    let y = frac01(luminance([p[0], p[1], p[2]]));
                    p[0] *= y;
                    p[1] *= y;
                    p[2] *= y;
                }
            }
            Ok(())
        },
    )?;

    let r = schedule::glow_radius(radius, frame.width, frame.height);
    let mut blurred = box_blur_three_pass_tiled(&bright, r, governor)?;
    drop(bright);

    let scratch_bytes = ((edge * edge) as u64) * PIXEL_BYTES;
    let _scratch_lease = governor.try_acquire(MemoryKind::CpuScratch, scratch_bytes)?;
    let mut sharp_tile = vec![[0.0f32; 4]; edge * edge];

    blurred.map_tiles_in_place(governor, |tx, ty, interior_w, interior_h, blur_tile| {
        frame.read_tile(tx, ty, &mut sharp_tile)?;
        for row in 0..interior_h {
            let row_base = row * edge;
            for col in 0..interior_w {
                let p = sharp_tile[row_base + col];
                let b = blur_tile[row_base + col];
                let mut out = p;
                for c in 0..3 {
                    let s = crate::float::finite_or_saturate(intensity * b[c], b[c]).max(0.0);
                    let headroom = 1.0 - frac01(p[c]);
                    let v = p[c] as f64 + headroom as f64 * s as f64;
                    out[c] = crate::float::finite_or_saturate(v as f32, p[c]);
                }
                blur_tile[row_base + col] = out;
            }
        }
        Ok(())
    })?;
    Ok(blurred)
}

/// Tiled [`crate::float::effects::focal_bw`]: preserves full-image radial
/// coordinates across tile boundaries.
pub fn focal_bw_tiled(
    frame: &mut TiledImage,
    amount: f32,
    size: f32,
    sharpness: f32,
    centre: [f32; 2],
    governor: &MemoryGovernor,
) -> Result<(), TiledImageError> {
    for (name, value) in [
        ("amount", amount),
        ("size", size),
        ("sharpness", sharpness),
        ("centre_x", centre[0]),
        ("centre_y", centre[1]),
    ] {
        if !value.is_finite() {
            return Err(TiledImageError::Linear(
                LinearImageError::NonFiniteParameter { name, value },
            ));
        }
    }
    if amount == 0.0 {
        return Ok(());
    }
    let (w, h) = (frame.width as f32, frame.height as f32);
    let cx = centre[0] * w;
    let cy = centre[1] * h;
    let half_span = 0.5 * w.max(h);
    let delta = (0.60 * (1.0 - sharpness)).max(0.02);
    let edge = frame.edge as usize;
    frame.map_tiles_in_place(governor, |tx, ty, interior_w, interior_h, tile| {
        let x0 = tx as usize * edge;
        let y0 = ty as usize * edge;
        for row in 0..interior_h {
            let y = y0 + row;
            let row_base = row * edge;
            for col in 0..interior_w {
                let x = x0 + col;
                let d = (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy) / half_span;
                let m = amount * smoothstep(size, size + delta, d);
                if m == 0.0 {
                    continue;
                }
                let p = &mut tile[row_base + col];
                let y_lum = crate::float::finite_or_saturate(luminance([p[0], p[1], p[2]]), p[0]);
                if m == 1.0 {
                    p[0] = y_lum;
                    p[1] = y_lum;
                    p[2] = y_lum;
                } else {
                    for c in p.iter_mut().take(3) {
                        let (a64, b64) = (*c as f64, y_lum as f64);
                        *c = crate::float::finite_or_saturate(
                            (a64 + (b64 - a64) * m as f64) as f32,
                            *c,
                        );
                    }
                }
            }
        }
        Ok(())
    })
}

/// Tiled [`crate::float::effects::graduated_tint`]: preserves full-image vertical
/// position across tile boundaries.
#[allow(clippy::too_many_arguments)]
pub fn graduated_tint_tiled(
    frame: &mut TiledImage,
    color: [u8; 3],
    amount: f32,
    shade: f32,
    feather: f32,
    split: f32,
    governor: &MemoryGovernor,
) -> Result<(), TiledImageError> {
    for (name, value) in [
        ("amount", amount),
        ("shade", shade),
        ("feather", feather),
        ("split", split),
    ] {
        if !value.is_finite() {
            return Err(TiledImageError::Linear(
                LinearImageError::NonFiniteParameter { name, value },
            ));
        }
    }
    if amount == 0.0 {
        return Ok(());
    }
    let target = color.map(srgb_to_linear);
    let full = frame.height as f32;
    let delta = (0.5 * feather).max(0.01);
    let keep = 1.0 - 0.5 * shade;
    let edge = frame.edge as usize;
    frame.map_tiles_in_place(governor, |_tx, ty, interior_w, interior_h, tile| {
        let y0 = ty as usize * edge;
        for row in 0..interior_h {
            let r = y0 + row;
            let v = (r as f32 + 0.5) / full;
            let wgt = amount * smoothstep(-delta, delta, split - v);
            if wgt == 0.0 {
                continue;
            }
            let row_base = row * edge;
            for col in 0..interior_w {
                let p = &mut tile[row_base + col];
                let y_lum = crate::float::finite_or_saturate(luminance([p[0], p[1], p[2]]), p[0]);
                for (c, &tc) in target.iter().enumerate() {
                    let a = p[c] as f64 * tc as f64;
                    let b = y_lum as f64 * tc as f64;
                    let dark = crate::float::finite_or_saturate(
                        ((a + (b - a) * 0.5) * keep as f64) as f32,
                        p[c],
                    );
                    let (a64, b64) = (p[c] as f64, dark as f64);
                    p[c] = crate::float::finite_or_saturate(
                        (a64 + (b64 - a64) * wgt as f64) as f32,
                        p[c],
                    );
                }
            }
        }
        Ok(())
    })
}

/// Tiled [`crate::float::effects::vignette`]: the mask reads the pixel's
/// position in the whole frame, so tile boundaries change nothing.
pub fn vignette_tiled(
    frame: &mut TiledImage,
    amount: f32,
    size: f32,
    color: [u8; 3],
    governor: &MemoryGovernor,
) -> Result<(), TiledImageError> {
    for (name, value) in [("amount", amount), ("size", size)] {
        if !value.is_finite() {
            return Err(TiledImageError::Linear(
                LinearImageError::NonFiniteParameter { name, value },
            ));
        }
    }
    if amount == 0.0 {
        return Ok(());
    }
    let (w, h) = (frame.width as usize, frame.height as usize);
    let target = color.map(|c| f32::from(c) / 255.0);
    let edge = frame.edge as usize;
    frame.map_tiles_in_place(governor, |tx, ty, interior_w, interior_h, tile| {
        let x0 = tx as usize * edge;
        let y0 = ty as usize * edge;
        for row in 0..interior_h {
            let row_base = row * edge;
            for col in 0..interior_w {
                let wgt = crate::ops::vignette_weight(x0 + col, y0 + row, w, h, amount, size);
                if wgt == 0.0 {
                    continue;
                }
                crate::float::effects::vignette_pixel(&mut tile[row_base + col], target, wgt);
            }
        }
        Ok(())
    })
}

/// Tiled [`crate::float::effects::frame`] for a layout that only colours
/// pixels in place (Border, Cinemascope): the layout reads the pixel's place in
/// the whole frame, so tile boundaries change nothing.
pub fn frame_overlay_tiled(
    frame: &mut TiledImage,
    layout: &crate::ops::FrameLayout,
    governor: &MemoryGovernor,
) -> Result<(), TiledImageError> {
    if layout.resamples() || layout.size() != (frame.width as usize, frame.height as usize) {
        return Ok(());
    }
    let edge = frame.edge as usize;
    frame.map_tiles_in_place(governor, |tx, ty, interior_w, interior_h, tile| {
        let x0 = tx as usize * edge;
        let y0 = ty as usize * edge;
        for row in 0..interior_h {
            for col in 0..interior_w {
                if let crate::ops::FrameSample::Colour(c) = layout.sample(x0 + col, y0 + row) {
                    crate::float::effects::frame_colour(&mut tile[row * edge + col], c);
                }
            }
        }
        Ok(())
    })
}

/// Tiled [`crate::float::effects::frame`] for a layout that rescales the photo
/// (Polaroid, Drop Shadow, Museum Matte). Each output tile reads the window
/// of the source its pixels interpolate from, gathered from the source tiles
/// it overlaps, and runs the contiguous kernel's own interpolation, so the
/// result is bit-identical to it. The window is
/// [`crate::ops::FrameLayout::window_side`] pixels square; the pass leases
/// [`schedule::frame_scratch_bytes`] for it.
pub fn frame_resample_tiled(
    frame: &TiledImage,
    layout: &crate::ops::FrameLayout,
    governor: &MemoryGovernor,
) -> Result<TiledImage, TiledImageError> {
    use crate::ops::{frame_bilinear, FrameSample};
    let (w, h) = (frame.width as usize, frame.height as usize);
    let edge = frame.edge as usize;
    if !layout.resamples() || layout.size() != (w, h) {
        return TiledImage::from_fn(
            frame.width,
            frame.height,
            frame.edge,
            frame.halo,
            frame.is_spilled(),
            governor,
            |tx, ty, _iw, _ih, out_tile| frame.read_tile(tx, ty, out_tile),
        );
    }
    let side = layout.window_side(frame.edge) as usize;
    let _scratch = governor.try_acquire(
        MemoryKind::CpuScratch,
        schedule::frame_scratch_bytes(frame.edge, side as u32),
    )?;
    let mut src_tile = vec![[0.0f32; 4]; edge * edge];
    let mut window = vec![[0.0f32; 4]; side * side];
    TiledImage::from_fn(
        frame.width,
        frame.height,
        frame.edge,
        frame.halo,
        frame.is_spilled(),
        governor,
        |tx, ty, interior_w, interior_h, out_tile| {
            out_tile.fill([0.0; 4]);
            let (x0, y0) = (tx as usize * edge, ty as usize * edge);
            // The source rectangle this tile's photo pixels interpolate from.
            let (mut lx, mut ly, mut hx, mut hy) = (usize::MAX, usize::MAX, 0usize, 0usize);
            for row in 0..interior_h {
                for col in 0..interior_w {
                    if let FrameSample::Photo { x, y } = layout.sample(x0 + col, y0 + row) {
                        let x = x.clamp(0.0, (w - 1) as f32);
                        let y = y.clamp(0.0, (h - 1) as f32);
                        let (fx, fy) = (x.floor() as usize, y.floor() as usize);
                        lx = lx.min(fx);
                        ly = ly.min(fy);
                        hx = hx.max((fx + 1).min(w - 1));
                        hy = hy.max((fy + 1).min(h - 1));
                    }
                }
            }
            let has_photo = lx != usize::MAX;
            let (ww, wh) = if has_photo {
                (hx - lx + 1, hy - ly + 1)
            } else {
                (0, 0)
            };
            if ww * wh > side * side {
                return Err(TiledImageError::Overflow {
                    context: "frame source window",
                });
            }
            if has_photo {
                for sty in ly / edge..=hy / edge {
                    for stx in lx / edge..=hx / edge {
                        frame.read_tile(stx as u32, sty as u32, &mut src_tile)?;
                        let (tx0, ty0) = (stx * edge, sty * edge);
                        for y in ly.max(ty0)..(hy + 1).min(ty0 + edge) {
                            for x in lx.max(tx0)..(hx + 1).min(tx0 + edge) {
                                window[(y - ly) * ww + (x - lx)] =
                                    src_tile[(y - ty0) * edge + (x - tx0)];
                            }
                        }
                    }
                }
            }
            for row in 0..interior_h {
                for col in 0..interior_w {
                    let out = &mut out_tile[row * edge + col];
                    match layout.sample(x0 + col, y0 + row) {
                        FrameSample::Keep => {}
                        FrameSample::Colour(c) => crate::float::effects::frame_colour(out, c),
                        FrameSample::Photo { x, y } => {
                            let mut fetch = |xx: usize, yy: usize| {
                                crate::float::effects::frame_encoded(
                                    window[(yy - ly) * ww + (xx - lx)],
                                )
                            };
                            *out = crate::float::effects::frame_decoded(frame_bilinear(
                                &mut fetch, x, y, w, h,
                            ));
                        }
                    }
                }
            }
            Ok(())
        },
    )
}

/// Tiled [`crate::float::effects::pixelate`]. A cell can start in one tile and
/// end in the next, so each output tile reads a window padded by `block`
/// pixels (the cell side) and sums each overlapping cell whole, in the
/// contiguous kernel's row order, so the result is bit-identical to it. The
/// caller must have admitted a halo of at least the block side
/// ([`crate::ops::pixelate_block`]); a block of one pixel, or zero `fraction`,
/// returns a copy.
pub fn pixelate_tiled(
    frame: &TiledImage,
    fraction: f32,
    governor: &MemoryGovernor,
) -> Result<TiledImage, TiledImageError> {
    if !fraction.is_finite() {
        return Err(TiledImageError::Linear(
            LinearImageError::NonFiniteParameter {
                name: "fraction",
                value: fraction,
            },
        ));
    }
    let block = crate::ops::pixelate_block(fraction, frame.width, frame.height) as usize;
    let edge = frame.edge as usize;
    if fraction == 0.0 || block <= 1 {
        return TiledImage::from_fn(
            frame.width,
            frame.height,
            frame.edge,
            frame.halo,
            frame.is_spilled(),
            governor,
            |tx, ty, _iw, _ih, out_tile| frame.read_tile(tx, ty, out_tile),
        );
    }
    let halo = block as u32;
    let padded_edge = edge + 2 * block;
    let scratch_bytes = schedule::pixelate_scratch_bytes(frame.edge, halo);
    let _scratch_lease = governor.try_acquire(MemoryKind::CpuScratch, scratch_bytes)?;
    let mut padded = vec![[0.0f32; 4]; padded_edge * padded_edge];
    let mut tile_scratch = vec![[0.0f32; 4]; edge * edge];
    let (w, h) = (frame.width as usize, frame.height as usize);

    TiledImage::from_fn(
        frame.width,
        frame.height,
        frame.edge,
        frame.halo,
        frame.is_spilled(),
        governor,
        |tx, ty, interior_w, interior_h, out_tile| {
            frame.gather_padded_with_halo(tx, ty, halo, &mut tile_scratch, &mut padded)?;
            let view = TileView {
                pixels: &padded,
                padded_edge,
                halo: block,
                interior_w,
                interior_h,
            };
            let (x0, y0) = (tx as usize * edge, ty as usize * edge);
            // Cells that overlap this tile's interior.
            let first_by = y0 / block * block;
            let first_bx = x0 / block * block;
            for by in (first_by..y0 + interior_h).step_by(block) {
                let y1 = (by + block).min(h);
                for bx in (first_bx..x0 + interior_w).step_by(block) {
                    let x1 = (bx + block).min(w);
                    let mut sum = [0.0f64; 3];
                    for y in by..y1 {
                        for x in bx..x1 {
                            let p = view.at(x as i64 - x0 as i64, y as i64 - y0 as i64);
                            for c in 0..3 {
                                sum[c] += f64::from(p[c]);
                            }
                        }
                    }
                    let n = ((y1 - by) * (x1 - bx)) as f64;
                    let out = sum.map(|s| crate::float::finite_or_saturate((s / n) as f32, 0.0));
                    for y in by.max(y0)..y1.min(y0 + interior_h) {
                        for x in bx.max(x0)..x1.min(x0 + interior_w) {
                            let src = view.at(x as i64 - x0 as i64, y as i64 - y0 as i64);
                            let o = &mut out_tile[(y - y0) * edge + (x - x0)];
                            *o = [out[0], out[1], out[2], src[3]];
                        }
                    }
                }
            }
            Ok(())
        },
    )
}

/// Tiled [`crate::float::effects::film_grain`]: preserves full-image linear pixel
/// index `i = y * width + x` so grain is bit-identical to the contiguous kernel.
pub fn film_grain_tiled(
    frame: &mut TiledImage,
    amount: f32,
    seed: u64,
    source_id: u64,
    governor: &MemoryGovernor,
) -> Result<(), TiledImageError> {
    if !amount.is_finite() {
        return Err(TiledImageError::Linear(
            LinearImageError::NonFiniteParameter {
                name: "amount",
                value: amount,
            },
        ));
    }
    if amount == 0.0 {
        return Ok(());
    }
    let w = frame.width as usize;
    let edge = frame.edge as usize;
    frame.map_tiles_in_place(governor, |tx, ty, interior_w, interior_h, tile| {
        let x0 = tx as usize * edge;
        let y0 = ty as usize * edge;
        for row in 0..interior_h {
            let y = y0 + row;
            let row_base = row * edge;
            for col in 0..interior_w {
                let x = x0 + col;
                let i = y * w + x;
                let random =
                    splitmix64(seed ^ source_id ^ (i as u64).wrapping_mul(0x9e3779b97f4a7c15));
                let unit = ((random >> 40) as f32) / 16_777_215.0;
                let p = &mut tile[row_base + col];
                let y_lum = luminance([p[0], p[1], p[2]]);
                let prod = 4.0 * y_lum * (1.0 - y_lum);
                let shape = if prod.is_nan() {
                    0.0
                } else {
                    prod.clamp(0.0, 1.0)
                };
                let midtone = 0.35 + 0.65 * shape;
                let noise = (unit * 2.0 - 1.0) * amount * 0.12 * midtone;
                for c in p.iter_mut().take(3) {
                    *c = crate::float::finite_or_saturate(*c + noise, *c);
                }
            }
        }
        Ok(())
    })
}

/// Tiled [`crate::float::effects::film_grain_parity`] (render version 5):
/// preserves full-image linear pixel index `i = y * width + x` so grain is
/// bit-identical to the contiguous parity kernel.
pub fn film_grain_parity_tiled(
    frame: &mut TiledImage,
    amount: f32,
    seed: u64,
    source_id: u64,
    governor: &MemoryGovernor,
) -> Result<(), TiledImageError> {
    if !amount.is_finite() {
        return Err(TiledImageError::Linear(
            LinearImageError::NonFiniteParameter {
                name: "amount",
                value: amount,
            },
        ));
    }
    let jmax = crate::ops::film_grain_parity_jmax(amount);
    if amount == 0.0 || jmax == 0 {
        return Ok(());
    }
    let w = frame.width as usize;
    let edge = frame.edge as usize;
    frame.map_tiles_in_place(governor, |tx, ty, interior_w, interior_h, tile| {
        let x0 = tx as usize * edge;
        let y0 = ty as usize * edge;
        for row in 0..interior_h {
            let y = y0 + row;
            let row_base = row * edge;
            for col in 0..interior_w {
                let i = y * w + x0 + col;
                let j = crate::ops::film_grain_parity_j(seed, source_id, i as u64, jmax);
                crate::ops::film_grain_parity_linear(&mut tile[row_base + col], j);
            }
        }
        Ok(())
    })
}

/// Tiled [`crate::float::effects::red_eye`]: preserves full-image ellipse
/// coordinates across tile boundaries.
pub fn red_eye_tiled(
    frame: &mut TiledImage,
    strength: f32,
    regions: &[[f32; 4]],
    governor: &MemoryGovernor,
) -> Result<(), TiledImageError> {
    if !strength.is_finite() {
        return Err(TiledImageError::Linear(
            LinearImageError::NonFiniteParameter {
                name: "strength",
                value: strength,
            },
        ));
    }
    for r in regions {
        for &v in r {
            if !v.is_finite() {
                return Err(TiledImageError::Linear(
                    LinearImageError::NonFiniteParameter {
                        name: "regions",
                        value: v,
                    },
                ));
            }
        }
    }
    if strength == 0.0 || regions.is_empty() {
        return Ok(());
    }
    let wf = frame.width as f32;
    let hf = frame.height as f32;
    let ellipses: Vec<[f32; 4]> = regions
        .iter()
        .map(|r| {
            [
                (r[0] + r[2] * 0.5) * wf,
                (r[1] + r[3] * 0.5) * hf,
                (r[2] * wf * 0.5).max(1.0e-3),
                (r[3] * hf * 0.5).max(1.0e-3),
            ]
        })
        .collect();
    let edge = frame.edge as usize;
    frame.map_tiles_in_place(governor, |tx, ty, interior_w, interior_h, tile| {
        let x0 = tx as usize * edge;
        let y0 = ty as usize * edge;
        for row in 0..interior_h {
            let py = (y0 + row) as f32 + 0.5;
            let row_base = row * edge;
            for col in 0..interior_w {
                let fx = (x0 + col) as f32 + 0.5;
                let mut mask = 0.0f32;
                for e in &ellipses {
                    let d = ((fx - e[0]) / e[2]).hypot((py - e[1]) / e[3]);
                    mask = mask.max(1.0 - smoothstep(0.75, 1.0, d));
                }
                if mask == 0.0 {
                    continue;
                }
                let p = &mut tile[row_base + col];
                let rgb = [p[0], p[1], p[2]];
                if luminance(rgb) < 0.005 {
                    continue;
                }
                let ratio = rgb[0] / rgb[1].max(rgb[2]).max(1.0e-6);
                let redness = smoothstep(4.0, 12.0, ratio);
                let t = strength * mask * redness;
                if t == 0.0 || t.is_nan() {
                    continue;
                }
                let target = ((rgb[1] as f64 + rgb[2] as f64) * 0.5) as f32;
                let (a64, b64) = (rgb[0] as f64, target as f64);
                p[0] =
                    crate::float::finite_or_saturate((a64 + (b64 - a64) * t as f64) as f32, rgb[0]);
            }
        }
        Ok(())
    })
}

/// Tiled [`crate::float::effects::red_eye_parity`] (render version 5):
/// preserves full-image ellipse coordinates across tile boundaries.
pub fn red_eye_parity_tiled(
    frame: &mut TiledImage,
    strength: f32,
    regions: &[[f32; 4]],
    governor: &MemoryGovernor,
) -> Result<(), TiledImageError> {
    let bad = std::iter::once(("strength", strength))
        .chain(regions.iter().flatten().map(|v| ("regions", *v)))
        .find(|(_, v)| !v.is_finite());
    if let Some((name, value)) = bad {
        return Err(TiledImageError::Linear(
            LinearImageError::NonFiniteParameter { name, value },
        ));
    }
    if strength == 0.0 || regions.is_empty() {
        return Ok(());
    }
    let ellipses = crate::ops::red_eye_ellipses(regions, frame.width as f32, frame.height as f32);
    let edge = frame.edge as usize;
    frame.map_tiles_in_place(governor, |tx, ty, interior_w, interior_h, tile| {
        let x0 = tx as usize * edge;
        let y0 = ty as usize * edge;
        for row in 0..interior_h {
            let py = (y0 + row) as f32 + 0.5;
            let row_base = row * edge;
            for col in 0..interior_w {
                let mask = crate::ops::red_eye_mask(&ellipses, (x0 + col) as f32 + 0.5, py);
                if mask == 0.0 {
                    continue;
                }
                let p = &mut tile[row_base + col];
                let rgb = [p[0], p[1], p[2]];
                let out = crate::ops::red_eye_parity_rgb(rgb, strength * mask);
                for c in 0..3 {
                    p[c] = crate::float::finite_or_saturate(out[c], rgb[c]);
                }
            }
        }
        Ok(())
    })
}

/// Tiled [`crate::float::composite::retouch_patch`]: freezes the source box by
/// reading only the intersecting source tiles and updates only the intersecting
/// target tiles.
pub fn retouch_patch_tiled(
    frame: &mut TiledImage,
    target: [f64; 2],
    source: [f64; 2],
    radius: f64,
    feather: f32,
    opacity: f32,
    governor: &MemoryGovernor,
) -> Result<(), TiledImageError> {
    retouch_patch_tiled_impl(
        frame, target, source, radius, feather, opacity, governor, false,
    )
}

/// Tiled [`crate::float::composite::retouch_patch_adapted`]: the ring mean is
/// streamed from the tiles around the target, one tile at a time through the
/// scratch the source freeze already holds.
pub fn retouch_patch_adapted_tiled(
    frame: &mut TiledImage,
    target: [f64; 2],
    source: [f64; 2],
    radius: f64,
    feather: f32,
    opacity: f32,
    governor: &MemoryGovernor,
) -> Result<(), TiledImageError> {
    retouch_patch_tiled_impl(
        frame, target, source, radius, feather, opacity, governor, true,
    )
}

#[allow(clippy::too_many_arguments)]
fn retouch_patch_tiled_impl(
    frame: &mut TiledImage,
    target: [f64; 2],
    source: [f64; 2],
    radius: f64,
    feather: f32,
    opacity: f32,
    governor: &MemoryGovernor,
    adapt: bool,
) -> Result<(), TiledImageError> {
    for (name, value) in [
        ("target_x", target[0]),
        ("target_y", target[1]),
        ("source_x", source[0]),
        ("source_y", source[1]),
        ("radius", radius),
    ] {
        if !value.is_finite() {
            return Err(TiledImageError::Linear(
                LinearImageError::NonFiniteParameter {
                    name,
                    value: value as f32,
                },
            ));
        }
    }
    for (name, value) in [("feather", feather), ("opacity", opacity)] {
        if !value.is_finite() {
            return Err(TiledImageError::Linear(
                LinearImageError::NonFiniteParameter { name, value },
            ));
        }
    }
    if radius <= 0.0 || opacity <= 0.0 {
        return Ok(());
    }
    let opacity = opacity.min(1.0);
    let feather = feather.clamp(RETOUCH_MIN_FEATHER, 1.0) as f64;
    let inner = radius * (1.0 - feather);
    let (w, h) = (frame.width as i64, frame.height as i64);
    let edge = frame.edge as usize;

    let span = |c: f64, len: i64| {
        let lo = ((c - radius - 0.5).floor() as i64).max(0);
        let hi = ((c + radius - 0.5).ceil() as i64).min(len - 1);
        (lo, hi)
    };
    let (tx0, tx1) = span(target[0], w);
    let (ty0, ty1) = span(target[1], h);
    if tx0 > tx1 || ty0 > ty1 {
        return Ok(());
    }

    let reach = |c: f64, len: i64| {
        let lo = ((c - radius - 2.0).floor() as i64).max(0);
        let hi = ((c + radius + 2.0).ceil() as i64).min(len - 1);
        (lo, hi)
    };
    let (sx0, _) = reach(source[0], w);
    let (sy0, _) = reach(source[1], h);
    let (frozen_w, frozen_h) =
        retouch_frozen_size(frame.width, frame.height, target, source, radius, opacity)
            .expect("a patch with a target span has a frozen box");
    let sx1 = sx0 + frozen_w as i64 - 1;
    let sy1 = sy0 + frozen_h as i64 - 1;

    // The frozen box lives until the in-place pass below has written every
    // target pixel, so its lease is taken first and held to the end.
    let _frozen_lease = governor.try_acquire(
        MemoryKind::CpuScratch,
        (frozen_w as u64) * (frozen_h as u64) * PIXEL_BYTES,
    )?;
    let mut frozen = vec![[0.0f32; 4]; frozen_w * frozen_h];
    if frozen_w > 0 && frozen_h > 0 {
        let scratch_bytes = tile_bytes(frame.edge);
        let _scratch_lease = governor.try_acquire(MemoryKind::CpuScratch, scratch_bytes)?;
        let mut src_tile = vec![[0.0f32; 4]; edge * edge];
        let stx_min = (sx0 as usize) / edge;
        let stx_max = (sx1 as usize) / edge;
        let sty_min = (sy0 as usize) / edge;
        let sty_max = (sy1 as usize) / edge;
        for sty in sty_min..=sty_max {
            let y_lo = (sty * edge).max(sy0 as usize);
            let y_hi = ((sty + 1) * edge - 1).min(sy1 as usize);
            for stx in stx_min..=stx_max {
                let x_lo = (stx * edge).max(sx0 as usize);
                let x_hi = ((stx + 1) * edge - 1).min(sx1 as usize);
                frame.read_tile(stx as u32, sty as u32, &mut src_tile)?;
                for y in y_lo..=y_hi {
                    let s_row = (y % edge) * edge;
                    let f_row = (y - sy0 as usize) * frozen_w;
                    for x in x_lo..=x_hi {
                        let p = src_tile[s_row + (x % edge)];
                        let a = p[3];
                        frozen[f_row + (x - sx0 as usize)] = [p[0] * a, p[1] * a, p[2] * a, a];
                    }
                }
            }
        }
    }

    let tap = |x: i64, y: i64| -> Option<[f32; 4]> {
        let (fx, fy) = (x - sx0, y - sy0);
        if fx < 0 || fy < 0 || fx >= frozen_w as i64 || fy >= frozen_h as i64 {
            return None;
        }
        Some(frozen[fy as usize * frozen_w + fx as usize])
    };

    let (dx, dy) = (source[0] - target[0], source[1] - target[1]);
    let source_at = |cx: f64, cy: f64| -> Option<([f32; 3], f32)> {
        let (fx, fy) = (cx + dx - 0.5, cy + dy - 0.5);
        let (x0_f, y0_f) = (fx.floor(), fy.floor());
        let (ax, ay) = ((fx - x0_f) as f32, (fy - y0_f) as f32);
        let (x0, y0) = (x0_f as i64, y0_f as i64);
        let mut acc = [0.0f32; 4];
        for (tap_x, tap_y, k) in [
            (x0, y0, (1.0 - ax) * (1.0 - ay)),
            (x0 + 1, y0, ax * (1.0 - ay)),
            (x0, y0 + 1, (1.0 - ax) * ay),
            (x0 + 1, y0 + 1, ax * ay),
        ] {
            if let Some(p) = tap(tap_x, tap_y) {
                for c in 0..4 {
                    acc[c] += p[c] * k;
                }
            }
        }
        let coverage = acc[3];
        if coverage <= 0.0 {
            return None;
        }
        Some((
            [acc[0] / coverage, acc[1] / coverage, acc[2] / coverage],
            coverage,
        ))
    };

    let mut offset = [0.0f32; 3];
    if adapt {
        let (mut source_sum, mut source_n) = ([0.0f64; 3], 0u64);
        for y in ty0..=ty1 {
            for x in tx0..=tx1 {
                let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
                if (cx - target[0]).hypot(cy - target[1]) >= radius {
                    continue;
                }
                if let Some((src, _)) = source_at(cx, cy) {
                    for c in 0..3 {
                        source_sum[c] += src[c] as f64;
                    }
                    source_n += 1;
                }
            }
        }
        // The ring is outside the disc, so this patch never writes it: its
        // tiles are read before or after the in-place pass alike.
        let outer = radius + retouch_ring_width(radius);
        let rx0 = ((target[0] - outer - 0.5).floor() as i64).max(0);
        let rx1 = ((target[0] + outer - 0.5).ceil() as i64).min(w - 1);
        let ry0 = ((target[1] - outer - 0.5).floor() as i64).max(0);
        let ry1 = ((target[1] + outer - 0.5).ceil() as i64).min(h - 1);
        let (mut ring_sum, mut ring_n) = ([0.0f64; 3], 0u64);
        if rx0 <= rx1 && ry0 <= ry1 {
            let scratch_bytes = tile_bytes(frame.edge);
            let _ring_lease = governor.try_acquire(MemoryKind::CpuScratch, scratch_bytes)?;
            let mut ring_tile = vec![[0.0f32; 4]; edge * edge];
            for sty in (ry0 as usize / edge)..=(ry1 as usize / edge) {
                for stx in (rx0 as usize / edge)..=(rx1 as usize / edge) {
                    frame.read_tile(stx as u32, sty as u32, &mut ring_tile)?;
                    let y_lo = (sty * edge).max(ry0 as usize);
                    let y_hi = ((sty + 1) * edge - 1).min(ry1 as usize);
                    let x_lo = (stx * edge).max(rx0 as usize);
                    let x_hi = ((stx + 1) * edge - 1).min(rx1 as usize);
                    for y in y_lo..=y_hi {
                        for x in x_lo..=x_hi {
                            let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
                            let dist = (cx - target[0]).hypot(cy - target[1]);
                            if dist < radius || dist >= outer {
                                continue;
                            }
                            let p = ring_tile[(y % edge) * edge + (x % edge)];
                            if p[3] <= 0.0 {
                                continue;
                            }
                            for c in 0..3 {
                                ring_sum[c] += p[c] as f64;
                            }
                            ring_n += 1;
                        }
                    }
                }
            }
        }
        offset = retouch_adapt_offset(source_sum, source_n, ring_sum, ring_n);
    }

    frame.map_tiles_in_place(governor, |tx, ty, interior_w, interior_h, tile| {
        let tile_x0 = (tx as usize * edge) as i64;
        let tile_y0 = (ty as usize * edge) as i64;
        let tile_x1 = tile_x0 + interior_w as i64 - 1;
        let tile_y1 = tile_y0 + interior_h as i64 - 1;
        if tile_x1 < tx0 || tile_x0 > tx1 || tile_y1 < ty0 || tile_y0 > ty1 {
            return Ok(());
        }
        let y_start = ty0.max(tile_y0);
        let y_end = ty1.min(tile_y1);
        let x_start = tx0.max(tile_x0);
        let x_end = tx1.min(tile_x1);
        for y in y_start..=y_end {
            let row_base = (y - tile_y0) as usize * edge;
            for x in x_start..=x_end {
                let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
                let dist = ((cx - target[0]).powi(2) + (cy - target[1]).powi(2)).sqrt();
                if dist >= radius {
                    continue;
                }
                let t = ((dist - inner) / (radius - inner)).clamp(0.0, 1.0);
                let weight = opacity * (1.0 - (t * t * (3.0 - 2.0 * t)) as f32);
                if weight <= 0.0 {
                    continue;
                }
                let Some((mut src, coverage)) = source_at(cx, cy) else {
                    continue;
                };
                if adapt {
                    for c in 0..3 {
                        src[c] = (src[c] + offset[c]).max(0.0);
                    }
                }
                let mix = weight * coverage.min(1.0);
                let px = &mut tile[row_base + (x - tile_x0) as usize];
                let out = lerp3([px[0], px[1], px[2]], src, mix);
                px[0] = out[0];
                px[1] = out[1];
                px[2] = out[2];
            }
        }
        Ok(())
    })
}

/// Tiled [`crate::float::composite::composite_text`]: composites `layer` over
/// the tiles intersecting its turned bounding box.
pub fn composite_text_tiled(
    frame: &mut TiledImage,
    layer: &TextLayer<'_>,
    governor: &MemoryGovernor,
) -> Result<(), TiledImageError> {
    let (width, height) = (frame.width, frame.height);
    let (lw, lh) = (layer.width as usize, layer.height as usize);
    if lw == 0 || lh == 0 || layer.fill.len() != lw * lh {
        return Ok(());
    }
    let has_outline = layer.outline.len() == lw * lh;
    let (sin, cos) = layer.rotation.sin_cos();
    let corners = [
        (0.0, 0.0),
        (lw as f32, 0.0),
        (0.0, lh as f32),
        (lw as f32, lh as f32),
    ];
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (cx, cy) in corners {
        let (rx, ry) = (cx - layer.origin[0], cy - layer.origin[1]);
        let dx = rx * cos - ry * sin + layer.anchor[0];
        let dy = rx * sin + ry * cos + layer.anchor[1];
        x0 = x0.min(dx);
        y0 = y0.min(dy);
        x1 = x1.max(dx);
        y1 = y1.max(dy);
    }
    if !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
        return Ok(());
    }
    let xs_start = x0.floor().max(0.0) as usize;
    let xs_end = x1.ceil().min(width as f32).max(0.0) as usize;
    let ys_start = y0.floor().max(0.0) as usize;
    let ys_end = y1.ceil().min(height as f32).max(0.0) as usize;
    if xs_start >= xs_end || ys_start >= ys_end {
        return Ok(());
    }
    let sample = |mask: &[u8], u: f32, v: f32| -> f32 {
        if u <= -1.0 || v <= -1.0 || u >= lw as f32 || v >= lh as f32 {
            return 0.0;
        }
        let (fx, fy) = (u.floor(), v.floor());
        let (tx, ty) = (u - fx, v - fy);
        let at = |x: f32, y: f32| -> f32 {
            if x < 0.0 || y < 0.0 || x >= lw as f32 || y >= lh as f32 {
                0.0
            } else {
                f32::from(mask[y as usize * lw + x as usize])
            }
        };
        let top = at(fx, fy) * (1.0 - tx) + at(fx + 1.0, fy) * tx;
        let bottom = at(fx, fy + 1.0) * (1.0 - tx) + at(fx + 1.0, fy + 1.0) * tx;
        (top * (1.0 - ty) + bottom * ty) / 255.0
    };
    let argb = |c: u32| {
        [
            srgb_to_linear(((c >> 16) & 0xFF) as u8),
            srgb_to_linear(((c >> 8) & 0xFF) as u8),
            srgb_to_linear((c & 0xFF) as u8),
            ((c >> 24) & 0xFF) as f32 / 255.0,
        ]
    };
    let (fill, outline) = (argb(layer.fill_argb), argb(layer.outline_argb));
    let over = |px: &mut [f32; 4], colour: [f32; 4], coverage: f32| {
        let a = colour[3] * coverage;
        if a <= 0.0 {
            return;
        }
        let da = px[3];
        let out_a = a + da * (1.0 - a);
        if out_a <= 0.0 {
            return;
        }
        for c in 0..3 {
            px[c] = (colour[c] * a + px[c] * da * (1.0 - a)) / out_a;
        }
        px[3] = out_a.min(1.0);
    };
    let edge = frame.edge as usize;
    frame.map_tiles_in_place(governor, |tx, ty, interior_w, interior_h, tile| {
        let tile_x0 = tx as usize * edge;
        let tile_y0 = ty as usize * edge;
        let tile_x1 = tile_x0 + interior_w;
        let tile_y1 = tile_y0 + interior_h;
        if tile_x1 <= xs_start || tile_x0 >= xs_end || tile_y1 <= ys_start || tile_y0 >= ys_end {
            return Ok(());
        }
        let y_lo = ys_start.max(tile_y0);
        let y_hi = ys_end.min(tile_y1);
        let x_lo = xs_start.max(tile_x0);
        let x_hi = xs_end.min(tile_x1);
        for y in y_lo..y_hi {
            let row_base = (y - tile_y0) * edge;
            for x in x_lo..x_hi {
                let (rx, ry) = (
                    x as f32 + 0.5 - layer.anchor[0],
                    y as f32 + 0.5 - layer.anchor[1],
                );
                let u = rx * cos + ry * sin + layer.origin[0] - 0.5;
                let v = -rx * sin + ry * cos + layer.origin[1] - 0.5;
                let px = &mut tile[row_base + (x - tile_x0)];
                if has_outline {
                    over(px, outline, sample(layer.outline, u, v));
                }
                over(px, fill, sample(layer.fill, u, v));
            }
        }
        Ok(())
    })
}

/// Tiled Neon and Comic Book: a Sobel pass over the encoded luma. Each output
/// tile reads a window padded by one pixel, edges clamped as the whole-frame
/// kernel clamps, and calls `style` with the pixel and its gradient magnitude,
/// so the result is bit-identical to the contiguous kernel. The caller must
/// have admitted a halo of at least one pixel.
fn sobel_style_tiled(
    frame: &TiledImage,
    governor: &MemoryGovernor,
    style: impl Fn([f32; 3], f32) -> [f32; 3],
) -> Result<TiledImage, TiledImageError> {
    let edge = frame.edge as usize;
    let halo = 1u32;
    let padded_edge = edge + 2;
    let scratch_bytes = schedule::pixelate_scratch_bytes(frame.edge, halo);
    let _scratch_lease = governor.try_acquire(MemoryKind::CpuScratch, scratch_bytes)?;
    let mut padded = vec![[0.0f32; 4]; padded_edge * padded_edge];
    let mut tile_scratch = vec![[0.0f32; 4]; edge * edge];
    TiledImage::from_fn(
        frame.width,
        frame.height,
        frame.edge,
        frame.halo,
        frame.is_spilled(),
        governor,
        |tx, ty, interior_w, interior_h, out_tile| {
            frame.gather_padded_with_halo(tx, ty, halo, &mut tile_scratch, &mut padded)?;
            let view = TileView {
                pixels: &padded,
                padded_edge,
                halo: 1,
                interior_w,
                interior_h,
            };
            for row in 0..interior_h {
                for col in 0..interior_w {
                    let mut win = [[0.0f32; 3]; 3];
                    for (dy, wrow) in win.iter_mut().enumerate() {
                        for (dx, v) in wrow.iter_mut().enumerate() {
                            let q = view.at(col as i64 + dx as i64 - 1, row as i64 + dy as i64 - 1);
                            *v = crate::ops::encoded_luma([q[0], q[1], q[2]]);
                        }
                    }
                    let mag = crate::ops::sobel_window(win);
                    let src = view.at(col as i64, row as i64);
                    let out = style([src[0], src[1], src[2]], mag);
                    out_tile[row * edge + col] = [out[0], out[1], out[2], src[3]];
                }
            }
            Ok(())
        },
    )
}

fn copy_tiled(
    frame: &TiledImage,
    governor: &MemoryGovernor,
) -> Result<TiledImage, TiledImageError> {
    TiledImage::from_fn(
        frame.width,
        frame.height,
        frame.edge,
        frame.halo,
        frame.is_spilled(),
        governor,
        |tx, ty, _iw, _ih, out_tile| frame.read_tile(tx, ty, out_tile),
    )
}

fn check_amount(amount: f32) -> Result<(), TiledImageError> {
    if amount.is_finite() {
        Ok(())
    } else {
        Err(TiledImageError::Linear(
            LinearImageError::NonFiniteParameter {
                name: "amount",
                value: amount,
            },
        ))
    }
}

/// Tiled [`crate::float::effects::neon`]. A halo of one pixel is needed;
/// `amount == 0` returns a copy.
pub fn neon_tiled(
    frame: &TiledImage,
    amount: f32,
    governor: &MemoryGovernor,
) -> Result<TiledImage, TiledImageError> {
    check_amount(amount)?;
    if amount == 0.0 {
        return copy_tiled(frame, governor);
    }
    sobel_style_tiled(frame, governor, |rgb, mag| {
        crate::ops::neon_rgb(rgb, mag, amount)
    })
}

/// Tiled [`crate::float::effects::comic_book`]. A halo of one pixel is needed;
/// `amount == 0` returns a copy.
pub fn comic_book_tiled(
    frame: &TiledImage,
    amount: f32,
    governor: &MemoryGovernor,
) -> Result<TiledImage, TiledImageError> {
    check_amount(amount)?;
    if amount == 0.0 {
        return copy_tiled(frame, governor);
    }
    sobel_style_tiled(frame, governor, |rgb, mag| {
        crate::ops::comic_rgb(rgb, mag, amount)
    })
}

/// Tiled [`crate::float::effects::pencil_sketch`]: the inverted encoded luma
/// is blurred with three box passes at [`crate::ops::sketch_radius`] and the
/// photo's tiles are dodged by it. The caller must have admitted a halo of at
/// least that radius; `amount == 0` returns a copy.
pub fn pencil_sketch_tiled(
    frame: &TiledImage,
    amount: f32,
    governor: &MemoryGovernor,
) -> Result<TiledImage, TiledImageError> {
    check_amount(amount)?;
    if amount == 0.0 {
        return copy_tiled(frame, governor);
    }
    let edge = frame.edge as usize;
    let inverse = TiledImage::from_fn(
        frame.width,
        frame.height,
        frame.edge,
        frame.halo,
        frame.is_spilled(),
        governor,
        |tx, ty, interior_w, interior_h, tile| {
            frame.read_tile(tx, ty, tile)?;
            for row in 0..interior_h {
                let row_base = row * edge;
                for col in 0..interior_w {
                    let p = &mut tile[row_base + col];
                    let i = crate::ops::sketch_inverse([p[0], p[1], p[2]]);
                    *p = [i, i, i, p[3]];
                }
            }
            Ok(())
        },
    )?;
    let r = crate::ops::sketch_radius(frame.width, frame.height);
    let mut blurred = box_blur_three_pass_tiled(&inverse, r, governor)?;
    drop(inverse);

    let scratch_bytes = ((edge * edge) as u64) * PIXEL_BYTES;
    let _scratch_lease = governor.try_acquire(MemoryKind::CpuScratch, scratch_bytes)?;
    let mut sharp_tile = vec![[0.0f32; 4]; edge * edge];
    blurred.map_tiles_in_place(governor, |tx, ty, interior_w, interior_h, blur_tile| {
        frame.read_tile(tx, ty, &mut sharp_tile)?;
        for row in 0..interior_h {
            let row_base = row * edge;
            for col in 0..interior_w {
                let p = sharp_tile[row_base + col];
                let b = blur_tile[row_base + col];
                let out = crate::ops::sketch_rgb([p[0], p[1], p[2]], b[0], amount);
                blur_tile[row_base + col] = [out[0], out[1], out[2], p[3]];
            }
        }
        Ok(())
    })?;
    Ok(blurred)
}

/// Tiled [`crate::float::effects::lomo`]: the vignette weight reads the
/// pixel's place in the whole frame, so tile boundaries change nothing.
pub fn lomo_tiled(
    frame: &mut TiledImage,
    amount: f32,
    governor: &MemoryGovernor,
) -> Result<(), TiledImageError> {
    check_amount(amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    let (w, h) = (frame.width as usize, frame.height as usize);
    let edge = frame.edge as usize;
    frame.map_tiles_in_place(governor, |tx, ty, interior_w, interior_h, tile| {
        let x0 = tx as usize * edge;
        let y0 = ty as usize * edge;
        for row in 0..interior_h {
            let row_base = row * edge;
            for col in 0..interior_w {
                let p = &mut tile[row_base + col];
                let vig = crate::looks::lomo_weight(x0 + col, y0 + row, w, h);
                let out = crate::looks::lomo_rgb([p[0], p[1], p[2]], vig, amount);
                p[..3].copy_from_slice(&out);
            }
        }
        Ok(())
    })
}

/// Tiled [`crate::float::effects::blur_look`]: blurs the frame with three box
/// passes at [`crate::looks::BlurLook::radius`] and combines the blurred and
/// sharp tiles. The caller must have admitted a halo of at least that radius;
/// `amount == 0` returns a copy.
pub fn blur_look_tiled(
    frame: &TiledImage,
    look: crate::looks::BlurLook,
    amount: f32,
    governor: &MemoryGovernor,
) -> Result<TiledImage, TiledImageError> {
    check_amount(amount)?;
    if amount == 0.0 {
        return copy_tiled(frame, governor);
    }
    let radius = look.radius(frame.width, frame.height);
    let edge = frame.edge as usize;
    let mut blurred = if look.blurs_encoded() {
        // The blur reads the encoded picture: a prepared copy, blurred, then dropped.
        let prepared = TiledImage::from_fn(
            frame.width,
            frame.height,
            frame.edge,
            frame.halo,
            frame.is_spilled(),
            governor,
            |tx, ty, interior_w, interior_h, tile| {
                frame.read_tile(tx, ty, tile)?;
                for row in 0..interior_h {
                    for col in 0..interior_w {
                        let p = &mut tile[row * edge + col];
                        let e = look.prepare([p[0], p[1], p[2]]);
                        p[..3].copy_from_slice(&e);
                    }
                }
                Ok(())
            },
        )?;
        let blurred = box_blur_three_pass_tiled(&prepared, radius, governor)?;
        drop(prepared);
        blurred
    } else {
        box_blur_three_pass_tiled(frame, radius, governor)?
    };
    let (w, h) = (frame.width as usize, frame.height as usize);
    let scratch_bytes = ((edge * edge) as u64) * PIXEL_BYTES;
    let _scratch_lease = governor.try_acquire(MemoryKind::CpuScratch, scratch_bytes)?;
    let mut sharp_tile = vec![[0.0f32; 4]; edge * edge];
    blurred.map_tiles_in_place(governor, |tx, ty, interior_w, interior_h, blur_tile| {
        frame.read_tile(tx, ty, &mut sharp_tile)?;
        let x0 = tx as usize * edge;
        let y0 = ty as usize * edge;
        for row in 0..interior_h {
            let row_base = row * edge;
            for col in 0..interior_w {
                let p = sharp_tile[row_base + col];
                let b = blur_tile[row_base + col];
                let out = look.pixel(
                    (x0 + col, y0 + row),
                    (w, h),
                    [p[0], p[1], p[2]],
                    [b[0], b[1], b[2]],
                    amount,
                );
                blur_tile[row_base + col] = [out[0], out[1], out[2], p[3]];
            }
        }
        Ok(())
    })?;
    Ok(blurred)
}

/// Tiled [`crate::float::effects::focal_zoom`]. Each output tile reads a window
/// padded by [`crate::looks::zoom_reach`], edges clamped as the whole-frame
/// kernel clamps, so the result is bit-identical to the contiguous kernel. The
/// caller must have admitted a halo of at least that reach; `amount == 0`
/// returns a copy.
pub fn focal_zoom_tiled(
    frame: &TiledImage,
    amount: f32,
    governor: &MemoryGovernor,
) -> Result<TiledImage, TiledImageError> {
    check_amount(amount)?;
    if amount == 0.0 {
        return copy_tiled(frame, governor);
    }
    let edge = frame.edge as usize;
    let halo = crate::looks::zoom_reach(frame.width, frame.height, amount);
    let padded_edge = edge + 2 * halo as usize;
    let scratch_bytes = schedule::pixelate_scratch_bytes(frame.edge, halo);
    let _scratch_lease = governor.try_acquire(MemoryKind::CpuScratch, scratch_bytes)?;
    let mut padded = vec![[0.0f32; 4]; padded_edge * padded_edge];
    let mut tile_scratch = vec![[0.0f32; 4]; edge * edge];
    let (w, h) = (frame.width as usize, frame.height as usize);
    TiledImage::from_fn(
        frame.width,
        frame.height,
        frame.edge,
        frame.halo,
        frame.is_spilled(),
        governor,
        |tx, ty, interior_w, interior_h, out_tile| {
            frame.gather_padded_with_halo(tx, ty, halo, &mut tile_scratch, &mut padded)?;
            let view = TileView {
                pixels: &padded,
                padded_edge,
                halo: halo as usize,
                interior_w,
                interior_h,
            };
            let (x0, y0) = (tx as i64 * edge as i64, ty as i64 * edge as i64);
            for row in 0..interior_h {
                for col in 0..interior_w {
                    let (x, y) = (x0 as usize + col, y0 as usize + row);
                    let out = crate::looks::zoom_blur_rgb(
                        |sx, sy| {
                            let q = view.at(sx as i64 - x0, sy as i64 - y0);
                            [q[0], q[1], q[2]]
                        },
                        x,
                        y,
                        w,
                        h,
                        amount,
                    );
                    let src = view.at(col as i64, row as i64);
                    out_tile[row * edge + col] = [out[0], out[1], out[2], src[3]];
                }
            }
            Ok(())
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::float::{effects, geometry};

    fn governor() -> MemoryGovernor {
        MemoryGovernor::new(1 << 30).unwrap()
    }

    fn synthetic_linear(w: u32, h: u32) -> LinearImage {
        let pixels: Vec<[f32; 4]> = (0..(w * h) as usize)
            .map(|i| {
                let x = (i as u32 % w) as f32 / w.max(1) as f32;
                let y = (i as u32 / w) as f32 / h.max(1) as f32;
                let r = 0.05 + 1.4 * x + 0.2 * (i as f32 * 0.13).sin().abs();
                let g = 0.10 + 0.9 * y + 0.15 * (i as f32 * 0.07).cos().abs();
                let b = 0.02 + 0.7 * (1.0 - x * 0.5) + 0.1 * ((i % 17) as f32 / 17.0);
                [r, g, b, 1.0]
            })
            .collect();
        LinearImage::from_linear_rgba(w, h, pixels).unwrap()
    }

    fn assert_linear_close(a: &LinearImage, b: &LinearImage, abs_tol: f32, rel_tol: f32) {
        assert_eq!((a.width(), a.height()), (b.width(), b.height()));
        for (idx, (pa, pb)) in a.pixels().iter().zip(b.pixels()).enumerate() {
            for c in 0..4 {
                let diff = (pa[c] - pb[c]).abs();
                let limit = abs_tol.max(rel_tol * pa[c].abs().max(pb[c].abs()));
                assert!(
                    diff <= limit,
                    "pixel {idx} ch {c}: {} vs {} (diff {diff} > {limit})",
                    pa[c],
                    pb[c]
                );
            }
        }
    }

    #[test]
    fn memory_and_spilled_round_trip_and_spill_removes_file_on_drop() {
        let gov = governor();
        let src = synthetic_linear(73, 47);
        let mem = TiledImage::from_linear(&src, 16, 2, &gov).unwrap();
        assert!(!mem.is_spilled());
        assert_eq!(mem.tile_grid(), (5, 3));
        assert_eq!(mem.resident_bytes(), 5 * 3 * 16 * 16 * 16);
        assert_eq!(mem.to_linear_diagnostic().unwrap(), src);

        let spill = TiledImage::spill_from_linear(&src, 16, 2, &gov).unwrap();
        assert!(spill.is_spilled());
        assert_eq!(spill.resident_bytes(), 16 * 16 * 16);
        let spill_path = match &spill.storage {
            Storage::Spilled(s) => s.path.clone(),
            Storage::Memory(_) => unreachable!(),
        };
        assert!(spill_path.exists());
        assert_eq!(spill.to_linear_diagnostic().unwrap(), src);
        drop(spill);
        assert!(!spill_path.exists());
    }

    #[test]
    fn sharpen_tiled_matches_contiguous_across_tile_seams() {
        let gov = governor();
        let src = synthetic_linear(67, 53);
        let mut expected = src.clone();
        effects::sharpen(&mut expected, 0.85).unwrap();

        let mem = TiledImage::from_linear(&src, 16, 2, &gov).unwrap();
        let got_mem = sharpen_tiled_diagnostic(&mem, 0.85).unwrap();
        assert_linear_close(&got_mem, &expected, 1e-6, 1e-5);

        let spill = TiledImage::spill_from_linear(&src, 16, 2, &gov).unwrap();
        let got_spill = sharpen_to_tiled(&spill, 0.85, &gov)
            .unwrap()
            .to_linear_diagnostic()
            .unwrap();
        assert_linear_close(&got_spill, &expected, 1e-6, 1e-5);
    }

    #[test]
    fn parity_straighten_tiled_matches_contiguous_and_fills_the_frame() {
        let gov = governor();
        let src = synthetic_linear(50, 38);
        for (edge, halo, spill) in [(16u32, 4u32, true), (16, 4, false), (7, 2, true)] {
            let tiled = if spill {
                TiledImage::spill_from_linear(&src, edge, halo, &gov).unwrap()
            } else {
                TiledImage::from_linear(&src, edge, halo, &gov).unwrap()
            };
            for deg in [6.5f32, -6.5, 33.0] {
                let want = geometry::straighten_with(&src, deg, true).unwrap();
                let got = straighten_tiled_with(&tiled, deg, true, &gov)
                    .unwrap()
                    .to_linear_diagnostic()
                    .unwrap();
                assert_eq!((got.width(), got.height()), (50, 38));
                assert_linear_close(&got, &want, 1e-6, 1e-5);
                assert!(
                    got.pixels().iter().all(|p| p[3] == 1.0),
                    "edge {edge} deg {deg}: a pixel is not opaque"
                );
            }
            // The non-parity wrapper still grows the canvas.
            let grown = straighten_tiled(&tiled, 6.5, &gov)
                .unwrap()
                .to_linear_diagnostic()
                .unwrap();
            assert_eq!(
                (grown.width(), grown.height()),
                geometry::straighten_size(50, 38, 6.5)
            );
        }
    }

    #[test]
    fn geometry_and_blur_tiled_match_contiguous() {
        let gov = governor();
        let src = synthetic_linear(50, 38);
        let tiled = TiledImage::spill_from_linear(&src, 16, 4, &gov).unwrap();

        for turn in [QuarterTurn::Cw90, QuarterTurn::Cw180, QuarterTurn::Cw270] {
            let want = geometry::rotate(&src, turn);
            let got = rotate_tiled(&tiled, turn, &gov)
                .unwrap()
                .to_linear_diagnostic()
                .unwrap();
            assert_eq!(got, want);
        }

        for (h, v) in [(true, false), (false, true), (true, true)] {
            let want = geometry::flip(&src, h, v);
            let got = flip_tiled(&tiled, h, v, &gov)
                .unwrap()
                .to_linear_diagnostic()
                .unwrap();
            assert_eq!(got, want, "flip h={h} v={v}");
        }
        // The contiguous flip moves pixels exactly: the corners swap.
        let flipped = geometry::flip(&src, true, true);
        assert_eq!(flipped.pixels()[0], src.pixels()[50 * 38 - 1]);

        let want_crop = geometry::crop(&src, 7, 5, 31, 23).unwrap();
        let got_crop = crop_tiled(&tiled, 7, 5, 31, 23, &gov)
            .unwrap()
            .to_linear_diagnostic()
            .unwrap();
        assert_eq!(got_crop, want_crop);

        let want_str = geometry::straighten(&src, 6.5).unwrap();
        let got_str = straighten_tiled(&tiled, 6.5, &gov)
            .unwrap()
            .to_linear_diagnostic()
            .unwrap();
        assert_linear_close(&got_str, &want_str, 1e-6, 1e-5);

        let mut want_sf = src.clone();
        effects::soft_focus(&mut want_sf, 0.75, 0.25, 0.5, [0.45, 0.55]).unwrap();
        let got_sf = soft_focus_tiled(&tiled, 0.75, 0.25, 0.5, [0.45, 0.55], &gov)
            .unwrap()
            .to_linear_diagnostic()
            .unwrap();
        assert_linear_close(&got_sf, &want_sf, 1e-6, 1e-5);

        let mut want_glow = src.clone();
        effects::glow(&mut want_glow, 0.65, 0.35).unwrap();
        let got_glow = glow_tiled(&tiled, 0.65, 0.35, &gov)
            .unwrap()
            .to_linear_diagnostic()
            .unwrap();
        assert_linear_close(&got_glow, &want_glow, 1e-6, 1e-5);
    }

    #[test]
    fn parity_soft_focus_tiled_matches_contiguous_across_tile_seams() {
        let gov = governor();
        // 600 px long side: a half-resolution box radius of 4, odd tile seams.
        let src = synthetic_linear(600, 201);
        assert_eq!(crate::ops::soft_focus_parity_radius(600, 201), 4);
        let mut want = src.clone();
        crate::float::effects::soft_focus_parity(&mut want, 0.9, 0.1, 0.3, [0.45, 0.55]).unwrap();
        assert_ne!(want, src);
        for spill in [false, true] {
            let mut tiled = if spill {
                TiledImage::spill_from_linear(&src, 48, 2, &gov).unwrap()
            } else {
                TiledImage::from_linear(&src, 48, 2, &gov).unwrap()
            };
            soft_focus_parity_tiled(&mut tiled, 0.9, 0.1, 0.3, [0.45, 0.55], &gov).unwrap();
            assert_eq!(tiled.to_linear_diagnostic().unwrap(), want, "spill {spill}");
        }
    }

    #[test]
    fn parity_film_grain_tiled_matches_contiguous_across_tile_seams() {
        let gov = governor();
        let src = synthetic_linear(70, 37);
        let mut want = src.clone();
        crate::float::effects::film_grain_parity(&mut want, 0.5, 11, 0xbeef).unwrap();
        assert_ne!(want, src);
        for spill in [false, true] {
            let mut tiled = if spill {
                TiledImage::spill_from_linear(&src, 16, 2, &gov).unwrap()
            } else {
                TiledImage::from_linear(&src, 16, 2, &gov).unwrap()
            };
            film_grain_parity_tiled(&mut tiled, 0.5, 11, 0xbeef, &gov).unwrap();
            assert_eq!(tiled.to_linear_diagnostic().unwrap(), want, "spill {spill}");
        }
    }

    #[test]
    fn parity_red_eye_tiled_matches_contiguous_across_tile_seams() {
        let gov = governor();
        let mut src = synthetic_linear(70, 37);
        // A red band across tile seams, pale (ratio about 2.2) to strong.
        for (i, p) in src.pixels_mut().iter_mut().enumerate() {
            if (10..30).contains(&(i / 70)) {
                let k = (i % 70) as f32 / 70.0;
                p[..3].copy_from_slice(&[0.2 + 0.4 * k, 0.09 - 0.06 * k, 0.05]);
            }
        }
        let regions = [[0.1f32, 0.2, 0.5, 0.6], [0.55, 0.1, 0.4, 0.8]];
        let mut want = src.clone();
        crate::float::effects::red_eye_parity(&mut want, 0.9, &regions).unwrap();
        assert_ne!(want, src);
        for spill in [false, true] {
            let mut tiled = if spill {
                TiledImage::spill_from_linear(&src, 16, 2, &gov).unwrap()
            } else {
                TiledImage::from_linear(&src, 16, 2, &gov).unwrap()
            };
            red_eye_parity_tiled(&mut tiled, 0.9, &regions, &gov).unwrap();
            assert_eq!(tiled.to_linear_diagnostic().unwrap(), want, "spill {spill}");
        }
        let mut tiled = TiledImage::from_linear(&src, 16, 2, &gov).unwrap();
        assert!(red_eye_parity_tiled(&mut tiled, f32::NAN, &regions, &gov).is_err());
        assert!(red_eye_parity_tiled(&mut tiled, 1.0, &[[0.0, f32::NAN, 1.0, 1.0]], &gov).is_err());
    }
}
