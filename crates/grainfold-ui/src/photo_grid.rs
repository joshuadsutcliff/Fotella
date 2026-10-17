//! The thumbnail grid as one custom widget.
//!
//! The iteration 1 spike built a `column![image, text]` widget per cell. At
//! the smallest zoom that is about 560 cells, so roughly 1,700 widgets laid
//! out every frame, and that is where iced's frame pacing degraded. This
//! widget is a single layout node as tall as the whole grid. It sits inside a
//! `scrollable`, uses the `viewport` iced passes to `draw` to cull, and emits
//! the visible thumbnails and captions straight to the renderer. Clicks are
//! mapped back to an item through [`GridSpec::item_at`].
//!
//! Each section's header is drawn here too, as Picasa lays out a folder's:
//! icon, title and date, a row of the folder's actions, a description prompt
//! and a right-aligned toggle. An action with no engine behind it is drawn
//! disabled, and hovering it shows why, drawn by the grid itself.

use std::cell::RefCell;
use std::collections::HashMap;

use iced::advanced::image::{self as core_image, FilterMethod};
use iced::advanced::layout::{self, Layout};
use iced::advanced::mouse::{self, click::Click};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::text::{self, Paragraph as _, Text};
use iced::advanced::widget::{tree, Tree, Widget};
use iced::advanced::{Clipboard, Shell};
use iced::alignment::Vertical;
use iced::widget::image::Handle;
use iced::{
    border, Border, Color, Element, Event, Font, Length, Pixels, Point, Radians, Rectangle, Size,
};

use crate::grid::Sections;

/// A decoded thumbnail ready for the GPU, with its pixel size so the grid can
/// letterbox it inside the square cell.
#[derive(Debug, Clone)]
pub struct Thumb {
    pub handle: Handle,
    pub width: u32,
    pub height: u32,
}

/// What the grid shows in one cell.
pub enum Tile {
    Ready(Thumb),
    Loading,
    Failed,
}

/// Source of cell contents. Called only for visible items, at draw time.
pub trait CellSource {
    fn cell(&self, index: usize) -> Tile;
    fn caption(&self, index: usize) -> &str;
    /// Draw this cell's STRIP badge: its export will drop the metadata.
    fn marked(&self, _index: usize) -> bool {
        false
    }
    /// Clockwise quarter turns to draw this cell's thumbnail at, for a
    /// rotation stored in the photo's edits but not baked into its pixels.
    fn quarter_turns(&self, _index: usize) -> u8 {
        0
    }
    /// What section `section`'s header band shows.
    fn header(&self, _section: usize) -> SectionHeader {
        SectionHeader::default()
    }
}

/// One section header: a folder's title, date line, actions, description
/// prompt and right-aligned toggle.
#[derive(Debug, Clone, Default)]
pub struct SectionHeader {
    pub title: String,
    pub detail: String,
    pub actions: Vec<HeaderAction>,
    pub prompt: String,
    /// Why the prompt cannot be edited.
    pub prompt_why: &'static str,
    pub right: Option<HeaderAction>,
}

/// A header action. Every one is disabled, with `why` shown on hover.
#[derive(Debug, Clone)]
pub struct HeaderAction {
    pub label: &'static str,
    pub why: &'static str,
}

/// Where a header's parts sit inside its band, so drawing and hovering agree.
struct HeaderBoxes {
    actions: Vec<Rectangle>,
    prompt: Rectangle,
    right: Rectangle,
}

impl SectionHeader {
    fn boxes(&self, band: Rectangle) -> HeaderBoxes {
        let mut x = band.x + 4.0;
        let actions = self
            .actions
            .iter()
            .map(|a| {
                let w = 16.0 + a.label.len() as f32 * 6.6;
                let r = Rectangle { x, y: band.y + 46.0, width: w, height: 22.0 };
                x += w + 4.0;
                r
            })
            .collect();
        HeaderBoxes {
            actions,
            prompt: Rectangle { x: band.x + 4.0, y: band.y + 74.0, width: 140.0, height: 18.0 },
            right: Rectangle { x: band.x + band.width - 96.0, y: band.y + 4.0, width: 90.0, height: 34.0 },
        }
    }

    /// The reason under `p`, if `p` is over a disabled part.
    fn why_at(&self, band: Rectangle, p: Point) -> Option<&'static str> {
        let b = self.boxes(band);
        b.actions
            .iter()
            .zip(&self.actions)
            .find(|(r, _)| r.contains(p))
            .map(|(_, a)| a.why)
            .or_else(|| (b.prompt.contains(p) && !self.prompt_why.is_empty()).then_some(self.prompt_why))
            .or_else(|| self.right.as_ref().filter(|_| b.right.contains(p)).map(|a| a.why))
    }
}

/// The part of the grid on screen, in grid content coordinates. The widget
/// reports it whenever it changes, so the app can request thumbnails for
/// exactly the rows the widget will draw, at the width it laid out with.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Visible {
    pub width: f32,
    pub top: f32,
    pub height: f32,
}

/// What a press on an item means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    Select(usize),
    Open(usize),
}

pub struct PhotoGrid<'a, Message> {
    spec: Sections,
    source: &'a dyn CellSource,
    selected: Option<usize>,
    on_press: Option<Box<dyn Fn(Press) -> Message + 'a>>,
    on_visible: Option<Box<dyn Fn(Visible) -> Message + 'a>>,
    captions: bool,
}

impl<'a, Message> PhotoGrid<'a, Message> {
    pub fn new(spec: impl Into<Sections>, source: &'a dyn CellSource) -> Self {
        let spec: Sections = spec.into();
        let captions = spec.spec.caption > 0.0;
        PhotoGrid {
            spec,
            source,
            selected: None,
            on_press: None,
            on_visible: None,
            captions,
        }
    }

    pub fn selected(mut self, index: Option<usize>) -> Self {
        self.selected = index;
        self
    }

    /// Draw captions under thumbnails. On by default when the spec reserves
    /// caption height.
    pub fn captions(mut self, on: bool) -> Self {
        self.captions = on;
        self
    }

    pub fn on_press(mut self, f: impl Fn(Press) -> Message + 'a) -> Self {
        self.on_press = Some(Box::new(f));
        self
    }

    pub fn on_visible(mut self, f: impl Fn(Visible) -> Message + 'a) -> Self {
        self.on_visible = Some(Box::new(f));
        self
    }

    /// Fit `w x h` inside the square at `(x, y)`, centred, never upscaled
    /// beyond the cell.
    fn fit(&self, x: f32, y: f32, w: u32, h: u32) -> Rectangle {
        let c = self.spec.spec.cell;
        let s = (c / w.max(1) as f32).min(c / h.max(1) as f32);
        let (dw, dh) = (w as f32 * s, h as f32 * s);
        Rectangle { x: x + (c - dw) / 2.0, y: y + (c - dh) / 2.0, width: dw, height: dh }
    }
}

/// Widget state. Captions are shaped once and kept while their item stays
/// near the viewport: re-shaping 500 captions per frame at the smallest zoom
/// cost more than the rest of the grid together.
struct State<P> {
    last_click: Option<Click>,
    visible: Option<Visible>,
    captions: RefCell<CaptionCache<P>>,
}

impl<P> Default for State<P> {
    fn default() -> Self {
        State { last_click: None, visible: None, captions: RefCell::new(CaptionCache::default()) }
    }
}

struct CaptionCache<P> {
    /// item -> (caption text, shaped paragraph, frame last drawn)
    entries: HashMap<usize, (String, P, u64)>,
    frame: u64,
}

impl<P> Default for CaptionCache<P> {
    fn default() -> Self {
        CaptionCache { entries: HashMap::new(), frame: 0 }
    }
}

impl<P: text::Paragraph> CaptionCache<P> {
    fn get(&mut self, index: usize, caption: &str, font: P::Font) -> &P {
        let frame = self.frame;
        let e = self.entries.entry(index).or_insert_with(|| (caption.to_owned(), shape(caption, font), 0));
        if e.0 != caption {
            e.0 = caption.to_owned();
            e.1 = shape(caption, font);
        }
        e.2 = frame;
        &e.1
    }

    /// Drop captions not drawn for a while, once the cache is well past what
    /// one screen needs.
    fn end_frame(&mut self, drawn: usize) {
        if self.entries.len() > (drawn * 4).max(1024) {
            let keep_after = self.frame.saturating_sub(2);
            self.entries.retain(|_, e| e.2 >= keep_after);
        }
        self.frame += 1;
    }
}

const PLACEHOLDER: Color = Color::from_rgb(0.18, 0.18, 0.19);
const FAILED: Color = Color::from_rgb(0.35, 0.12, 0.12);
const SELECTED: Color = Color::from_rgb(0.25, 0.55, 0.95);
const CAPTION_PX: f32 = 11.0;
const STRIP: Color = Color::from_rgb(0.85, 0.25, 0.2);
const BADGE_W: f32 = 40.0;
const BADGE_H: f32 = 15.0;
const TITLE_PX: f32 = 17.0;
const HEADER_PX: f32 = 12.0;
const HEADER: Color = Color::from_rgb(0.88, 0.88, 0.9);
const HEADER_FAINT: Color = Color::from_rgb(0.55, 0.55, 0.58);
const HEADER_OFF: Color = Color::from_rgb(0.42, 0.42, 0.45);
const HEADER_RULE: Color = Color::from_rgb(0.3, 0.3, 0.33);
const FOLDER: Color = Color::from_rgb(0.86, 0.74, 0.48);
const TIP: Color = Color::from_rgb(0.2, 0.2, 0.22);

/// Shape a caption once, left aligned and unbounded, so the same paragraph
/// serves every cell size and the grid centres it itself.
fn shape<P: text::Paragraph>(caption: &str, font: P::Font) -> P {
    P::with_text(Text {
        content: caption,
        bounds: Size::INFINITE,
        size: Pixels(CAPTION_PX),
        line_height: text::LineHeight::default(),
        font,
        align_x: text::Alignment::Left,
        align_y: Vertical::Top,
        shaping: text::Shaping::Basic,
        wrapping: text::Wrapping::None,
    })
}
const CAPTION: Color = Color::from_rgb(0.75, 0.75, 0.75);

/// Draw `content` with its top-left at `at`, unclipped beyond `clip`.
fn label<R: text::Renderer<Font = Font>>(renderer: &mut R, content: &str, at: Point, px: f32, font: Font, color: Color, clip: Rectangle) {
    renderer.fill_text(
        Text {
            content: content.to_owned(),
            bounds: Size::new(f32::INFINITY, px * 1.5),
            size: Pixels(px),
            line_height: text::LineHeight::default(),
            font,
            align_x: text::Alignment::Left,
            align_y: Vertical::Top,
            shaping: text::Shaping::Basic,
            wrapping: text::Wrapping::None,
        },
        at,
        color,
        clip,
    );
}

/// Draw a section header into `band`.
fn draw_header<R: renderer::Renderer + text::Renderer<Font = Font>>(renderer: &mut R, h: &SectionHeader, band: Rectangle, font: Font) {
    let boxes = h.boxes(band);
    // A folder icon: a tab over a body.
    let tab = Rectangle { x: band.x + 6.0, y: band.y + 7.0, width: 12.0, height: 5.0 };
    let body = Rectangle { x: band.x + 4.0, y: band.y + 11.0, width: 28.0, height: 21.0 };
    renderer.fill_quad(Quad { bounds: tab, border: border::rounded(1), ..Quad::default() }, FOLDER);
    renderer.fill_quad(Quad { bounds: body, border: border::rounded(2), ..Quad::default() }, FOLDER);
    // The default face has no bold cut; a bold request falls back to a
    // monospace face, so the title is set larger instead, in the same face.
    label(renderer, &h.title, Point::new(band.x + 40.0, band.y + 4.0), TITLE_PX, font, HEADER, band);
    label(renderer, &h.detail, Point::new(band.x + 40.0, band.y + 26.0), 11.0, font, HEADER_FAINT, band);
    let off = Border { color: HEADER_RULE, width: 1.0, radius: 3.0.into() };
    for (r, a) in boxes.actions.iter().zip(&h.actions) {
        renderer.fill_quad(Quad { bounds: *r, border: off, ..Quad::default() }, Color::TRANSPARENT);
        label(renderer, a.label, Point::new(r.x + 8.0, r.y + 4.0), HEADER_PX, font, HEADER_OFF, band);
    }
    label(renderer, &h.prompt, Point::new(boxes.prompt.x, boxes.prompt.y), HEADER_PX, font, HEADER_FAINT, band);
    if let Some(a) = &h.right {
        let r = boxes.right;
        label(renderer, a.label, Point::new(r.x + 10.0, r.y), 11.0, font, HEADER_OFF, band);
        let toggle = Rectangle { x: r.x + 44.0, y: r.y + 17.0, width: 40.0, height: 14.0 };
        renderer.fill_quad(Quad { bounds: toggle, border: off, ..Quad::default() }, Color::TRANSPARENT);
    }
    let rule = Rectangle { x: band.x, y: band.y + band.height - 4.0, width: band.width, height: 1.0 };
    renderer.fill_quad(Quad { bounds: rule, ..Quad::default() }, HEADER_RULE);
}

/// A hover reason, drawn beside the cursor over everything else.
fn draw_tip<R: renderer::Renderer + text::Renderer<Font = Font>>(renderer: &mut R, why: &str, at: Point, font: Font) {
    let w = 16.0 + why.len() as f32 * 6.4;
    let r = Rectangle { x: at.x + 12.0, y: at.y + 16.0, width: w, height: 22.0 };
    renderer.fill_quad(
        Quad { bounds: r, border: Border { color: HEADER_RULE, width: 1.0, radius: 3.0.into() }, ..Quad::default() },
        TIP,
    );
    label(renderer, why, Point::new(r.x + 8.0, r.y + 4.0), HEADER_PX, font, HEADER, r);
}

impl<Message, Theme, R> Widget<Message, Theme, R> for PhotoGrid<'_, Message>
where
    R: renderer::Renderer + core_image::Renderer<Handle = Handle> + text::Renderer<Font = Font>,
{
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State<R::Paragraph>>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::<R::Paragraph>::default())
    }

    fn layout(&mut self, _tree: &mut Tree, _renderer: &R, limits: &layout::Limits) -> layout::Node {
        let width = limits.max().width;
        layout::Node::new(Size::new(width, self.spec.content_height(width)))
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut R,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let b = layout.bounds();
        let s = &self.spec;
        let g = &s.spec;
        let font = renderer.default_font();
        let mut tip = None;
        let hover = cursor.position().filter(|p| viewport.contains(*p));
        for h in s.visible_headers(b.width, viewport.y - b.y, viewport.height) {
            let band = Rectangle { x: b.x, y: b.y + h.y, width: b.width, height: s.header };
            let header = self.source.header(h.section);
            draw_header(renderer, &header, band, font);
            if let Some(p) = hover.filter(|p| band.contains(*p)) {
                tip = header.why_at(band, p).map(|why| (why, p));
            }
        }
        let mut captions = tree.state.downcast_ref::<State<R::Paragraph>>().captions.borrow_mut();
        let mut drawn = 0;
        {
            for i in s.visible_items(b.width, viewport.y - b.y, viewport.height, 0) {
                let (cx, cy) = s.cell_origin(b.width, i);
                let (x, y) = (b.x + cx, b.y + cy);
                let square = Rectangle { x, y, width: g.cell, height: g.cell };
                if self.selected == Some(i) {
                    renderer.fill_quad(
                        Quad { bounds: square.expand(3.0), border: border::rounded(3), ..Quad::default() },
                        SELECTED,
                    );
                }
                match self.source.cell(i) {
                    Tile::Ready(t) => renderer.draw_image(
                        core_image::Image {
                            handle: t.handle.clone(),
                            filter_method: FilterMethod::Linear,
                            rotation: Radians(f32::from(self.source.quarter_turns(i) % 4) * std::f32::consts::FRAC_PI_2),
                            border_radius: border::Radius::default(),
                            opacity: 1.0,
                            snap: true,
                        },
                        self.fit(x, y, t.width, t.height),
                        *viewport,
                    ),
                    Tile::Loading => renderer.fill_quad(
                        Quad { bounds: square, border: Border::default(), ..Quad::default() },
                        PLACEHOLDER,
                    ),
                    Tile::Failed => renderer.fill_quad(
                        Quad { bounds: square, border: Border::default(), ..Quad::default() },
                        FAILED,
                    ),
                }
                if self.source.marked(i) {
                    renderer.fill_quad(
                        Quad { bounds: square, border: Border { color: STRIP, width: 2.0, radius: 0.0.into() }, ..Quad::default() },
                        Color::TRANSPARENT,
                    );
                    let badge = Rectangle { x: x + 2.0, y: y + 2.0, width: BADGE_W.min(g.cell), height: BADGE_H };
                    renderer.fill_quad(Quad { bounds: badge, border: border::rounded(2), ..Quad::default() }, STRIP);
                    renderer.fill_text(
                        Text {
                            content: "STRIP".to_owned(),
                            bounds: badge.size(),
                            size: Pixels(CAPTION_PX),
                            line_height: text::LineHeight::default(),
                            font,
                            align_x: text::Alignment::Center,
                            align_y: Vertical::Center,
                            shaping: text::Shaping::Basic,
                            wrapping: text::Wrapping::None,
                        },
                        badge.center(),
                        Color::WHITE,
                        badge,
                    );
                }
                if self.captions {
                    let p = captions.get(i, self.source.caption(i), font);
                    let w = p.min_bounds().width;
                    renderer.fill_paragraph(
                        p,
                        Point::new(x + ((g.cell - w) / 2.0).max(0.0), y + g.cell + (g.caption - CAPTION_PX) / 2.0 - 1.0),
                        CAPTION,
                        Rectangle { x, y: y + g.cell, width: g.cell, height: g.caption },
                    );
                }
                drawn += 1;
            }
        }
        captions.end_frame(drawn);
        if let Some((why, p)) = tip {
            draw_tip(renderer, why, p, font);
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &R,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let b = layout.bounds();
        let state = tree.state.downcast_mut::<State<R::Paragraph>>();
        if let Some(on_visible) = &self.on_visible {
            let v = Visible { width: b.width, top: viewport.y - b.y, height: viewport.height };
            if state.visible != Some(v) {
                state.visible = Some(v);
                shell.publish(on_visible(v));
            }
        }
        // Header hover reasons are drawn by the grid, so moving anywhere over
        // it must repaint, to draw a reason or to clear one.
        if let Event::Mouse(mouse::Event::CursorMoved { .. }) = event {
            if cursor.position_over(b).is_some() {
                shell.request_redraw();
            }
        }
        let Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) = event else {
            return;
        };
        let Some(on_press) = &self.on_press else { return };
        let Some(p) = cursor.position_over(b).filter(|p| viewport.contains(*p)) else {
            return;
        };
        let Some(i) = self.spec.item_at(b.width, p.x - b.x, p.y - b.y) else {
            return;
        };
        let click = Click::new(p, mouse::Button::Left, state.last_click);
        state.last_click = Some(click);
        let press = match click.kind() {
            mouse::click::Kind::Single => Press::Select(i),
            _ => Press::Open(i),
        };
        shell.publish(on_press(press));
        shell.capture_event();
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &R,
    ) -> mouse::Interaction {
        let b = layout.bounds();
        match cursor.position_over(b) {
            Some(p) if self.spec.item_at(b.width, p.x - b.x, p.y - b.y).is_some() => {
                mouse::Interaction::Pointer
            }
            _ => mouse::Interaction::None,
        }
    }
}

impl<'a, Message: 'a, Theme, R> From<PhotoGrid<'a, Message>> for Element<'a, Message, Theme, R>
where
    R: renderer::Renderer + core_image::Renderer<Handle = Handle> + text::Renderer<Font = Font> + 'a,
{
    fn from(grid: PhotoGrid<'a, Message>) -> Self {
        Element::new(grid)
    }
}
