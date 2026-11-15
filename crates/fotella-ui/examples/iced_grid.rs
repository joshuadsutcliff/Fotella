//! UI toolkit gate spike, iced side.
//!
//! A virtualised grid of 50,000 placeholder thumbnails with a legacy app-style
//! zoom slider. `--bench` runs the scripted scroll, zoom and jump phases from
//! `fotella_ui::bench`, prints `RESULT` lines and exits. `--churn` gives
//! every newly visible item a fresh texture instead of reusing a small pool.
//! `--custom` draws the grid with the single `photo_grid::PhotoGrid` widget
//! instead of a widget per cell, on the identical script.
//!
//! cargo run --release -p fotella-ui --example iced_grid -- --bench
//! ICED_PRESENT_MODE=immediate ... measures headroom with vsync off.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use bytes::Bytes;
use fotella_ui::bench::{self, Options, Phase, Recorder, Script, Target, ThumbCache};
use fotella_ui::grid::GridSpec;
use fotella_ui::photo_grid::{CellSource, PhotoGrid, Thumb, Tile};
use iced::widget::image::Handle;
use iced::widget::operation::{self, AbsoluteOffset};
use iced::widget::scrollable::Viewport;
use iced::widget::{column, container, image, row, scrollable, slider, text, Column, Row, Space};
use iced::{window, Element, Length, Size, Subscription, Task};

const GRID_ID: &str = "grid";

struct Spike {
    opts: Options,
    cell: f32,
    scroll_y: f32,
    viewport: Size,
    pool: Vec<Handle>,
    pool_bytes: Vec<Bytes>,
    cache: RefCell<ThumbCache<Handle>>,
    script: Script,
    phase: Phase,
    start: Option<Instant>,
    recorder: Recorder,
    /// CPU time and cell count of the most recent `view`, read back on the next frame.
    last_view: Cell<(Duration, usize)>,
    last_update: Duration,
    /// Captions precomputed for `--custom`, which borrows them at draw time.
    captions: Vec<String>,
}

#[derive(Debug, Clone)]
enum Message {
    Frame(Instant),
    Scrolled(Viewport),
    Zoom(f32),
}

impl Spike {
    fn new(opts: Options) -> Self {
        let pool_bytes: Vec<Bytes> = (0..bench::POOL)
            .map(|i| Bytes::from(bench::placeholder_rgba(i)))
            .collect();
        let pool = pool_bytes
            .iter()
            .map(|b| Handle::from_rgba(bench::THUMB_W, bench::THUMB_H, b.clone()))
            .collect();
        Spike {
            opts,
            cell: bench::CELL_DEFAULT,
            scroll_y: 0.0,
            viewport: Size::new(bench::WINDOW.0, bench::WINDOW.1 - bench::TOOLBAR_H),
            pool,
            pool_bytes,
            cache: RefCell::new(ThumbCache::new(bench::CHURN_CACHE)),
            script: Script::default(),
            phase: Phase::Warmup,
            start: None,
            recorder: Recorder::default(),
            last_view: Cell::new((Duration::ZERO, 0)),
            last_update: Duration::ZERO,
            captions: if opts.custom {
                (0..bench::ITEM_COUNT).map(bench::caption).collect()
            } else {
                Vec::new()
            },
        }
    }

    fn spec(&self) -> GridSpec {
        bench::spec(self.cell)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        let t0 = Instant::now();
        let task = match message {
            Message::Frame(now) => self.on_frame(now),
            Message::Scrolled(vp) => {
                self.scroll_y = vp.absolute_offset().y;
                self.viewport = vp.bounds().size();
                Task::none()
            }
            Message::Zoom(cell) => {
                let y = self.spec().anchored_scroll(
                    &bench::spec(cell),
                    self.viewport.width,
                    self.scroll_y,
                );
                self.cell = cell;
                self.scroll_y = y;
                operation::scroll_to(GRID_ID, AbsoluteOffset { x: 0.0, y })
            }
        };
        self.last_update = t0.elapsed();
        task
    }

    fn on_frame(&mut self, now: Instant) -> Task<Message> {
        let start = *self.start.get_or_insert(now);
        let (view_time, cells) = self.last_view.get();
        self.recorder.frame(now, self.phase);
        self.recorder
            .cpu(self.phase, view_time + self.last_update, cells);

        let current = Target {
            phase: self.phase,
            cell: self.cell,
            scroll_y: self.scroll_y,
        };
        let t = now.duration_since(start).as_secs_f32();
        let next = self
            .script
            .target(t, &current, self.viewport.width, self.viewport.height);
        if next.phase == Phase::Done {
            print!("{}", self.recorder.report("iced-0.14.0", self.opts.mode()));
            println!(
                "INFO viewport={}x{} cache_len={}",
                self.viewport.width,
                self.viewport.height,
                self.cache.borrow().len()
            );
            return iced::exit();
        }
        self.phase = next.phase;
        self.cell = next.cell;
        self.scroll_y = next.scroll_y;
        operation::scroll_to(
            GRID_ID,
            AbsoluteOffset {
                x: 0.0,
                y: next.scroll_y,
            },
        )
    }

    fn thumb(&self, index: usize) -> Handle {
        if self.opts.churn {
            let slot = index % bench::POOL;
            self.cache
                .borrow_mut()
                .get_or_insert_with(index, || {
                    Handle::from_rgba(
                        bench::THUMB_W,
                        bench::THUMB_H,
                        self.pool_bytes[slot].clone(),
                    )
                })
                .clone()
        } else {
            self.pool[index % bench::POOL].clone()
        }
    }

    fn view(&self) -> Element<'_, Message> {
        let t0 = Instant::now();
        let g = self.spec();
        if self.opts.custom {
            let rows = g.visible_rows(self.viewport.width, self.scroll_y, self.viewport.height, 0);
            let cells = rows.len() * g.columns(self.viewport.width);
            let el = self.frame(
                cells,
                PhotoGrid::new(g, self)
                    .captions(std::env::var_os("GF_NO_CAPTIONS").is_none())
                    .into(),
            );
            self.last_view.set((t0.elapsed(), cells));
            return el;
        }
        let width = self.viewport.width;
        let rows = g.visible_rows(width, self.scroll_y, self.viewport.height, bench::OVERSCAN);
        let rh = g.row_height();
        let top = rows.start as f32 * rh;
        let bottom = (g.rows(width) - rows.end) as f32 * rh;

        let mut cells = 0;
        let mut grid = Column::new().push(Space::new().height(top));
        for r in rows {
            let items = g.row_items(width, r);
            cells += items.len();
            let row_el = Row::with_children(items.map(|i| {
                column![
                    image(self.thumb(i)).width(g.cell).height(g.cell),
                    text(bench::caption(i)).size(bench::CAPTION_PX),
                ]
                .width(g.cell)
                .height(g.cell + g.caption)
                .into()
            }))
            .spacing(g.gap)
            .height(rh);
            grid = grid.push(row_el);
        }
        grid = grid.push(Space::new().height(bottom));
        let el = self.frame(cells, grid.into());
        self.last_view.set((t0.elapsed(), cells));
        el
    }

    /// Toolbar above a scrollable holding `grid`.
    fn frame<'a>(&'a self, cells: usize, grid: Element<'a, Message>) -> Element<'a, Message> {
        let toolbar = container(
            row![
                text("Zoom"),
                slider(bench::CELL_MIN..=bench::CELL_MAX, self.cell, Message::Zoom).width(300),
                text(format!("{} items, {} built", bench::ITEM_COUNT, cells)),
            ]
            .spacing(12),
        )
        .padding(8)
        .height(bench::TOOLBAR_H);

        let body = scrollable(grid)
            .id(GRID_ID)
            .on_scroll(Message::Scrolled)
            .width(Length::Fill)
            .height(Length::Fill);

        column![toolbar, body].into()
    }

    fn subscription(&self) -> Subscription<Message> {
        if self.opts.bench {
            window::frames().map(Message::Frame)
        } else {
            Subscription::none()
        }
    }
}

impl CellSource for Spike {
    fn cell(&self, index: usize) -> Tile {
        Tile::Ready(Thumb {
            handle: self.thumb(index),
            width: bench::THUMB_W,
            height: bench::THUMB_H,
        })
    }

    fn caption(&self, index: usize) -> String {
        self.captions[index].clone()
    }
}

fn main() -> iced::Result {
    let opts = Options::from_args();
    iced::application(move || Spike::new(opts), Spike::update, Spike::view)
        .title("fotella iced grid spike")
        .subscription(Spike::subscription)
        .window_size(Size::new(bench::WINDOW.0, bench::WINDOW.1))
        .resizable(false)
        .run()
}
