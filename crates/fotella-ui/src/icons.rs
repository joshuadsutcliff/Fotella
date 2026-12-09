//! The button icons, drawn in code.
//!
//! fotella has no icon assets, so each icon is a 16 by 16 mask of
//! characters, one per pixel, in the manner of the legacy app's own small bitmap
//! icons. A mask is painted as quads, one per horizontal run of a colour,
//! scaled to whatever edge [`crate::metrics::Metrics`] gives. That needs no
//! canvas feature and no new dependency. The rings, the pin and the magnifier
//! were laid out from circle equations; the rest were drawn by hand.
//!
//! Every icon names itself through [`Glyph::name`], which the buttons use as
//! their tooltip and, when labels are on, their text.

use iced::advanced::layout::{self, Layout};
use iced::advanced::mouse;
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::{Tree, Widget};
use iced::{Border, Color, Element, Length, Rectangle, Size};

use crate::theme;

/// One icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    Import,
    AddToAlbum,
    Flat,
    Tree,
    Tags,
    Hold,
    Clear,
    Album,
    Star,
    RotateLeft,
    RotateRight,
    Share,
    Email,
    Print,
    Export,
    Zoom,
    People,
    Places,
    Info,
    Settings,
    Play,
    Back,
    Next,
    Folder,
    Wrench,
    Sun,
    Brush,
    ToolCrop,
    ToolStraighten,
    ToolRedeye,
    ToolLucky,
    ToolAutoContrast,
    ToolAutoColor,
    ToolRetouch,
    ToolText,
}

impl Glyph {
    pub const ALL: [Glyph; 35] = [
        Glyph::Import,
        Glyph::AddToAlbum,
        Glyph::Flat,
        Glyph::Tree,
        Glyph::Tags,
        Glyph::Hold,
        Glyph::Clear,
        Glyph::Album,
        Glyph::Star,
        Glyph::RotateLeft,
        Glyph::RotateRight,
        Glyph::Share,
        Glyph::Email,
        Glyph::Print,
        Glyph::Export,
        Glyph::Zoom,
        Glyph::People,
        Glyph::Places,
        Glyph::Info,
        Glyph::Settings,
        Glyph::Play,
        Glyph::Back,
        Glyph::Next,
        Glyph::Folder,
        Glyph::Wrench,
        Glyph::Sun,
        Glyph::Brush,
        Glyph::ToolCrop,
        Glyph::ToolStraighten,
        Glyph::ToolRedeye,
        Glyph::ToolLucky,
        Glyph::ToolAutoContrast,
        Glyph::ToolAutoColor,
        Glyph::ToolRetouch,
        Glyph::ToolText,
    ];

    /// The button's name: its tooltip, and its label when labels are on.
    pub fn name(self) -> &'static str {
        match self {
            Glyph::Import => "Import",
            Glyph::AddToAlbum => "Add to Album",
            Glyph::Flat => "Flat View",
            Glyph::Tree => "Tree View",
            Glyph::Tags => "Tags",
            Glyph::Hold => "Hold",
            Glyph::Clear => "Clear",
            Glyph::Album => "Album",
            Glyph::Star => "Star",
            Glyph::RotateLeft => "Rotate Left",
            Glyph::RotateRight => "Rotate Right",
            Glyph::Share => "Share",
            Glyph::Email => "Email",
            Glyph::Print => "Print",
            Glyph::Export => "Export",
            Glyph::Zoom => "Zoom",
            Glyph::People => "People",
            Glyph::Places => "Places",
            Glyph::Info => "Info",
            Glyph::Settings => "Toolbar Settings",
            Glyph::Play => "Play",
            Glyph::Back => "Previous",
            Glyph::Next => "Next",
            Glyph::Folder => "Folder",
            Glyph::Wrench => "Basic Fixes",
            Glyph::Sun => "Tuning",
            Glyph::Brush => "Effects",
            Glyph::ToolCrop => "Crop",
            Glyph::ToolStraighten => "Straighten",
            Glyph::ToolRedeye => "Redeye",
            Glyph::ToolLucky => "I'm Feeling Lucky",
            Glyph::ToolAutoContrast => "Auto Contrast",
            Glyph::ToolAutoColor => "Auto Color",
            Glyph::ToolRetouch => "Retouch",
            Glyph::ToolText => "Text",
        }
    }

    /// The mask, and whether to draw it mirrored left to right.
    fn mask(self) -> (&'static Mask, bool) {
        match self {
            Glyph::Import => (&IMPORT, false),
            Glyph::AddToAlbum => (&ADD_TO_ALBUM, false),
            Glyph::Flat => (&FLAT, false),
            Glyph::Tree => (&TREE, false),
            Glyph::Tags => (&TAGS, false),
            Glyph::Hold => (&HOLD, false),
            Glyph::Clear => (&CLEAR, false),
            Glyph::Album => (&ALBUM, false),
            Glyph::Star => (&STAR, false),
            Glyph::RotateLeft => (&ROTATE_RIGHT, true),
            Glyph::RotateRight => (&ROTATE_RIGHT, false),
            Glyph::Share => (&SHARE, false),
            Glyph::Email => (&EMAIL, false),
            Glyph::Print => (&PRINT, false),
            Glyph::Export => (&EXPORT, false),
            Glyph::Zoom => (&ZOOM, false),
            Glyph::People => (&PEOPLE, false),
            Glyph::Places => (&PLACES, false),
            Glyph::Info => (&INFO, false),
            Glyph::Settings => (&GEAR, false),
            Glyph::Play => (&PLAY, false),
            Glyph::Back => (&BACK, false),
            Glyph::Next => (&BACK, true),
            Glyph::Folder => (&FOLDER, false),
            Glyph::Wrench => (&WRENCH, false),
            Glyph::Sun => (&SUN, false),
            Glyph::Brush => (&BRUSH, false),
            Glyph::ToolCrop => (&TOOL_CROP, false),
            Glyph::ToolStraighten => (&TOOL_STRAIGHTEN, false),
            Glyph::ToolRedeye => (&TOOL_REDEYE, false),
            Glyph::ToolLucky => (&TOOL_LUCKY, false),
            Glyph::ToolAutoContrast => (&TOOL_AUTO_CONTRAST, false),
            Glyph::ToolAutoColor => (&TOOL_AUTO_COLOR, false),
            Glyph::ToolRetouch => (&TOOL_RETOUCH, false),
            Glyph::ToolText => (&TOOL_TEXT, false),
        }
    }
}

type Mask = [&'static str; 16];

/// A mask character's colour: ink, two blues, the Share green, a red, a
/// star yellow, white, and the folder's three tans (front, back, edge), as
/// sampled from the rail's folder icons in `library-left-panel.png`. `.` is
/// transparent.
fn colour(c: u8) -> Option<Color> {
    Some(match c {
        b'#' => theme::tokens().glyph_ink,
        b'b' => theme::tokens().glyph_blue,
        b'l' => theme::tokens().glyph_blue_light,
        b'g' => theme::tokens().share,
        b'r' => theme::tokens().glyph_red,
        b'y' => theme::tokens().glyph_yellow,
        b'w' => theme::tokens().on_accent,
        b'o' => theme::tokens().glyph_folder_front,
        b'e' => theme::tokens().glyph_folder_back,
        b'd' => theme::tokens().glyph_folder_edge,
        _ => return None,
    })
}

/// Paint `glyph` into `at`, dimmed if `dim`. Each row's runs of one colour
/// become one quad, about a dozen per icon.
pub fn paint<R: renderer::Renderer>(renderer: &mut R, glyph: Glyph, at: Rectangle, dim: bool) {
    let (mask, mirror) = glyph.mask();
    let cell = at.width.min(at.height) / 16.0;
    let (ox, oy) = (
        at.x + (at.width - cell * 16.0) / 2.0,
        at.y + (at.height - cell * 16.0) / 2.0,
    );
    for (y, row) in mask.iter().enumerate() {
        let bytes: Vec<u8> = if mirror {
            row.bytes().rev().collect()
        } else {
            row.bytes().collect()
        };
        let mut x = 0;
        while x < bytes.len() {
            let c = bytes[x];
            let run = bytes[x..].iter().take_while(|&&b| b == c).count();
            if let Some(mut color) = colour(c) {
                if dim {
                    color.a = 0.35;
                }
                let bounds = Rectangle {
                    x: ox + x as f32 * cell,
                    y: oy + y as f32 * cell,
                    width: run as f32 * cell,
                    height: cell,
                };
                renderer.fill_quad(
                    Quad {
                        bounds,
                        border: Border::default(),
                        ..Quad::default()
                    },
                    color,
                );
            }
            x += run;
        }
    }
}

/// An icon as a widget, `size` logical pixels square.
pub struct Icon {
    glyph: Glyph,
    size: f32,
    dim: bool,
}

/// `glyph` at `size`, dimmed when its button is disabled.
pub fn icon(glyph: Glyph, size: f32, dim: bool) -> Icon {
    Icon { glyph, size, dim }
}

impl<Message, Theme, R: renderer::Renderer> Widget<Message, Theme, R> for Icon {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.size), Length::Fixed(self.size))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &R,
        _limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(Size::new(self.size, self.size))
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut R,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        paint(renderer, self.glyph, layout.bounds(), self.dim);
    }
}

impl<'a, Message, Theme, R: renderer::Renderer + 'a> From<Icon> for Element<'a, Message, Theme, R> {
    fn from(i: Icon) -> Self {
        Element::new(i)
    }
}

const IMPORT: Mask = [
    "................",
    "................",
    "....#####.......",
    "...#.....#......",
    ".##############.",
    ".#............#.",
    ".#....####..y.#.",
    ".#...#llll#...#.",
    ".#..#llbbll#..#.",
    ".#..#lbbbbl#..#.",
    ".#..#llbbll#..#.",
    ".#...#llll#...#.",
    ".#....####....#.",
    ".##############.",
    "................",
    "................",
];

const ADD_TO_ALBUM: Mask = [
    "................",
    "..gg............",
    "..gg............",
    "gggggg..........",
    "gggggg.#######..",
    "..gg..#bbbbbbb#.",
    "..gg..#blllllb#.",
    "......#blllllb#.",
    "......#blllllb#.",
    "......#blllllb#.",
    "......#blllllb#.",
    "......#bbbbbbb#.",
    ".......#######..",
    "................",
    "................",
    "................",
];

const FLAT: Mask = [
    "................",
    "................",
    "..##.#########..",
    "..##.#########..",
    "................",
    "..##.#########..",
    "..##.#########..",
    "................",
    "..##.#########..",
    "..##.#########..",
    "................",
    "..##.#########..",
    "..##.#########..",
    "................",
    "................",
    "................",
];

const TREE: Mask = [
    "................",
    "................",
    ".###.#########..",
    ".###............",
    "..#.............",
    "..###.########..",
    "..#.............",
    "..#.............",
    "..###.########..",
    "..#.............",
    "..#.............",
    "..###.########..",
    "................",
    "................",
    "................",
    "................",
];

const TAGS: Mask = [
    "................",
    "................",
    "................",
    ".....##########.",
    "....#yyyyyyyyy#.",
    "...#yyyyyyyyyy#.",
    "..#yy..yyyyyyy#.",
    ".#yyy..yyyyyyy#.",
    "..#yyyyyyyyyyy#.",
    "...#yyyyyyyyyy#.",
    "....#yyyyyyyyy#.",
    ".....##########.",
    "................",
    "................",
    "................",
    "................",
];

const HOLD: Mask = [
    "................",
    "......####......",
    ".....#gggg#.....",
    ".....#gggg#.....",
    "......#gg#......",
    "......#gg#......",
    ".....#gggg#.....",
    "....#gggggg#....",
    "...##########...",
    ".......##.......",
    ".......##.......",
    ".......##.......",
    "........#.......",
    "................",
    "................",
    "................",
];

const CLEAR: Mask = [
    "................",
    "................",
    "......rrrr......",
    "....rrrrrrrr....",
    "...rrr....rrr...",
    "...rr......rr...",
    "..rr........rr..",
    "..rr........rr..",
    "..rr........rr..",
    "..rr........rr..",
    "...rr......rr...",
    "...rrr....rrr...",
    "....rrrrrrrr....",
    "......rrrr......",
    "................",
    "................",
];

const ALBUM: Mask = [
    "................",
    "................",
    "...##########...",
    "..#bbbbbbbbbb#..",
    "..#bbbbbbbbbb#..",
    "..#bb######bb#..",
    "..#bb#wwww#bb#..",
    "..#bb######bb#..",
    "..#bbbbbbbbbb#..",
    "..#bbbbbbbbbb#..",
    "..#bbbbbbbbbb#..",
    "..#bbbbbbbbbb#..",
    "..#llllllllll#..",
    "...##########...",
    "................",
    "................",
];

const STAR: Mask = [
    "................",
    ".......##.......",
    ".......##.......",
    "......#yy#......",
    "......#yy#......",
    ".#####yyyy#####.",
    "..#yyyyyyyyyy#..",
    "...#yyyyyyyy#...",
    "....#yyyyyy#....",
    "....#yyyyyy#....",
    "...#yyy##yyy#...",
    "...#yy#..#yy#...",
    "..#yy#....#yy#..",
    "..###......###..",
    "................",
    "................",
];

/// Clockwise; Rotate Left draws it mirrored.
const ROTATE_RIGHT: Mask = [
    "........#.......",
    "........##......",
    ".....######.....",
    "...#########....",
    "..###...###.....",
    "..##....##......",
    ".##.....#.......",
    ".##..........##.",
    ".##..........##.",
    ".##..........##.",
    "..##........##..",
    "..###......###..",
    "...##########...",
    ".....######.....",
    "................",
    "................",
];

/// White, for the green Share button.
const SHARE: Mask = [
    "................",
    "................",
    ".........w......",
    ".........ww.....",
    ".....wwwwwww....",
    "...wwwwwwwww....",
    "..www....ww.....",
    "..ww.....w......",
    ".ww.............",
    ".ww.............",
    ".ww.............",
    ".ww.............",
    "................",
    "................",
    "................",
    "................",
];

const EMAIL: Mask = [
    "................",
    "................",
    "................",
    ".##############.",
    ".##..........##.",
    ".#.#........#.#.",
    ".#..#......#..#.",
    ".#...#....#...#.",
    ".#....#..#....#.",
    ".#.....##.....#.",
    ".#............#.",
    ".#............#.",
    ".##############.",
    "................",
    "................",
    "................",
];

const PRINT: Mask = [
    "................",
    "....########....",
    "....#wwwwww#....",
    "....#wwwwww#....",
    "..############..",
    ".#bbbbbbbbbbbb#.",
    ".#bbbbbbbbbgbb#.",
    ".#bbbbbbbbbbbb#.",
    ".#bbbbbbbbbbbb#.",
    ".##############.",
    "...#wwwwwwww#...",
    "...#w######w#...",
    "...#wwwwwwww#...",
    "...##########...",
    "................",
    "................",
];

const EXPORT: Mask = [
    "................",
    "................",
    ".#####..........",
    "#ooooo#.........",
    "#oooooo########.",
    "#oooooooobooooo#",
    "#ooooooobbboooo#",
    "#oooooobbbbbooo#",
    "#oooooooobooooo#",
    "#oooooooobooooo#",
    "#oooooooobooooo#",
    "#oooooooooooooo#",
    ".##############.",
    "................",
    "................",
    "................",
];

const ZOOM: Mask = [
    "................",
    ".....###........",
    "...#######......",
    "..###lll###.....",
    "..##lllll##.....",
    ".##lllllll##....",
    ".##lllllll##....",
    ".##lllllll##....",
    "..##lllll##.....",
    "..###lll###.....",
    "...#########....",
    ".....###..###...",
    "...........###..",
    "............###.",
    ".............##.",
    "................",
];

const PEOPLE: Mask = [
    "................",
    "................",
    "......bbbb......",
    ".....bbbbbb.....",
    ".....bbbbbb.....",
    ".....bbbbbb.....",
    ".....bbbbbb.....",
    "......bbbb......",
    "................",
    ".....bbbbbb.....",
    ".....bbbbbb.....",
    "....bbbbbbbb....",
    "...bbbbbbbbbb...",
    "..bbbbbbbbbbbb..",
    ".bbbbbbbbbbbbbb.",
    "................",
];

const PLACES: Mask = [
    "................",
    ".......rr.......",
    ".....rrrrrr.....",
    "....rrrrrrrr....",
    "....rrrwwrrr....",
    "...rrrwwwwrrr...",
    "...rrrwwwwrrr...",
    "...rrrrwwrrrr...",
    "....rrrrrrrr....",
    "....rrrrrrrr....",
    ".....rrrrrr.....",
    ".....rrrrrr.....",
    "......rrrr......",
    "......rrrr......",
    ".......rr.......",
    ".......rr.......",
];

const INFO: Mask = [
    "................",
    ".....bbbbbb.....",
    "....bbbbbbbb....",
    "...bbbbwwbbbb...",
    "..bbbbbwwbbbbb..",
    ".bbbbbbbbbbbbbb.",
    ".bbbbbwwwbbbbbb.",
    ".bbbbbbwwbbbbbb.",
    ".bbbbbbwwbbbbbb.",
    ".bbbbbbwwbbbbbb.",
    ".bbbbbbwwbbbbbb.",
    "..bbbbbwwbbbbb..",
    "...bbbwwwwbbb...",
    "....bbbbbbbb....",
    ".....bbbbbb.....",
    "................",
];

const GEAR: Mask = [
    "................",
    "......####......",
    "...#..####..#...",
    "..############..",
    "...##########...",
    "...###....###...",
    ".####......####.",
    ".####......####.",
    ".####......####.",
    ".####......####.",
    "...###....###...",
    "...##########...",
    "..############..",
    "...#..####..#...",
    "......####......",
    "................",
];

const PLAY: Mask = [
    "................",
    "................",
    "....g...........",
    "....ggg.........",
    "....gggg........",
    "....gggggg......",
    "....gggggggg....",
    "....ggggggggg...",
    "....ggggggggg...",
    "....gggggggg....",
    "....gggggg......",
    "....gggg........",
    "....ggg.........",
    "....g...........",
    "................",
    "................",
];

/// Points left; Next draws it mirrored.
const BACK: Mask = [
    "................",
    "................",
    "................",
    "......b.........",
    ".....bb.........",
    "....bbb.........",
    "...bbbbbbbbbbbb.",
    "..bbbbbbbbbbbbb.",
    "...bbbbbbbbbbbb.",
    "....bbb.........",
    ".....bb.........",
    "......b.........",
    "................",
    "................",
    "................",
    "................",
];

/// The rail's per-folder icon: a tan folder, its tab at the top left.
const FOLDER: Mask = [
    "................",
    "................",
    "................",
    ".dddd...........",
    "deeeedddddddd...",
    "deeeeeeeeeeeed..",
    "dedddddddddddddd",
    "dedooooooooooood",
    "dedooooooooooood",
    "dedooooooooooood",
    "dedooooooooooood",
    "dedooooooooooood",
    "dedooooooooooood",
    "dddddddddddddddd",
    "................",
    "................",
];

/// The Edit screen's tabs, per `edit-basic-fixes.png`: a wrench for Basic
/// Fixes, a half-lit sun for Tuning, a brush for Effects, and the brush over
/// a green and over a blue picture for the second and third effects pages.
const WRENCH: Mask = [
    "................",
    "...........##...",
    "..........##..#.",
    ".........###.##.",
    ".........######.",
    "........######..",
    ".......#####....",
    "......###.......",
    ".....###........",
    "....###.........",
    "...###..........",
    "..###...........",
    ".###............",
    ".##.............",
    "................",
    "................",
];

const SUN: Mask = [
    "................",
    ".......#........",
    "..#....#....#...",
    "...#.......#....",
    "......###.......",
    ".....###w#......",
    "....####ww#.....",
    ".##.####ww#.##..",
    "....####ww#.....",
    ".....###w#......",
    "......###.......",
    "...#.......#....",
    "..#....#....#...",
    ".......#........",
    "................",
    "................",
];

const BRUSH: Mask = [
    "................",
    ".............##.",
    "............###.",
    "...........###..",
    "..........###...",
    ".........###....",
    "........###.....",
    ".......l##......",
    "......lll.......",
    "....####........",
    "...#####........",
    "...####.........",
    "..####..........",
    ".###............",
    "................",
    "................",
];

const TOOL_CROP: Mask = [
    "................",
    "...##...........",
    "...##...........",
    ".############...",
    ".##llllllll##...",
    "...##llllll##...",
    "...##llllll##...",
    "...##llllll##...",
    "...##llllll##...",
    "...##llllll##...",
    "...##llllll##...",
    "...############.",
    "...############.",
    "...........##...",
    "...........##...",
    "................",
];

const TOOL_STRAIGHTEN: Mask = [
    "................",
    ".##############.",
    ".#llllllllllll#.",
    ".#llllllll#lll#.",
    ".#llllll###lll#.",
    ".#llll###lllll#.",
    ".#ll###bbbbbbb#.",
    ".####bbbbbbbbb#.",
    ".#bbbbbbbbbbbb#.",
    ".##############.",
    "................",
    "....#..#..#.....",
    "..############..",
    "....#..#..#.....",
    "................",
    "................",
];

const TOOL_REDEYE: Mask = [
    "................",
    "................",
    "................",
    "....########....",
    "..##wwwwwwww##..",
    ".#wwwwrrrrwwww#.",
    "#wwwwrrrrrrwwww#",
    "#wwwrrr##rrrwww#",
    "#wwwrrr##rrrwww#",
    "#wwwwrrrrrrwwww#",
    ".#wwwwrrrrwwww#.",
    "..##wwwwwwww##..",
    "....########....",
    "..........bb....",
    ".........bbbb...",
    "................",
];

const TOOL_LUCKY: Mask = [
    "................",
    ".......y........",
    "..y...yyy...y...",
    ".......y........",
    ".........yy.....",
    "........yyyy....",
    "....y...y##y....",
    "........###.....",
    ".......###......",
    "......###.......",
    ".....###........",
    "....###.........",
    "...###..........",
    "..###...........",
    "................",
    "................",
];

const TOOL_AUTO_CONTRAST: Mask = [
    "................",
    ".....######.....",
    "...##wwww####...",
    "..#wwwwww#####..",
    ".#wwwwwww######.",
    ".#wwwwwww######.",
    "#wwwwwwww#######",
    "#wwwwwwww#######",
    "#wwwwwwww#######",
    "#wwwwwwww#######",
    ".#wwwwwww######.",
    ".#wwwwwww######.",
    "..#wwwwww#####..",
    "...##wwww####...",
    ".....######.....",
    "................",
];

const TOOL_AUTO_COLOR: Mask = [
    "................",
    ".....######.....",
    "....#rrrrrr#....",
    "...#rrrrrrrr#...",
    "...#rrrrrrrr#...",
    "....#rrrrrr#....",
    "..####....####..",
    ".#gggg#..#bbbb#.",
    "#gggggg##bbbbbb#",
    "#gggggg##bbbbbb#",
    "#gggggg##bbbbbb#",
    ".#gggg#..#bbbb#.",
    "..####....####..",
    "................",
    "................",
    "................",
];

const TOOL_RETOUCH: Mask = [
    "................",
    "................",
    ".........####...",
    "........#oooo#..",
    ".......#oooooo#.",
    "......#oo####oo#",
    ".....#oo#dddd#o#",
    "....#oo#dddddd#.",
    "...#oo#dddddd#..",
    "..#oo#dddddd#...",
    ".#oo#dddddd#....",
    ".#o#dddd#oo#....",
    "..#oooo#oo#.....",
    "...######.......",
    "................",
    "................",
];

const TOOL_TEXT: Mask = [
    "................",
    "................",
    "..############..",
    "..############..",
    "..##...##...##..",
    ".......##.......",
    ".......##.......",
    ".......##.......",
    ".......##.......",
    ".......##.......",
    ".......##.......",
    ".......##.......",
    ".....######.....",
    ".....######.....",
    "..bbbbbbbbbbbb..",
    "................",
];

#[cfg(test)]
mod tests {
    use super::*;

    /// A renderer that keeps the colour of every quad it is given.
    #[derive(Default)]
    struct Recording(Vec<Color>);

    impl renderer::Renderer for Recording {
        fn start_layer(&mut self, _: Rectangle) {}
        fn end_layer(&mut self) {}
        fn start_transformation(&mut self, _: iced::Transformation) {}
        fn end_transformation(&mut self) {}
        fn reset(&mut self, _: Rectangle) {}
        fn fill_quad(&mut self, _: Quad, background: impl Into<iced::Background>) {
            if let iced::Background::Color(c) = background.into() {
                self.0.push(c);
            }
        }
        fn allocate_image(
            &mut self,
            _: &iced::advanced::image::Handle,
            _: impl FnOnce(Result<iced::advanced::image::Allocation, iced::advanced::image::Error>)
                + Send
                + 'static,
        ) {
        }
    }

    /// A real draw: the quads an icon paints carry the active preset's colours.
    #[test]
    fn a_painted_icon_carries_the_active_presets_colours() {
        let _guard = theme::test_lock();
        let at = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 16.0,
            height: 16.0,
        };
        let mut drawn = Vec::new();
        for preset in theme::Preset::ALL {
            theme::set_active(preset);
            let mut r = Recording::default();
            for g in Glyph::ALL {
                paint(&mut r, g, at, false);
            }
            let t = preset.tokens();
            assert!(!r.0.is_empty());
            assert!(r.0.contains(&t.glyph_ink), "{preset:?} ink");
            assert!(r.0.contains(&t.glyph_blue), "{preset:?} blue");
            drawn.push(r.0);
        }
        theme::set_active(theme::Preset::ClassicLight);
        for (i, a) in drawn.iter().enumerate() {
            for b in &drawn[i + 1..] {
                assert_ne!(a, b, "two presets drew the same icons");
            }
        }
    }

    #[test]
    fn every_mask_is_sixteen_square_and_uses_known_colours() {
        for g in Glyph::ALL {
            let (mask, _) = g.mask();
            for (y, row) in mask.iter().enumerate() {
                assert_eq!(row.len(), 16, "{g:?} row {y}: {row:?}");
                for c in row.bytes() {
                    assert!(
                        c == b'.' || colour(c).is_some(),
                        "{g:?} row {y}: {:?}",
                        c as char
                    );
                }
            }
            assert!(
                mask.iter().any(|r| r.bytes().any(|c| c != b'.')),
                "{g:?} is empty"
            );
        }
    }

    #[test]
    fn every_glyph_has_a_distinct_name() {
        let mut names: Vec<_> = Glyph::ALL.map(Glyph::name).into();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), Glyph::ALL.len());
    }
}
