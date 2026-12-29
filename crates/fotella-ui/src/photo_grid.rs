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
//! Each section's header is drawn here too, as the legacy app lays out a folder's:
//! icon, title and date, a row of the folder's actions, a description prompt
//! and a right-aligned toggle. An action with no engine behind it is drawn
//! disabled, and hovering it shows why, drawn by the grid itself. Every
//! position in the header comes from a [`HeaderStyle`], which the gallery
//! builds from its [`Metrics`](crate::metrics::Metrics), so the header scales
//! with the window like the bands around it.
//!
//! As in `library-full.png`, the section holding the selection is drawn on
//! the legacy app's lighter grey, and the others on the darker canvas grey.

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
use crate::icons::{self, Glyph};
use crate::metrics::Metrics;
use crate::theme;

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
    fn caption(&self, index: usize) -> String;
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
    /// This cell is one of several selected: it carries the selection
    /// outline as the focused cell does.
    fn chosen(&self, _index: usize) -> bool {
        false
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

/// A header action, `why` shown on hover: why it is disabled, or, when
/// `live`, what a press does. One with a glyph draws as that icon, and with labels on, the icon and label.
#[derive(Debug, Clone)]
pub struct HeaderAction {
    pub label: &'static str,
    pub glyph: Option<Glyph>,
    pub why: &'static str,
    pub live: bool,
}

/// The sizes a header is drawn at, and whether actions carry labels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeaderStyle {
    pub title: f32,
    pub body: f32,
    pub small: f32,
    pub icon: f32,
    pub pad: f32,
    /// The shared left gutter: the folder icon and the first thumbnail
    /// column start here.
    pub gutter: f32,
    pub action_h: f32,
    pub labels: bool,
}

impl HeaderStyle {
    pub fn new(m: &Metrics, labels: bool) -> HeaderStyle {
        HeaderStyle {
            title: m.text.title,
            body: m.text.body,
            small: m.text.small,
            icon: m.icon,
            pad: m.pad,
            gutter: m.gutter,
            action_h: m.header_action_h(),
            labels,
        }
    }

    fn folder_icon(&self) -> Size {
        Size::new((self.title * 1.7).round(), (self.title * 1.35).round())
    }

    fn action_w(&self, a: &HeaderAction) -> f32 {
        let text = Metrics::text_width(a.label, self.small);
        match (a.glyph, self.labels) {
            (Some(_), false) => self.icon + self.pad + 2.0,
            (Some(_), true) => self.icon + text + self.pad * 2.0 + 2.0,
            (None, _) => text + self.pad * 2.0 + 2.0,
        }
    }
}

impl Default for HeaderStyle {
    fn default() -> Self {
        HeaderStyle::new(&Metrics::default(), false)
    }
}

/// Where a header's parts sit inside its band, so drawing and hovering agree.
struct HeaderBoxes {
    icon: Rectangle,
    title: Rectangle,
    /// The title as drawn: cut to fit, if it had to be.
    title_text: String,
    title_cut: bool,
    detail: Point,
    actions: Vec<Rectangle>,
    prompt: Rectangle,
    right: Rectangle,
}

impl SectionHeader {
    fn boxes(&self, band: Rectangle, st: &HeaderStyle) -> HeaderBoxes {
        let (g, p) = (st.gutter, st.pad);
        let icon_size = st.folder_icon();
        let icon = Rectangle {
            x: band.x + g,
            y: band.y + p,
            width: icon_size.width,
            height: icon_size.height,
        };
        let right_w = self
            .right
            .as_ref()
            .map_or(0.0, |a| Metrics::text_width(a.label, st.small) + p * 2.0);
        let right = Rectangle {
            x: band.x + band.width - g - right_w,
            y: band.y + p * 0.5,
            width: right_w,
            height: st.small * 1.4 + st.small * 1.2 + 4.0,
        };
        let title_x = icon.x + icon.width + p;
        let title_room = (right.x - p - title_x).max(st.title * 3.0);
        let (title_text, title_cut) = match Metrics::ellipsize(&self.title, title_room, st.title) {
            Some(cut) => (cut, true),
            None => (self.title.clone(), false),
        };
        let title_w = Metrics::text_width(&title_text, st.title).min(title_room);
        let title = Rectangle {
            x: title_x,
            y: band.y + p * 0.5,
            width: title_w,
            height: st.title * 1.3,
        };
        let detail = Point::new(title_x, title.y + title.height);
        let actions_y = (detail.y + st.small * 1.4 + p * 0.5).max(icon.y + icon.height + p * 0.5);
        let mut x = band.x + g;
        let actions = self
            .actions
            .iter()
            .map(|a| {
                let w = st.action_w(a);
                let r = Rectangle {
                    x,
                    y: actions_y,
                    width: w,
                    height: st.action_h,
                };
                x += w + p * 0.5;
                r
            })
            .collect();
        let prompt = Rectangle {
            x: band.x + g,
            y: actions_y + st.action_h + p * 0.5,
            width: Metrics::text_width(&self.prompt, st.body),
            height: st.body * 1.4,
        };
        HeaderBoxes {
            icon,
            title,
            title_text,
            title_cut,
            detail,
            actions,
            prompt,
            right,
        }
    }

    /// The live action under `p`, by index.
    fn live_action_at(&self, band: Rectangle, st: &HeaderStyle, p: Point) -> Option<usize> {
        self.boxes(band, st)
            .actions
            .iter()
            .zip(&self.actions)
            .position(|(r, a)| a.live && r.contains(p))
    }

    /// What to show under `p`: why a part is disabled, or a cut title whole.
    fn tip_at(&self, band: Rectangle, st: &HeaderStyle, p: Point) -> Option<String> {
        let b = self.boxes(band, st);
        if b.title_cut && b.title.contains(p) {
            return Some(self.title.clone());
        }
        b.actions
            .iter()
            .zip(&self.actions)
            .find(|(r, _)| r.contains(p))
            .map(|(_, a)| format!("{}: {}", a.label, a.why))
            .or_else(|| {
                (!self.prompt.is_empty() && b.prompt.contains(p) && !self.prompt_why.is_empty())
                    .then(|| self.prompt_why.to_owned())
            })
            .or_else(|| {
                self.right
                    .as_ref()
                    .filter(|_| b.right.contains(p))
                    .map(|a| format!("{}: {}", a.label, a.why))
            })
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
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Press {
    Select(usize),
    Open(usize),
    /// A right press on an item, with the pointer in window coordinates.
    Context(usize, Point),
    /// A right press on a section's header band, with the pointer in window
    /// coordinates.
    HeaderContext(usize, Point),
    /// A left press on a live action of a section's header, by its index.
    HeaderAction(usize, usize),
}

pub struct PhotoGrid<'a, Message> {
    spec: Sections,
    source: &'a dyn CellSource,
    selected: Option<usize>,
    on_press: Option<Box<dyn Fn(Press) -> Message + 'a>>,
    on_visible: Option<Box<dyn Fn(Visible) -> Message + 'a>>,
    captions: bool,
    style: HeaderStyle,
    /// The section drawn on the lighter grey, when nothing is selected.
    active: Option<usize>,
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
            style: HeaderStyle::default(),
            active: None,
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

    /// Size the headers, the captions and the badges.
    pub fn style(mut self, style: HeaderStyle) -> Self {
        self.style = style;
        self
    }

    /// The section to draw on the lighter grey when no photo is selected:
    /// the folder picked in the rail.
    pub fn active(mut self, section: Option<usize>) -> Self {
        self.active = section;
        self
    }

    pub fn on_press(mut self, f: impl Fn(Press) -> Message + 'a) -> Self {
        self.on_press = Some(Box::new(f));
        self
    }

    /// A left press at `p` on a header's live action, if it is on one.
    fn header_press(&self, b: Rectangle, p: Point) -> Option<Press> {
        let section = self.spec.header_at(b.width, p.y - b.y)?;
        let band = Rectangle {
            x: b.x,
            y: b.y + self.spec.section_top(b.width, section)?,
            width: b.width,
            height: self.spec.header,
        };
        let action = self
            .source
            .header(section)
            .live_action_at(band, &self.style, p)?;
        Some(Press::HeaderAction(section, action))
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
        Rectangle {
            x: x + (c - dw) / 2.0,
            y: y + (c - dh) / 2.0,
            width: dw,
            height: dh,
        }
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
        State {
            last_click: None,
            visible: None,
            captions: RefCell::new(CaptionCache::default()),
        }
    }
}

struct CaptionCache<P> {
    /// item -> (caption text, size, cell width, shaped paragraph, frame last drawn)
    entries: HashMap<usize, (String, f32, f32, P, u64)>,
    frame: u64,
}

impl<P> Default for CaptionCache<P> {
    fn default() -> Self {
        CaptionCache {
            entries: HashMap::new(),
            frame: 0,
        }
    }
}

impl<P: text::Paragraph> CaptionCache<P> {
    /// The paragraph for `caption` at `px`, cut with an ellipsis to `width`
    /// by the shaped text's own measure.
    fn get(&mut self, index: usize, caption: &str, px: f32, width: f32, font: P::Font) -> &P {
        let frame = self.frame;
        let make = || fit(caption, px, width, font);
        let e = self
            .entries
            .entry(index)
            .or_insert_with(|| (caption.to_owned(), px, width, make(), 0));
        if e.0 != caption || e.1 != px || e.2 != width {
            (e.0, e.1, e.2, e.3) = (caption.to_owned(), px, width, make());
        }
        e.4 = frame;
        &e.3
    }

    /// Drop captions not drawn for a while, once the cache is well past what
    /// one screen needs.
    fn end_frame(&mut self, drawn: usize) {
        if self.entries.len() > (drawn * 4).max(1024) {
            let keep_after = self.frame.saturating_sub(2);
            self.entries.retain(|_, e| e.4 >= keep_after);
        }
        self.frame += 1;
    }
}

/// `caption` shaped, and when it is wider than `width` cut with an ellipsis
/// to fit, measuring each candidate by its shaped width.
fn fit<P: text::Paragraph>(caption: &str, px: f32, width: f32, font: P::Font) -> P {
    let whole = shape::<P>(caption, px, font);
    if whole.min_bounds().width <= width {
        return whole;
    }
    let cut = crate::caption::ellipsize(caption, width, |t| {
        shape::<P>(t, px, font).min_bounds().width
    });
    shape(&cut, px, font)
}

/// Shape a caption once, left aligned and unbounded, so the same paragraph
/// serves every cell size and the grid centres it itself.
fn shape<P: text::Paragraph>(caption: &str, px: f32, font: P::Font) -> P {
    P::with_text(Text {
        content: caption,
        bounds: Size::INFINITE,
        size: Pixels(px),
        line_height: text::LineHeight::default(),
        font,
        align_x: text::Alignment::Left,
        align_y: Vertical::Top,
        shaping: text::Shaping::Basic,
        wrapping: text::Wrapping::None,
    })
}

/// Draw `content` with its top-left at `at`, unclipped beyond `clip`.
fn label<R: text::Renderer<Font = Font>>(
    renderer: &mut R,
    content: &str,
    at: Point,
    px: f32,
    font: Font,
    color: Color,
    clip: Rectangle,
) {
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

fn quad<R: renderer::Renderer>(renderer: &mut R, bounds: Rectangle, border: Border, color: Color) {
    renderer.fill_quad(
        Quad {
            bounds,
            border,
            ..Quad::default()
        },
        color,
    );
}

/// Draw a section header into `band`.
fn draw_header<R: renderer::Renderer + text::Renderer<Font = Font>>(
    renderer: &mut R,
    h: &SectionHeader,
    band: Rectangle,
    st: &HeaderStyle,
    font: Font,
) {
    let b = h.boxes(band, st);
    // the legacy app's folder icon: a tab over a body, tan edge on cream.
    let i = b.icon;
    let edge = Border {
        color: theme::tokens().folder_edge,
        width: 1.0,
        radius: 2.0.into(),
    };
    let tab = Rectangle {
        x: i.x + i.width * 0.08,
        y: i.y,
        width: i.width * 0.42,
        height: i.height * 0.3,
    };
    let body = Rectangle {
        x: i.x,
        y: i.y + i.height * 0.18,
        width: i.width,
        height: i.height * 0.82,
    };
    quad(renderer, tab, edge, theme::tokens().folder_fill);
    quad(renderer, body, edge, theme::tokens().folder_fill);
    // The default face has no bold cut; a bold request falls back to a
    // monospace face, so the title is set larger instead, in the same face.
    label(
        renderer,
        &b.title_text,
        Point::new(b.title.x, b.title.y),
        st.title,
        font,
        theme::tokens().title,
        band,
    );
    label(
        renderer,
        &h.detail,
        b.detail,
        st.small,
        font,
        theme::tokens().date,
        band,
    );
    let off = Border {
        color: theme::tokens().rule,
        width: 1.0,
        radius: theme::control_radius().into(),
    };
    for (r, a) in b.actions.iter().zip(&h.actions) {
        quad(renderer, *r, off, Color::TRANSPARENT);
        let mut x = r.x + 1.0 + st.pad * 0.5;
        if let Some(g) = a.glyph {
            let at = Rectangle {
                x,
                y: r.y + (r.height - st.icon) / 2.0,
                width: st.icon,
                height: st.icon,
            };
            icons::paint(renderer, g, at, !a.live);
            x += st.icon + st.pad * 0.5;
        } else {
            x += st.pad * 0.5;
        }
        if a.glyph.is_none() || st.labels {
            let y = r.y + (r.height - st.small * 1.3) / 2.0;
            label(
                renderer,
                a.label,
                Point::new(x, y),
                st.small,
                font,
                if a.live {
                    theme::tokens().ink
                } else {
                    theme::tokens().disabled
                },
                band,
            );
        }
    }
    if !h.prompt.is_empty() {
        label(
            renderer,
            &h.prompt,
            Point::new(b.prompt.x, b.prompt.y),
            st.body,
            font,
            theme::tokens().prompt,
            band,
        );
    }
    if let Some(a) = &h.right {
        let r = b.right;
        label(
            renderer,
            a.label,
            Point::new(r.x + st.pad, r.y),
            st.small,
            font,
            theme::tokens().faint,
            band,
        );
        let toggle = Rectangle {
            x: r.x + r.width - st.small * 3.2 - st.pad,
            y: r.y + st.small * 1.4,
            width: st.small * 3.2,
            height: st.small * 1.2,
        };
        quad(renderer, toggle, off, theme::tokens().rail_row);
    }
}

/// A hover tip, drawn beside the cursor over everything else, kept inside
/// the viewport.
fn draw_tip<R: renderer::Renderer + text::Renderer<Font = Font>>(
    renderer: &mut R,
    why: &str,
    at: Point,
    st: &HeaderStyle,
    viewport: Rectangle,
    font: Font,
) {
    let w = Metrics::text_width(why, st.small) + st.pad * 2.0;
    let h = st.small * 1.4 + st.pad;
    let x = (at.x + 12.0)
        .min(viewport.x + viewport.width - w - 2.0)
        .max(viewport.x);
    let y = if at.y + 16.0 + h > viewport.y + viewport.height {
        at.y - h - 4.0
    } else {
        at.y + 16.0
    };
    let r = Rectangle {
        x,
        y,
        width: w,
        height: h,
    };
    quad(
        renderer,
        r,
        Border {
            color: theme::tokens().rule,
            width: 1.0,
            radius: theme::control_radius().into(),
        },
        theme::tokens().menu_bar,
    );
    label(
        renderer,
        why,
        Point::new(r.x + st.pad, r.y + st.pad * 0.5),
        st.small,
        font,
        theme::tokens().ink,
        r,
    );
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
        let st = &self.style;
        let font = renderer.default_font();
        let mut tip = None;
        let hover = cursor.position().filter(|p| viewport.contains(*p));
        let (top, bottom) = (viewport.y - b.y, viewport.y - b.y + viewport.height);
        // Section backgrounds, the full width of the viewport so they run
        // under the scrollable's padding too.
        let active = self
            .selected
            .and_then(|sel| {
                s.placed(b.width)
                    .find(|p| (p.start..p.start + p.len).contains(&sel))
            })
            .map(|p| p.section)
            .or(self.active);
        for p in s.placed(b.width).filter(|p| p.end > top && p.y < bottom) {
            let lit = active == Some(p.section);
            let (head, body) = if theme::is_modern() {
                (theme::tokens().canvas, theme::tokens().canvas)
            } else if lit {
                (theme::tokens().active_header, theme::tokens().active_body)
            } else {
                (theme::tokens().header_band, theme::tokens().canvas)
            };
            let band = Rectangle {
                x: viewport.x,
                y: b.y + p.y,
                width: viewport.width,
                height: p.body - p.y,
            };
            quad(renderer, band, Border::default(), head);
            if theme::is_modern() {
                let hairline = Rectangle {
                    x: band.x,
                    y: band.y + band.height - 1.0,
                    width: band.width,
                    height: 1.0,
                };
                quad(
                    renderer,
                    hairline,
                    Border::default(),
                    theme::tokens().rule_soft,
                );
            }
            let rest = Rectangle {
                x: viewport.x,
                y: b.y + p.body,
                width: viewport.width,
                height: p.end - p.body,
            };
            quad(renderer, rest, Border::default(), body);
        }
        for h in s.visible_headers(b.width, top, viewport.height) {
            let band = Rectangle {
                x: b.x,
                y: b.y + h.y,
                width: b.width,
                height: s.header,
            };
            let header = self.source.header(h.section);
            draw_header(renderer, &header, band, st, font);
            if let Some(p) = hover.filter(|p| band.contains(*p)) {
                tip = header.tip_at(band, st, p).map(|why| (why, p));
            }
        }
        let mut captions = tree
            .state
            .downcast_ref::<State<R::Paragraph>>()
            .captions
            .borrow_mut();
        let mut drawn = 0;
        for i in s.visible_items(b.width, top, viewport.height, 0) {
            let (cx, cy) = s.cell_origin(b.width, i);
            let (x, y) = (b.x + cx, b.y + cy);
            let square = Rectangle {
                x,
                y,
                width: g.cell,
                height: g.cell,
            };
            let picture = match self.source.cell(i) {
                Tile::Ready(t) => {
                    let at = self.fit(x, y, t.width, t.height);
                    let turns = self.source.quarter_turns(i) % 4;
                    // A quarter turn swaps the drawn box's sides.
                    let shown = if turns % 2 == 1 {
                        Rectangle {
                            x: at.center_x() - at.height / 2.0,
                            y: at.center_y() - at.width / 2.0,
                            width: at.height,
                            height: at.width,
                        }
                    } else {
                        at
                    };
                    renderer.draw_image(
                        core_image::Image {
                            handle: t.handle.clone(),
                            filter_method: FilterMethod::Linear,
                            rotation: Radians(f32::from(turns) * std::f32::consts::FRAC_PI_2),
                            border_radius: border::Radius::default(),
                            opacity: 1.0,
                            snap: true,
                        },
                        at,
                        *viewport,
                    );
                    shown
                }
                Tile::Loading => {
                    quad(
                        renderer,
                        square,
                        Border::default(),
                        theme::tokens().placeholder,
                    );
                    square
                }
                Tile::Failed => {
                    quad(renderer, square, Border::default(), theme::tokens().failed);
                    square
                }
            };
            if self.selected == Some(i) || self.source.chosen(i) {
                // Nested corner radius: inner ring <= outer ring - border width.
                let outer_r = if theme::is_modern() { 4.0 } else { 1.0 };
                let inner_r = theme::inner_radius(outer_r, 2.0);
                let white = Border {
                    color: theme::tokens().selection_inner,
                    width: 1.0,
                    radius: inner_r.into(),
                };
                quad(renderer, picture.expand(1.0), white, Color::TRANSPARENT);
                let blue = Border {
                    color: theme::inactive_tint(theme::tokens().selection),
                    width: 2.0,
                    radius: outer_r.into(),
                };
                quad(renderer, picture.expand(3.0), blue, Color::TRANSPARENT);
            }
            if self.source.marked(i) {
                let edge = Border {
                    color: theme::tokens().strip_badge,
                    width: 2.0,
                    radius: 0.0.into(),
                };
                quad(renderer, square, edge, Color::TRANSPARENT);
                let badge = Rectangle {
                    x: x + st.pad / 2.0,
                    y: y + st.pad / 2.0,
                    width: (Metrics::text_width("STRIP", st.small) + st.pad).min(g.cell),
                    height: st.small * 1.35,
                };
                let badge_r = theme::inner_radius(theme::control_radius(), 1.0).max(1.0);
                quad(
                    renderer,
                    badge,
                    border::rounded(badge_r),
                    theme::tokens().strip_badge,
                );
                renderer.fill_text(
                    Text {
                        content: "STRIP".to_owned(),
                        bounds: badge.size(),
                        size: Pixels(st.small),
                        line_height: text::LineHeight::default(),
                        font,
                        align_x: text::Alignment::Center,
                        align_y: Vertical::Center,
                        shaping: text::Shaping::Basic,
                        wrapping: text::Wrapping::None,
                    },
                    badge.center(),
                    theme::tokens().on_accent,
                    badge,
                );
            }
            if self.captions && g.caption > 0.0 {
                let px = st.small.min(g.caption);
                let p = captions.get(i, &self.source.caption(i), px, g.cell, font);
                let w = p.min_bounds().width;
                renderer.fill_paragraph(
                    p,
                    Point::new(
                        x + ((g.cell - w) / 2.0).max(0.0),
                        y + g.cell + (g.caption - px * 1.3) / 2.0,
                    ),
                    theme::tokens().date,
                    Rectangle {
                        x,
                        y: y + g.cell,
                        width: g.cell,
                        height: g.caption,
                    },
                );
            }
            drawn += 1;
        }
        captions.end_frame(drawn);
        if let Some((why, p)) = tip {
            draw_tip(renderer, &why, p, st, *viewport, font);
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
            let v = Visible {
                width: b.width,
                top: viewport.y - b.y,
                height: viewport.height,
            };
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
        let Event::Mouse(mouse::Event::ButtonPressed(button)) = event else {
            return;
        };
        let Some(on_press) = &self.on_press else {
            return;
        };
        let Some(p) = cursor.position_over(b).filter(|p| viewport.contains(*p)) else {
            return;
        };
        if *button == mouse::Button::Right {
            // The scrollable hands the cursor over in content coordinates;
            // the menu is placed in the window's, so take the scroll back off.
            let at = Point::new(p.x, p.y - (viewport.y - b.y));
            let press = match self.spec.item_at(b.width, p.x - b.x, p.y - b.y) {
                Some(i) => Press::Context(i, at),
                None => match self.spec.header_at(b.width, p.y - b.y) {
                    Some(section) => Press::HeaderContext(section, at),
                    None => return,
                },
            };
            shell.publish(on_press(press));
            shell.capture_event();
            return;
        }
        if *button != mouse::Button::Left {
            return;
        }
        let Some(i) = self.spec.item_at(b.width, p.x - b.x, p.y - b.y) else {
            if let Some(press) = self.header_press(b, p) {
                shell.publish(on_press(press));
                shell.capture_event();
            }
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
    R: renderer::Renderer
        + core_image::Renderer<Handle = Handle>
        + text::Renderer<Font = Font>
        + 'a,
{
    fn from(grid: PhotoGrid<'a, Message>) -> Self {
        Element::new(grid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header() -> SectionHeader {
        let a = |label, glyph| HeaderAction {
            label,
            glyph,
            why: "no engine",
            live: false,
        };
        SectionHeader {
            title: "Year 12 (Grand War Period)".into(),
            detail: "Sep 7, 2026    13 photos".into(),
            actions: vec![
                a("Play", Some(Glyph::Play)),
                a("Collage", None),
                a("Star", Some(Glyph::Star)),
            ],
            prompt: "Add a description".into(),
            prompt_why: "not stored",
            right: Some(a("Sync to Web", None)),
        }
    }

    /// At every reference size the header's four lines fit inside its band.
    #[test]
    fn header_parts_fit_the_band_at_three_window_sizes() {
        for (w, h) in [(1280.0, 800.0), (1760.0, 1100.0), (2560.0, 1440.0)] {
            let m = Metrics::new(Size::new(w, h), 1.0);
            for labels in [false, true] {
                let st = HeaderStyle::new(&m, labels);
                let band = Rectangle {
                    x: 0.0,
                    y: 0.0,
                    width: w - m.rail_w,
                    height: m.header_h,
                };
                let b = header().boxes(band, &st);
                assert!(
                    b.prompt.y + b.prompt.height <= band.height,
                    "{w}x{h}: prompt at {:?}",
                    b.prompt
                );
                assert!(
                    b.icon.x == m.gutter && b.prompt.x == m.gutter,
                    "{w}x{h}: off the gutter"
                );
                assert!(
                    b.title.x + b.title.width <= b.right.x,
                    "{w}x{h}: title runs into Sync to Web"
                );
                for pair in b.actions.windows(2) {
                    assert!(
                        pair[0].x + pair[0].width < pair[1].x,
                        "{w}x{h}: actions overlap"
                    );
                }
            }
        }
    }

    #[test]
    fn a_long_title_is_cut_and_shows_whole_on_hover() {
        let m = Metrics::new(Size::new(1280.0, 800.0), 1.0);
        let st = HeaderStyle::new(&m, false);
        let mut h = header();
        h.title =
            "A folder name long enough that no small window could ever hold it on one line".into();
        let band = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 700.0,
            height: m.header_h,
        };
        let b = h.boxes(band, &st);
        assert!(b.title_cut && b.title_text.ends_with('\u{2026}'));
        let over = Point::new(b.title.x + 4.0, b.title.y + 4.0);
        assert_eq!(h.tip_at(band, &st, over), Some(h.title.clone()));
        let on_action = Point::new(b.actions[0].x + 2.0, b.actions[0].y + 2.0);
        assert_eq!(
            h.tip_at(band, &st, on_action).as_deref(),
            Some("Play: no engine")
        );
    }

    #[test]
    fn labels_widen_icon_actions_only() {
        let m = Metrics::default();
        let (off, on) = (HeaderStyle::new(&m, false), HeaderStyle::new(&m, true));
        let play = HeaderAction {
            label: "Play",
            glyph: Some(Glyph::Play),
            why: "",
            live: false,
        };
        let collage = HeaderAction {
            label: "Collage",
            glyph: None,
            why: "",
            live: false,
        };
        assert!(on.action_w(&play) > off.action_w(&play));
        assert_eq!(on.action_w(&collage), off.action_w(&collage));
    }
}
