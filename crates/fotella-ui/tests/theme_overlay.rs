//! The overlay through the real write path. The overlay can be installed once
//! per process, so this is its own test binary with one test.

use fotella_ui::icons::{paint, Glyph};
use fotella_ui::theme::{self, OsMode, Preset, ThemeChoice, TOKEN_NAMES};
use iced::advanced::{image, renderer};
use iced::widget::button::Status;
use iced::{Background, Color, Rectangle, Theme, Transformation};

#[derive(Default)]
struct Recording(Vec<Color>);

impl renderer::Renderer for Recording {
    fn start_layer(&mut self, _: Rectangle) {}
    fn end_layer(&mut self) {}
    fn start_transformation(&mut self, _: Transformation) {}
    fn end_transformation(&mut self) {}
    fn reset(&mut self, _: Rectangle) {}
    fn fill_quad(&mut self, _: renderer::Quad, background: impl Into<Background>) {
        if let Background::Color(c) = background.into() {
            self.0.push(c);
        }
    }
    fn allocate_image(
        &mut self,
        _: &image::Handle,
        _: impl FnOnce(Result<image::Allocation, image::Error>) + Send + 'static,
    ) {
    }
}

#[test]
fn the_files_colours_reach_every_reader_and_survive_an_os_switch() {
    // Every token but `canvas`, which is left to show the preset still moving.
    let mut text = String::new();
    let mut want = Vec::new();
    for (i, name) in TOKEN_NAMES.iter().enumerate() {
        if *name != "canvas" {
            let rgb = [10 + i as u8, 200 - i as u8, (i * 3) as u8];
            text.push_str(&format!(
                "{name} = \"#{:02x}{:02x}{:02x}\"\n",
                rgb[0], rgb[1], rgb[2]
            ));
            want.push((*name, theme::swatch(rgb)));
        }
    }
    let overlay = theme::parse_overlay(&text).unwrap();
    assert!(theme::install_overlay(overlay));
    assert!(
        !theme::install_overlay(theme::Overlay::default()),
        "the first stays"
    );

    let any = Theme::Light;
    let colour_of = |name: &str| want.iter().find(|(n, _)| *n == name).unwrap().1;
    for (mode, preset) in [
        (OsMode::Light, Preset::ClassicLight),
        (OsMode::Dark, Preset::Dark),
        (OsMode::None, Preset::ClassicLight),
    ] {
        theme::set_active(theme::resolve(ThemeChoice::Auto, mode));
        let t = theme::tokens();
        for (name, colour) in &want {
            assert_eq!(t.get(name), Some(*colour), "{mode:?} {name}");
        }
        assert_eq!(
            t.canvas,
            preset.tokens().canvas,
            "{mode:?}: the preset moved"
        );

        let style = theme::raised(&any, Status::Active);
        assert_eq!(style.background, Some(colour_of("raised").into()));
        assert_eq!(style.text_color, colour_of("ink"));
        let style = theme::share(&any, Status::Hovered);
        assert_eq!(style.background, Some(colour_of("share_hover").into()));
        let style = theme::tab(false)(&any, Status::Active);
        assert_eq!(style.background, Some(colour_of("tab_off").into()));
        assert_eq!(
            theme::popup(&any).background,
            Some(colour_of("menu_bar").into())
        );

        let palette = theme::iced_theme(preset).palette();
        assert_eq!(palette.background, colour_of("toolbar"));
        assert_eq!(palette.text, colour_of("ink"));
        assert_eq!(palette.primary, colour_of("selection"));

        let mut r = Recording::default();
        let at = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 16.0,
            height: 16.0,
        };
        for g in Glyph::ALL {
            paint(&mut r, g, at, false);
        }
        assert!(r.0.contains(&colour_of("glyph_ink")));
        assert!(r.0.contains(&colour_of("glyph_blue")));
        assert!(!r.0.contains(&preset.tokens().glyph_ink), "{mode:?}");
    }
}
