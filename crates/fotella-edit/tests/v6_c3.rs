//! Auto Color real-photo harness (autocolor-framework HARNESS.md sections 1 to 5,
//! docs/auto-color-gate-n/Q5-ELIGIBILITY-v1.md, GATE-N.md).
//!
//! Two kinds of test live here.
//!
//! * Ordinary tests are synthetic and self-contained. They never read
//!   `PICASA_TOOLCHAIN`, any `AUTOCOLOR_*` variable or a user path, so they run
//!   on every CI platform. They cover the 32-bit wrap fixtures of Picasa's white
//!   estimate against an independent integer oracle, neutral controls, the
//!   one-level neutral exception, and the harness's own helpers (SHA-256,
//!   percentiles, orientation, tile ROI, path safety).
//! * `prepare_inputs` and `measure_fixtures` are `#[ignore]`d and driven by
//!   `AUTOCOLOR_MANIFEST` and `AUTOCOLOR_OUTPUT`.
//!
//! Manifest (`testphotos/autocolor/manifest.json`, schema_version 1; paths are
//! relative to `testphotos/`, which is the manifest directory's parent):
//! `fixtures` and `q5` are two lists of the same entry shape. Entry keys: `id`
//! (unique), `kind` (`test1`, `rgbgrey`, `neutral_cast`, `region`, `q5`, `negative`),
//! `source`, `source_sha256`, `provenance`, `canonical` (PNG path),
//! `oriented_dims` `[w, h]`, `exif_orientation`, `roi` `[x, y, w, h]` in
//! oriented full-resolution pixels (may be null for `q5`), `roi_mask`
//! (`none`, `clip_dark_v1`, `tiles_v1`, `tiles_neg_v1`, `tiles_neg_v2`, `tiles_band_v1`), `neutrality_label` (a string, or for
//! `q5` an object `{"class": ..., "reviewer": ...}` with class one of `paper`,
//! `snow`, `white_or_grey_paint`, `grey_concrete_or_stone`), `reference`
//! (`{"autocolor": {path, sha256}, "noedit": {path, sha256}}` or null, only
//! allowed for `q5`) and `tolerances` (`v3`, `v4`, `v5` objects).
//! `prepare_inputs` writes per-fixture sidecars under
//! `autocolor/provenance/<id>.json` and never rewrites the manifest.

// Per-channel index loops and 4-byte pixel chunking are the clearest form for
// the statistics here; the lint's rewrites would obscure the channel maths.
#![allow(clippy::chunks_exact_to_as_chunks, clippy::needless_range_loop)]

use fotella_edit::{
    analysis_sample, analysis_scale, auto_color_sampled, auto_color_v6, migrate_final_crop,
    neutral_balance_from_sample, picasa_neutral_balance_from_sample, promote_v1_to_final_crop,
    render, EditStack, FloatStack, NeutralBalance, Op, RenderVersion, Rendered, StackRecord,
};
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

/// Source identity handed to the renderer, so seeded ops are deterministic.
const SOURCE_ID: u64 = 0x5EED;
const SCHEMA_VERSION: u64 = 1;
const PROVENANCE_DIR: &str = "autocolor/provenance";

type Res<T> = Result<T, String>;

// ---------------------------------------------------------------------------
// SHA-256 (the lockfile has no sha2 and tests may not add a package).
// ---------------------------------------------------------------------------

#[rustfmt::skip]
const SHA_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for block in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, c) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([c[0], c[1], c[2], c[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let mut v = h;
        for i in 0..64 {
            let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
            let ch = (v[4] & v[5]) ^ (!v[4] & v[6]);
            let t1 = v[7]
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA_K[i])
                .wrapping_add(w[i]);
            let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
            let maj = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
            let t2 = s0.wrapping_add(maj);
            v = [
                t1.wrapping_add(t2),
                v[0],
                v[1],
                v[2],
                v[3].wrapping_add(t1),
                v[4],
                v[5],
                v[6],
            ];
        }
        for i in 0..8 {
            h[i] = h[i].wrapping_add(v[i]);
        }
    }
    h.iter().map(|x| format!("{x:08x}")).collect()
}

// ---------------------------------------------------------------------------
// Pixels, orientation, statistics.
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Img {
    w: u32,
    h: u32,
    rgba: Vec<u8>,
}

fn read_img(path: &Path) -> Res<Img> {
    let d = fotella_image::decode_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Img {
        w: d.width,
        h: d.height,
        rgba: d.rgba,
    })
}

/// `img` with EXIF orientation `code` (1..=8) applied.
fn orient(img: &Img, code: u8) -> Img {
    let (w, h) = (img.w as usize, img.h as usize);
    let (ow, oh) = if code >= 5 { (h, w) } else { (w, h) };
    let mut out = vec![0u8; ow * oh * 4];
    for y in 0..oh {
        for x in 0..ow {
            let (sx, sy) = match code {
                1 => (x, y),
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                8 => (w - 1 - y, x),
                _ => unreachable!("EXIF orientation is 1..=8"),
            };
            let (s, d) = ((sy * w + sx) * 4, (y * ow + x) * 4);
            out[d..d + 4].copy_from_slice(&img.rgba[s..s + 4]);
        }
    }
    Img {
        w: ow as u32,
        h: oh as u32,
        rgba: out,
    }
}

/// Mean absolute RGB difference over every `stride`th pixel in both axes.
fn mad_strided(a: &Img, b: &Img, stride: usize) -> f64 {
    assert_eq!((a.w, a.h), (b.w, b.h));
    let (w, h) = (a.w as usize, a.h as usize);
    let (mut sum, mut n) = (0u64, 0u64);
    for y in (0..h).step_by(stride) {
        for x in (0..w).step_by(stride) {
            let i = (y * w + x) * 4;
            for c in 0..3 {
                sum += u64::from(a.rgba[i + c].abs_diff(b.rgba[i + c]));
                n += 1;
            }
        }
    }
    sum as f64 / n.max(1) as f64
}

/// The EXIF orientation that, applied to `reference`, best matches `canon`
/// (minimum MAD over the orientations whose dimensions fit). Dimensions must
/// then match, or this is an error.
fn best_orientation(canon: &Img, reference: &Img) -> Res<(u8, f64)> {
    let mut best: Option<(u8, f64)> = None;
    for code in 1..=8u8 {
        let (ow, oh) = if code >= 5 {
            (reference.h, reference.w)
        } else {
            (reference.w, reference.h)
        };
        if (ow, oh) != (canon.w, canon.h) {
            continue;
        }
        let t = orient(reference, code);
        let m = mad_strided(canon, &t, 3);
        if best.is_none_or(|(_, bm)| m < bm) {
            best = Some((code, m));
        }
    }
    best.ok_or_else(|| {
        format!(
            "no orientation of the {}x{} reference matches the {}x{} canonical input",
            reference.w, reference.h, canon.w, canon.h
        )
    })
}

#[derive(Clone, Debug, PartialEq)]
struct Stats {
    n: u64,
    mean: [f64; 3],
    p05: [f64; 3],
    p95: [f64; 3],
}

/// Nearest-rank lower percentile (numpy `method='lower'`): the sorted value at
/// index `floor((n - 1) * q)`.
fn percentile_hist(hist: &[u64; 256], n: u64, q: f64) -> u8 {
    let idx = ((n - 1) as f64 * q).floor() as u64;
    let mut cum = 0u64;
    for (v, &c) in hist.iter().enumerate() {
        cum += c;
        if cum > idx {
            return v as u8;
        }
    }
    255
}

fn stats_from_hists(hist: &[[u64; 256]; 3], n: u64) -> Option<Stats> {
    if n == 0 {
        return None;
    }
    let mut s = Stats {
        n,
        mean: [0.0; 3],
        p05: [0.0; 3],
        p95: [0.0; 3],
    };
    for c in 0..3 {
        let sum: u64 = hist[c].iter().enumerate().map(|(v, &k)| v as u64 * k).sum();
        s.mean[c] = sum as f64 / n as f64;
        s.p05[c] = f64::from(percentile_hist(&hist[c], n, 0.05));
        s.p95[c] = f64::from(percentile_hist(&hist[c], n, 0.95));
    }
    Some(s)
}

/// Statistics of the pixels `mask` selects (all pixels when `None`).
fn stats(rgba: &[u8], mask: Option<&[bool]>) -> Option<Stats> {
    let mut hist = [[0u64; 256]; 3];
    let mut n = 0u64;
    for (i, px) in rgba.chunks_exact(4).enumerate() {
        if mask.is_some_and(|m| !m[i]) {
            continue;
        }
        for c in 0..3 {
            hist[c][usize::from(px[c])] += 1;
        }
        n += 1;
    }
    stats_from_hists(&hist, n)
}

fn ptp(a: [f64; 3]) -> f64 {
    a.iter().cloned().fold(f64::MIN, f64::max) - a.iter().cloned().fold(f64::MAX, f64::min)
}

fn range(s: &Stats) -> [f64; 3] {
    [0, 1, 2].map(|c| s.p95[c] - s.p05[c])
}

fn abs_diff3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|c| (a[c] - b[c]).abs())
}

fn max3(a: [f64; 3]) -> f64 {
    a.into_iter().fold(f64::MIN, f64::max)
}

/// The three cross-channel spreads (max - min over R, G, B) of mean, p05, p95.
fn spreads(s: &Stats) -> (f64, f64, f64) {
    (ptp(s.mean), ptp(s.p05), ptp(s.p95))
}

/// Literal Q5: every spread at most `limit`.
fn q5_pass(s: &Stats, limit: f64) -> bool {
    let (m, a, b) = spreads(s);
    m <= limit && a <= limit && b <= limit
}

fn max_pixel_err(a: &[u8], b: &[u8], mask: Option<&[bool]>) -> u8 {
    let mut m = 0u8;
    for (i, (x, y)) in a.chunks_exact(4).zip(b.chunks_exact(4)).enumerate() {
        if mask.is_some_and(|k| !k[i]) {
            continue;
        }
        for c in 0..3 {
            m = m.max(x[c].abs_diff(y[c]));
        }
    }
    m
}

// ---------------------------------------------------------------------------
// JSON helpers. Finite numbers only.
// ---------------------------------------------------------------------------

fn num(x: f64) -> Value {
    assert!(x.is_finite(), "non-finite measurement {x}");
    json!(x)
}

fn arr3(a: [f64; 3]) -> Value {
    json!([num(a[0]), num(a[1]), num(a[2])])
}

fn stats_json(s: &Stats) -> Value {
    let (m, a, b) = spreads(s);
    json!({
        "n": s.n,
        "mean": arr3(s.mean),
        "p05": arr3(s.p05),
        "p95": arr3(s.p95),
        "range": arr3(range(s)),
        "spread": {"mean": num(m), "p05": num(a), "p95": num(b)},
    })
}

fn opt_stats_json(s: &Option<Stats>) -> Value {
    s.as_ref().map_or(Value::Null, stats_json)
}

fn get<'a>(v: &'a Value, k: &str) -> Res<&'a Value> {
    v.get(k).ok_or_else(|| format!("missing key `{k}`"))
}

fn get_str<'a>(v: &'a Value, k: &str) -> Res<&'a str> {
    get(v, k)?
        .as_str()
        .ok_or_else(|| format!("`{k}` is not a string"))
}

fn get_f64(v: &Value, k: &str) -> Res<f64> {
    get(v, k)?
        .as_f64()
        .ok_or_else(|| format!("`{k}` is not a number"))
}

// ---------------------------------------------------------------------------
// Manifest.
// ---------------------------------------------------------------------------

/// `root` joined with a manifest-relative path, rejecting anything that could
/// leave it: absolute paths, `..`, `.`, drive prefixes, separators of the other
/// platform and colons.
fn safe_join(root: &Path, rel: &str) -> Res<PathBuf> {
    if rel.is_empty() || rel.contains('\\') || rel.contains(':') {
        return Err(format!("unsafe manifest path `{rel}`"));
    }
    let p = Path::new(rel);
    if rel
        .split('/')
        .any(|s| s.is_empty() || s == "." || s == "..")
    {
        return Err(format!("unsafe manifest path `{rel}`"));
    }
    if p.is_absolute() || !p.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(format!("unsafe manifest path `{rel}`"));
    }
    Ok(root.join(p))
}

#[derive(Debug)]
struct Manifest {
    /// `testphotos/`.
    root: PathBuf,
    fixtures: Vec<Value>,
}

fn load_manifest(path: &Path) -> Res<Manifest> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("manifest: {e}"))?;
    if v.get("schema_version").and_then(Value::as_u64) != Some(SCHEMA_VERSION) {
        return Err("manifest schema_version must be 1".into());
    }
    let mut fixtures = Vec::new();
    for list in ["fixtures", "q5"] {
        if let Some(a) = v.get(list) {
            fixtures.extend(
                a.as_array()
                    .ok_or_else(|| format!("`{list}` is not a list"))?
                    .iter()
                    .cloned(),
            );
        }
    }
    let mut seen = HashSet::new();
    for f in &fixtures {
        let id = get_str(f, "id")?;
        if !seen.insert(id.to_string()) {
            return Err(format!("duplicate fixture id `{id}`"));
        }
        if !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Err(format!("fixture id `{id}` has unsafe characters"));
        }
    }
    let root = path
        .parent()
        .and_then(Path::parent)
        .ok_or("manifest must sit in testphotos/<dir>/")?
        .to_path_buf();
    Ok(Manifest { root, fixtures })
}

fn manifest_from_env() -> Res<Manifest> {
    let p = std::env::var("AUTOCOLOR_MANIFEST").map_err(|_| "AUTOCOLOR_MANIFEST is not set")?;
    load_manifest(Path::new(&p))
}

fn revision() -> String {
    std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "unknown".into())
}

fn provenance_path(root: &Path, id: &str) -> PathBuf {
    root.join(PROVENANCE_DIR).join(format!("{id}.json"))
}

// ---------------------------------------------------------------------------
// prepare_inputs.
// ---------------------------------------------------------------------------

fn prepare_one(root: &Path, fx: &Value, rev: &str) -> Res<()> {
    let id = get_str(fx, "id")?;
    let src = safe_join(root, get_str(fx, "source")?)?;
    let ext = src
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !["jpg", "jpeg", "png", "tif", "tiff"].contains(&ext.as_str()) {
        return Err(format!(
            "`.{ext}` needs an explicit RAW develop recipe and canonical PNG; refusing to substitute a preview"
        ));
    }
    let bytes = std::fs::read(&src).map_err(|e| format!("{}: {e}", src.display()))?;
    let sha = sha256_hex(&bytes);
    if sha != get_str(fx, "source_sha256")? {
        return Err(format!("source sha256 {sha} differs from the manifest"));
    }
    let wd = fotella_image::decode_working_file(&src).map_err(|e| format!("decode: {e}"))?;
    let (w, h) = (wd.image.width(), wd.image.height());
    let rgba = wd.image.to_srgb8();
    if rgba.chunks_exact(4).any(|p| p[3] != 255) {
        return Err("transparent pixels are not allowed".into());
    }
    if let Some(d) = fx.get("oriented_dims").and_then(Value::as_array) {
        let want = (
            d.first().and_then(Value::as_u64),
            d.get(1).and_then(Value::as_u64),
        );
        if want != (Some(u64::from(w)), Some(u64::from(h))) {
            return Err(format!("decoded {w}x{h}, manifest says {d:?}"));
        }
    }
    if let Some(o) = fx.get("exif_orientation").and_then(Value::as_u64) {
        if o != u64::from(wd.orientation) {
            return Err(format!(
                "decoder applied orientation {}, manifest says {o}",
                wd.orientation
            ));
        }
    }
    let rgb: Vec<u8> = rgba
        .chunks_exact(4)
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    let png = safe_join(root, get_str(fx, "canonical")?)?;
    if let Some(dir) = png.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    image::RgbImage::from_raw(w, h, rgb)
        .ok_or("rgb buffer size")?
        .save(&png)
        .map_err(|e| format!("write {}: {e}", png.display()))?;
    let back = read_img(&png)?;
    if (back.w, back.h) != (w, h) || back.rgba != rgba {
        return Err("reopened canonical PNG differs from the decoded pixels".into());
    }
    let plain = read_img(&src)?;
    let plain_max = if (plain.w, plain.h) == (w, h) {
        json!(max_pixel_err(&plain.rgba, &rgba, None))
    } else {
        Value::Null
    };
    let side = json!({
        "schema_version": SCHEMA_VERSION,
        "id": id,
        "decoder_revision": rev,
        "source_sha256": sha,
        "source_colour": format!("{:?}", wd.source),
        "orientation_applied": wd.orientation,
        "width": w,
        "height": h,
        "canonical": get_str(fx, "canonical")?,
        "canonical_png_sha256": sha256_hex(&std::fs::read(&png).map_err(|e| e.to_string())?),
        "canonical_pixel_sha256": sha256_hex(&rgba),
        "reopened_identical": true,
        "max_abs_vs_plain_decode_file": plain_max,
    });
    let sp = provenance_path(root, id);
    std::fs::create_dir_all(sp.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(&sp, serde_json::to_string_pretty(&side).unwrap() + "\n")
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[test]
#[ignore = "needs AUTOCOLOR_MANIFEST and the staged originals"]
fn prepare_inputs() {
    let m = manifest_from_env().expect("manifest");
    let rev = revision();
    let mut failed = Vec::new();
    for fx in &m.fixtures {
        let id = get_str(fx, "id").unwrap_or("?");
        match prepare_one(&m.root, fx, &rev) {
            Ok(()) => eprintln!("prepared {id}"),
            Err(e) => {
                eprintln!("FAILED {id}: {e}");
                failed.push(format!("{id}: {e}"));
            }
        }
    }
    assert!(failed.is_empty(), "prepare failures: {failed:#?}");
}

// ---------------------------------------------------------------------------
// Region masks and Q5 eligibility (Q5-ELIGIBILITY-v1.md; input only).
// ---------------------------------------------------------------------------

const TILE_GRID: usize = 32;
const ELIGIBLE_CLASSES: [&str; 4] = [
    "paper",
    "snow",
    "white_or_grey_paint",
    "grey_concrete_or_stone",
];

struct Elig {
    mask: Vec<bool>,
    json: Value,
    eligible: bool,
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

/// The rule of Q5-ELIGIBILITY-v1.md on the decoded input only. Choices the
/// rule leaves open (recorded in the output): tile bounds are
/// `floor(i * size / 32)`; tile R/G and B/G are ratios of tile channel means;
/// the median is over tiles with a positive green mean, the mean of the two
/// middle values when the count is even; the ROI is the largest 4-connected
/// set (first in row-major order on a tie); feasibility scales R and B to the
/// green mean, rounds to a byte and clamps.
fn eligibility(img: &Img, class: Option<&str>) -> Elig {
    eligibility_tol(img, class, 0.01)
}

/// `eligibility` with the tile tolerance as a parameter (the negative-control
/// rules use +/-3% (v1) and +/-8% (v2) for the dominant region).
fn eligibility_tol(img: &Img, class: Option<&str>, tol: f64) -> Elig {
    let (w, h) = (img.w as usize, img.h as usize);
    let bound = |i: usize, size: usize| i * size / TILE_GRID;
    let mut sum = vec![[0u64; 3]; TILE_GRID * TILE_GRID];
    let mut cnt = vec![0u64; TILE_GRID * TILE_GRID];
    for ty in 0..TILE_GRID {
        for tx in 0..TILE_GRID {
            let t = ty * TILE_GRID + tx;
            for y in bound(ty, h)..bound(ty + 1, h) {
                for x in bound(tx, w)..bound(tx + 1, w) {
                    let i = (y * w + x) * 4;
                    for c in 0..3 {
                        sum[t][c] += u64::from(img.rgba[i + c]);
                    }
                    cnt[t] += 1;
                }
            }
        }
    }
    let ratio = |t: usize, c: usize| -> Option<f64> {
        (cnt[t] > 0 && sum[t][1] > 0).then(|| sum[t][c] as f64 / sum[t][1] as f64)
    };
    let rg: Vec<Option<f64>> = (0..sum.len()).map(|t| ratio(t, 0)).collect();
    let bg: Vec<Option<f64>> = (0..sum.len()).map(|t| ratio(t, 2)).collect();
    let med = |v: &[Option<f64>]| {
        let k: Vec<f64> = v.iter().flatten().cloned().collect();
        (!k.is_empty()).then(|| median(k))
    };
    let (mrg, mbg) = (med(&rg), med(&bg));
    let within = |v: Option<f64>, m: Option<f64>| match (v, m) {
        (Some(v), Some(m)) => (v - m).abs() <= tol * m,
        _ => false,
    };
    let ok: Vec<bool> = (0..sum.len())
        .map(|t| within(rg[t], mrg) && within(bg[t], mbg))
        .collect();
    let mut seen = vec![false; ok.len()];
    let mut best: Vec<usize> = Vec::new();
    for s in 0..ok.len() {
        if !ok[s] || seen[s] {
            continue;
        }
        let (mut comp, mut stack) = (Vec::new(), vec![s]);
        seen[s] = true;
        while let Some(t) = stack.pop() {
            comp.push(t);
            let (tx, ty) = (t % TILE_GRID, t / TILE_GRID);
            let mut nb = Vec::with_capacity(4);
            if tx > 0 {
                nb.push(t - 1);
            }
            if tx + 1 < TILE_GRID {
                nb.push(t + 1);
            }
            if ty > 0 {
                nb.push(t - TILE_GRID);
            }
            if ty + 1 < TILE_GRID {
                nb.push(t + TILE_GRID);
            }
            for u in nb {
                if ok[u] && !seen[u] {
                    seen[u] = true;
                    stack.push(u);
                }
            }
        }
        if comp.len() > best.len() {
            best = comp;
        }
    }
    let mut mask = vec![false; w * h];
    for &t in &best {
        let (tx, ty) = (t % TILE_GRID, t / TILE_GRID);
        for y in bound(ty, h)..bound(ty + 1, h) {
            for x in bound(tx, w)..bound(tx + 1, w) {
                mask[y * w + x] = true;
            }
        }
    }
    let tiles = TILE_GRID * TILE_GRID;
    let dominance_ok = best.len() * 2 >= tiles;
    // Clipping, feasibility and non-triviality on the ROI pixels.
    let (mut roi_n, mut clipped) = (0u64, 0u64);
    let mut hist = [[0u64; 256]; 3];
    for (i, px) in img.rgba.chunks_exact(4).enumerate() {
        if !mask[i] {
            continue;
        }
        roi_n += 1;
        if px[..3].iter().any(|&v| v <= 1 || v >= 254) {
            clipped += 1;
        }
        for c in 0..3 {
            hist[c][usize::from(px[c])] += 1;
        }
    }
    let in_stats = stats_from_hists(&hist, roi_n);
    let clip_frac = if roi_n > 0 {
        clipped as f64 / roi_n as f64
    } else {
        1.0
    };
    let clipping_ok = roi_n > 0 && clip_frac < 0.001;
    let (mut feas, mut feas_ok, mut nontrivial, mut nontrivial_ok) =
        (Value::Null, false, Value::Null, false);
    if let Some(s) = &in_stats {
        let target = s.mean[1];
        let mut sh = [[0u64; 256]; 3];
        for c in 0..3 {
            let gain = if s.mean[c] > 0.0 {
                target / s.mean[c]
            } else {
                1.0
            };
            for (v, &k) in hist[c].iter().enumerate() {
                let nv = (v as f64 * gain).round().clamp(0.0, 255.0) as usize;
                sh[c][nv] += k;
            }
        }
        let f = stats_from_hists(&sh, roi_n).unwrap();
        let (_, p05s, p95s) = spreads(&f);
        feas_ok = p05s <= 2.0 && p95s <= 2.0;
        feas = json!({"p05_spread": num(p05s), "p95_spread": num(p95s), "ok": feas_ok});
        let cast = ptp(s.mean);
        nontrivial_ok = cast >= 4.0;
        nontrivial = json!({"mean_spread": num(cast), "ok": nontrivial_ok});
    }
    let label_ok = class.is_some_and(|c| ELIGIBLE_CLASSES.contains(&c));
    let eligible = label_ok && dominance_ok && clipping_ok && feas_ok && nontrivial_ok && roi_n > 0;
    let json = json!({
        "rule": "Q5-ELIGIBILITY-v1",
        "label": {"class": class, "ok": label_ok},
        "tile_roi": {
            "grid": TILE_GRID,
            "tiles": best.len(),
            "fraction": num(best.len() as f64 / tiles as f64),
            "pixels": roi_n,
            "median_r_over_g": mrg,
            "median_b_over_g": mbg,
        },
        "dominance": {"ok": dominance_ok},
        "clipping": {"fraction": num(clip_frac), "ok": clipping_ok},
        "feasibility": feas,
        "non_trivial": nontrivial,
        "eligible": eligible,
        "choices": [
            "tile bounds floor(i*size/32)",
            "tile R/G and B/G are ratios of tile channel means",
            "median over tiles with positive green mean; mean of the two middle values when even",
            "largest 4-connected set, first in row-major order on a tie",
            "feasibility scales R and B to the green mean, rounds to byte, clamps; nearest-rank lower percentiles",
            "dominance is tiles*2 >= 1024",
        ],
    });
    Elig {
        mask,
        json,
        eligible,
    }
}

/// The fixture's ROI mask over the canonical input.
fn roi_mask(fx: &Value, img: &Img, tile: &Elig) -> Res<Vec<bool>> {
    let (w, h) = (img.w as usize, img.h as usize);
    match get_str(fx, "roi_mask")? {
        "tiles_v1" => Ok(tile.mask.clone()),
        // Negative-control dominant region (NEGATIVE-CONTROLS-v1 +/-3%, v2 +/-8%).
        "tiles_neg_v1" => Ok(eligibility_tol(img, None, 0.03).mask),
        "tiles_neg_v2" => Ok(eligibility_tol(img, None, 0.08).mask),
        // Pale-band negatives (NEGATIVE-CONTROLS-BAND-v1, +/-4%).
        "tiles_band_v1" => Ok(eligibility_tol(img, None, 0.04).mask),
        kind @ ("none" | "clip_dark_v1") => {
            let r = get(fx, "roi")?
                .as_array()
                .filter(|a| a.len() == 4)
                .ok_or("roi must be [x, y, w, h]")?;
            let v: Vec<usize> = r
                .iter()
                .map(|n| n.as_u64().map(|n| n as usize))
                .collect::<Option<_>>()
                .ok_or("roi entries must be integers")?;
            let (x, y, rw, rh) = (v[0], v[1], v[2], v[3]);
            if rw == 0 || rh == 0 || x + rw > w || y + rh > h {
                return Err(format!("roi {v:?} is outside the {w}x{h} image"));
            }
            let mut m = vec![false; w * h];
            for yy in y..y + rh {
                for xx in x..x + rw {
                    let i = yy * w + xx;
                    let p = &img.rgba[i * 4..i * 4 + 3];
                    let keep = kind == "none" || {
                        let (r, g, b) = (f64::from(p[0]), f64::from(p[1]), f64::from(p[2]));
                        p.iter().max().copied().unwrap() < 250
                            && 0.2126 * r + 0.7152 * g + 0.0722 * b >= 20.0
                    };
                    m[i] = keep;
                }
            }
            Ok(m)
        }
        other => Err(format!("unknown roi_mask `{other}`")),
    }
}

// ---------------------------------------------------------------------------
// Rendering (HARNESS section 3).
// ---------------------------------------------------------------------------

fn round4(g: f32) -> f32 {
    (g * 1e4).round() / 1e4
}

fn stored(b: NeutralBalance) -> NeutralBalance {
    NeutralBalance {
        l: round4(b.l),
        m: round4(b.m),
        s: round4(b.s),
    }
}

fn gains_json(b: Option<NeutralBalance>) -> Value {
    b.map_or(Value::Null, |b| {
        json!([
            num(f64::from(b.l)),
            num(f64::from(b.m)),
            num(f64::from(b.s))
        ])
    })
}

/// Render `balance` (or an empty stack) over the full `rgba` at `version`.
fn render_balance(
    version: RenderVersion,
    balance: Option<NeutralBalance>,
    w: u32,
    h: u32,
    rgba: &[u8],
) -> Res<Vec<u8>> {
    let ops: Vec<Op> = balance.map(Op::NeutralBalance).into_iter().collect();
    let err = |e: fotella_edit::EditError| format!("{e}");
    let record = match version {
        RenderVersion::V3 => {
            let v2 = StackRecord::V2(FloatStack::from_ops(ops).map_err(err)?);
            migrate_final_crop(&v2, w, h).map_err(err)?
        }
        RenderVersion::V4 => {
            StackRecord::V1(EditStack::from_ops(ops).map_err(err)?.with_parity(true))
        }
        RenderVersion::V5 => {
            let stack = EditStack::from_ops(ops).map_err(err)?.with_parity(true);
            promote_v1_to_final_crop(&stack, w, h).map_err(err)?
        }
        RenderVersion::V6 => {
            let mut stack = fotella_edit::FinalCropStack::empty_v6();
            stack.set_group(ops).map_err(err)?;
            StackRecord::V3(stack)
        }
        v => return Err(format!("unsupported render version {v:?}")),
    };
    if record.render_version() != version {
        return Err(format!(
            "record is {:?}, wanted {version:?}",
            record.render_version()
        ));
    }
    let out = match render(&record, w, h, rgba, SOURCE_ID).map_err(err)? {
        Rendered::Byte {
            width,
            height,
            rgba,
        } => (width, height, rgba),
        Rendered::Float(img) => (img.width(), img.height(), img.to_srgb8()),
    };
    if (out.0, out.1) != (w, h) {
        return Err(format!("render changed size to {}x{}", out.0, out.1));
    }
    Ok(out.2)
}

// ---------------------------------------------------------------------------
// measure_fixtures.
// ---------------------------------------------------------------------------

struct Check {
    name: &'static str,
    pass: bool,
    hard: bool,
    detail: Value,
}

struct Ctx<'a> {
    kind: &'a str,
    tol: &'a Value,
    input: &'a Img,
    mask: &'a [bool],
    i_roi: &'a Stats,
    /// Picasa Auto Color export in the canonical frame, with its statistics.
    p: Option<(&'a Img, &'a Stats, &'a Stats)>,
    eligible: bool,
}

fn vtag(v: RenderVersion) -> u8 {
    match v {
        RenderVersion::V3 => 3,
        RenderVersion::V4 => 4,
        RenderVersion::V6 => 6,
        _ => 5,
    }
}

/// Record one (version, mode) output against the input and Picasa.
fn measure_output(
    cx: &Ctx,
    version: RenderVersion,
    mode: &str,
    raw: Option<NeutralBalance>,
    st: Option<NeutralBalance>,
    out: &[u8],
    v5_roi: Option<&Stats>,
) -> Res<(Value, Vec<Check>)> {
    let f_roi = stats(out, Some(cx.mask)).ok_or("empty ROI")?;
    let f_whole = stats(out, None).ok_or("empty image")?;
    let v45 = version != RenderVersion::V3;
    let t = |k: &str| get_f64(cx.tol, k);
    let mut checks: Vec<Check> = Vec::new();
    let mut m = Map::new();
    m.insert("version".into(), json!(vtag(version)));
    m.insert("mode".into(), json!(mode));
    m.insert("parity".into(), json!(v45));
    m.insert("raw_gains".into(), gains_json(raw));
    m.insert("stored_gains".into(), gains_json(st));
    m.insert(
        "status".into(),
        json!(if st.is_some() { "balanced" } else { "no_op" }),
    );
    m.insert(
        "F".into(),
        json!({"roi": stats_json(&f_roi), "whole": stats_json(&f_whole)}),
    );
    m.insert(
        "F_vs_I_max_pixel".into(),
        json!(max_pixel_err(out, &cx.input.rgba, None)),
    );
    let cast_f = ptp(f_roi.mean);
    let cast_i = ptp(cx.i_roi.mean);
    // Exact grey output (rgbgrey control).
    let (mut rg, mut gb) = (0u8, 0u8);
    for p in out.chunks_exact(4) {
        rg = rg.max(p[0].abs_diff(p[1]));
        gb = gb.max(p[1].abs_diff(p[2]));
    }
    m.insert("max_abs_R_minus_G".into(), json!(rg));
    m.insert("max_abs_G_minus_B".into(), json!(gb));
    if cx.kind == "rgbgrey" {
        checks.push(Check {
            name: "grey_exact",
            pass: rg == 0 && gb == 0,
            hard: true,
            detail: json!({"max_abs_R_minus_G": rg, "max_abs_G_minus_B": gb}),
        });
    }
    // Gate N3: no harm against the input.
    m.insert("cast".into(), json!({"F": num(cast_f), "I": num(cast_i)}));
    // Q5 on the ROI.
    let q5_lim = t("q5_spread").unwrap_or(2.0);
    let mut q5 = json!({"limit": q5_lim, "F": q5_pass(&f_roi, q5_lim)});
    if let Some((_, p_roi, _)) = cx.p {
        q5["P"] = json!(q5_pass(p_roi, q5_lim));
    }
    m.insert("q5".into(), q5);
    if cx.kind == "q5" {
        checks.push(Check {
            name: "q5_literal",
            pass: q5_pass(&f_roi, q5_lim),
            hard: v45 && cx.eligible,
            detail: json!({"eligible": cx.eligible}),
        });
    }
    if let Some((p_img, p_roi, p_whole)) = cx.p {
        let e_roi = abs_diff3(f_roi.mean, p_roi.mean);
        let e_whole = abs_diff3(f_whole.mean, p_whole.mean);
        let blk = |f: &Stats, p: &Stats, mask: Option<&[bool]>| {
            json!({
                "mean_abs_err": arr3(abs_diff3(f.mean, p.mean)),
                "p05_abs_err": arr3(abs_diff3(f.p05, p.p05)),
                "p95_abs_err": arr3(abs_diff3(f.p95, p.p95)),
                "range_spread_err": arr3(abs_diff3(range(f), range(p))),
                "max_pixel_channel_err": max_pixel_err(out, &p_img.rgba, mask),
            })
        };
        m.insert(
            "vs_P".into(),
            json!({"roi": blk(&f_roi, p_roi, Some(cx.mask)), "whole": blk(&f_whole, p_whole, None)}),
        );
        let mean_tol = if mode == "full" {
            t("mean_full").unwrap_or(1.5)
        } else {
            t("mean_sampled").unwrap_or(2.5)
        };
        let range_tol = t("range_spread").unwrap_or(2.0);
        let range_err_roi = max3(abs_diff3(range(&f_roi), range(p_roi)));
        let range_err_whole = max3(abs_diff3(range(&f_whole), range(p_whole)));
        // SPEC section 3 channel-mean and range tolerances: hard for the
        // whole-frame neutral_cast fixture, recorded for the others.
        checks.push(Check {
            name: "mean_tol",
            pass: max3(e_roi) <= mean_tol && max3(e_whole) <= mean_tol,
            hard: v45 && cx.kind == "neutral_cast",
            detail: json!({"limit": mean_tol, "roi_max": num(max3(e_roi)), "whole_max": num(max3(e_whole))}),
        });
        checks.push(Check {
            name: "range_tol",
            pass: range_err_roi <= range_tol && range_err_whole <= range_tol,
            hard: v45 && cx.kind == "neutral_cast",
            detail: json!({"limit": range_tol, "roi_max": num(range_err_roi), "whole_max": num(range_err_whole)}),
        });
        if cx.kind == "negative" {
            // Amendment 1 item 5: region and whole-image means within 5.0 per
            // channel of Picasa's Auto Color export. Hard on version 6 only.
            let lim = t("neg_mean_err").unwrap_or(5.0);
            checks.push(Check {
                name: "neg_parity",
                pass: max3(e_roi) <= lim && max3(e_whole) <= lim,
                hard: version == RenderVersion::V6,
                detail: json!({"limit": lim, "roi": arr3(e_roi), "whole": arr3(e_whole)}),
            });
        }
        // Pale-band negatives: the colour stays. v6 region chroma
        // max(|R/G - 1|, |B/G - 1|) of the channel means must be at least
        // `band_chroma_min` (0.5) of the input region chroma. Hard on version 6.
        if cx.kind == "negative" {
            if let Ok(min) = t("band_chroma_min") {
                let chroma = |m: [f64; 3]| (m[0] / m[1] - 1.0).abs().max((m[2] / m[1] - 1.0).abs());
                let (cf, ci) = (chroma(f_roi.mean), chroma(cx.i_roi.mean));
                checks.push(Check {
                    name: "band_chroma",
                    pass: cf >= min * ci,
                    hard: version == RenderVersion::V6,
                    detail: json!({"min_ratio": min, "chroma_F": num(cf), "chroma_I": num(ci), "ratio": num(if ci > 0.0 { cf / ci } else { f64::NAN })}),
                });
            }
        }
        if cx.kind == "test1" {
            let lim = t("blue_mean_err")?;
            checks.push(Check {
                name: "test1_blue",
                pass: e_whole[2] <= lim,
                hard: v45,
                detail: json!({"limit": lim, "blue": num(e_whole[2]), "all_channels": arr3(e_whole)}),
            });
        }
        // Gate N (GATE-N.md): N1 parity, N2 floor-relative Q5, N3 no harm, and
        // the dated amendment N3' (Fotella cast <= Picasa cast + 1.0).
        let n1_lim = t("n1").unwrap_or(5.0);
        let n1_max = max3([
            max3(e_roi),
            max3(abs_diff3(f_roi.p05, p_roi.p05)),
            max3(abs_diff3(f_roi.p95, p_roi.p95)),
        ]);
        let floor = t("n2_floor").unwrap_or(2.0);
        let (sfm, sfa, sfb) = spreads(&f_roi);
        let (spm, spa, spb) = spreads(p_roi);
        let lim = (
            floor.max(spm + t("n2_margin_mean").unwrap_or(0.5)),
            floor.max(spa + t("n2_margin_p05").unwrap_or(1.5)),
            floor.max(spb + t("n2_margin_p95").unwrap_or(1.5)),
        );
        let n2 = sfm <= lim.0 && sfa <= lim.1 && sfb <= lim.2;
        let cast_p = ptp(p_roi.mean);
        let slack = t("n3p_slack").unwrap_or(1.0);
        let region = cx.kind == "region";
        // Render version 6 replaces N1 with N1b on the region photos
        // (docs/auto-color-gate-n/V6-CONSTANTS-v2-SELECTION.md): on the ROI,
        // (1) spread(mean) of F <= max(spread(mean) of P + 0.5, that of v5);
        // (2) no channel-order flip versus the input unless Picasa has the same
        // flip; (3) max per-channel |F - P| over mean, p05, p95 <= the Picasa ROI
        // cast + 2.0. Versions 3 to 5 keep N1.
        let v6 = version == RenderVersion::V6;
        checks.push(Check {
            name: "n1",
            pass: n1_max <= n1_lim,
            hard: v45 && region && !v6,
            detail: json!({"limit": n1_lim, "max": num(n1_max)}),
        });
        if v6 {
            let cast_pm = ptp(p_roi.mean);
            let c1_lim = v5_roi.map_or(cast_pm + 0.5, |v| (cast_pm + 0.5).max(ptp(v.mean)));
            let c1 = ptp(f_roi.mean) <= c1_lim + 1e-9;
            let flips = |o: [f64; 3]| -> Vec<(usize, usize)> {
                let i = cx.i_roi.mean;
                [(0, 1), (0, 2), (1, 2)]
                    .into_iter()
                    .filter(|&(a, b)| {
                        (i[a] - i[b]).abs() > 1e-9
                            && (o[a] - o[b]).abs() > 1e-9
                            && (i[a] - i[b]).signum() != (o[a] - o[b]).signum()
                    })
                    .collect()
            };
            let (fl_f, fl_p) = (flips(f_roi.mean), flips(p_roi.mean));
            let c2 = fl_f.iter().all(|x| fl_p.contains(x));
            let dep_lim = cast_pm + t("n1b_dep_margin").unwrap_or(2.0);
            let c3 = n1_max <= dep_lim + 1e-9;
            checks.push(Check {
                name: "n1b",
                pass: c1 && c2 && c3,
                hard: region,
                detail: json!({
                    "c1_spread_mean": {"pass": c1, "F": num(ptp(f_roi.mean)), "limit": num(c1_lim)},
                    "c2_no_new_flip": {"pass": c2, "flips_F": fl_f.len(), "flips_P": fl_p.len()},
                    "c3_departure": {"pass": c3, "max": num(n1_max), "limit": num(dep_lim)},
                }),
            });
        }
        checks.push(Check {
            name: "n2",
            pass: n2,
            hard: v45 && region,
            detail: json!({
                "F": {"mean": num(sfm), "p05": num(sfa), "p95": num(sfb)},
                "limit": {"mean": num(lim.0), "p05": num(lim.1), "p95": num(lim.2)},
            }),
        });
        checks.push(Check {
            name: "n3",
            pass: cast_f <= cast_i + 1e-9,
            hard: false,
            detail: json!({"cast_F": num(cast_f), "cast_I": num(cast_i), "note": "Gate N as frozen (dba50eb); reported, not enforced here"}),
        });
        checks.push(Check {
            name: "n3_prime",
            pass: cast_f <= cast_p + slack + 1e-9,
            hard: v45 && region,
            detail: json!({"cast_F": num(cast_f), "cast_P": num(cast_p), "slack": slack}),
        });
        // One-level neutral exception (SPEC section 3.3): applies when no gains
        // are stored, so F == I and Picasa shifts non-zero R and B down by one.
        if st.is_none() {
            let mean_d = [
                f_roi.mean[0] - p_roi.mean[0],
                f_roi.mean[1] - p_roi.mean[1],
                f_roi.mean[2] - p_roi.mean[2],
            ];
            let (mut px_ok, mut f_eq_i) = (true, true);
            for (i, ((f, p), s)) in out
                .chunks_exact(4)
                .zip(p_img.rgba.chunks_exact(4))
                .zip(cx.input.rgba.chunks_exact(4))
                .enumerate()
            {
                if !cx.mask[i] {
                    continue;
                }
                f_eq_i &= f[..3] == s[..3];
                for c in [0, 2] {
                    px_ok &= matches!(i16::from(f[c]) - i16::from(p[c]), 0 | 1);
                }
                px_ok &= f[1] == p[1];
            }
            m.insert(
                "one_level_exception".into(),
                json!({
                    "applies": true,
                    "F_equals_I_on_roi": f_eq_i,
                    "mean_F_minus_P": arr3(mean_d),
                    "mean_rb_in_0_1": (0.0..=1.0).contains(&mean_d[0]) && (0.0..=1.0).contains(&mean_d[2]),
                    "mean_g_in_pm_0_1": mean_d[1].abs() <= 0.1,
                    "pixel_rb_diff_in_0_1_and_g_equal": px_ok,
                }),
            );
        }
    }
    let ch: Map<String, Value> = checks
        .iter()
        .map(|c| {
            let mut d = c.detail.clone();
            if let Some(o) = d.as_object_mut() {
                o.insert("pass".into(), json!(c.pass));
                o.insert("hard".into(), json!(c.hard));
            }
            (c.name.to_string(), d)
        })
        .collect();
    m.insert("checks".into(), Value::Object(ch));
    Ok((Value::Object(m), checks))
}

fn load_reference(root: &Path, r: &Value, which: &str) -> Res<Img> {
    let e = get(r, which)?;
    let path = safe_join(root, get_str(e, "path")?)?;
    let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let sha = sha256_hex(&bytes);
    if sha != get_str(e, "sha256")? {
        return Err(format!(
            "{which} reference sha256 {sha} differs from the manifest"
        ));
    }
    read_img(&path)
}

/// Measure one fixture. Returns its JSON record and the failed hard checks.
fn measure_one(root: &Path, fx: &Value, rev: &str) -> Res<(Value, Vec<String>)> {
    let id = get_str(fx, "id")?;
    let kind = get_str(fx, "kind")?;
    if ![
        "test1",
        "rgbgrey",
        "neutral_cast",
        "region",
        "q5",
        "negative",
    ]
    .contains(&kind)
    {
        return Err(format!("unknown fixture kind `{kind}`"));
    }
    let side: Value = serde_json::from_str(
        &std::fs::read_to_string(provenance_path(root, id))
            .map_err(|e| format!("no provenance sidecar (run prepare_inputs): {e}"))?,
    )
    .map_err(|e| format!("sidecar: {e}"))?;
    let png = safe_join(root, get_str(fx, "canonical")?)?;
    let png_bytes = std::fs::read(&png).map_err(|e| format!("{}: {e}", png.display()))?;
    let png_sha = sha256_hex(&png_bytes);
    if png_sha != get_str(&side, "canonical_png_sha256")? {
        return Err("canonical PNG changed since prepare_inputs".into());
    }
    let canon = read_img(&png)?;
    let pixel_sha = sha256_hex(&canon.rgba);
    if pixel_sha != get_str(&side, "canonical_pixel_sha256")? {
        return Err("canonical pixels differ from the provenance sidecar".into());
    }
    if let Some(d) = fx.get("oriented_dims").and_then(Value::as_array) {
        if (
            d.first().and_then(Value::as_u64),
            d.get(1).and_then(Value::as_u64),
        ) != (Some(u64::from(canon.w)), Some(u64::from(canon.h)))
        {
            return Err(format!(
                "canonical is {}x{}, manifest says {d:?}",
                canon.w, canon.h
            ));
        }
    }
    // Neutrality label comes from the manifest.
    let class: Option<String> = match fx.get("neutrality_label") {
        Some(Value::String(s)) => Some(s.clone()),
        Some(o @ Value::Object(_)) => o.get("class").and_then(Value::as_str).map(String::from),
        _ => None,
    };
    let elig = eligibility(&canon, class.as_deref());
    let mask = roi_mask(fx, &canon, &elig)?;
    let i_roi = stats(&canon.rgba, Some(&mask)).ok_or("empty ROI")?;
    let i_whole = stats(&canon.rgba, None).ok_or("empty image")?;

    // Picasa references, matched to the canonical orientation.
    let reference = fx.get("reference").filter(|r| !r.is_null());
    if reference.is_none() && kind != "q5" {
        return Err("missing reference (only q5 entries may omit it)".into());
    }
    let mut ref_blk = Value::Null;
    let mut ne_stats: Option<(Stats, Stats)> = None;
    let mut p_all: Option<(Img, Stats, Stats)> = None;
    if let Some(r) = reference {
        let ne_raw = load_reference(root, r, "noedit")?;
        let ac_raw = load_reference(root, r, "autocolor")?;
        let (code, ne_mad) = best_orientation(&canon, &ne_raw)?;
        let ne = orient(&ne_raw, code);
        let ac = orient(&ac_raw, code);
        if (ac.w, ac.h) != (canon.w, canon.h) || (ne.w, ne.h) != (canon.w, canon.h) {
            return Err(format!(
                "reference {}x{} (orientation {code}) differs from canonical {}x{}",
                ac.w, ac.h, canon.w, canon.h
            ));
        }
        ref_blk = json!({
            "orientation_code": code,
            "noedit_mad_vs_input": num(ne_mad),
            "autocolor_sha256": get_str(get(r, "autocolor")?, "sha256")?,
            "noedit_sha256": get_str(get(r, "noedit")?, "sha256")?,
        });
        ne_stats = Some((
            stats(&ne.rgba, Some(&mask)).ok_or("empty ROI")?,
            stats(&ne.rgba, None).ok_or("empty image")?,
        ));
        let (pr, pw) = (
            stats(&ac.rgba, Some(&mask)).ok_or("empty ROI")?,
            stats(&ac.rgba, None).ok_or("empty image")?,
        );
        p_all = Some((ac, pr, pw));
    }

    let (w, h) = (canon.w, canon.h);
    let (sw, sh, sample) = analysis_sample(w, h, &canon.rgba);
    let scale = analysis_scale(w, h, canon.rgba.len());
    let tols = get(fx, "tolerances")?;
    let mut measurements = Vec::new();
    let mut failures = Vec::new();
    let mut v4_out: Option<[Rc<Vec<u8>>; 2]> = None;
    let mut v5_out: Option<[Rc<Vec<u8>>; 2]> = None;
    for version in [
        RenderVersion::V3,
        RenderVersion::V4,
        RenderVersion::V5,
        RenderVersion::V6,
    ] {
        let parity = version != RenderVersion::V3;
        // A manifest written before version 6 has no `v6` tolerances: the
        // version 5 ones apply (same kernels, same checks).
        let tol = match version {
            RenderVersion::V6 => tols.get("v6").map_or_else(|| get(tols, "v5"), Ok)?,
            _ => get(tols, &format!("v{}", vtag(version)))?,
        };
        let cx = Ctx {
            kind,
            tol,
            input: &canon,
            mask: &mask,
            i_roi: &i_roi,
            p: p_all.as_ref().map(|(i, r, w)| (i, r, w)),
            eligible: elig.eligible,
        };
        let (raw_s, raw_f) = if version == RenderVersion::V6 {
            (
                auto_color_v6(&sample, scale),
                auto_color_v6(&canon.rgba, 1.0),
            )
        } else {
            (
                auto_color_sampled(&sample, parity, scale),
                auto_color_sampled(&canon.rgba, parity, 1.0),
            )
        };
        let (st_s, st_f) = (raw_s.map(stored), raw_f.map(stored));
        let out_s = Rc::new(render_balance(version, st_s, w, h, &canon.rgba)?);
        let out_f = if st_s == st_f {
            Rc::clone(&out_s)
        } else {
            Rc::new(render_balance(version, st_f, w, h, &canon.rgba)?)
        };
        for (mode, raw, st, out) in [
            ("sampled", raw_s, st_s, &out_s),
            ("full", raw_f, st_f, &out_f),
        ] {
            let v5_roi = v5_out
                .as_ref()
                .and_then(|v5| stats(&v5[usize::from(mode == "full")], Some(&mask)));
            let (mut mv, checks) =
                measure_output(&cx, version, mode, raw, st, out, v5_roi.as_ref())?;
            if version == RenderVersion::V5 {
                if let Some(v4) = &v4_out {
                    let o4 = &v4[usize::from(mode == "full")];
                    let (s4, s5) = (
                        stats(o4, Some(&mask)).unwrap(),
                        stats(out, Some(&mask)).unwrap(),
                    );
                    mv["v5_vs_v4"] = json!({
                        "roi_mean_abs_diff": arr3(abs_diff3(s4.mean, s5.mean)),
                        "max_pixel_channel_diff": max_pixel_err(o4, out, None),
                        "note": "SPEC section 4: means within 0.25 and 1 byte per pixel; recorded, not enforced",
                    });
                }
            }
            if version == RenderVersion::V6 {
                if let Some(v5) = &v5_out {
                    let o5 = &v5[usize::from(mode == "full")];
                    let (s5, s6) = (
                        stats(o5, Some(&mask)).unwrap(),
                        stats(out, Some(&mask)).unwrap(),
                    );
                    mv["v6_vs_v5"] = json!({
                        "roi_mean_abs_diff": arr3(abs_diff3(s5.mean, s6.mean)),
                        "max_pixel_channel_diff": max_pixel_err(o5, out, None),
                        "identical": o5.as_slice() == out.as_slice(),
                    });
                }
            }
            for c in &checks {
                if c.hard && !c.pass {
                    failures.push(format!("{id} v{} {mode} {}", vtag(version), c.name));
                }
            }
            measurements.push(mv);
        }
        if version == RenderVersion::V4 {
            v4_out = Some([out_s, out_f]);
        } else if version == RenderVersion::V5 {
            v5_out = Some([out_s, out_f]);
        }
    }
    let pic = p_all.as_ref();
    let rec = json!({
        "schema_version": SCHEMA_VERSION,
        "id": id,
        "kind": kind,
        "split": fx.get("split"),
        "neutrality_label": fx.get("neutrality_label"),
        "revision": rev,
        "source_sha256": get_str(fx, "source_sha256")?,
        "canonical_png_sha256": png_sha,
        "canonical_pixel_sha256": pixel_sha,
        "reference": ref_blk,
        "width": w,
        "height": h,
        "roi": fx.get("roi"),
        "roi_mask": get_str(fx, "roi_mask")?,
        "roi_pixels": i_roi.n,
        "sample_dims": [sw, sh],
        "scale": num(scale),
        "input": {"roi": stats_json(&i_roi), "whole": stats_json(&i_whole)},
        "picasa": pic.map_or(Value::Null, |(_, r, w)| json!({"roi": stats_json(r), "whole": stats_json(w)})),
        "picasa_noedit": ne_stats.as_ref().map_or(Value::Null, |(r, w)| json!({"roi": stats_json(r), "whole": stats_json(w)})),
        "picasa_noedit_q5": opt_stats_json(&ne_stats.as_ref().map(|(r, _)| r.clone())),
        "eligibility": elig.json,
        "measurements": measurements,
        "failed_checks": failures,
        "status": if failures.is_empty() { "pass" } else { "fail" },
    });
    Ok((rec, failures))
}

#[test]
#[ignore = "needs AUTOCOLOR_MANIFEST, AUTOCOLOR_OUTPUT, prepared inputs and references"]
fn measure_fixtures() {
    use std::io::Write;
    let m = manifest_from_env().expect("manifest");
    let out_path = std::env::var("AUTOCOLOR_OUTPUT").expect("AUTOCOLOR_OUTPUT is not set");
    let mut out = std::fs::File::create(&out_path).expect("create output");
    let rev = revision();
    let mut failed: Vec<String> = Vec::new();
    for fx in &m.fixtures {
        let id = get_str(fx, "id").unwrap_or("?").to_string();
        let t0 = std::time::Instant::now();
        let line = match measure_one(&m.root, fx, &rev) {
            Ok((rec, f)) => {
                failed.extend(f);
                rec
            }
            Err(e) => {
                failed.push(format!("{id}: {e}"));
                json!({"schema_version": SCHEMA_VERSION, "id": id, "status": "error", "error": e})
            }
        };
        eprintln!(
            "{id}: {} in {:.1}s",
            line["status"],
            t0.elapsed().as_secs_f64()
        );
        writeln!(out, "{}", serde_json::to_string(&line).unwrap()).unwrap();
        out.flush().unwrap();
    }
    assert!(
        failed.is_empty(),
        "failed hard checks or fixtures: {failed:#?}"
    );
}

// ---------------------------------------------------------------------------
// Synthetic tests (no toolchain, no environment, no user paths).
// ---------------------------------------------------------------------------

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as u32
    }
}

/// An RGBA buffer of consecutive `(pixel, count)` runs, padded with opaque
/// black to `total` pixels.
fn runs(groups: &[([u8; 4], usize)], total: usize) -> Vec<u8> {
    let mut v = Vec::with_capacity(total * 4);
    for &(px, n) in groups {
        for _ in 0..n {
            v.extend_from_slice(&px);
        }
    }
    assert!(v.len() <= total * 4);
    v.resize(total * 4, 0);
    for p in v.chunks_exact_mut(4).skip(groups.iter().map(|g| g.1).sum()) {
        p[3] = 255;
    }
    v
}

/// Independent integer oracle for Picasa's white estimate (0x90f8f0). It uses a
/// different arithmetic route than the kernel: i64 sums, a precomputed integer
/// weight table, `% 2^32` instead of a mask, and an explicit `as i32` wrap.
/// `scale` is the integer number of source pixels per counted pixel.
fn oracle_white(rgba: &[u8], scale: u64) -> Option<[u32; 3]> {
    let weight: Vec<Vec<u64>> = (0..64)
        .map(|b: i64| {
            (0..64)
                .map(|a: i64| {
                    let d = (a - 32).abs().max((b - 32).abs());
                    ((32 - d).pow(3) / 32) as u64
                })
                .collect()
        })
        .collect();
    let mut count = vec![vec![0u64; 64]; 64];
    let mut any = false;
    for p in rgba.chunks_exact(4) {
        if p[3] == 0 {
            continue;
        }
        let (r, g, b) = (i64::from(p[0]), i64::from(p[1]), i64::from(p[2]));
        if !(32..=224).contains(&g) || g >= 2 * r || r >= 2 * g || g >= 2 * b || b >= 2 * g {
            continue;
        }
        let a = ((r - g) * 32 / r.min(g) + 32).clamp(0, 63);
        let c = ((b - g) * 32 / b.min(g) + 32).clamp(0, 63);
        count[c as usize][a as usize] += 1;
        any = true;
    }
    if !any {
        return None;
    }
    let (mut total, mut sa, mut sb) = (0i64, 0i64, 0i64);
    for (bi, row) in count.iter().enumerate() {
        for (ai, &n) in row.iter().enumerate() {
            let w = weight[bi][ai];
            if w < 1 || n == 0 {
                continue;
            }
            let cell = ((n * scale * w) % (1u64 << 32)) >> 8;
            total += cell as i64;
            sa += (ai as i64 - 32) * cell as i64;
            sb += (bi as i64 - 32) * cell as i64;
        }
    }
    let (total, sa, sb) = (
        i64::from(total as i32),
        i64::from(sa as i32),
        i64::from(sb as i32),
    );
    if total == 0 {
        return None;
    }
    let ratio = |s: i64| {
        let c = (s / total).clamp(-32, 32);
        let v = if c < 0 { 4096 / (32 - c) } else { (c + 32) * 4 };
        v.clamp(0, 255) as u32
    };
    Some([ratio(sa), 128, ratio(sb)])
}

/// The gains `auto_color_sampled` must return for an oracle white.
fn expect_gains(white: Option<[u32; 3]>, parity: bool) -> Option<NeutralBalance> {
    let w = white?;
    if w == [128; 3] {
        return None;
    }
    Some(if parity {
        picasa_neutral_balance_from_sample(w.map(|v| v as u8))
    } else {
        neutral_balance_from_sample(w.map(|v| v as u8))
    })
}

fn same_gains(a: Option<NeutralBalance>, b: Option<NeutralBalance>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            (a.l - b.l).abs() < 1e-3 && (a.m - b.m).abs() < 1e-3 && (a.s - b.s).abs() < 1e-3
        }
        _ => false,
    }
}

const NEUTRAL: [u8; 4] = [128, 128, 128, 255];
const WARM: [u8; 4] = [140, 128, 128, 255]; // a = 35, b = 32 (d = 3, w = 762)
const COOL: [u8; 4] = [128, 128, 140, 255]; // a = 32, b = 35 (d = 3, w = 762)
const RING1: [u8; 4] = [132, 128, 128, 255]; // a = 33, b = 32 (d = 1, w = 930)
const RING2: [u8; 4] = [136, 128, 128, 255]; // a = 34, b = 32 (d = 2, w = 843)

/// Check the oracle against `want`, then the kernel against the oracle, at
/// full resolution for both parity settings.
fn check_white(rgba: &[u8], want: Option<[u32; 3]>, what: &str) {
    let white = oracle_white(rgba, 1);
    assert_eq!(white, want, "{what}: oracle white");
    for parity in [true, false] {
        let got = auto_color_sampled(rgba, parity, 1.0);
        assert!(
            same_gains(got, expect_gains(white, parity)),
            "{what}: parity {parity}: kernel {got:?} vs oracle white {white:?}"
        );
    }
}

#[test]
fn wrap_center_cell_at_the_32_bit_boundary() {
    // 1024 * 4_194_304 = 2^32: the product wraps to zero. The off-centre
    // population (100_000 at cell (35, 32), weight 762) is 297_656 after the
    // shift. SPEC section 5 expects [140,128,128] at 4_194_305; the integer
    // truncation of 892_968 / 297_660 gives 2, so red is (2 + 32) * 4 = 136.
    for (n, want) in [
        (4_194_303usize, None),
        (4_194_304, Some([140, 128, 128])),
        (4_194_305, Some([136, 128, 128])),
    ] {
        let px = runs(&[(NEUTRAL, n), (WARM, 100_000)], n + 100_000);
        check_white(&px, want.or(Some([128; 3])), &format!("centre {n}"));
        let balanced = auto_color_sampled(&px, true, 1.0).is_some();
        assert_eq!(balanced, want.is_some(), "centre {n}");
    }
}

#[test]
fn wrap_ring1_neighbour_cell_at_the_32_bit_boundary() {
    // ceil(2^32 / 930) = 4_618_245. At 4_618_244 the ring-1 cell is
    // 16_777_214 and swamps the cool cell, so both centroids truncate to
    // neutral. At 4_618_245 it wraps to 2 and the cool cell sets blue: 892_968 /
    // 297_658 = 2, so (2 + 32) * 4 = 136 (SPEC section 5 says 140).
    assert_eq!((1u64 << 32).div_ceil(930), 4_618_245);
    for (n, want) in [
        (4_618_244usize, [128, 128, 128]),
        (4_618_245, [128, 128, 136]),
    ] {
        let px = runs(&[(RING1, n), (COOL, 100_000)], n + 100_000);
        check_white(&px, Some(want), &format!("ring1 {n}"));
    }
}

#[test]
fn wrap_boundaries_hold_for_the_second_ring_too() {
    // The same +-1 pairs around ceil(2^32 / 843): oracle and kernel agree, and
    // the wrap flips the result across the boundary.
    let edge = ((1u64 << 32).div_ceil(843)) as usize;
    let mut results = Vec::new();
    for n in [edge - 1, edge, edge + 1] {
        let px = runs(&[(RING2, n), (COOL, 100_000)], n + 100_000);
        let white = oracle_white(&px, 1);
        for parity in [true, false] {
            assert!(
                same_gains(
                    auto_color_sampled(&px, parity, 1.0),
                    expect_gains(white, parity)
                ),
                "ring2 {n} parity {parity}"
            );
        }
        results.push(white);
    }
    assert_ne!(
        results[0], results[1],
        "wrap changes the estimate: {results:?}"
    );
}

#[test]
fn wrap_sampled_12mp_matches_full_analysis() {
    // 4032 x 3024: 6 M neutral, 2 M warm, the rest opaque black. Sampling takes
    // one pixel per 4 x 4 block (scale 16), so counts are scaled back up and
    // the wrap is reproduced. Without the scale the neutral cell dominates.
    let (w, h) = (4032u32, 3024u32);
    let px = runs(&[(NEUTRAL, 6_000_000), (WARM, 2_000_000)], (w * h) as usize);
    let (sw, sh, sample) = analysis_sample(w, h, &px);
    let scale = analysis_scale(w, h, px.len());
    assert_eq!((sw, sh), (1008, 756));
    assert_eq!(scale, 16.0);
    // 6_000_000 * 1024 mod 2^32 >> 8 = 7_222_784; 2_000_000 * 762 >> 8 =
    // 5_953_125; 3 * 5_953_125 / 13_175_909 = 1, so red is 33 * 4 = 132.
    let full_white = oracle_white(&px, 1);
    assert_eq!(full_white, Some([132, 128, 128]));
    for parity in [true, false] {
        let want = expect_gains(full_white, parity);
        assert!(want.is_some());
        assert!(
            same_gains(auto_color_sampled(&px, parity, 1.0), want),
            "full {parity}"
        );
        assert!(
            same_gains(auto_color_sampled(&sample, parity, scale), want),
            "sampled {parity}"
        );
        assert!(
            auto_color_sampled(&sample, parity, 1.0).is_none(),
            "unscaled sample {parity}"
        );
    }
}

#[test]
fn rgbgrey_style_neutral_control_is_an_exact_no_op() {
    // R = G = B = floor(0.299 R + 0.587 G + 0.114 B + 0.5) of pseudo-random
    // colour, as SPEC section 1 derives rgbgrey from test1.
    let mut rng = Lcg(0xC0FFEE);
    let (w, h) = (96u32, 64u32);
    let mut px = Vec::new();
    for _ in 0..w * h {
        let (r, g, b) = (rng.next() % 256, rng.next() % 256, rng.next() % 256);
        let y = ((299 * r + 587 * g + 114 * b + 500) / 1000) as u8;
        px.extend_from_slice(&[y, y, y, 255]);
    }
    assert_eq!(oracle_white(&px, 1).filter(|w| *w != [128; 3]), None);
    for parity in [true, false] {
        assert!(auto_color_sampled(&px, parity, 1.0).is_none());
    }
    for v in [RenderVersion::V3, RenderVersion::V4, RenderVersion::V5] {
        let out = render_balance(v, None, w, h, &px).expect("renders");
        assert_eq!(out, px, "version {v:?}");
        let (mut rg, mut gb) = (0u8, 0u8);
        for p in out.chunks_exact(4) {
            rg = rg.max(p[0].abs_diff(p[1]));
            gb = gb.max(p[1].abs_diff(p[2]));
        }
        assert_eq!((rg, gb), (0, 0));
    }
}

#[test]
fn one_level_exception_when_the_white_is_neutral() {
    // Pixels within one level of grey all fall in the central cell, so the
    // white is [128,128,128] and Fotella stores nothing (F == I). Picasa's
    // matrix has 65535/65536 on the R and B diagonals: (65535 * v) >> 16 =
    // v - 1 for v > 0. The independent model P below states that; F - P must
    // be 0 or 1 on R and B and exactly 0 on G.
    let mut rng = Lcg(0xFACADE);
    let (w, h) = (80u32, 60u32);
    let mut px = Vec::new();
    for _ in 0..w * h {
        let v = 40 + (rng.next() % 180) as u8;
        px.extend_from_slice(&[
            v + (rng.next() % 2) as u8,
            v,
            v - (rng.next() % 2) as u8,
            255,
        ]);
    }
    assert_eq!(oracle_white(&px, 1), Some([128; 3]));
    for parity in [true, false] {
        assert!(auto_color_sampled(&px, parity, 1.0).is_none());
    }
    let p: Vec<u8> = px
        .chunks_exact(4)
        .flat_map(|q| {
            let t = |v: u8| ((65535u32 * u32::from(v)) >> 16) as u8;
            [t(q[0]), q[1], t(q[2]), 255]
        })
        .collect();
    for v in [RenderVersion::V4, RenderVersion::V5] {
        let f = render_balance(v, None, w, h, &px).expect("renders");
        assert_eq!(f, px, "F == I at {v:?}");
        let (sf, sp) = (stats(&f, None).unwrap(), stats(&p, None).unwrap());
        for c in [0, 2] {
            assert!((0.0..=1.0).contains(&(sf.mean[c] - sp.mean[c])), "mean {c}");
        }
        assert!((sf.mean[1] - sp.mean[1]).abs() <= 0.1);
        for (a, b) in f.chunks_exact(4).zip(p.chunks_exact(4)) {
            assert!(matches!(a[0] - b[0], 0 | 1) && matches!(a[2] - b[2], 0 | 1));
            assert_eq!(a[1], b[1]);
        }
    }
}

#[test]
fn a_cast_is_corrected_by_every_version_and_agrees_with_the_oracle() {
    // A warm cast: 40 % of pixels at (140, 128, 117), the rest grey-ish.
    let mut rng = Lcg(7);
    let (w, h) = (100u32, 100u32);
    let mut px = Vec::new();
    for _ in 0..w * h {
        let v = 60 + (rng.next() % 120) as i32;
        let (r, b) = (v * 140 / 128, v * 117 / 128);
        px.extend_from_slice(&[r.min(249) as u8, v as u8, b as u8, 255]);
    }
    let white = oracle_white(&px, 1);
    assert!(white.is_some_and(|w| w != [128; 3]), "{white:?}");
    for (v, parity) in [
        (RenderVersion::V3, false),
        (RenderVersion::V4, true),
        (RenderVersion::V5, true),
    ] {
        let g = auto_color_sampled(&px, parity, 1.0).expect("a cast is balanced");
        assert!(same_gains(Some(g), expect_gains(white, parity)));
        let out = render_balance(v, Some(stored(g)), w, h, &px).expect("renders");
        let (si, so) = (stats(&px, None).unwrap(), stats(&out, None).unwrap());
        assert!(ptp(so.mean) < ptp(si.mean), "{v:?} reduces the cast");
    }
}

#[test]
fn sha256_known_answers() {
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    // Two blocks (56 bytes pads into a second block).
    assert_eq!(
        sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );
}

#[test]
fn percentiles_are_numpy_lower_nearest_rank() {
    let mut hist = [0u64; 256];
    for v in 1..=10u8 {
        hist[usize::from(v)] += 1;
    }
    // index floor(9 * 0.05) = 0 and floor(9 * 0.95) = 8.
    assert_eq!(percentile_hist(&hist, 10, 0.05), 1);
    assert_eq!(percentile_hist(&hist, 10, 0.95), 9);
    let px: Vec<u8> = (0..20u8).flat_map(|i| [i, 255 - i, 7, 255]).collect();
    let s = stats(&px, None).unwrap();
    assert_eq!(s.n, 20);
    assert_eq!(s.p05, [0.0, 236.0, 7.0]); // index floor(19 * 0.05) = 0
    assert_eq!(s.p95, [18.0, 254.0, 7.0]); // index floor(19 * 0.95) = 18
    assert_eq!(s.mean, [9.5, 245.5, 7.0]);
}

#[test]
fn orientation_matching_recovers_every_exif_code() {
    let (w, h) = (5u32, 3u32);
    let mut base = Img {
        w,
        h,
        rgba: Vec::new(),
    };
    for i in 0..w * h {
        base.rgba
            .extend_from_slice(&[(i * 17) as u8, (i * 5) as u8, (i * 29 + 3) as u8, 255]);
    }
    for code in 1..=8u8 {
        let reference = orient(&base, code);
        let (found, mad) = best_orientation(&base, &reference).expect("matches");
        assert_eq!(orient(&reference, found).rgba, base.rgba, "code {code}");
        assert_eq!(mad, 0.0);
    }
    // Orientation 6 turns the picture clockwise: the top-left pixel moves to the top-right.
    let r6 = orient(&base, 6);
    assert_eq!((r6.w, r6.h), (h, w));
    assert_eq!(
        &r6.rgba[(h as usize - 1) * 4..h as usize * 4],
        &base.rgba[..4]
    );
    // A reference whose dimensions fit no orientation is an error.
    let odd = Img {
        w: 4,
        h: 4,
        rgba: vec![0; 64],
    };
    assert!(best_orientation(&base, &odd).is_err());
}

#[test]
fn tile_roi_eligibility_follows_the_frozen_rule() {
    // 64 x 64: 2 x 2 pixel tiles. The left 24 columns of tiles are one flat
    // warm paper colour; the right 8 are blue.
    let (w, h) = (64u32, 64u32);
    let build = |clip: bool| {
        let mut img = Img {
            w,
            h,
            rgba: Vec::new(),
        };
        for _ in 0..h {
            for x in 0..w {
                let px = match (x < 48, clip) {
                    (true, false) => [190, 180, 170, 255],
                    // Every ROI pixel has a channel at 254 or more.
                    (true, true) => [254, 240, 226, 255],
                    (false, _) => [60, 90, 200, 255],
                };
                img.rgba.extend_from_slice(&px);
            }
        }
        img
    };
    let img = build(false);
    let e = eligibility(&img, Some("paper"));
    assert!(e.eligible, "{}", e.json);
    assert_eq!(e.json["tile_roi"]["tiles"], 768);
    assert_eq!(e.mask.iter().filter(|&&m| m).count(), 48 * 64);
    assert!(!e.mask[63]); // the blue strip is outside
                          // The label gates eligibility, and so does a missing one.
    assert!(!eligibility(&img, Some("sky")).eligible);
    assert!(!eligibility(&img, None).eligible);
    // Clipped ROI pixels beyond 0.1 % remove eligibility.
    let e = eligibility(&build(true), Some("snow"));
    assert!(!e.eligible);
    assert_eq!(e.json["clipping"]["ok"], false);
    // A neutral photo has nothing to correct: the identity could pass.
    let grey = Img {
        w,
        h,
        rgba: [128u8, 128, 128, 255].repeat((w * h) as usize),
    };
    let e = eligibility(&grey, Some("paper"));
    assert_eq!(e.json["non_trivial"]["ok"], false);
    assert!(!e.eligible);
}

#[test]
fn manifest_paths_cannot_leave_testphotos() {
    let root = Path::new("testphotos");
    for bad in [
        "../x", "/abs/x", "a/../b", "a\\b", "C:/x", "", "./x", "a/./b",
    ] {
        assert!(safe_join(root, bad).is_err(), "{bad}");
    }
    assert_eq!(
        safe_join(root, "autocolor/canonical/a.png").unwrap(),
        root.join("autocolor/canonical/a.png")
    );
}

#[test]
fn manifest_rejects_duplicate_ids_and_wrong_schema() {
    let dir = std::env::temp_dir().join(format!("autocolor-manifest-{}", std::process::id()));
    let sub = dir.join("testphotos").join("autocolor");
    std::fs::create_dir_all(&sub).unwrap();
    let p = sub.join("manifest.json");
    let write = |s: &str| std::fs::write(&p, s).unwrap();
    write(r#"{"schema_version":1,"fixtures":[{"id":"a"},{"id":"a"}],"q5":[]}"#);
    assert!(load_manifest(&p).unwrap_err().contains("duplicate"));
    write(r#"{"schema_version":2,"fixtures":[]}"#);
    assert!(load_manifest(&p).is_err());
    write(r#"{"schema_version":1,"fixtures":[{"id":"a"}],"q5":[{"id":"b"}]}"#);
    let m = load_manifest(&p).unwrap();
    assert_eq!(m.fixtures.len(), 2);
    assert_eq!(m.root, dir.join("testphotos"));
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// Step 0 oracle (measurement only, no product code): feed the v5 apply stage
// the ROI's true white and record what the apply stage can reach.
// ---------------------------------------------------------------------------

/// Picasa's cone-to-RGB matrix and its inverse, in f64 (a local copy for the
/// oracle; the kernel's own copy is private).
const ORACLE_M: [[f64; 3]; 3] = [
    [1.9044, 0.4508, -0.3826],
    [-0.0532, 1.8018, 0.1995],
    [0.0491, -0.3057, 1.8576],
];

fn inv3(m: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let d = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    let c =
        |r1: usize, c1: usize, r2: usize, c2: usize| m[r1][c1] * m[r2][c2] - m[r1][c2] * m[r2][c1];
    [
        [c(1, 1, 2, 2) / d, -c(0, 1, 2, 2) / d, c(0, 1, 1, 2) / d],
        [-c(1, 0, 2, 2) / d, c(0, 0, 2, 2) / d, -c(0, 0, 1, 2) / d],
        [c(1, 0, 2, 1) / d, -c(0, 0, 2, 1) / d, c(0, 0, 1, 1) / d],
    ]
}

/// Cone gains taking the float white `w` to the grey of equal luma.
fn oracle_cone_gains(w: [f64; 3]) -> [f64; 3] {
    let a = inv3(ORACLE_M);
    let luma = (w[0] * 77.0 + w[1] * 151.0 + w[2] * 28.0) / 256.0;
    let dot = |row: [f64; 3], c: [f64; 3]| row[0] * c[0] + row[1] * c[1] + row[2] * c[2];
    [0, 1, 2].map(|i| dot(a[i], [luma; 3]) / dot(a[i], w))
}

fn roi_mean(img: &Img, mask: &[bool]) -> [f64; 3] {
    let (mut s, mut n) = ([0f64; 3], 0f64);
    for (i, px) in img.rgba.chunks_exact(4).enumerate() {
        if mask[i] {
            for c in 0..3 {
                s[c] += f64::from(px[c]);
            }
            n += 1.0;
        }
    }
    s.map(|v| v / n)
}

fn spread_line(tag: &str, s: &Stats) -> String {
    let (m, a, b) = spreads(s);
    format!(
        "{tag}: spread mean {m:.2} p05 {a:.0} p95 {b:.0}  mean {:?}",
        s.mean.map(|v| (v * 100.0).round() / 100.0)
    )
}

#[test]
#[ignore = "needs AUTOCOLOR_MANIFEST and prepared inputs (Step 0 oracle)"]
fn step0_oracle() {
    let m = manifest_from_env().expect("manifest");
    for fx in &m.fixtures {
        let id = get_str(fx, "id").unwrap();
        if !["q01", "q02", "q03", "q04"].contains(&id) {
            continue;
        }
        let canon =
            read_img(&safe_join(&m.root, get_str(fx, "canonical").unwrap()).unwrap()).unwrap();
        let class = fx["neutrality_label"]["class"].as_str().map(String::from);
        let elig = eligibility(&canon, class.as_deref());
        let (w, h) = (canon.w, canon.h);
        let i_roi = stats(&canon.rgba, Some(&elig.mask)).unwrap();
        let white = roi_mean(&canon, &elig.mask);
        eprintln!(
            "== {id} {w}x{h} roi_pixels {} eligible {}",
            i_roi.n, elig.eligible
        );
        eprintln!("{}", spread_line("input ROI", &i_roi));
        eprintln!("ROI true white {white:?}");
        // A: the v5 apply stage fed the byte-rounded ROI mean through the public
        // neutral-picker route (picasa_cone_gains on byte white).
        let wb = white.map(|v| v.round() as u8);
        let ga = stored(picasa_neutral_balance_from_sample(wb));
        let out = render_balance(RenderVersion::V5, Some(ga), w, h, &canon.rgba).unwrap();
        eprintln!(
            "{}",
            spread_line(
                "A v5 apply, byte white",
                &stats(&out, Some(&elig.mask)).unwrap()
            )
        );
        // B: the same cone matrix with the float white.
        let g = oracle_cone_gains(white);
        let gb = stored(NeutralBalance {
            l: g[0] as f32,
            m: g[1] as f32,
            s: g[2] as f32,
        });
        let out = render_balance(RenderVersion::V5, Some(gb), w, h, &canon.rgba).unwrap();
        eprintln!(
            "{}",
            spread_line(
                "B v5 apply, float white",
                &stats(&out, Some(&elig.mask)).unwrap()
            )
        );
        // C: per-channel encoded-domain diagonal to the ROI green mean (the
        // feasibility rule's own transform; the best a diagonal apply can do).
        let gain = white.map(|v| white[1] / v);
        let mut out = canon.rgba.clone();
        for px in out.chunks_exact_mut(4) {
            for c in 0..3 {
                px[c] = (f64::from(px[c]) * gain[c]).round().clamp(0.0, 255.0) as u8;
            }
        }
        eprintln!(
            "{}",
            spread_line(
                "C encoded diagonal",
                &stats(&out, Some(&elig.mask)).unwrap()
            )
        );
        // D: linear-light diagonal to the ROI mean in linear light.
        let lin = |v: f64| {
            let c = v / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        let enc = |l: f64| {
            let c = if l <= 0.0031308 {
                l * 12.92
            } else {
                1.055 * l.powf(1.0 / 2.4) - 0.055
            };
            (c * 255.0).round().clamp(0.0, 255.0) as u8
        };
        let (mut ls, mut n) = ([0f64; 3], 0f64);
        for (i, px) in canon.rgba.chunks_exact(4).enumerate() {
            if elig.mask[i] {
                for c in 0..3 {
                    ls[c] += lin(f64::from(px[c]));
                }
                n += 1.0;
            }
        }
        let lg = ls.map(|v| ls[1] / v);
        let mut out = canon.rgba.clone();
        for px in out.chunks_exact_mut(4) {
            for c in 0..3 {
                px[c] = enc(lin(f64::from(px[c])) * lg[c]);
            }
        }
        let _ = n;
        eprintln!(
            "{}",
            spread_line("D linear diagonal", &stats(&out, Some(&elig.mask)).unwrap())
        );
    }
}

// ---------------------------------------------------------------------------
// Constant selection for render version 6 (development data only: q01..q04,
// the region photos, test1, rgbgrey). Prints one table; changes nothing.
// ---------------------------------------------------------------------------

#[test]
#[ignore = "needs AUTOCOLOR_MANIFEST and prepared inputs (v6 constant selection)"]
fn tune_v6_constants() {
    use fotella_edit::{auto_color_refined, RefineParams};
    struct Dev {
        id: String,
        kind: String,
        canon: Img,
        mask: Vec<bool>,
        sample: Vec<u8>,
        scale: f64,
        p_roi: Option<Stats>,
        p_whole: Option<Stats>,
    }
    let m = manifest_from_env().expect("manifest");
    let mut dev: Vec<Dev> = Vec::new();
    for fx in &m.fixtures {
        let id = get_str(fx, "id").unwrap().to_string();
        let kind = get_str(fx, "kind").unwrap().to_string();
        let keep = matches!(kind.as_str(), "test1" | "rgbgrey" | "region")
            || ["q01", "q02", "q03", "q04"].contains(&id.as_str());
        if !keep {
            continue;
        }
        let canon =
            read_img(&safe_join(&m.root, get_str(fx, "canonical").unwrap()).unwrap()).unwrap();
        let class = fx["neutrality_label"]["class"].as_str().map(String::from);
        let elig = eligibility(&canon, class.as_deref());
        let mask = roi_mask(fx, &canon, &elig).unwrap();
        let sample = analysis_sample(canon.w, canon.h, &canon.rgba)
            .2
            .into_owned();
        let scale = analysis_scale(canon.w, canon.h, canon.rgba.len());
        let (mut p_roi, mut p_whole) = (None, None);
        if let Some(r) = fx.get("reference").filter(|r| !r.is_null()) {
            let ne = load_reference(&m.root, r, "noedit").unwrap();
            let ac = load_reference(&m.root, r, "autocolor").unwrap();
            let (code, _) = best_orientation(&canon, &ne).unwrap();
            let ac = orient(&ac, code);
            p_roi = stats(&ac.rgba, Some(&mask));
            p_whole = stats(&ac.rgba, None);
        }
        dev.push(Dev {
            id,
            kind,
            canon,
            mask,
            sample,
            scale,
            p_roi,
            p_whole,
        });
    }
    eprintln!("dev photos: {}", dev.len());
    if let Ok(v) = std::env::var("TUNE_SUPPORT") {
        // No renders: support at the start white and at the fixed point, the
        // chroma drift and the iteration count, per photo and radius.
        for r in v.split(',').map(|x| x.parse::<f64>().unwrap()) {
            let p = RefineParams {
                radius: r,
                min_support: 0.0,
                max_iter: 24,
            };
            for d in &dev {
                if let Some(t) = fotella_edit::refine_trace(&d.sample, d.scale, &p) {
                    let drift = ((t.white[0] - t.start[0]).powi(2)
                        + (t.white[1] - t.start[1]).powi(2))
                    .sqrt();
                    eprintln!("r={r:.2} {:8} {:7} support_start {:.3} support_end {:.3} drift {:.4} iters {} start {:.3?} white {:.3?}", d.id, d.kind, t.support_start, t.support_end, drift, t.iterations, t.start, t.white);
                }
            }
        }
        return;
    }
    if let Ok(v) = std::env::var("TUNE_ONE") {
        let f: Vec<f64> = v.split(',').map(|x| x.parse().unwrap()).collect();
        let p = RefineParams {
            radius: f[0],
            min_support: f[1],
            max_iter: 24,
        };
        for d in &dev {
            let g5 = auto_color_sampled(&d.sample, true, d.scale).map(stored);
            let g6 = auto_color_refined(&d.sample, d.scale, &p).map(stored);
            let o = NeutralBalance::IDENTITY;
            let (a, b) = (g5.unwrap_or(o), g6.unwrap_or(o));
            let shift = [(a.l - b.l).abs(), (a.m - b.m).abs(), (a.s - b.s).abs()]
                .into_iter()
                .fold(0f32, f32::max);
            let out =
                render_balance(RenderVersion::V5, g6, d.canon.w, d.canon.h, &d.canon.rgba).unwrap();
            let f = stats(&out, Some(&d.mask)).unwrap();
            let n1 = d.p_roi.as_ref().map(|pr| {
                max3([
                    max3(abs_diff3(f.mean, pr.mean)),
                    max3(abs_diff3(f.p05, pr.p05)),
                    max3(abs_diff3(f.p95, pr.p95)),
                ])
            });
            eprintln!(
                "{:8} {:8} gains_shift {shift:.4} v5 {:?} v6 {:?} N1 {:?} spread {:?}",
                d.id,
                d.kind,
                g5.map(|g| [g.l, g.m, g.s]),
                g6.map(|g| [g.l, g.m, g.s]),
                n1,
                spreads(&f)
            );
        }
        return;
    }
    let env_list = |k: &str, d: &[f64]| -> Vec<f64> {
        std::env::var(k).map_or_else(
            |_| d.to_vec(),
            |v| v.split(',').map(|x| x.parse().unwrap()).collect(),
        )
    };
    let radii = env_list("TUNE_RADII", &[0.03, 0.04, 0.05, 0.06, 0.08, 0.10, 0.14]);
    let supports = env_list("TUNE_SUPPORTS", &[0.05, 0.10, 0.20, 0.30, 0.40]);
    let cap = env_list("TUNE_CAP", &[24.0])[0] as u32;
    for &radius in &radii {
        for &min_support in &supports {
            let (radius, min_support) = (radius, min_support);
            let p = RefineParams {
                radius,
                min_support,
                max_iter: cap,
            };
            let mut line = format!("r={radius:.2} s={min_support:.2} |");
            let (mut q_ok, mut n1_ok, mut n1_worst) = (0, 0, 0f64);
            let (mut blue, mut grey) = (f64::NAN, 255u8);
            let mut detail = String::new();
            for d in &dev {
                let full = std::env::var("TUNE_FULL").is_ok();
                let (px, sc) = if full {
                    (&d.canon.rgba, 1.0)
                } else {
                    (&d.sample, d.scale)
                };
                let g = auto_color_refined(px, sc, &p).map(stored);
                let out = render_balance(RenderVersion::V5, g, d.canon.w, d.canon.h, &d.canon.rgba)
                    .unwrap();
                match d.kind.as_str() {
                    "q5" => {
                        let f = stats(&out, Some(&d.mask)).unwrap();
                        let (a, b, c) = spreads(&f);
                        if a <= 2.0 && b <= 2.0 && c <= 2.0 {
                            q_ok += 1;
                        }
                        detail += &format!(" {}:{a:.1}/{b:.0}/{c:.0}", d.id);
                    }
                    "region" => {
                        let f = stats(&out, Some(&d.mask)).unwrap();
                        let pr = d.p_roi.as_ref().unwrap();
                        let n1 = max3([
                            max3(abs_diff3(f.mean, pr.mean)),
                            max3(abs_diff3(f.p05, pr.p05)),
                            max3(abs_diff3(f.p95, pr.p95)),
                        ]);
                        n1_worst = n1_worst.max(n1);
                        if n1 <= 5.0 {
                            n1_ok += 1;
                        }
                        if n1 > 5.0 {
                            detail += &format!(" {}:N1={n1:.1}", d.id);
                        }
                    }
                    "test1" => {
                        let f = stats(&out, None).unwrap();
                        blue = abs_diff3(f.mean, d.p_whole.as_ref().unwrap().mean)[2];
                    }
                    "rgbgrey" => {
                        let exact = out
                            .chunks_exact(4)
                            .all(|px| px[0] == px[1] && px[1] == px[2]);
                        grey = if exact { 0 } else { 255 };
                    }
                    _ => {}
                }
            }
            line += &format!(" Q5 {q_ok}/4 | N1 {n1_ok}/16 worst {n1_worst:.1} | test1 blue {blue:.2} | rgbgrey {} |{detail}", if grey == 0 { "exact" } else { "NOT exact" });
            eprintln!("{line}");
        }
    }
}

// ===========================================================================
// v6 diagnostics (measurement only; untracked file, nothing here is product).
// ===========================================================================

struct DD {
    id: String,
    canon: Img,
    mask: Vec<bool>,
    sample: Vec<u8>,
    scale: f64,
    p_img: Option<Img>,
    p_roi: Option<Stats>,
    p_whole: Option<Stats>,
    i_roi: Stats,
}

fn load_dd(m: &Manifest, id: &str) -> DD {
    let fx = m
        .fixtures
        .iter()
        .find(|f| get_str(f, "id").unwrap() == id)
        .unwrap_or_else(|| panic!("no fixture {id}"));
    let canon = read_img(&safe_join(&m.root, get_str(fx, "canonical").unwrap()).unwrap()).unwrap();
    let class = fx["neutrality_label"]["class"].as_str().map(String::from);
    let elig = eligibility(&canon, class.as_deref());
    let mask = roi_mask(fx, &canon, &elig).unwrap();
    let sample = analysis_sample(canon.w, canon.h, &canon.rgba).2.into_owned();
    let scale = analysis_scale(canon.w, canon.h, canon.rgba.len());
    let (mut p_img, mut p_roi, mut p_whole) = (None, None, None);
    if let Some(r) = fx.get("reference").filter(|r| !r.is_null()) {
        let ne = load_reference(&m.root, r, "noedit").unwrap();
        let ac = load_reference(&m.root, r, "autocolor").unwrap();
        let (code, _) = best_orientation(&canon, &ne).unwrap();
        let ac = orient(&ac, code);
        p_roi = stats(&ac.rgba, Some(&mask));
        p_whole = stats(&ac.rgba, None);
        p_img = Some(ac);
    }
    let i_roi = stats(&canon.rgba, Some(&mask)).unwrap();
    DD { id: id.into(), canon, mask, sample, scale, p_img, p_roi, p_whole, i_roi }
}

fn out_dir() -> PathBuf {
    let d = PathBuf::from(std::env::var("VDIAG_OUT").unwrap_or_else(|_| "/tmp".into()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

macro_rules! emit {
    ($b:expr, $($a:tt)*) => {{ let s = format!($($a)*); eprintln!("{s}"); $b.push_str(&s); $b.push('\n'); }};
}

fn render_g(version: RenderVersion, g: Option<NeutralBalance>, d: &DD) -> Vec<u8> {
    match g {
        None => d.canon.rgba.clone(),
        Some(g) => render_balance(version, Some(g), d.canon.w, d.canon.h, &d.canon.rgba).unwrap(),
    }
}

fn f3(a: [f64; 3]) -> String {
    format!("{:.2}/{:.2}/{:.2}", a[0], a[1], a[2])
}

fn stat_line(tag: &str, s: &Stats) -> String {
    let (m, a, b) = spreads(s);
    format!(
        "{tag:<28} spread mean {m:.2} p05 {a:.0} p95 {b:.0} | p05 {} mean {} p95 {}",
        f3(s.p05), f3(s.mean), f3(s.p95)
    )
}

fn lin_f(v: f64) -> f64 {
    let c = v / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}
fn enc_f(l: f64) -> f64 {
    let c = if l <= 0.0031308 { l * 12.92 } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 };
    (c * 255.0).round().clamp(0.0, 255.0)
}

fn roi_hists(img: &Img, mask: &[bool]) -> ([[u64; 256]; 3], u64) {
    let mut h = [[0u64; 256]; 3];
    let mut n = 0;
    for (i, px) in img.rgba.chunks_exact(4).enumerate() {
        if mask[i] {
            for c in 0..3 {
                h[c][usize::from(px[c])] += 1;
            }
            n += 1;
        }
    }
    (h, n)
}

fn remap_stats(h: &[[u64; 256]; 3], n: u64, lut: &[[u8; 256]; 3]) -> Stats {
    let mut o = [[0u64; 256]; 3];
    for c in 0..3 {
        for v in 0..256 {
            o[c][usize::from(lut[c][v])] += h[c][v];
        }
    }
    stats_from_hists(&o, n).unwrap()
}

fn diag_lut(g: [f64; 3], linear: bool) -> [[u8; 256]; 3] {
    let mut l = [[0u8; 256]; 3];
    for c in 0..3 {
        for v in 0..256 {
            l[c][v] = if linear {
                enc_f(lin_f(v as f64) * g[c]) as u8
            } else {
                (v as f64 * g[c]).round().clamp(0.0, 255.0) as u8
            };
        }
    }
    l
}

fn score(s: &Stats) -> f64 {
    let (m, a, b) = spreads(s);
    m.max(a).max(b) + 1e-3 * m
}

fn best_diag(h: &[[u64; 256]; 3], n: u64, linear: bool) -> ([f64; 3], Stats) {
    let mut best = (f64::MAX, [1.0; 3]);
    let (mut lo, mut hi, mut step) = (0.6f64, 1.8f64, 0.01f64);
    let mut centre = [1.0, 1.0];
    for _round in 0..3 {
        let mut b = best;
        let mut r = lo;
        while r <= hi {
            let mut bl = lo;
            while bl <= hi {
                let g = [r, 1.0, bl];
                let s = score(&remap_stats(h, n, &diag_lut(g, linear)));
                if s < b.0 { b = (s, g); }
                bl += step;
            }
            r += step;
        }
        best = b;
        centre = [best.1[0], best.1[2]];
        lo = 0.0f64.max(centre[0] - 3.0 * step);
        hi = centre[0] + 3.0 * step;
        // keep a single window for both axes: widen to cover both
        let lo2 = 0.0f64.max(centre[1] - 3.0 * step);
        let hi2 = centre[1] + 3.0 * step;
        lo = lo.min(lo2);
        hi = hi.max(hi2);
        step /= 5.0;
    }
    let _ = centre;
    let s = remap_stats(h, n, &diag_lut(best.1, linear));
    (best.1, s)
}

fn tone_bins(d: &DD, outs: &[(&str, &[u8])]) -> String {
    let mut idx: Vec<(f64, usize)> = Vec::new();
    for (i, px) in d.canon.rgba.chunks_exact(4).enumerate() {
        if d.mask[i] {
            idx.push((0.2126 * f64::from(px[0]) + 0.7152 * f64::from(px[1]) + 0.0722 * f64::from(px[2]), i));
        }
    }
    idx.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    let nb = 5;
    let mut s = String::new();
    for b in 0..nb {
        let sl = &idx[b * idx.len() / nb..(b + 1) * idx.len() / nb];
        let lum = sl.iter().map(|x| x.0).sum::<f64>() / sl.len() as f64;
        s += &format!("  luma-quintile {} (mean input luma {lum:.1})\n", b + 1);
        let mut line = |tag: &str, buf: &[u8]| {
            let mut m = [0f64; 3];
            for &(_, i) in sl {
                for c in 0..3 { m[c] += f64::from(buf[i * 4 + c]); }
            }
            let m = m.map(|v| v / sl.len() as f64);
            s += &format!("    {tag:<12} mean {}  max-min {:.2}  (R-G {:+.2}, B-G {:+.2})\n", f3(m), ptp(m), m[0] - m[1], m[2] - m[1]);
        };
        line("input", &d.canon.rgba);
        for (t, o) in outs { line(t, o); }
    }
    s
}

#[test]
#[ignore = "needs AUTOCOLOR_MANIFEST and prepared inputs (v6 diagnostics A)"]
fn diag_a_oracle_q05() {
    let m = manifest_from_env().unwrap();
    let mut b = String::new();
    for id in ["q05", "q02"] {
        let d = load_dd(&m, id);
        let (w, h) = (d.canon.w, d.canon.h);
        emit!(b, "== {id} {w}x{h} ROI pixels {}", d.i_roi.n);
        emit!(b, "{}", stat_line("input ROI", &d.i_roi));
        if let Some(p) = &d.p_roi { emit!(b, "{}", stat_line("Picasa ROI", p)); }
        let white = roi_mean(&d.canon, &d.mask);
        emit!(b, "ROI true white (mean) {:?}", white);
        let wb = white.map(|v| v.round() as u8);
        emit!(b, "byte white {wb:?}");
        let ga = stored(picasa_neutral_balance_from_sample(wb));
        let oa = render_balance(RenderVersion::V5, Some(ga), w, h, &d.canon.rgba).unwrap();
        emit!(b, "v5 gains byte white {:?}", ga);
        let sa = stats(&oa, Some(&d.mask)).unwrap();
        emit!(b, "{}", stat_line("v5 apply, byte ROI white", &sa));
        let g = oracle_cone_gains(white);
        let gf = stored(NeutralBalance { l: g[0] as f32, m: g[1] as f32, s: g[2] as f32 });
        emit!(b, "v5 gains float white {:?}", gf);
        let of = render_balance(RenderVersion::V5, Some(gf), w, h, &d.canon.rgba).unwrap();
        let sf = stats(&of, Some(&d.mask)).unwrap();
        emit!(b, "{}", stat_line("v5 apply, float ROI white", &sf));
        emit!(b, "tone dependence (float white output; Picasa too):");
        let mut outs: Vec<(&str, &[u8])> = vec![("v5 float", &of)];
        if let Some(p) = &d.p_img { outs.push(("Picasa", &p.rgba)); }
        b += &tone_bins(&d, &outs);
        let (hh, n) = roi_hists(&d.canon, &d.mask);
        // encoded diagonal to green mean
        let gm = white.map(|v| white[1] / v);
        let s = remap_stats(&hh, n, &diag_lut(gm, false));
        emit!(b, "{}", stat_line("diag encoded, mean-match", &s));
        let (g1, s1) = best_diag(&hh, n, false);
        emit!(b, "{}  gains {:.4?}", stat_line("diag encoded, best-fit", &s1), g1);
        let ls: Vec<f64> = (0..3).map(|c| (0..256).map(|v| lin_f(v as f64) * hh[c][v] as f64).sum::<f64>() / n as f64).collect();
        let lg = [ls[1] / ls[0], 1.0, ls[1] / ls[2]];
        let s = remap_stats(&hh, n, &diag_lut(lg, true));
        emit!(b, "{}", stat_line("diag linear, mean-match", &s));
        let (g2, s2) = best_diag(&hh, n, true);
        emit!(b, "{}  gains {:.4?}", stat_line("diag linear, best-fit", &s2), g2);
        // diagonal applied after the v5 float-white output (residual fix by gains only)
        let d2 = Img { w, h, rgba: of.clone() };
        let (hh2, n2) = roi_hists(&d2, &d.mask);
        let (g3, s3) = best_diag(&hh2, n2, false);
        emit!(b, "{}  gains {:.4?}", stat_line("v5 float + diag encoded fit", &s3), g3);
        emit!(b, "");
    }
    std::fs::write(out_dir().join("A_oracle_q05.txt"), b).unwrap();
}

// --- estimator with parameters, measurement-side copy -----------------------

fn refine_copy(rgba: &[u8], start: [f64; 2], radius: f64, min_support: f64, max_iter: u32) -> Option<([f64; 2], f64)> {
    let mut chroma: Vec<[f32; 2]> = Vec::new();
    let mut opaque = 0u64;
    for px in rgba.chunks_exact(4) {
        if px[3] == 0 { continue; }
        opaque += 1;
        let (r, g, b) = (i32::from(px[0]), i32::from(px[1]), i32::from(px[2]));
        if !(0x20..=0xe0).contains(&g) || g >= 2 * r || r >= 2 * g || g >= 2 * b || b >= 2 * g { continue; }
        chroma.push([r as f32 / g as f32, b as f32 / g as f32]);
    }
    let need = (min_support * opaque as f64).ceil().max(1.0) as u64;
    let r2 = radius * radius;
    let mut w = start;
    let mut res = None;
    for _ in 0..max_iter {
        let (mut n, mut sr, mut sb) = (0u64, 0f64, 0f64);
        for c in &chroma {
            let (dr, db) = (f64::from(c[0]) - w[0], f64::from(c[1]) - w[1]);
            if dr * dr + db * db <= r2 { n += 1; sr += f64::from(c[0]); sb += f64::from(c[1]); }
        }
        if n < need { break; }
        let next = [sr / n as f64, sb / n as f64];
        res = Some((next, n as f64 / opaque.max(1) as f64));
        let moved = (next[0] - w[0]).abs().max((next[1] - w[1]).abs());
        w = next;
        if moved < 1e-6 { break; }
    }
    res
}

fn gains_f(white: [f64; 2]) -> Option<NeutralBalance> {
    let g = oracle_cone_gains([white[0] * 128.0, 128.0, white[1] * 128.0]);
    let g = NeutralBalance { l: g[0] as f32, m: g[1] as f32, s: g[2] as f32 };
    let tidy = |v: f32| (v * 1e4).round() / 1e4;
    (tidy(g.l) != 1.0 || tidy(g.m) != 1.0 || tidy(g.s) != 1.0).then_some(g)
}

/// Picasa start (r/g, b/g) from the product trace.
fn picasa_start(d: &DD, p: &fotella_edit::RefineParams) -> Option<[f64; 2]> {
    fotella_edit::refine_trace(&d.sample, d.scale, p).map(|t| t.start)
}

/// Unquantised centroids of the gate-passing pixels: (U1 histogram-cell weighted, no truncation, no floor;
/// U2 per-pixel continuous weights; M unweighted mean). Each as (r/g, b/g).
fn unquantised(sample: &[u8], scale: f64) -> Option<([f64; 2], [f64; 2], [f64; 2])> {
    let mut hist = [[0u64; 64]; 64];
    let (mut ws, mut wa, mut wb) = (0f64, 0f64, 0f64);
    let (mut ms, mut mr, mut mb) = (0f64, 0f64, 0f64);
    for px in sample.chunks_exact(4) {
        if px[3] == 0 { continue; }
        let (r, g, b) = (i32::from(px[0]), i32::from(px[1]), i32::from(px[2]));
        if !(0x20..=0xe0).contains(&g) || g >= 2 * r || r >= 2 * g || g >= 2 * b || b >= 2 * g { continue; }
        let a = ((r - g) * 32 / r.min(g) + 32).clamp(0, 63) as usize;
        let bb = ((b - g) * 32 / b.min(g) + 32).clamp(0, 63) as usize;
        hist[bb][a] += 1;
        let xa = f64::from(r - g) * 32.0 / f64::from(r.min(g));
        let xb = f64::from(b - g) * 32.0 / f64::from(b.min(g));
        let dd = xa.abs().max(xb.abs());
        let w = (32.0 - dd).max(0.0).powi(3) / 32.0;
        if w >= 1.0 { ws += w; wa += w * xa; wb += w * xb; }
        ms += 1.0; mr += f64::from(r) / f64::from(g); mb += f64::from(b) / f64::from(g);
    }
    if ms == 0.0 { return None; }
    let (mut t, mut sa, mut sb) = (0f64, 0f64, 0f64);
    for (i, row) in hist.iter().enumerate() {
        for (j, &count) in row.iter().enumerate() {
            let d = (i as i32 - 32).abs().max((j as i32 - 32).abs());
            let weight = ((32 - d).pow(3) >> 5) as u64;
            if weight < 1 || count == 0 { continue; }
            let full = (count as f64 * scale).round() as u64;
            let prod = (full * weight) & 0xffff_ffff;
            let cell = prod as f64 / 256.0;
            t += cell; sa += (j as f64 - 32.0) * cell; sb += (i as f64 - 32.0) * cell;
        }
    }
    let to_ratio = |c: f64| if c >= 0.0 { (c + 32.0) / 32.0 } else { 32.0 / (32.0 - c) };
    if t == 0.0 || ws == 0.0 { return None; }
    Some((
        [to_ratio(sa / t), to_ratio(sb / t)],
        [to_ratio(wa / ws), to_ratio(wb / ws)],
        [mr / ms, mb / ms],
    ))
}

fn order_flips(i: [f64; 3], o: [f64; 3]) -> usize {
    let mut n = 0;
    for (a, b) in [(0, 1), (0, 2), (1, 2)] {
        let (si, so) = ((i[a] - i[b]).signum(), (o[a] - o[b]).signum());
        if (i[a] - i[b]).abs() > 1e-9 && (o[a] - o[b]).abs() > 1e-9 && si != so { n += 1; }
    }
    n
}

fn n1_of(f: &Stats, p: &Stats) -> (f64, f64) {
    let mean = max3(abs_diff3(f.mean, p.mean));
    let all = max3([mean, max3(abs_diff3(f.p05, p.p05)), max3(abs_diff3(f.p95, p.p95))]);
    (mean, all)
}

const REGIONS: [&str; 16] = ["k001","k004","k005","k008","k010","k014","k016","k020","k029","k030","k037","k041","k043","k050","k055","k057"];

#[test]
#[ignore = "needs AUTOCOLOR_MANIFEST and prepared inputs (v6 diagnostics B)"]
fn diag_b_direction() {
    let m = manifest_from_env().unwrap();
    let mut b = String::new();
    let mut tsv = String::from("id\tradius\tI_spread\tP_spread\tv5_spread\tv6_spread\tN1_mean\tN1_all\tflag_spread<=P\tflag_dep<=Pcast+2\tflips_v6\tflips_P\tv6_support_refined\n");
    emit!(b, "id     r     | I_spr  P_spr  v5_spr v6_spr | maxdiff(mean) N1(all) | v6<=P  dep<=P+2  flips(v6/P) refined");
    let mut fail = std::collections::BTreeMap::<String, Vec<String>>::new();
    for id in REGIONS {
        let d = load_dd(&m, id);
        let p = d.p_roi.as_ref().unwrap();
        let i_spr = ptp(d.i_roi.mean);
        let p_spr = ptp(p.mean);
        let g5 = auto_color_sampled(&d.sample, true, d.scale).map(stored);
        let o5 = render_g(RenderVersion::V5, g5, &d);
        let s5 = stats(&o5, Some(&d.mask)).unwrap();
        for r in [0.03, 0.05, 0.06] {
            let rp = fotella_edit::RefineParams { radius: r, min_support: 0.40, max_iter: 24 };
            let g6 = fotella_edit::auto_color_refined(&d.sample, d.scale, &rp).map(stored);
            let t = fotella_edit::refine_trace(&d.sample, d.scale, &rp).unwrap();
            let o6 = render_g(RenderVersion::V6, g6, &d);
            let s6 = stats(&o6, Some(&d.mask)).unwrap();
            let (n1m, n1a) = n1_of(&s6, p);
            let v6_spr = ptp(s6.mean);
            let f1 = v6_spr <= p_spr + 1e-9;
            let f2 = n1a <= p_spr + 2.0;
            let fl6 = order_flips(d.i_roi.mean, s6.mean);
            let flp = order_flips(d.i_roi.mean, p.mean);
            emit!(b, "{id} {r:.2} | {i_spr:5.2} {p_spr:5.2} {:5.2} {v6_spr:5.2} | {n1m:5.2} {n1a:5.2} | {} {} {fl6}/{flp} {}",
                ptp(s5.mean), if f1 {"Y"} else {"N"}, if f2 {"Y"} else {"N"}, t.refined);
            tsv += &format!("{id}\t{r}\t{i_spr:.3}\t{p_spr:.3}\t{:.3}\t{v6_spr:.3}\t{n1m:.3}\t{n1a:.3}\t{f1}\t{f2}\t{fl6}\t{flp}\t{}\n", ptp(s5.mean), t.refined);
            let mut why = vec![];
            if !f1 { why.push("spread>P"); }
            if !f2 { why.push("departure>Pcast+2"); }
            if fl6 > flp { why.push("overshoot(flip)"); }
            if !why.is_empty() { fail.entry(format!("{r:.2}")).or_default().push(format!("{id}[{}]", why.join(","))); }
        }
    }
    emit!(b, "\nflagged:");
    for (r, v) in &fail { emit!(b, "r={r}: {}", v.join(" ")); }
    std::fs::write(out_dir().join("B_direction.txt"), b).unwrap();
    std::fs::write(out_dir().join("B_direction.tsv"), tsv).unwrap();
}

#[test]
#[ignore = "needs AUTOCOLOR_MANIFEST and prepared inputs (v6 diagnostics C)"]
fn diag_c_start_white() {
    let m = manifest_from_env().unwrap();
    let mut b = String::new();
    let p0 = fotella_edit::REFINE_V6;
    emit!(b, "-- C1 start white vs true ROI chromaticity (chroma metric = Euclid on (r/g, b/g))");
    for id in ["q01", "q02", "q03", "q04", "q05"] {
        let d = load_dd(&m, id);
        let st = picasa_start(&d, &p0).unwrap();
        let t = fotella_edit::refine_trace(&d.sample, d.scale, &p0).unwrap();
        let rm = roi_mean(&d.canon, &d.mask);
        let rom = [rm[0] / rm[1], rm[2] / rm[1]];
        // mean of ratios in ROI
        let (mut sr, mut sb, mut n) = (0f64, 0f64, 0f64);
        for (i, px) in d.canon.rgba.chunks_exact(4).enumerate() {
            if d.mask[i] && px[1] > 0 { sr += f64::from(px[0]) / f64::from(px[1]); sb += f64::from(px[2]) / f64::from(px[1]); n += 1.0; }
        }
        let mor = [sr / n, sb / n];
        let dist = |a: [f64; 2], c: [f64; 2]| ((a[0] - c[0]).powi(2) + (a[1] - c[1]).powi(2)).sqrt();
        let cell = |rho: f64| if rho >= 1.0 { 1.0 / 32.0 } else { rho * rho / 32.0 };
        let c2 = [cell(st[0]), cell(st[1])];
        let half = (0.25 * (c2[0] * c2[0] + c2[1] * c2[1])).sqrt();
        let full = (c2[0] * c2[0] + c2[1] * c2[1]).sqrt();
        let (u1, u2, mm) = unquantised(&d.sample, d.scale).unwrap();
        emit!(b, "{id}: Picasa start {:.4?}  ROI ratio-of-means {:.4?}  ROI mean-of-ratios {:.4?}", st, rom, mor);
        emit!(b, "    dist(start, ROI rom) {:.4}  per-axis diff {:+.4?}  refined white {:.4?} (dist to ROI {:.4}) support_start {:.3} refined {}", dist(st, rom), [rom[0]-st[0], rom[1]-st[1]], t.white, dist(t.white, rom), t.support_start, t.refined);
        emit!(b, "    cell width in ratio units {:.4?}; half-cell 2D bound {half:.4}; full-cell (centroid truncation) 2D bound {full:.4}", c2);
        emit!(b, "    U1 (weighted cell centroid, untruncated) {:.4?} dist-from-start {:.4}, to ROI {:.4}", u1, dist(u1, st), dist(u1, rom));
        emit!(b, "    U2 (per-pixel continuous weighted)       {:.4?} dist-from-start {:.4}, to ROI {:.4}", u2, dist(u2, st), dist(u2, rom));
        emit!(b, "    M  (unweighted gate-pass mean ratio)     {:.4?} dist-from-start {:.4}, to ROI {:.4}", mm, dist(mm, st), dist(mm, rom));
        emit!(b, "    cubic-pull bias (U2 - M) {:.4}; trunc part (start - U1) {:.4}", dist(u2, mm), dist(st, u1));
    }
    emit!(b, "");
    // C2 variant runs
    let mut variants: Vec<(&str, Box<dyn Fn(&DD, [f64; 2]) -> Option<[f64; 2]>>)> = vec![];
    variants.push(("base(quantised)", Box::new(|_d, st| Some(st))));
    variants.push(("U1", Box::new(|d, _| unquantised(&d.sample, d.scale).map(|x| x.0))));
    variants.push(("U2", Box::new(|d, _| unquantised(&d.sample, d.scale).map(|x| x.1))));
    let gains_for = |d: &DD, start: [f64; 2]| -> Option<NeutralBalance> {
        match refine_copy(&d.sample, start, p0.radius, p0.min_support, p0.max_iter) {
            Some((w, _)) => gains_f(w).map(stored),
            None => auto_color_sampled(&d.sample, true, d.scale).map(stored),
        }
    };
    // fidelity check of the copy
    let mut maxdiff = 0f32;
    emit!(b, "-- C2 Q5 spreads (mean/p05/p95) on q01..q05, radius 0.03, support 0.40");
    for id in ["q01", "q02", "q03", "q04", "q05"] {
        let d = load_dd(&m, id);
        let st = picasa_start(&d, &p0).unwrap();
        let prod = fotella_edit::auto_color_v6(&d.sample, d.scale).map(stored);
        let mine = gains_for(&d, st);
        if let (Some(a), Some(c)) = (prod, mine) {
            maxdiff = maxdiff.max((a.l - c.l).abs()).max((a.m - c.m).abs()).max((a.s - c.s).abs());
        }
        for (name, f) in &variants {
            let start = f(&d, st).unwrap();
            let g = gains_for(&d, start);
            let o = render_g(RenderVersion::V6, g, &d);
            let s = stats(&o, Some(&d.mask)).unwrap();
            let (x, y, z) = spreads(&s);
            emit!(b, "{id} {name:<16} start {:.4?} spread {x:.2}/{y:.0}/{z:.0} {}", start, if x <= 2.0 && y <= 2.0 && z <= 2.0 { "PASS" } else { "fail" });
        }
    }
    emit!(b, "(measurement-side copy vs product auto_color_v6, max stored-gain diff on q01..q05: {maxdiff:.6})");
    emit!(b, "\n-- C3 v6 vs Picasa: regions (ROI N1 = max over mean/p05/p95 and channels; mean-only in brackets) and negatives (ROI mean / whole mean max channel diff)");
    emit!(b, "id    | {}", variants.iter().map(|v| format!("{:<26}", v.0)).collect::<Vec<_>>().join("| "));
    let mut worst: Vec<(f64, f64)> = vec![(0.0, 0.0); variants.len()];
    let mut worst_n: Vec<(f64, f64)> = vec![(0.0, 0.0); variants.len()];
    let negs: Vec<String> = (1..=15).map(|i| format!("n{i:02}")).collect();
    for id in REGIONS.iter().map(|s| s.to_string()).chain(negs) {
        let d = load_dd(&m, &id);
        let st = picasa_start(&d, &p0).unwrap();
        let p = d.p_roi.as_ref().unwrap();
        let pw = d.p_whole.as_ref().unwrap();
        let mut cells = vec![];
        for (vi, (_, f)) in variants.iter().enumerate() {
            let start = f(&d, st).unwrap();
            let g = gains_for(&d, start);
            let o = render_g(RenderVersion::V6, g, &d);
            let s = stats(&o, Some(&d.mask)).unwrap();
            let (nm, na) = n1_of(&s, p);
            if id.starts_with('k') {
                cells.push(format!("N1 {na:5.2} (mean {nm:5.2})      "));
                worst[vi].0 = worst[vi].0.max(na);
                worst[vi].1 = worst[vi].1.max(nm);
            } else {
                let sw = stats(&o, None).unwrap();
                let wm = max3(abs_diff3(sw.mean, pw.mean));
                cells.push(format!("roi {nm:5.2} whole {wm:5.2}      "));
                worst_n[vi].0 = worst_n[vi].0.max(nm);
                worst_n[vi].1 = worst_n[vi].1.max(wm);
            }
        }
        emit!(b, "{id} | {}", cells.join("| "));
    }
    for (vi, v) in variants.iter().enumerate() {
        emit!(b, "worst {:<16} regions N1 {:.2} (mean {:.2}); negatives roi-mean {:.2} whole-mean {:.2}", v.0, worst[vi].0, worst[vi].1, worst_n[vi].0, worst_n[vi].1);
    }
    std::fs::write(out_dir().join("C_start_white.txt"), b).unwrap();
}

// --- constants v2 grid (V6-CONSTANTS-v2-SELECTION.md) -----------------------

fn flip_pairs(i: [f64; 3], o: [f64; 3]) -> Vec<(usize, usize)> {
    let mut v = vec![];
    for (a, b) in [(0, 1), (0, 2), (1, 2)] {
        let (si, so) = ((i[a] - i[b]).signum(), (o[a] - o[b]).signum());
        if (i[a] - i[b]).abs() > 1e-9 && (o[a] - o[b]).abs() > 1e-9 && si != so { v.push((a, b)); }
    }
    v
}

#[test]
#[ignore = "needs AUTOCOLOR_MANIFEST and prepared inputs (constants v2 grid)"]
fn grid_c2() {
    use fotella_edit::{auto_color_refined, RefineParams};
    let m = manifest_from_env().unwrap();
    let supports: Vec<f64> = std::env::var("C3_SUPPORTS").unwrap().split(',').map(|x| x.parse().unwrap()).collect();
    let qs = ["q01", "q02", "q03", "q04", "q05"];
    let mut summary = String::from("min_support\tQ5_passes(sampled)\tQ5_passes(full)\ttest1_blue_sampled\ttest1_blue_full\trgbgrey_sampled\trgbgrey_full\tN1b_pass_sampled\tN1b_pass_full\tN1b_fail_sampled\tN1b_fail_full\tcell_pass\n");
    let mut detail = String::from("min_support\tid\tmode\tmetric\tvalues\n");
    let mut dds: Vec<(String, DD)> = vec![];
    for id in qs.iter().chain(["test1", "rgbgrey"].iter()).copied().chain(REGIONS.iter().copied()) {
        dds.push((id.to_string(), load_dd(&m, id)));
    }
    // v5 baseline per region photo and mode
    let mut v5s: std::collections::BTreeMap<(String, bool), Stats> = Default::default();
    for (id, d) in &dds {
        if !id.starts_with('k') { continue; }
        for full in [false, true] {
            let g = if full { auto_color_sampled(&d.canon.rgba, true, 1.0) } else { auto_color_sampled(&d.sample, true, d.scale) }.map(stored);
            let o = render_g(RenderVersion::V5, g, d);
            v5s.insert((id.clone(), full), stats(&o, Some(&d.mask)).unwrap());
        }
    }
    for &ms in supports.iter() {
        let p = RefineParams { radius: 0.03, min_support: ms, max_iter: 24 };
        let mut q = [vec![], vec![]];
        let mut blue = [f64::NAN; 2];
        let mut grey = ["?"; 2];
        let mut n1 = [vec![], vec![]];
        let mut n1f = [vec![], vec![]];
        for (id, d) in &dds {
            for (mi, full) in [false, true].into_iter().enumerate() {
                let mode = if full { "full" } else { "sampled" };
                let g = if full { auto_color_refined(&d.canon.rgba, 1.0, &p) } else { auto_color_refined(&d.sample, d.scale, &p) }.map(stored);
                let o = render_g(RenderVersion::V6, g, d);
                if id.starts_with('q') {
                    let s = stats(&o, Some(&d.mask)).unwrap();
                    let (a, b, c) = spreads(&s);
                    let ok = a <= 2.0 && b <= 2.0 && c <= 2.0;
                    if ok { q[mi].push(id.clone()); }
                    detail += &format!("{ms}\t{id}\t{mode}\tQ5\t{a:.2}/{b:.0}/{c:.0} {}\n", if ok { "PASS" } else { "fail" });
                } else if id == "test1" {
                    let s = stats(&o, None).unwrap();
                    blue[mi] = abs_diff3(s.mean, d.p_whole.as_ref().unwrap().mean)[2];
                } else if id == "rgbgrey" {
                    let exact = o.chunks_exact(4).all(|px| px[0] == px[1] && px[1] == px[2]);
                    grey[mi] = if exact { "exact" } else { "NOT_exact" };
                } else {
                    let f = stats(&o, Some(&d.mask)).unwrap();
                    let pr = d.p_roi.as_ref().unwrap();
                    let v5 = &v5s[&(id.clone(), full)];
                    let c1 = ptp(f.mean) <= (ptp(pr.mean) + 0.5).max(ptp(v5.mean)) + 1e-9;
                    let fl_v = flip_pairs(d.i_roi.mean, f.mean);
                    let fl_p = flip_pairs(d.i_roi.mean, pr.mean);
                    let c2 = fl_v.iter().all(|x| fl_p.contains(x));
                    let (_, dep) = n1_of(&f, pr);
                    let c3 = dep <= ptp(pr.mean) + 2.0 + 1e-9;
                    let ok = c1 && c2 && c3;
                    if ok { n1[mi].push(id.clone()); } else {
                        let mut w = vec![];
                        if !c1 { w.push("c1"); } if !c2 { w.push("c2"); } if !c3 { w.push("c3"); }
                        n1f[mi].push(format!("{id}[{}]", w.join("+")));
                    }
                    detail += &format!("{ms}\t{id}\t{mode}\tN1b\tc1 {c1} (v6 {:.3} <= max(P {:.3}+0.5, v5 {:.3})) c2 {c2} (flips v6 {fl_v:?} P {fl_p:?}) c3 {c3} (dep {dep:.3} <= Pcast {:.3}+2)\n", ptp(f.mean), ptp(pr.mean), ptp(v5.mean), ptp(pr.mean));
                }
            }
        }
        let test1_ok = blue[0] <= 5.0 && blue[1] <= 5.0;
        let cell = test1_ok && grey == ["exact", "exact"] && n1[0].len() == 16 && n1[1].len() == 16;
        summary += &format!("{ms}\t{}/5 [{}]\t{}/5 [{}]\t{:.3}\t{:.3}\t{}\t{}\t{}/16\t{}/16\t{}\t{}\t{}\n", q[0].len(), q[0].join(" "), q[1].len(), q[1].join(" "), blue[0], blue[1], grey[0], grey[1], n1[0].len(), n1[1].len(), n1f[0].join(" "), n1f[1].join(" "), cell);
        eprintln!("{}", summary.lines().last().unwrap());
    }
    let dir = out_dir();
    std::fs::write(dir.join("grid.tsv"), summary).unwrap();
    std::fs::write(dir.join("grid_detail.tsv"), detail).unwrap();
}

#[test]
#[ignore = "support probe"]
fn band_support_probe() {
    let m = manifest_from_env().unwrap();
    let mut out = String::new();
    for id in ["q01","q02","q03","q04","q05","test1","rgbgrey","n01","n02","n03","n04","n05","n06","n07","n08","n09","n10","n11","n12","n13","n14","n15","b01","b02","b03","b04","b05","b06","b07","b08","b09","b10"] {
        let d = load_dd(&m, id);
        let p = fotella_edit::RefineParams { radius: 0.03, min_support: 0.0, max_iter: 24 };
        let t = fotella_edit::refine_trace(&d.sample, d.scale, &p).unwrap();
        out += &format!("PROBE {id} support_start {:.4} support_end {:.4} start {:.4?} white {:.4?}\n", t.support_start, t.support_end, t.start, t.white);
    }
    eprint!("{out}");
    std::fs::write(out_dir().join("support_probe.txt"), out).unwrap();
}

#[test]
fn zz_synth_probe() {
    let mut rng = 2u64;
    let mut next = || { rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (rng >> 33) as u32 };
    for (share, base) in (118..=140).flat_map(|r| (112..=128).map(move |b| (0.9f64,[r as i32,128,b as i32]))).filter(|(_,b)| b[0]-b[2]>=12) {
        let n = 6000usize;
        let mut v = vec![];
        for i in 0..n {
            if (i as f64) < share * n as f64 { for c in base { v.push((c + (next() % 3) as i32 - 1).clamp(0,255) as u8); } } else { v.extend_from_slice(&[4,4,4]); }
            v.push(255);
        }
        let p = fotella_edit::RefineParams { radius: 0.03, min_support: 0.0, max_iter: 24 };
        let t = fotella_edit::refine_trace(&v, 1.0, &p).unwrap();
        eprintln!("SYN {base:?} share {share} start_support {:.3} end {:.3}", t.support_start, t.support_end);
    }
}
