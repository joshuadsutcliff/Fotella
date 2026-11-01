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
    BrushGreen,
    BrushBlue,
}

impl Glyph {
    pub const ALL: [Glyph; 29] = [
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
        Glyph::BrushGreen,
        Glyph::BrushBlue,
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
            Glyph::BrushGreen => "Effects 2",
            Glyph::BrushBlue => "Effects 3",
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
            Glyph::BrushGreen => (&BRUSH_GREEN, false),
            Glyph::BrushBlue => (&BRUSH_BLUE, false),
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
        b'#' => theme::GLYPH_INK,
        b'b' => theme::GLYPH_BLUE,
        b'l' => theme::GLYPH_BLUE_LIGHT,
        b'g' => theme::SHARE,
        b'r' => theme::GLYPH_RED,
        b'y' => theme::GLYPH_YELLOW,
        b'w' => theme::ON_ACCENT,
        b'o' => theme::GLYPH_FOLDER_FRONT,
        b'e' => theme::GLYPH_FOLDER_BACK,
        b'd' => theme::GLYPH_FOLDER_EDGE,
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

const BRUSH_GREEN: Mask = [
    "..............##",
    ".............###",
    "............###.",
    "...........###..",
    "..........###...",
    "############....",
    "#gggggggll#.....",
    "#ggggg##lg#.....",
    "#gggg###gg#.....",
    "#ggww##gwg#.....",
    "#gwggwgwgw#.....",
    "#wggggwggg#.....",
    "#ggggggggg#.....",
    "###########.....",
    "................",
    "................",
];

const BRUSH_BLUE: Mask = [
    "..............##",
    ".............###",
    "............###.",
    "...........###..",
    "..........###...",
    "############....",
    "#bbbbbbbll#.....",
    "#bbbbb##lb#.....",
    "#bbbb###bb#.....",
    "#bbww##bwb#.....",
    "#bwbbwbwbw#.....",
    "#wbbbbwbbb#.....",
    "#bbbbbbbbb#.....",
    "###########.....",
    "................",
    "................",
];

#[cfg(test)]
mod tests {
    use super::*;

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
