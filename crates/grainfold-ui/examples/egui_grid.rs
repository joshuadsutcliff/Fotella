//! UI toolkit gate spike, egui fallback side.
//!
//! Same workload as `iced_grid`, read from `grainfold_ui::bench`. Cells are
//! painted directly inside `ScrollArea::show_viewport`, the idiomatic egui
//! virtualisation. `GF_PRESENT_MODE=no_vsync` measures headroom.
//!
//! cargo run --release -p grainfold-ui --example egui_grid -- --bench

use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;
use eframe::egui_wgpu::wgpu;
use egui::{pos2, vec2, Align2, Color32, ColorImage, FontId, Rect, TextureHandle, TextureOptions};
use grainfold_ui::bench::{self, Options, Phase, Recorder, Script, Target, ThumbCache};

struct Spike {
    opts: Options,
    cell: f32,
    scroll_y: f32,
    viewport: egui::Vec2,
    pool_images: Vec<Arc<ColorImage>>,
    pool: Vec<TextureHandle>,
    cache: ThumbCache<TextureHandle>,
    script: Script,
    phase: Phase,
    start: Option<Instant>,
    recorder: Recorder,
    last_cells: usize,
    done: bool,
}

impl Spike {
    fn new(cc: &eframe::CreationContext<'_>, opts: Options) -> Self {
        let size = [bench::THUMB_W as usize, bench::THUMB_H as usize];
        let pool_images: Vec<Arc<ColorImage>> = (0..bench::POOL)
            .map(|i| {
                Arc::new(ColorImage::from_rgba_unmultiplied(
                    size,
                    &bench::placeholder_rgba(i),
                ))
            })
            .collect();
        let pool = pool_images
            .iter()
            .enumerate()
            .map(|(i, img)| {
                cc.egui_ctx
                    .load_texture(format!("pool{i}"), img.clone(), TextureOptions::LINEAR)
            })
            .collect();
        Spike {
            opts,
            cell: bench::CELL_DEFAULT,
            scroll_y: 0.0,
            viewport: vec2(bench::WINDOW.0, bench::WINDOW.1 - bench::TOOLBAR_H),
            pool_images,
            pool,
            cache: ThumbCache::new(bench::CHURN_CACHE),
            script: Script::default(),
            phase: Phase::Warmup,
            start: None,
            recorder: Recorder::default(),
            last_cells: 0,
            done: false,
        }
    }

    /// Advance the benchmark script. Returns false once it is done.
    fn bench_step(&mut self, ctx: &egui::Context, cpu: Duration) -> bool {
        let now = Instant::now();
        let start = *self.start.get_or_insert(now);
        self.recorder.frame(now, self.phase);
        self.recorder.cpu(self.phase, cpu, self.last_cells);
        let current = Target {
            phase: self.phase,
            cell: self.cell,
            scroll_y: self.scroll_y,
        };
        let t = now.duration_since(start).as_secs_f32();
        let next = self
            .script
            .target(t, &current, self.viewport.x, self.viewport.y);
        if next.phase == Phase::Done {
            print!("{}", self.recorder.report("egui-0.37.0", self.opts.mode()));
            println!(
                "INFO viewport={}x{} cache_len={}",
                self.viewport.x,
                self.viewport.y,
                self.cache.len()
            );
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return false;
        }
        self.phase = next.phase;
        self.cell = next.cell;
        self.scroll_y = next.scroll_y;
        ctx.request_repaint();
        true
    }

    fn texture(&mut self, ctx: &egui::Context, index: usize) -> egui::TextureId {
        let slot = index % bench::POOL;
        if self.opts.churn {
            let img = &self.pool_images[slot];
            self.cache
                .get_or_insert_with(index, || {
                    ctx.load_texture(format!("t{index}"), img.clone(), TextureOptions::LINEAR)
                })
                .id()
        } else {
            self.pool[slot].id()
        }
    }
}

impl eframe::App for Spike {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // cpu_usage covers the previous frame's ui, tessellation and render
        // submission, excluding the vsync wait.
        let cpu = Duration::from_secs_f32(frame.info().cpu_usage.unwrap_or(0.0));
        if self.done {
            return;
        }
        if self.opts.bench && !self.bench_step(&ctx, cpu) {
            self.done = true;
            return;
        }

        egui::Frame::central_panel(ui.style())
            .inner_margin(0)
            .show(ui, |ui| {
                ui.allocate_ui(vec2(ui.available_width(), bench::TOOLBAR_H), |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.add_space(8.0);
                        ui.label("Zoom");
                        let mut cell = self.cell;
                        ui.spacing_mut().slider_width = 300.0;
                        if ui
                            .add(egui::Slider::new(
                                &mut cell,
                                bench::CELL_MIN..=bench::CELL_MAX,
                            ))
                            .changed()
                        {
                            self.scroll_y = bench::spec(self.cell).anchored_scroll(
                                &bench::spec(cell),
                                self.viewport.x,
                                self.scroll_y,
                            );
                            self.cell = cell;
                        }
                        ui.label(format!(
                            "{} items, {} built",
                            bench::ITEM_COUNT,
                            self.last_cells
                        ));
                    });
                });

                let g = bench::spec(self.cell);
                let mut cells = 0;
                let out = egui::ScrollArea::vertical()
                    .id_salt("grid")
                    .auto_shrink([false, false])
                    .vertical_scroll_offset(self.scroll_y)
                    .show_viewport(ui, |ui, viewport| {
                        let width = ui.available_width();
                        ui.set_height(g.content_height(width));
                        let origin = ui.min_rect().min;
                        let painter = ui.painter().clone();
                        let rh = g.row_height();
                        let cols = g.columns(width);
                        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                        let font = FontId::proportional(bench::CAPTION_PX);
                        let aspect = bench::THUMB_H as f32 / bench::THUMB_W as f32;
                        for r in g.visible_rows(
                            width,
                            viewport.min.y,
                            viewport.height(),
                            bench::OVERSCAN,
                        ) {
                            for i in g.row_items(width, r) {
                                let col = i % cols;
                                let min =
                                    origin + vec2(col as f32 * (g.cell + g.gap), r as f32 * rh);
                                // ContentFit::Contain, as iced's image widget does by default.
                                let h = g.cell * aspect;
                                let img = Rect::from_min_size(
                                    min + vec2(0.0, (g.cell - h) / 2.0),
                                    vec2(g.cell, h),
                                );
                                let tex = self.texture(&ctx, i);
                                painter.image(tex, img, uv, Color32::WHITE);
                                painter.text(
                                    min + vec2(0.0, g.cell + 2.0),
                                    Align2::LEFT_TOP,
                                    bench::caption(i),
                                    font.clone(),
                                    Color32::LIGHT_GRAY,
                                );
                                cells += 1;
                            }
                        }
                    });
                self.last_cells = cells;
                self.scroll_y = out.state.clamped_offset().y;
                self.viewport = out.inner_rect.size();
            });
    }
}

fn main() -> eframe::Result {
    let opts = Options::from_args();
    let mut native = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([bench::WINDOW.0, bench::WINDOW.1])
            .with_resizable(false)
            .with_title("grainfold egui grid spike"),
        ..Default::default()
    };
    if std::env::var("GF_PRESENT_MODE").as_deref() == Ok("no_vsync") {
        native.wgpu_options.surface.present_mode = wgpu::PresentMode::AutoNoVsync;
    }
    eframe::run_native(
        "grainfold egui grid spike",
        native,
        Box::new(move |cc| Ok(Box::new(Spike::new(cc, opts)))),
    )
}
