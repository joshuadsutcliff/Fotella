//! The theme tokens: one value per drawn colour, in four presets.
//!
//! Classic Light is the legacy app 3.9's palette, sampled from the captures
//! rather than described. Every Classic Light value below names the capture and
//! the pixel (or box) it was read from, in the capture's own 2560x1440 pixel
//! coordinates, so it can be audited by sampling the same place again. The
//! captures are in the vault at the reverse-engineering dossier in the vault. A
//! box gives the most common colour inside it for fills, the darkest for text.
//! Dark, Pro 18 percent grey and OLED Black are fotella's own; the provenance
//! comments do not apply to them.
//!
//! Three Classic Light values are not the sampled ones, because the capture's
//! own pairing fails WCAG contrast badly (below 3:1, the floor even for large
//! text): [`Tokens::rail_selected`], [`Tokens::tray_label`] and
//! [`Tokens::disabled`]. Each says what was sampled and what it measures. Pairs
//! between 3:1 and 4.5:1 keep the legacy app's value; they are listed in the
//! round 9a report.
//!
//! Call sites read [`tokens()`], the active set. Switching presets replaces that
//! set in [`set_active`], the one place an overlay would be merged, so a read
//! never pays for it.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::RwLock;
use std::time::Duration;

use iced::widget::{button, container};
use iced::{Border, Color, Theme};

pub use fotella_core::{MotionChoice, ThemeChoice};
/// What the OS reports for its appearance. Named here so a crate without a
/// direct iced dependency can speak it.
pub use iced::theme::Mode as OsMode;

const fn hex(rgb: u32) -> Color {
    Color::from_rgb8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// Declares every token once: its documentation, its name (lower case, also
/// its future configuration key) and its value in Classic Light, Dark, Pro
/// grey and OLED Black. Whatever else must exist per token is one more item
/// emitted here.
macro_rules! tokens {
    ($($(#[$doc:meta])* $name:ident: $classic:expr, $dark:expr, $pro:expr, $oled:expr;)*) => {
        /// One colour for every drawn role. Read the active set with [`tokens()`].
        #[derive(Debug, Clone, Copy, PartialEq)]
        pub struct Tokens {
            $($(#[$doc])* pub $name: Color,)*
        }

        const CLASSIC_LIGHT: Tokens = Tokens { $($name: $classic,)* };
        const DARK: Tokens = Tokens { $($name: $dark,)* };
        const PRO_GREY: Tokens = Tokens { $($name: $pro,)* };
        const OLED_BLACK: Tokens = Tokens { $($name: $oled,)* };

        /// Every token's name, in declaration order.
        pub const TOKEN_NAMES: &[&str] = &[$(stringify!($name),)*];
    };
}

tokens! {
    // The menu bar and the toolbar, `library-full.png`.

    /// The menu bar: column x=1280, rows 62 to 81.
    menu_bar: hex(0xffffff), hex(0x2b2b2b), hex(0x8c8c8c), hex(0x000000);
    /// Menu titles and every primary label: darkest in box (6,67)-(22,78).
    ink: hex(0x000000), hex(0xf2f2f2), hex(0x0a0a0a), hex(0xffffff);
    /// The toolbar band: column x=1280, rows 81 to 88 and 112 to 118. Also the
    /// Edit screen's sidebar, `edit-basic-fixes.png` box (20,450)-(260,1100).
    toolbar: hex(0xe8e8e8), hex(0x262626), hex(0x868686), hex(0x000000);
    /// The line under the toolbar: (1280,119). Also the rail's right edge, (243,600).
    rule: hex(0xbababa), hex(0x4a4a4a), hex(0x505050), hex(0x3a3a3a);
    /// The softer line above it: (1280,118).
    rule_soft: hex(0xd7d7d7), hex(0x3a3a3a), hex(0x6a6a6a), hex(0x262626);
    /// The search field's fill and border: (1280,109) and (1280,111).
    field: hex(0xffffff), hex(0x1e1e1e), hex(0x999999), hex(0x0c0c0c);
    field_border: hex(0x7f9db9), hex(0x5a7a9a), hex(0x2f4a66), hex(0x4f7298);

    // The folder rail, `library-full.png`.

    /// The rail below its rows: column x=128, rows 450 to 1335.
    rail: hex(0xe8e8e8), hex(0x222222), hex(0x808080), hex(0x000000);
    /// A folder row: column x=128, rows 173 to 214.
    rail_row: hex(0xf3f3f3), hex(0x2a2a2a), hex(0x8a8a8a), hex(0x0a0a0a);
    /// The `Folders (14)` header, two tones of its bevel: box (28,124)-(96,136).
    rail_header: hex(0xeceef2), hex(0x303236), hex(0x8e9094), hex(0x141414);
    rail_header_shade: hex(0xdfe1e5), hex(0x3a3c40), hex(0x7a7c80), hex(0x262626);
    /// Folder row and header text: darkest in box (42,168)-(211,180).
    rail_text: hex(0x4d4d4d), hex(0xd0d0d0), hex(0x101010), hex(0xe0e0e0);
    /// The selected folder row. Sampled #97a0a5 at (128,145); white on it is
    /// 2.66:1. Darkened in the same grey-blue to #66717a, 4.99:1.
    rail_selected: hex(0x66717a), hex(0x3f5f7a), hex(0x2b2f33), hex(0x1f4466);
    /// The selected row's text: box (42,146)-(190,158).
    rail_selected_text: hex(0xffffff), hex(0xffffff), hex(0xffffff), hex(0xffffff);

    // The thumbnail canvas, `library-full.png` column x=1280.

    /// A folder section's body: rows 624 to 804.
    canvas: hex(0xe2e2e2), hex(0x1e1e1e), hex(0x808080), hex(0x000000);
    /// A folder section's header band: rows 538 to 624.
    header_band: hex(0xeaeaea), hex(0x262626), hex(0x888888), hex(0x000000);
    /// The selected folder's header band and body: rows 120 to 206, 207 to 538.
    active_header: hex(0xf8f8f8), hex(0x303030), hex(0x909090), hex(0x141414);
    active_body: hex(0xf2f2f2), hex(0x282828), hex(0x8a8a8a), hex(0x0a0a0a);
    /// The folder title, a warm brown: darkest in box (294,129)-(461,146).
    title: hex(0x634b45), hex(0xe3cdb8), hex(0x1f1410), hex(0xf0d9c2);
    /// The folder date: darkest in box (294,148)-(356,159).
    date: hex(0x161616), hex(0xe0e0e0), hex(0x0c0c0c), hex(0xe6e6e6);
    /// `Add a description`: darkest in box (268,218)-(362,228).
    prompt: hex(0x3d3d3d), hex(0xc8c8c8), hex(0x121212), hex(0xd0d0d0);
    /// `Sync to Web`, and every faint secondary label: box (2479,128)-(2534,137).
    faint: hex(0x808080), hex(0x9a9a9a), hex(0x2e2e2e), hex(0x9a9a9a);
    /// The folder icon's edge and fill: box (256,128)-(288,154).
    folder_edge: hex(0xbaa088), hex(0xa89078), hex(0x4a3a2a), hex(0xa89078);
    folder_fill: hex(0xfff9e3), hex(0xc9b88a), hex(0xd6cdb0), hex(0xc9b88a);
    /// The selected thumbnail's outline, two pixels, then one white: column
    /// x=2419, rows 378 to 380.
    selection: hex(0x009eff), hex(0x3daaff), hex(0x00224d), hex(0x3daaff);
    selection_inner: hex(0xffffff), hex(0xffffff), hex(0xffffff), hex(0xffffff);
    /// The Straighten panel's level grid over the photo, translucent where drawn.
    straighten_grid: hex(0xffffff), hex(0xffffff), hex(0xffffff), hex(0xffffff);
    /// Drawn on the photo itself, whatever surrounds it: the crop tool's shade
    /// and the edge of its grips. Black in every preset, since a preset changes
    /// the app's surfaces and not what darkens a photo. Added with the presets;
    /// these sites read the primary ink before, which is black only in Classic
    /// Light.
    photo_ink: hex(0x000000), hex(0x000000), hex(0x000000), hex(0x000000);
    /// A hovered menu item. Not in any capture; the selection blue would be
    /// the natural fill, but white on #009eff is 2.86:1, so it is darkened in
    /// the same hue to #0073c4, 4.94:1.
    menu_hover: hex(0x0073c4), hex(0x1a6fb0), hex(0x1f4f80), hex(0x005a9e);

    // The status bar, `library-full.png`.

    /// The facts strip: column x=128, rows 1336 to 1351.
    strip: hex(0x568fb7), hex(0x2f5673), hex(0x2f4a5f), hex(0x1a3a55);
    /// Its text: box (1100,1338)-(1203,1348), sampled #fcfdfe.
    strip_text: hex(0xffffff), hex(0xffffff), hex(0xffffff), hex(0xffffff);
    /// The selection tray, left: column x=128, rows 1357 to 1434.
    tray: hex(0xf8f8f8), hex(0x262626), hex(0x888888), hex(0x000000);
    /// The action half of the tray: column x=1280, rows 1353 to 1385.
    tray_actions: hex(0xeaeaea), hex(0x2e2e2e), hex(0x8c8c8c), hex(0x0c0c0c);
    /// The word `Selection`. Sampled #c3c3c3 in box (435,1390)-(484,1400); on
    /// the tray that is 1.66:1. Darkened to #707070, 4.66:1.
    tray_label: hex(0x707070), hex(0xb0b0b0), hex(0x101010), hex(0xb8b8b8);
    /// The labels under Email, Print and Export: box (1089,1417)-(1114,1427).
    button_label: hex(0x5d5d5d), hex(0xc0c0c0), hex(0x101010), hex(0xc8c8c8);
    /// The Share button: box (935,1398)-(1069,1428).
    share: hex(0x3b8f00), hex(0x358a00), hex(0x1f5a00), hex(0x2f7a00);

    // The Edit screen, `edit-basic-fixes.png`.

    /// The stage behind the photo: box (320,200)-(700,600).
    stage: hex(0x808080), hex(0x303030), hex(0x808080), hex(0x000000);
    /// An unselected sidebar tab: box (85,125)-(140,145).
    tab_off: hex(0xcac5bc), hex(0x3a3834), hex(0x7c7c7c), hex(0x1a1a1a);
    /// Tool names under the tiles: darkest in box (40,205)-(75,215).
    tool_text: hex(0x2f2f2f), hex(0xe0e0e0), hex(0x0c0c0c), hex(0xe6e6e6);
    /// The camera information text: box (32,1265)-(140,1282).
    hist_text: hex(0x777777), hex(0xa8a8a8), hex(0x262626), hex(0xa8a8a8);
    /// The caption field: box (1300,1316)-(1500,1332).
    caption_field: hex(0xf5f5f5), hex(0x2a2a2a), hex(0x949494), hex(0x101010);
    /// Disabled text. Sampled #b9b9b9 on Undo in box (20,415)-(120,430); on the
    /// sidebar that is 1.60:1, which the disabled Undo can afford in the legacy app
    /// because nothing explains it. Here every disabled control carries a
    /// reason on hover that is worth finding, so it is darkened to #8c8c8c,
    /// 2.74:1 on the sidebar, still plainly off.
    disabled: hex(0x8c8c8c), hex(0x808080), hex(0x3f3f3f), hex(0x7a7a7a);

    /// A placeholder cell while its thumbnail decodes: between the canvas and
    /// the rule, not sampled (the legacy app draws nothing).
    placeholder: hex(0xd0d0d0), hex(0x3a3a3a), hex(0x777777), hex(0x1a1a1a);
    /// A cell whose thumbnail failed: not in any capture.
    failed: hex(0xd9b3b3), hex(0x5a3535), hex(0xc08080), hex(0x4a2828);
    /// The STRIP badge: not in any capture; fotella's own mark.
    strip_badge: hex(0xc62828), hex(0xc62828), hex(0x7a0f0f), hex(0xc62828);
    /// A held photo's frame in the tray: the Share green.
    held: hex(0x3b8f00), hex(0x358a00), hex(0x1f5a00), hex(0x2f7a00);

    // Overlays, buttons and marks that are fotella's own.

    /// The modal scrim over the whole window: not in any capture; fotella's own.
    scrim: Color::from_rgba(0.0, 0.0, 0.0, 0.35), Color::from_rgba(0.0, 0.0, 0.0, 0.6), Color::from_rgba(0.0, 0.0, 0.0, 0.45), Color::from_rgba(0.0, 0.0, 0.0, 0.7);
    /// The settings panel's warning text, a dark amber that reads on the popup's
    /// white: not in any capture; fotella's own.
    warn: Color::from_rgb(0.62, 0.32, 0.0), hex(0xffb74d), hex(0x3a1c00), hex(0xffb74d);
    /// The palette's warning hue: not in any capture; fotella's own.
    warning: hex(0xf2c230), hex(0xf2c230), hex(0xf2c230), hex(0xf2c230);
    /// The facts strip's right-hand notes, a paler blue-white than its facts.
    /// Not in any capture; fotella's own. Was #e4eef6, 2.96:1 on [`Tokens::strip`];
    /// lightened in the same hue to #eaf3fa.
    strip_notes: hex(0xeaf3fa), hex(0xd6e4ef), hex(0xdfe9f2), hex(0xd6e4ef);
    /// Text and glyphs on a saturated fill (Share, a hovered menu item, the
    /// STRIP badge): not in any capture; fotella's own.
    on_accent: hex(0xffffff), hex(0xffffff), hex(0xffffff), hex(0xffffff);
    /// Text on the Edit stage. Not in any capture; fotella's own. White on
    /// [`Tokens::stage`] is 3.95:1, so it is dark ink instead.
    stage_text: hex(0x101010), hex(0xf0f0f0), hex(0x101010), hex(0xf0f0f0);
    /// The histogram's red channel: not in any capture; fotella's own.
    hist_red: Color::from_rgba(0.9, 0.3, 0.3, 0.6), Color::from_rgba(0.9, 0.3, 0.3, 0.6), Color::from_rgba(0.9, 0.3, 0.3, 0.6), Color::from_rgba(0.9, 0.3, 0.3, 0.6);
    /// The histogram's green channel: not in any capture; fotella's own.
    hist_green: Color::from_rgba(0.3, 0.75, 0.3, 0.6), Color::from_rgba(0.3, 0.75, 0.3, 0.6), Color::from_rgba(0.3, 0.75, 0.3, 0.6), Color::from_rgba(0.3, 0.75, 0.3, 0.6);
    /// The histogram's blue channel: not in any capture; fotella's own.
    hist_blue: Color::from_rgba(0.35, 0.5, 1.0, 0.6), Color::from_rgba(0.35, 0.5, 1.0, 0.6), Color::from_rgba(0.35, 0.5, 1.0, 0.6), Color::from_rgba(0.35, 0.5, 1.0, 0.6);
    /// A hovered flat tool button: not in any capture; fotella's own.
    tool_hover: hex(0xf6f6f6), hex(0x3a3a3a), hex(0x949494), hex(0x262626);
    /// A pressed button: not in any capture; fotella's own.
    pressed: hex(0xdadada), hex(0x1a1a1a), hex(0x7a7a7a), hex(0x0f0f0f);
    /// A hovered raised button or rail row: not in any capture; fotella's own.
    raised_hover: hex(0xfafafa), hex(0x444444), hex(0x9c9c9c), hex(0x333333);
    /// A raised button at rest: not in any capture; fotella's own.
    raised: hex(0xf0f0f0), hex(0x363636), hex(0x929292), hex(0x1f1f1f);
    /// A tool button shown as on: not in any capture; fotella's own.
    tool_on: hex(0xd4dde6), hex(0x3b5166), hex(0x9fb0c0), hex(0x274056);
    /// The Share button hovered: not in any capture; fotella's own.
    share_hover: hex(0x46a300), hex(0x42a000), hex(0x277000), hex(0x358a00);
    /// The Share button disabled: not in any capture; fotella's own.
    share_disabled: hex(0x7fb35a), hex(0x3d5a2a), hex(0x4f6f3f), hex(0x2f4a1f);
    /// The Share button's edge: not in any capture; fotella's own.
    share_edge: hex(0x2d6e00), hex(0x256000), hex(0x123a00), hex(0x1f5200);

    // The icon masks in `icons.rs`: pixel art drawn by fotella, not sampled.

    /// Glyph ink: not in any capture; fotella's own.
    glyph_ink: hex(0x3c3c3c), hex(0xe0e0e0), hex(0x101010), hex(0xe6e6e6);
    /// Glyph blue: not in any capture; fotella's own.
    glyph_blue: hex(0x2f6fb5), hex(0x6aa9e6), hex(0x0a3a78), hex(0x6aa9e6);
    /// Glyph light blue: not in any capture; fotella's own.
    glyph_blue_light: hex(0x9cc3e6), hex(0x9cc3e6), hex(0xc8e0f4), hex(0x9cc3e6);
    /// Glyph red: not in any capture; fotella's own.
    glyph_red: hex(0xd22b2b), hex(0xff6b6b), hex(0x6e0000), hex(0xff6b6b);
    /// Glyph star yellow: not in any capture; fotella's own.
    glyph_yellow: hex(0xf2c230), hex(0xf2c230), hex(0xffe066), hex(0xf2c230);
    // The open-folder icon on every rail row, `library-left-panel.png`: the
    // most common saturated colours in box (18,60)-(32,329), the icon column.
    // The header's large folder ([`Tokens::folder_edge`], [`Tokens::folder_fill`]) is paler.

    /// The folder glyph's front: #f9dca1.
    glyph_folder_front: hex(0xf9dca1), hex(0xf9dca1), hex(0xffe9b8), hex(0xf9dca1);
    /// The folder glyph's back tab: #e9c98c.
    glyph_folder_back: hex(0xe9c98c), hex(0xe9c98c), hex(0xf0d090), hex(0xe9c98c);
    /// The folder glyph's edge, a muted brown: #ab8981.
    glyph_folder_edge: hex(0xab8981), hex(0xab8981), hex(0x4a3a2a), hex(0xab8981);
}

/// A built-in palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    ClassicLight,
    Dark,
    ProGrey,
    OledBlack,
}

impl Preset {
    pub const ALL: [Preset; 4] = [
        Preset::ClassicLight,
        Preset::Dark,
        Preset::ProGrey,
        Preset::OledBlack,
    ];

    /// This preset's values, independent of which one is active.
    pub const fn tokens(self) -> Tokens {
        match self {
            Preset::ClassicLight => CLASSIC_LIGHT,
            Preset::Dark => DARK,
            Preset::ProGrey => PRO_GREY,
            Preset::OledBlack => OLED_BLACK,
        }
    }

    /// The name the toolkit theme carries.
    pub const fn name(self) -> &'static str {
        match self {
            Preset::ClassicLight => "Classic Light",
            Preset::Dark => "Dark",
            Preset::ProGrey => "Pro 18 percent grey",
            Preset::OledBlack => "OLED Black",
        }
    }
}

static ACTIVE: RwLock<Tokens> = RwLock::new(CLASSIC_LIGHT);

/// The active tokens. Never panics: a poisoned lock still holds a whole set,
/// because the only write replaces it in one assignment.
pub fn tokens() -> Tokens {
    *ACTIVE.read().unwrap_or_else(|e| e.into_inner())
}

/// Make `preset` the active set. The one place the active set is written.
pub fn set_active(preset: Preset) {
    *ACTIVE.write().unwrap_or_else(|e| e.into_inner()) = preset.tokens();
}

/// The preset a choice shows under the OS's appearance: Auto follows the OS,
/// an unknown appearance reads as light, an explicit choice ignores the OS.
pub fn resolve(choice: ThemeChoice, os: OsMode) -> Preset {
    match (choice, os) {
        (ThemeChoice::Auto, OsMode::Dark) => Preset::Dark,
        (ThemeChoice::Auto, OsMode::Light | OsMode::None) => Preset::ClassicLight,
        (ThemeChoice::ClassicLight, _) => Preset::ClassicLight,
        (ThemeChoice::Dark, _) => Preset::Dark,
        (ThemeChoice::Pro, _) => Preset::ProGrey,
        (ThemeChoice::Oled, _) => Preset::OledBlack,
    }
}

/// The stored motion choice: 0 Auto, 1 On, 2 Off.
static MOTION: AtomicU8 = AtomicU8::new(0);

/// Record the motion choice [`reduced_motion`] answers from.
pub fn set_motion(choice: MotionChoice) {
    let v = match choice {
        MotionChoice::Auto => 0,
        MotionChoice::On => 1,
        MotionChoice::Off => 2,
    };
    MOTION.store(v, Ordering::Relaxed);
}

/// Whether motion is reduced under `choice`, given what the OS asks for.
pub fn resolve_motion(choice: MotionChoice, os_prefers_reduced: bool) -> bool {
    match choice {
        MotionChoice::Auto => os_prefers_reduced,
        MotionChoice::On => true,
        MotionChoice::Off => false,
    }
}

/// Whether animations should be skipped now. Auto asks the OS on each call, so
/// it follows a change to the system setting without a notification.
pub fn reduced_motion() -> bool {
    match MOTION.load(Ordering::Relaxed) {
        1 => resolve_motion(MotionChoice::On, false),
        2 => resolve_motion(MotionChoice::Off, false),
        _ => resolve_motion(MotionChoice::Auto, os_prefers_reduced_motion()),
    }
}

/// An animation's length: `full`, or zero when motion is reduced.
pub fn motion(full: Duration) -> Duration {
    if reduced_motion() {
        Duration::ZERO
    } else {
        full
    }
}

#[cfg(target_os = "macos")]
#[link(name = "AppKit", kind = "framework")]
extern "C" {}

/// NSWorkspace's Reduce Motion accessibility setting.
#[cfg(target_os = "macos")]
fn os_prefers_reduced_motion() -> bool {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};
    let Some(class) = AnyClass::get(c"NSWorkspace") else {
        return false;
    };
    // SAFETY: both selectors are NSWorkspace's documented API; the shared
    // workspace is an unowned singleton and the getter returns a BOOL.
    unsafe {
        let workspace: *mut AnyObject = msg_send![class, sharedWorkspace];
        if workspace.is_null() {
            return false;
        }
        msg_send![workspace, accessibilityDisplayShouldReduceMotion]
    }
}

/// No probe on this platform yet: the setting's On and Off still apply.
#[cfg(not(target_os = "macos"))]
fn os_prefers_reduced_motion() -> bool {
    false
}

/// Apply what a settings file chose, as the app starts. A write happens only
/// when the result differs from the process's initial state (Classic Light,
/// Auto motion), so building a gallery with the defaults leaves the globals
/// alone. An Auto theme is applied when the OS's answer arrives.
pub fn apply_saved(theme: ThemeChoice, motion: MotionChoice) {
    let preset = resolve(theme, OsMode::None);
    if preset != Preset::ClassicLight {
        set_active(preset);
    }
    if motion != MotionChoice::Auto {
        set_motion(motion);
    }
}

/// A swatch built from data (an 8-bit sampled colour), not from the palette.
pub fn swatch(c: [u8; 3]) -> Color {
    Color::from_rgb8(c[0], c[1], c[2])
}

/// WCAG 2 contrast ratio between two colours, 1 to 21.
pub fn contrast(a: Color, b: Color) -> f32 {
    fn lum(c: Color) -> f32 {
        let f = |v: f32| {
            if v <= 0.040_45 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b)
    }
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// The iced theme for `preset`, so the stock widgets (text inputs, sliders,
/// scrollbars, tooltips) follow the palette without restyling each.
pub fn iced_theme(preset: Preset) -> Theme {
    let t = preset.tokens();
    Theme::custom(
        preset.name(),
        iced::theme::Palette {
            background: t.toolbar,
            text: t.ink,
            primary: t.selection,
            success: t.share,
            warning: t.warning,
            danger: t.strip_badge,
        },
    )
}

/// A band of solid colour.
pub fn fill(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style::default().background(color)
}

fn popup_with(t: Tokens) -> container::Style {
    container::Style::default()
        .background(t.menu_bar)
        .color(t.ink)
        .border(Border {
            color: t.rule,
            width: 1.0,
            radius: 2.0.into(),
        })
}

/// A tooltip or popup box: the menu's fill, one rule line.
pub fn popup(_: &Theme) -> container::Style {
    popup_with(tokens())
}

fn tool_with(t: Tokens, status: button::Status) -> button::Style {
    let raised = |bg: Color| button::Style {
        background: Some(bg.into()),
        text_color: t.ink,
        border: Border {
            color: t.rule,
            width: 1.0,
            radius: 3.0.into(),
        },
        ..button::Style::default()
    };
    match status {
        button::Status::Hovered => raised(t.tool_hover),
        button::Status::Pressed => raised(t.pressed),
        button::Status::Active => button::Style {
            text_color: t.ink,
            ..button::Style::default()
        },
        button::Status::Disabled => button::Style {
            text_color: t.disabled,
            ..button::Style::default()
        },
    }
}

/// the legacy app's flat tool button: no fill until hovered, then a light raised
/// box. Disabled ones keep the flat look; their content is dimmed by the
/// caller, since a button cannot dim an icon it does not draw.
pub fn tool(_: &Theme, status: button::Status) -> button::Style {
    tool_with(tokens(), status)
}

fn tool_on_with(t: Tokens) -> button::Style {
    button::Style {
        background: Some(t.tool_on.into()),
        text_color: t.ink,
        border: Border {
            color: t.field_border,
            width: 1.0,
            radius: 3.0.into(),
        },
        ..button::Style::default()
    }
}

/// A tool button shown as on: the flat view toggle, the open menu title.
pub fn tool_on(_: &Theme, _: button::Status) -> button::Style {
    tool_on_with(tokens())
}

fn menu_item_with(t: Tokens, status: button::Status) -> button::Style {
    match status {
        button::Status::Hovered | button::Status::Pressed => button::Style {
            background: Some(t.menu_hover.into()),
            text_color: t.on_accent,
            ..button::Style::default()
        },
        button::Status::Disabled => button::Style {
            text_color: t.disabled,
            ..button::Style::default()
        },
        button::Status::Active => button::Style {
            text_color: t.ink,
            ..button::Style::default()
        },
    }
}

/// A menu item: flat, the selection blue under the pointer.
pub fn menu_item(_: &Theme, status: button::Status) -> button::Style {
    menu_item_with(tokens(), status)
}

fn rail_row_with(t: Tokens, selected: bool, status: button::Status) -> button::Style {
    let background = match (selected, status) {
        (true, _) => t.rail_selected,
        (false, button::Status::Hovered) => t.raised_hover,
        (false, _) => t.rail_row,
    };
    button::Style {
        background: Some(background.into()),
        text_color: if selected {
            t.rail_selected_text
        } else {
            t.rail_text
        },
        ..button::Style::default()
    }
}

/// A folder row in the rail, selected or not.
pub fn rail_row(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| rail_row_with(tokens(), selected, status)
}

fn share_with(t: Tokens, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered => t.share_hover,
        button::Status::Disabled => t.share_disabled,
        _ => t.share,
    };
    button::Style {
        background: Some(bg.into()),
        text_color: t.on_accent,
        border: Border {
            color: t.share_edge,
            width: 1.0,
            radius: 2.0.into(),
        },
        ..button::Style::default()
    }
}

/// The green Share button, and the Edit screen's green Play.
pub fn share(_: &Theme, status: button::Status) -> button::Style {
    share_with(tokens(), status)
}

fn raised_with(t: Tokens, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered => t.raised_hover,
        button::Status::Pressed => t.pressed,
        _ => t.raised,
    };
    button::Style {
        background: Some(bg.into()),
        text_color: if status == button::Status::Disabled {
            t.disabled
        } else {
            t.ink
        },
        border: Border {
            color: t.rule,
            width: 1.0,
            radius: 3.0.into(),
        },
        ..button::Style::default()
    }
}

/// A raised box button: Back to Library, Undo, Redo, the sidebar tabs.
pub fn raised(_: &Theme, status: button::Status) -> button::Style {
    raised_with(tokens(), status)
}

fn tab_with(t: Tokens, selected: bool, status: button::Status) -> button::Style {
    button::Style {
        background: Some(if selected { t.toolbar } else { t.tab_off }.into()),
        text_color: if status == button::Status::Disabled {
            t.disabled
        } else {
            t.ink
        },
        border: Border {
            color: t.rule,
            width: 1.0,
            radius: 2.0.into(),
        },
        ..button::Style::default()
    }
}

/// A sidebar tab: the selected one merges into the sidebar, the rest are
/// the legacy app's warm grey.
pub fn tab(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| tab_with(tokens(), selected, status)
}

/// Serialises the tests that change the process's active tokens or motion.
#[cfg(test)]
pub(crate) fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn floors(pairs: &[(&str, Color, Color, f32)], preset: Preset) {
        for &(name, fg, bg, floor) in pairs {
            let c = contrast(fg, bg);
            assert!(c >= floor, "{preset:?} {name}: {c:.2} < {floor}");
        }
    }

    /// The pairs the shell actually draws, with the floor each must meet:
    /// 4.5 for body text, 3 where the legacy app's own value was kept as large or
    /// bold text, and the disabled floor where a reason sits on hover.
    #[test]
    fn drawn_text_pairs_meet_their_floor() {
        for preset in Preset::ALL {
            let t = preset.tokens();
            floors(
                &[
                    ("menu", t.ink, t.menu_bar, 4.5),
                    ("rail", t.rail_text, t.rail_row, 4.5),
                    ("rail selected", t.rail_selected_text, t.rail_selected, 4.5),
                    ("title", t.title, t.active_header, 4.5),
                    ("title, other folders", t.title, t.header_band, 4.5),
                    ("prompt", t.prompt, t.active_body, 4.5),
                    ("tray label", t.tray_label, t.tray, 4.5),
                    ("button label", t.button_label, t.tray_actions, 4.5),
                    ("tool", t.tool_text, t.toolbar, 4.5),
                    ("strip, kept", t.strip_text, t.strip, 3.0),
                    ("share, kept", t.on_accent, t.share, 3.0),
                    ("camera info, kept", t.hist_text, t.toolbar, 3.0),
                    ("faint, kept", t.faint, t.active_header, 3.0),
                    ("disabled", t.disabled, t.toolbar, 2.5),
                ],
                preset,
            );
        }
    }

    /// The pairs added when every literal moved here, and the 3.0 floor for
    /// the ones that are large or bold.
    #[test]
    fn swept_text_pairs_meet_their_floor() {
        for preset in Preset::ALL {
            let t = preset.tokens();
            floors(
                &[
                    ("menu item hover", t.on_accent, t.menu_hover, 4.5),
                    ("warning", t.warn, t.menu_bar, 4.5),
                    ("stage", t.stage_text, t.stage, 4.5),
                    ("strip badge", t.on_accent, t.strip_badge, 4.5),
                    ("strip notes, kept", t.strip_notes, t.strip, 3.0),
                ],
                preset,
            );
        }
    }

    /// Further text pairs the call sites draw, found when the presets were
    /// added: ink on every button face, and the secondary text on each surface
    /// it lands on. Floors are the body and kept floors above.
    #[test]
    fn call_site_text_pairs_meet_their_floor() {
        for preset in Preset::ALL {
            let t = preset.tokens();
            floors(
                &[
                    ("raised", t.ink, t.raised, 4.5),
                    ("raised hover", t.ink, t.raised_hover, 4.5),
                    ("pressed", t.ink, t.pressed, 4.5),
                    ("tool hover", t.ink, t.tool_hover, 4.5),
                    ("tool on", t.ink, t.tool_on, 4.5),
                    ("tab", t.ink, t.tab_off, 4.5),
                    ("caption field", t.ink, t.caption_field, 4.5),
                    ("text field", t.ink, t.field, 4.5),
                    ("thumbnail caption", t.date, t.canvas, 4.5),
                    ("selected caption", t.date, t.active_body, 4.5),
                    ("selected row", t.rail_text, t.raised_hover, 4.5),
                    ("rail header", t.rail_text, t.rail_header, 4.5),
                    ("panel heading", t.title, t.menu_bar, 4.5),
                    ("panel small", t.hist_text, t.menu_bar, 3.0),
                    ("faint on a popup", t.faint, t.menu_bar, 3.0),
                    ("faint on the rail", t.faint, t.rail, 3.0),
                    ("faint on the toolbar", t.faint, t.toolbar, 3.0),
                    ("edit sidebar text", t.tool_text, t.toolbar, 4.5),
                    ("disabled on raised", t.disabled, t.raised, 2.5),
                    ("disabled on the rail", t.disabled, t.rail, 2.5),
                    ("disabled in a header", t.disabled, t.header_band, 2.5),
                    ("disabled on a tab", t.disabled, t.tab_off, 1.9),
                ],
                preset,
            );
        }
    }

    /// Marks that are not text must still show on what they are drawn on.
    /// These floors are set no higher than Classic Light's own values, which
    /// are the sampled palette and may not change: selection blue on the canvas
    /// measures 2.2 there, and a pale star or a placeholder measure little more
    /// than 1.
    #[test]
    fn marks_and_glyphs_show_on_their_backgrounds() {
        for preset in Preset::ALL {
            let t = preset.tokens();
            let mut pairs = vec![
                ("selection on canvas", t.selection, t.canvas, 2.0),
                ("selection on active", t.selection, t.active_body, 2.0),
                ("panel focus frame", t.selection, t.menu_bar, 2.0),
                ("placeholder", t.placeholder, t.canvas, 1.1),
                ("failed", t.failed, t.canvas, 1.2),
                ("rule on toolbar", t.rule, t.toolbar, 1.3),
                ("folder edge", t.folder_edge, t.active_header, 1.5),
                ("strip badge on canvas", t.strip_badge, t.canvas, 2.5),
                ("held frame", t.held, t.tray, 1.5),
            ];
            for bg in [t.toolbar, t.rail_row, t.raised] {
                pairs.extend([
                    ("glyph ink", t.glyph_ink, bg, 3.0),
                    ("glyph blue", t.glyph_blue, bg, 3.0),
                    ("glyph red", t.glyph_red, bg, 2.5),
                    ("glyph green", t.share, bg, 1.5),
                    ("glyph pale blue", t.glyph_blue_light, bg, 1.3),
                    ("glyph star", t.glyph_yellow, bg, 1.2),
                    ("glyph folder edge", t.glyph_folder_edge, bg, 1.5),
                ]);
            }
            floors(&pairs, preset);
        }
    }

    #[test]
    fn contrast_matches_the_wcag_reference_points() {
        let t = Preset::ClassicLight.tokens();
        assert!((contrast(t.ink, t.menu_bar) - 21.0).abs() < 0.01);
        assert!((contrast(t.strip, t.strip) - 1.0).abs() < 0.001);
        // The sampled values that were replaced really do fail badly.
        assert!(contrast(t.on_accent, hex(0x97a0a5)) < 3.0);
        assert!(contrast(hex(0xc3c3c3), t.tray) < 3.0);
    }

    /// Classic Light is the constants this file used to hold, value for value.
    #[test]
    fn classic_light_pins_the_former_constants() {
        let t = Preset::ClassicLight.tokens();
        let rgb = |v: u32| Color::from_rgb8((v >> 16) as u8, (v >> 8) as u8, v as u8);
        for (name, got, want) in [
            ("menu_bar", t.menu_bar, rgb(0xffffff)),
            ("ink", t.ink, rgb(0x000000)),
            ("toolbar", t.toolbar, rgb(0xe8e8e8)),
            ("rail_selected", t.rail_selected, rgb(0x66717a)),
            ("canvas", t.canvas, rgb(0xe2e2e2)),
            ("title", t.title, rgb(0x634b45)),
            ("selection", t.selection, rgb(0x009eff)),
            ("menu_hover", t.menu_hover, rgb(0x0073c4)),
            ("strip", t.strip, rgb(0x568fb7)),
            ("tray_label", t.tray_label, rgb(0x707070)),
            ("share", t.share, rgb(0x3b8f00)),
            ("held", t.held, rgb(0x3b8f00)),
            ("stage", t.stage, rgb(0x808080)),
            ("disabled", t.disabled, rgb(0x8c8c8c)),
            ("strip_notes", t.strip_notes, rgb(0xeaf3fa)),
            ("stage_text", t.stage_text, rgb(0x101010)),
            ("glyph_folder_edge", t.glyph_folder_edge, rgb(0xab8981)),
            ("scrim", t.scrim, Color::from_rgba(0.0, 0.0, 0.0, 0.35)),
            ("warn", t.warn, Color::from_rgb(0.62, 0.32, 0.0)),
            ("hist_red", t.hist_red, Color::from_rgba(0.9, 0.3, 0.3, 0.6)),
            (
                "hist_green",
                t.hist_green,
                Color::from_rgba(0.3, 0.75, 0.3, 0.6),
            ),
            (
                "hist_blue",
                t.hist_blue,
                Color::from_rgba(0.35, 0.5, 1.0, 0.6),
            ),
            ("photo_ink", t.photo_ink, t.ink),
        ] {
            assert_eq!(got, want, "{name}");
        }
    }

    /// The token names are the future configuration keys.
    #[test]
    fn token_names_are_unique_lower_case_and_complete() {
        assert_eq!(TOKEN_NAMES.len(), 71);
        let mut seen = std::collections::HashSet::new();
        for n in TOKEN_NAMES {
            assert!(seen.insert(*n), "{n} twice");
            assert!(
                n.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                "{n}"
            );
        }
        for key in ["scrim", "held", "share", "raised", "tool_on"] {
            assert!(seen.contains(key), "{key}");
        }
    }

    #[test]
    fn presets_keep_their_invariants() {
        let black = Color::from_rgb8(0, 0, 0);
        let oled = Preset::OledBlack.tokens();
        for (name, c) in [
            ("menu_bar", oled.menu_bar),
            ("toolbar", oled.toolbar),
            ("rail", oled.rail),
            ("canvas", oled.canvas),
            ("stage", oled.stage),
            ("tray", oled.tray),
        ] {
            assert_eq!(c, black, "OLED {name} is true black");
        }
        let pro = Preset::ProGrey.tokens();
        assert_eq!(pro.stage, Color::from_rgb8(0x80, 0x80, 0x80));
        assert_eq!(pro.canvas, Color::from_rgb8(0x80, 0x80, 0x80));
        for preset in Preset::ALL {
            let t = preset.tokens();
            assert_eq!(t.held, t.share, "{preset:?}: held is the Share green");
            assert_eq!(t.photo_ink, black, "{preset:?}");
            assert_eq!(t.selection_inner, Color::WHITE, "{preset:?}");
        }
        for (i, a) in Preset::ALL.iter().enumerate() {
            for b in &Preset::ALL[i + 1..] {
                assert_ne!(a.tokens(), b.tokens(), "{a:?} and {b:?}");
            }
        }
    }

    #[test]
    fn resolve_follows_the_os_only_for_auto() {
        use ThemeChoice as C;
        assert_eq!(resolve(C::Auto, OsMode::Dark), Preset::Dark);
        assert_eq!(resolve(C::Auto, OsMode::Light), Preset::ClassicLight);
        assert_eq!(resolve(C::Auto, OsMode::None), Preset::ClassicLight);
        for os in [OsMode::None, OsMode::Light, OsMode::Dark] {
            assert_eq!(resolve(C::ClassicLight, os), Preset::ClassicLight);
            assert_eq!(resolve(C::Dark, os), Preset::Dark);
            assert_eq!(resolve(C::Pro, os), Preset::ProGrey);
            assert_eq!(resolve(C::Oled, os), Preset::OledBlack);
        }
    }

    #[test]
    fn resolve_motion_honours_the_choice_then_the_os() {
        assert!(resolve_motion(MotionChoice::Auto, true));
        assert!(!resolve_motion(MotionChoice::Auto, false));
        for os in [true, false] {
            assert!(resolve_motion(MotionChoice::On, os));
            assert!(!resolve_motion(MotionChoice::Off, os));
        }
    }

    /// Each style function draws its preset's own tokens, and no two presets
    /// draw the same style.
    #[test]
    fn every_style_produces_its_presets_tokens() {
        use button::Status::{Active, Disabled, Hovered, Pressed};
        let bg = |s: button::Style| s.background;
        for preset in Preset::ALL {
            let t = preset.tokens();
            assert_eq!(bg(raised_with(t, Active)), Some(t.raised.into()));
            assert_eq!(raised_with(t, Pressed).border.color, t.rule);
            assert_eq!(raised_with(t, Disabled).text_color, t.disabled);
            assert_eq!(bg(share_with(t, Active)), Some(t.share.into()));
            assert_eq!(bg(share_with(t, Hovered)), Some(t.share_hover.into()));
            assert_eq!(share_with(t, Active).border.color, t.share_edge);
            assert_eq!(bg(tool_with(t, Hovered)), Some(t.tool_hover.into()));
            assert_eq!(tool_with(t, Active).text_color, t.ink);
            assert_eq!(bg(tool_on_with(t)), Some(t.tool_on.into()));
            assert_eq!(bg(menu_item_with(t, Hovered)), Some(t.menu_hover.into()));
            assert_eq!(menu_item_with(t, Active).text_color, t.ink);
            assert_eq!(bg(rail_row_with(t, false, Active)), Some(t.rail_row.into()));
            assert_eq!(
                bg(rail_row_with(t, true, Active)),
                Some(t.rail_selected.into())
            );
            assert_eq!(bg(tab_with(t, false, Active)), Some(t.tab_off.into()));
            assert_eq!(bg(tab_with(t, true, Active)), Some(t.toolbar.into()));
            let p = popup_with(t);
            assert_eq!(p.background, Some(t.menu_bar.into()));
            assert_eq!(p.text_color, Some(t.ink));
            assert_eq!(p.border.color, t.rule);

            let palette = iced_theme(preset).palette();
            assert_eq!(palette.background, t.toolbar);
            assert_eq!(palette.text, t.ink);
            assert_eq!(palette.primary, t.selection);
            assert_eq!(palette.success, t.share);
            assert_eq!(palette.danger, t.strip_badge);
            assert_eq!(iced_theme(preset).to_string(), preset.name());
        }
        for (i, a) in Preset::ALL.iter().enumerate() {
            for b in &Preset::ALL[i + 1..] {
                let (x, y) = (a.tokens(), b.tokens());
                let pair = format!("{a:?} and {b:?}");
                assert_ne!(raised_with(x, Active), raised_with(y, Active), "{pair}");
                assert_ne!(share_with(x, Active), share_with(y, Active), "{pair}");
                assert_ne!(tool_with(x, Hovered), tool_with(y, Hovered), "{pair}");
                assert_ne!(
                    menu_item_with(x, Hovered),
                    menu_item_with(y, Hovered),
                    "{pair}"
                );
                assert_ne!(
                    rail_row_with(x, false, Active),
                    rail_row_with(y, false, Active),
                    "{pair}"
                );
                assert_ne!(
                    tab_with(x, false, Active),
                    tab_with(y, false, Active),
                    "{pair}"
                );
                assert_ne!(popup_with(x), popup_with(y), "{pair}");
                assert_ne!(iced_theme(*a).palette(), iced_theme(*b).palette(), "{pair}");
            }
        }
    }

    /// The public style functions read the active set, which the pure tests
    /// above cannot show.
    #[test]
    fn the_public_styles_read_the_active_preset() {
        let _guard = test_lock();
        let any = Theme::Light;
        let active = button::Status::Active;
        for preset in Preset::ALL {
            set_active(preset);
            let t = preset.tokens();
            assert_eq!(tokens(), t);
            assert_eq!(raised(&any, active), raised_with(t, active));
            assert_eq!(share(&any, active), share_with(t, active));
            assert_eq!(tool(&any, active), tool_with(t, active));
            assert_eq!(tool_on(&any, active), tool_on_with(t));
            assert_eq!(menu_item(&any, active), menu_item_with(t, active));
            assert_eq!(rail_row(true)(&any, active), rail_row_with(t, true, active));
            assert_eq!(tab(false)(&any, active), tab_with(t, false, active));
            assert_eq!(popup(&any), popup_with(t));
        }
        set_active(Preset::ClassicLight);
    }

    /// A panic while the lock is held must not make a later read panic.
    #[test]
    fn a_poisoned_lock_still_reads() {
        let _guard = test_lock();
        let _ = std::thread::spawn(|| {
            let _w = ACTIVE.write().unwrap();
            panic!("poison the active tokens on purpose");
        })
        .join();
        assert!(ACTIVE.is_poisoned());
        assert_eq!(tokens(), Preset::ClassicLight.tokens());
        set_active(Preset::Dark);
        assert_eq!(tokens(), Preset::Dark.tokens());
        set_active(Preset::ClassicLight);
        ACTIVE.clear_poison();
    }

    #[test]
    fn motion_is_zero_when_reduced() {
        let _guard = test_lock();
        let full = Duration::from_millis(180);
        set_motion(MotionChoice::On);
        assert!(reduced_motion());
        assert_eq!(motion(full), Duration::ZERO);
        set_motion(MotionChoice::Off);
        assert!(!reduced_motion());
        assert_eq!(motion(full), full);
        // Auto asks the OS; its answer belongs to the machine, so only that it
        // answers consistently with `motion` is checked.
        set_motion(MotionChoice::Auto);
        let reduced = reduced_motion();
        assert_eq!(motion(full).is_zero(), reduced);
    }

    /// What may not appear outside this file, as written in source.
    const BANNED: &[&str] = &[
        "Color::from_rgb",
        "Color::from_rgba",
        "from_rgb8",
        "Color::WHITE",
        "Color::BLACK",
        "hex(0x",
        "Color {",
        "Color::new(",
        "color!(",
    ];

    fn offending(src: &str) -> Option<&'static str> {
        BANNED.iter().copied().find(|p| src.contains(p))
    }

    /// A reference to a former constant: `theme::` then an upper-case letter
    /// and one more upper-case letter, digit or underscore.
    fn former_constant(src: &str) -> Option<&str> {
        src.match_indices("theme::").find_map(|(i, m)| {
            let rest = &src[i + m.len()..];
            let mut b = rest.bytes();
            let first = b.next()?;
            let second = b.next()?;
            (first.is_ascii_uppercase()
                && (second.is_ascii_uppercase() || second.is_ascii_digit() || second == b'_'))
                .then(|| {
                    rest.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                        .next()
                        .unwrap_or(rest)
                })
        })
    }

    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    /// `theme.rs` is the only source of colour values in the app UI. The
    /// toolkit benchmark, `bench.rs`, is not the app and is left out.
    #[test]
    fn no_other_ui_file_holds_a_colour_literal() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        walk(&root, &mut files);
        let names: Vec<String> = files
            .iter()
            .map(|p| {
                p.strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        assert!(names.len() >= 20, "only {} files walked", names.len());
        for must in [
            "gallery/shell.rs",
            "print_view.rs",
            "collage_view.rs",
            "theme.rs",
            "bench.rs",
        ] {
            assert!(names.iter().any(|n| n == must), "{must} was not walked");
        }
        let mut scanned = 0;
        for (path, name) in files.iter().zip(&names) {
            if name == "theme.rs" || name == "bench.rs" {
                continue;
            }
            let src = std::fs::read_to_string(path).unwrap();
            scanned += 1;
            if let Some(pattern) = offending(&src) {
                panic!("{name} holds `{pattern}`");
            }
            if let Some(constant) = former_constant(&src) {
                panic!("{name} reads the former constant theme::{constant}");
            }
        }
        assert_eq!(scanned, names.len() - 2);
    }

    #[test]
    fn the_colour_scanner_catches_each_banned_pattern() {
        for line in [
            "let c = Color::from_rgb(0.1, 0.2, 0.3);",
            "let c = Color::from_rgba(0.1, 0.2, 0.3, 1.0);",
            "let c = iced::Color::from_rgb8(1, 2, 3);",
            "let c = Color::WHITE;",
            "let c = Color::BLACK;",
            "let c = hex(0x123456);",
            "let c = Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };",
            "let c = Color::new(0.0, 0.0, 0.0, 1.0);",
            "let c = color!(0x123456);",
        ] {
            assert!(offending(line).is_some(), "missed: {line}");
        }
        for pattern in BANNED {
            assert!(offending(pattern).is_some(), "{pattern}");
        }
        assert_eq!(offending("let c = theme::tokens().ink;"), None);
    }

    #[test]
    fn the_constant_scanner_catches_a_former_constant_only() {
        assert_eq!(former_constant("x.color(theme::INK);"), Some("INK"));
        assert_eq!(former_constant("theme::RAIL_ROW)"), Some("RAIL_ROW"));
        assert_eq!(former_constant("crate::theme::H2"), Some("H2"));
        assert_eq!(former_constant("use iced::theme::Mode;"), None);
        assert_eq!(former_constant("iced::theme::Palette {"), None);
        assert_eq!(former_constant("theme::tokens().ink"), None);
        assert_eq!(former_constant("theme::tool_on"), None);
        assert_eq!(former_constant("theme::"), None);
    }
}
