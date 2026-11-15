//! Make a Poster (Picasa's "Poster Settings" dialog).
//!
//! Picasa cuts the edited render into an N x N grid of JPEG tiles beside the
//! source, named `<row>-<col>-<stem>.jpg`, each at source resolution divided
//! by N (measured: a 1024x768 photo at the default 2x2 gives four 512x384
//! tiles; no upscale). This module does the same for N = 2, 3 or 4.
//!
//! Overlap is Fotella's reading of Picasa's overlap option (unverified against
//! Picasa): neighbouring tiles share a strip as wide as `overlap_percent` of
//! the base tile side, half of it taken from each side of every inner edge.
//! The outer edges of the grid stay on the image border, so edge tiles grow
//! on their inner sides only.
//!
//! Naming never replaces a file. If any name of the set for `<stem>` is taken,
//! the whole set moves to `<stem>-2`, then `<stem>-3`, and so on, so the four
//! (or nine, or sixteen) tiles always share one stem.

use std::path::{Path, PathBuf};

use crate::{export_rgba_with_options, ExportError, ExportFormat, ExportOptions, MetadataPolicy};

/// The grid sizes the dialog offers.
pub const POSTER_GRIDS: [u8; 3] = [2, 3, 4];
/// The default grid (200%).
pub const DEFAULT_POSTER_GRID: u8 = 2;
/// The largest overlap, in percent of the base tile side.
pub const MAX_POSTER_OVERLAP: u8 = 50;
/// How many stems (`a`, `a-2`, ...) are tried before giving up.
const POSTER_STEMS: u32 = 999;

/// What the Poster Settings dialog chooses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PosterSettings {
    /// Tiles per side: 2, 3 or 4.
    pub grid: u8,
    /// Overlap in percent of the base tile side, `0..=50`.
    pub overlap_percent: u8,
}

impl Default for PosterSettings {
    fn default() -> Self {
        PosterSettings {
            grid: DEFAULT_POSTER_GRID,
            overlap_percent: 0,
        }
    }
}

impl PosterSettings {
    pub fn validate(&self) -> Result<(), String> {
        if !POSTER_GRIDS.contains(&self.grid) {
            return Err("The poster grid is 2x2, 3x3 or 4x4".into());
        }
        if self.overlap_percent > MAX_POSTER_OVERLAP {
            return Err(format!("The overlap is at most {MAX_POSTER_OVERLAP}%"));
        }
        Ok(())
    }
}

/// The pixel rectangle `(x, y, width, height)` of tile (`row`, `col`).
pub fn tile_rect(
    width: u32,
    height: u32,
    settings: &PosterSettings,
    row: u32,
    col: u32,
) -> (u32, u32, u32, u32) {
    let n = u32::from(settings.grid);
    let edge = |len: u32, i: u32| (u64::from(len) * u64::from(i) / u64::from(n)) as u32;
    let (x0, x1) = (edge(width, col), edge(width, col + 1));
    let (y0, y1) = (edge(height, row), edge(height, row + 1));
    let pct = u64::from(settings.overlap_percent);
    // Half the shared strip, taken from each side of an inner edge.
    let ox = (u64::from(width / n) * pct).div_ceil(200) as u32;
    let oy = (u64::from(height / n) * pct).div_ceil(200) as u32;
    let x0 = if col == 0 { x0 } else { x0.saturating_sub(ox) };
    let x1 = if col + 1 == n {
        x1
    } else {
        (x1 + ox).min(width)
    };
    let y0 = if row == 0 { y0 } else { y0.saturating_sub(oy) };
    let y1 = if row + 1 == n {
        y1
    } else {
        (y1 + oy).min(height)
    };
    (x0, y0, x1 - x0, y1 - y0)
}

/// The tile file name: `<row>-<col>-<stem>.jpg`.
pub fn tile_name(row: u32, col: u32, stem: &str) -> String {
    format!("{row}-{col}-{stem}.jpg")
}

/// Cut `rgba` (`width` x `height`) into the grid and write the JPEG tiles into
/// `dir`. `source` is the photo the render came from (its colour profile is
/// read for the conversion; metadata is stripped). Returns the written paths in
/// row-major order. Nothing existing is replaced; on a failure the tiles this
/// call wrote are removed.
pub fn write_poster(
    width: u32,
    height: u32,
    rgba: &[u8],
    source: &Path,
    dir: &Path,
    settings: &PosterSettings,
) -> Result<Vec<PathBuf>, String> {
    settings.validate()?;
    let n = u32::from(settings.grid);
    if width < n || height < n {
        return Err(format!(
            "A {width}x{height} photo is too small for a {n}x{n} poster"
        ));
    }
    let base = source
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "photo".into());
    let stem = (1..=POSTER_STEMS)
        .map(|k| {
            if k == 1 {
                base.clone()
            } else {
                format!("{base}-{k}")
            }
        })
        .find(|stem| (0..n).all(|r| (0..n).all(|c| !dir.join(tile_name(r, c, stem)).exists())))
        .ok_or_else(|| format!("{POSTER_STEMS} posters of {base} already exist"))?;
    let options = ExportOptions::default();
    let mut written: Vec<PathBuf> = Vec::new();
    for r in 0..n {
        for c in 0..n {
            let (x, y, w, h) = tile_rect(width, height, settings, r, c);
            let mut tile = Vec::with_capacity(w as usize * h as usize * 4);
            for row in y..y + h {
                let at = (row as usize * width as usize + x as usize) * 4;
                tile.extend_from_slice(&rgba[at..at + w as usize * 4]);
            }
            let path = dir.join(tile_name(r, c, &stem));
            let result = export_rgba_with_options(
                w,
                h,
                &tile,
                ExportFormat::Jpeg,
                &path,
                MetadataPolicy::Strip(source),
                &options,
                None,
            );
            match result {
                Ok(_) => written.push(path),
                Err(e) => {
                    for p in &written {
                        let _ = std::fs::remove_file(p);
                    }
                    return Err(describe(&path, e));
                }
            }
        }
    }
    Ok(written)
}

fn describe(path: &Path, e: ExportError) -> String {
    format!("{}: {e}", path.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_cover_the_image_and_halve_it_at_the_default() {
        let s = PosterSettings::default();
        let mut area = 0;
        for r in 0..2 {
            for c in 0..2 {
                let (x, y, w, h) = tile_rect(1024, 768, &s, r, c);
                assert_eq!((w, h), (512, 384));
                assert_eq!((x, y), (c * 512, r * 384));
                area += w * h;
            }
        }
        assert_eq!(area, 1024 * 768);
    }

    #[test]
    fn overlap_grows_inner_edges_only() {
        let s = PosterSettings {
            grid: 2,
            overlap_percent: 10,
        };
        // Strip = 10% of 512 = 51.2, half each side = 26 (rounded up).
        assert_eq!(tile_rect(1024, 768, &s, 0, 0), (0, 0, 538, 404));
        assert_eq!(tile_rect(1024, 768, &s, 1, 1), (486, 364, 538, 404));
    }

    #[test]
    fn odd_sizes_still_tile_without_gaps() {
        let s = PosterSettings {
            grid: 3,
            overlap_percent: 0,
        };
        let mut cover = vec![0u8; 100 * 77];
        for r in 0..3 {
            for c in 0..3 {
                let (x, y, w, h) = tile_rect(100, 77, &s, r, c);
                for yy in y..y + h {
                    for xx in x..x + w {
                        cover[(yy * 100 + xx) as usize] += 1;
                    }
                }
            }
        }
        assert!(cover.iter().all(|&n| n == 1));
    }
}
