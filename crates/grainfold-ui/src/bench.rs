//! The fixed toolkit gate workload and its frame statistics.
//!
//! Both spikes read every constant from here and drive the grid from
//! [`Script::target`], so the iced and egui numbers measure the same thing.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use crate::grid::GridSpec;

pub const ITEM_COUNT: usize = 50_000;
/// Distinct placeholder textures. Cells reuse them by `index % POOL`.
pub const POOL: usize = 256;
pub const THUMB_W: u32 = 160;
pub const THUMB_H: u32 = 120;
pub const CELL_MIN: f32 = 64.0;
pub const CELL_MAX: f32 = 256.0;
pub const CELL_DEFAULT: f32 = 128.0;
pub const GAP: f32 = 8.0;
pub const CAPTION_H: f32 = 16.0;
pub const CAPTION_PX: f32 = 11.0;
/// Logical window size. Fits the 2560x1440 test display at scale 1.
pub const WINDOW: (f32, f32) = (2400.0, 1300.0);
/// Height of the zoom slider toolbar above the grid.
pub const TOOLBAR_H: f32 = 40.0;
pub const OVERSCAN: usize = 1;
/// Capacity of the simulated thumbnail cache in `--churn` mode.
pub const CHURN_CACHE: usize = 2000;
/// Scroll velocity in the scroll phase, logical px per second.
pub const SCROLL_SPEED: f32 = 3000.0;
/// One full small-to-large-to-small zoom sweep takes this long.
pub const ZOOM_PERIOD: f32 = 4.0;
/// The 60 Hz frame budget, and the interval above which a frame counts as dropped.
pub const BUDGET_MS: f64 = 1000.0 / 60.0;
pub const DROP_MS: f64 = BUDGET_MS * 1.5;

pub const WARMUP_S: f32 = 2.0;
pub const PHASE_S: f32 = 8.0;

pub fn spec(cell: f32) -> GridSpec {
    GridSpec {
        item_count: ITEM_COUNT,
        cell,
        gap: GAP,
        caption: CAPTION_H,
    }
}

pub fn caption(index: usize) -> String {
    format!("IMG_{index:05}.JPG")
}

/// Deterministic RGBA placeholder: a two-axis gradient tinted per pool slot.
pub fn placeholder_rgba(slot: usize) -> Vec<u8> {
    let (w, h) = (THUMB_W as usize, THUMB_H as usize);
    let hue = (slot * 47 % 256) as u32;
    let mut px = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let r = (hue + (x * 255 / w) as u32 / 2) % 256;
            let g = (y * 255 / h) as u32;
            let b = (255 - hue + (x as u32 ^ y as u32) % 32) % 256;
            px.extend_from_slice(&[r as u8, g as u8, b as u8, 255]);
        }
    }
    px
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Phase {
    Warmup,
    /// Constant-velocity scroll at the default cell size.
    Scroll,
    /// Cell size changes every frame along a sine sweep, top item anchored.
    Zoom,
    /// Every frame lands at an unrelated position, like dragging the
    /// scrollbar across the whole library: no row survives between frames.
    Jump,
    Done,
}

impl Phase {
    pub const MEASURED: [Phase; 3] = [Phase::Scroll, Phase::Zoom, Phase::Jump];

    pub fn at(t: f32) -> Phase {
        let p = t - WARMUP_S;
        if p < 0.0 {
            Phase::Warmup
        } else if p < PHASE_S {
            Phase::Scroll
        } else if p < 2.0 * PHASE_S {
            Phase::Zoom
        } else if p < 3.0 * PHASE_S {
            Phase::Jump
        } else {
            Phase::Done
        }
    }

    fn start(self) -> f32 {
        match self {
            Phase::Warmup => 0.0,
            Phase::Scroll => WARMUP_S,
            Phase::Zoom => WARMUP_S + PHASE_S,
            Phase::Jump => WARMUP_S + 2.0 * PHASE_S,
            Phase::Done => WARMUP_S + 3.0 * PHASE_S,
        }
    }
}

/// Where the grid should be on a given frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Target {
    pub phase: Phase,
    pub cell: f32,
    pub scroll_y: f32,
}

/// Drives the benchmark from elapsed time and frame number.
#[derive(Debug, Default)]
pub struct Script {
    frame: u64,
}

impl Script {
    pub fn target(&mut self, t: f32, current: &Target, width: f32, viewport_h: f32) -> Target {
        self.frame += 1;
        let phase = Phase::at(t);
        let local = t - phase.start();
        let (cell, scroll_y) = match phase {
            Phase::Warmup | Phase::Scroll | Phase::Done => {
                let g = spec(CELL_DEFAULT);
                let max = g.max_scroll(width, viewport_h).max(1.0);
                (CELL_DEFAULT, (SCROLL_SPEED * t) % max)
            }
            Phase::Zoom => {
                let mid = (CELL_MIN + CELL_MAX) / 2.0;
                let amp = (CELL_MAX - CELL_MIN) / 2.0;
                let s = (local / ZOOM_PERIOD * std::f32::consts::TAU).sin();
                let cell = mid - amp * s;
                let y = spec(current.cell).anchored_scroll(&spec(cell), width, current.scroll_y);
                (cell, y.min(spec(cell).max_scroll(width, viewport_h)))
            }
            Phase::Jump => {
                let g = spec(CELL_DEFAULT);
                let x = self.frame.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40;
                let frac = x as f32 / (1u64 << 24) as f32;
                (CELL_DEFAULT, frac * g.max_scroll(width, viewport_h))
            }
        };
        Target {
            phase,
            cell,
            scroll_y,
        }
    }
}

/// Per-phase frame interval and CPU build time samples.
#[derive(Debug, Default)]
pub struct Recorder {
    origin: Option<Instant>,
    last: Option<(Instant, Phase)>,
    /// Seconds since the first frame at which each dropped frame ended.
    drops_at: HashMap<Phase, Vec<f64>>,
    intervals: HashMap<Phase, Vec<f64>>,
    cpu: HashMap<Phase, Vec<f64>>,
    visible: HashMap<Phase, Vec<usize>>,
}

impl Recorder {
    /// Record a frame boundary. The interval is attributed to the phase of
    /// the frame that just ended, and only if it stayed in one phase.
    pub fn frame(&mut self, now: Instant, phase: Phase) {
        let origin = *self.origin.get_or_insert(now);
        if let Some((prev, prev_phase)) = self.last {
            if prev_phase == phase {
                let ms = now.duration_since(prev).as_secs_f64() * 1e3;
                self.intervals.entry(phase).or_default().push(ms);
                if ms > DROP_MS {
                    let at = now.duration_since(origin).as_secs_f64();
                    self.drops_at.entry(phase).or_default().push(at);
                }
            }
        }
        self.last = Some((now, phase));
    }

    /// Record CPU time spent building the frame (update plus view), and how
    /// many cells it built.
    pub fn cpu(&mut self, phase: Phase, d: Duration, cells: usize) {
        self.cpu
            .entry(phase)
            .or_default()
            .push(d.as_secs_f64() * 1e3);
        self.visible.entry(phase).or_default().push(cells);
    }

    pub fn report(&self, toolkit: &str, mode: &str) -> String {
        let mut out = String::new();
        for p in Phase::MEASURED {
            let iv = self.intervals.get(&p).map(Vec::as_slice).unwrap_or(&[]);
            let cpu = self.cpu.get(&p).map(Vec::as_slice).unwrap_or(&[]);
            let vis = self.visible.get(&p).map(Vec::as_slice).unwrap_or(&[]);
            let i = Summary::of(iv);
            let c = Summary::of(cpu);
            let drops = iv.iter().filter(|&&ms| ms > DROP_MS).count();
            let fps = if i.mean > 0.0 { 1000.0 / i.mean } else { 0.0 };
            let cells = vis.iter().copied().max().unwrap_or(0);
            let at: Vec<String> = self
                .drops_at
                .get(&p)
                .map(|v| v.iter().map(|s| format!("{s:.2}")).collect())
                .unwrap_or_default();
            out.push_str(&format!(
                "RESULT toolkit={toolkit} mode={mode} phase={p:?} frames={} fps={fps:.1} \
                 interval_ms p50={:.2} p95={:.2} p99={:.2} max={:.2} drops>{DROP_MS:.1}ms={drops} \
                 cpu_ms p50={:.2} p95={:.2} max={:.2} max_cells={cells} drops_at_s=[{}]\n",
                iv.len(),
                i.p50,
                i.p95,
                i.p99,
                i.max,
                c.p50,
                c.p95,
                c.max,
                at.join(","),
            ));
        }
        out
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Summary {
    pub mean: f64,
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
}

impl Summary {
    pub fn of(samples: &[f64]) -> Summary {
        if samples.is_empty() {
            return Summary::default();
        }
        let mut s = samples.to_vec();
        s.sort_by(f64::total_cmp);
        let pct = |q: f64| s[((s.len() - 1) as f64 * q).round() as usize];
        Summary {
            mean: s.iter().sum::<f64>() / s.len() as f64,
            p50: pct(0.50),
            p95: pct(0.95),
            p99: pct(0.99),
            max: s[s.len() - 1],
        }
    }
}

/// FIFO-evicting cache standing in for the real thumbnail cache. In
/// `--churn` mode each newly visible item gets a fresh texture, so scrolling
/// pays GPU upload cost the way real thumbnails would.
#[derive(Debug)]
pub struct ThumbCache<T> {
    cap: usize,
    map: HashMap<usize, T>,
    order: VecDeque<usize>,
}

impl<T> ThumbCache<T> {
    pub fn new(cap: usize) -> Self {
        ThumbCache {
            cap,
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    pub fn get_or_insert_with(&mut self, key: usize, f: impl FnOnce() -> T) -> &T {
        if !self.map.contains_key(&key) {
            while self.map.len() >= self.cap {
                match self.order.pop_front() {
                    Some(old) => {
                        self.map.remove(&old);
                    }
                    None => break,
                }
            }
            self.order.push_back(key);
            self.map.insert(key, f());
        }
        &self.map[&key]
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

/// Command line options common to both spikes.
#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    pub bench: bool,
    pub churn: bool,
    /// Draw the grid with the single custom widget in `photo_grid` instead
    /// of one `column![image, text]` per cell.
    pub custom: bool,
}

impl Options {
    pub fn from_args() -> Options {
        let args: Vec<String> = std::env::args().collect();
        Options {
            bench: args.iter().any(|a| a == "--bench"),
            churn: args.iter().any(|a| a == "--churn"),
            custom: args.iter().any(|a| a == "--custom"),
        }
    }

    pub fn mode(&self) -> &'static str {
        match (self.churn, self.custom) {
            (false, false) => "pooled",
            (true, false) => "churn",
            (false, true) => "pooled-custom",
            (true, true) => "churn-custom",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases_are_ordered_and_finite() {
        assert_eq!(Phase::at(0.0), Phase::Warmup);
        assert_eq!(Phase::at(WARMUP_S + 0.1), Phase::Scroll);
        assert_eq!(Phase::at(WARMUP_S + PHASE_S + 0.1), Phase::Zoom);
        assert_eq!(Phase::at(WARMUP_S + 2.0 * PHASE_S + 0.1), Phase::Jump);
        assert_eq!(Phase::at(WARMUP_S + 3.0 * PHASE_S), Phase::Done);
    }

    #[test]
    fn zoom_phase_changes_cell_every_frame_within_bounds() {
        let mut s = Script::default();
        let mut cur = Target {
            phase: Phase::Zoom,
            cell: CELL_DEFAULT,
            scroll_y: 5000.0,
        };
        let mut last_cell = None;
        for f in 0..120 {
            let t = WARMUP_S + PHASE_S + 0.01 + f as f32 / 60.0;
            let next = s.target(t, &cur, WINDOW.0, WINDOW.1);
            assert!((CELL_MIN..=CELL_MAX).contains(&next.cell));
            if let Some(l) = last_cell {
                assert_ne!(l, next.cell, "frame {f}");
            }
            last_cell = Some(next.cell);
            cur = next;
        }
    }

    #[test]
    fn jump_phase_stays_in_range_and_moves() {
        let mut s = Script::default();
        let cur = Target {
            phase: Phase::Jump,
            cell: CELL_DEFAULT,
            scroll_y: 0.0,
        };
        let max = spec(CELL_DEFAULT).max_scroll(WINDOW.0, WINDOW.1);
        let t = WARMUP_S + 2.0 * PHASE_S + 1.0;
        let a = s.target(t, &cur, WINDOW.0, WINDOW.1).scroll_y;
        let b = s.target(t, &cur, WINDOW.0, WINDOW.1).scroll_y;
        assert!((0.0..=max).contains(&a) && (0.0..=max).contains(&b));
        assert!((a - b).abs() > spec(CELL_DEFAULT).row_height() * 20.0);
    }

    #[test]
    fn summary_percentiles() {
        let v: Vec<f64> = (1..=100).map(f64::from).collect();
        let s = Summary::of(&v);
        assert_eq!(s.p50, 51.0);
        assert_eq!(s.p95, 95.0);
        assert_eq!(s.max, 100.0);
        assert_eq!(Summary::of(&[]), Summary::default());
    }

    #[test]
    fn recorder_ignores_intervals_spanning_phases() {
        let mut r = Recorder::default();
        let t0 = Instant::now();
        r.frame(t0, Phase::Warmup);
        r.frame(t0 + Duration::from_millis(500), Phase::Scroll);
        r.frame(t0 + Duration::from_millis(516), Phase::Scroll);
        assert_eq!(r.intervals[&Phase::Scroll].len(), 1);
        assert!(!r.intervals.contains_key(&Phase::Warmup));
    }

    #[test]
    fn thumb_cache_evicts_in_insertion_order() {
        let mut c = ThumbCache::new(2);
        c.get_or_insert_with(1, || 'a');
        c.get_or_insert_with(2, || 'b');
        c.get_or_insert_with(3, || 'c');
        assert_eq!(c.len(), 2);
        assert_eq!(*c.get_or_insert_with(1, || 'z'), 'z');
    }

    #[test]
    fn placeholder_has_rgba_size() {
        assert_eq!(placeholder_rgba(7).len(), (THUMB_W * THUMB_H * 4) as usize);
    }
}
