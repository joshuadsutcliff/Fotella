//! Picasa 3.9's palette, sampled from the captures rather than described.
//!
//! Every value below names the capture and the pixel (or box) it was read
//! from, in the capture's own 2560x1440 pixel coordinates, so it can be
//! audited by sampling the same place again. The captures are in the vault at
//! `Areas/Work/Projects/PicasaRE/screenshots/`. A box gives the most common
//! colour inside it for fills, the darkest for text.
//!
//! Three values are not the sampled ones, because the capture's own pairing
//! fails WCAG contrast badly (below 3:1, the floor even for large text):
//! [`RAIL_SELECTED`], [`TRAY_LABEL`] and [`DISABLED`]. Each says what was
//! sampled and what it measures. Pairs between 3:1 and 4.5:1 keep Picasa's
//! value; they are listed in the round 9a report.

use iced::widget::{button, container};
use iced::{Border, Color, Theme};

const fn hex(rgb: u32) -> Color {
    Color::from_rgb8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

// The menu bar and the toolbar, `library-full.png`.

/// The menu bar: column x=1280, rows 62 to 81.
pub const MENU_BAR: Color = hex(0xffffff);
/// Menu titles and every primary label: darkest in box (6,67)-(22,78).
pub const INK: Color = hex(0x000000);
/// The toolbar band: column x=1280, rows 81 to 88 and 112 to 118. Also the
/// Edit screen's sidebar, `edit-basic-fixes.png` box (20,450)-(260,1100).
pub const TOOLBAR: Color = hex(0xe8e8e8);
/// The line under the toolbar: (1280,119). Also the rail's right edge, (243,600).
pub const RULE: Color = hex(0xbababa);
/// The softer line above it: (1280,118).
pub const RULE_SOFT: Color = hex(0xd7d7d7);
/// The search field's fill and border: (1280,109) and (1280,111).
pub const FIELD: Color = hex(0xffffff);
pub const FIELD_BORDER: Color = hex(0x7f9db9);

// The folder rail, `library-full.png`.

/// The rail below its rows: column x=128, rows 450 to 1335.
pub const RAIL: Color = hex(0xe8e8e8);
/// A folder row: column x=128, rows 173 to 214.
pub const RAIL_ROW: Color = hex(0xf3f3f3);
/// The `Folders (14)` header, two tones of its bevel: box (28,124)-(96,136).
pub const RAIL_HEADER: Color = hex(0xeceef2);
pub const RAIL_HEADER_SHADE: Color = hex(0xdfe1e5);
/// Folder row and header text: darkest in box (42,168)-(211,180).
pub const RAIL_TEXT: Color = hex(0x4d4d4d);
/// The selected folder row. Sampled #97a0a5 at (128,145); white on it is
/// 2.66:1. Darkened in the same grey-blue to #66717a, 4.99:1.
pub const RAIL_SELECTED: Color = hex(0x66717a);
/// The selected row's text: box (42,146)-(190,158).
pub const RAIL_SELECTED_TEXT: Color = hex(0xffffff);

// The thumbnail canvas, `library-full.png` column x=1280.

/// A folder section's body: rows 624 to 804.
pub const CANVAS: Color = hex(0xe2e2e2);
/// A folder section's header band: rows 538 to 624.
pub const HEADER_BAND: Color = hex(0xeaeaea);
/// The selected folder's header band and body: rows 120 to 206, 207 to 538.
pub const ACTIVE_HEADER: Color = hex(0xf8f8f8);
pub const ACTIVE_BODY: Color = hex(0xf2f2f2);
/// The folder title, a warm brown: darkest in box (294,129)-(461,146).
pub const TITLE: Color = hex(0x634b45);
/// The folder date: darkest in box (294,148)-(356,159).
pub const DATE: Color = hex(0x161616);
/// `Add a description`: darkest in box (268,218)-(362,228).
pub const PROMPT: Color = hex(0x3d3d3d);
/// `Sync to Web`, and every faint secondary label: box (2479,128)-(2534,137).
pub const FAINT: Color = hex(0x808080);
/// The folder icon's edge and fill: box (256,128)-(288,154).
pub const FOLDER_EDGE: Color = hex(0xbaa088);
pub const FOLDER_FILL: Color = hex(0xfff9e3);
/// The selected thumbnail's outline, two pixels, then one white: column
/// x=2419, rows 378 to 380.
pub const SELECTION: Color = hex(0x009eff);
pub const SELECTION_INNER: Color = hex(0xffffff);

// The status bar, `library-full.png`.

/// The facts strip: column x=128, rows 1336 to 1351.
pub const STRIP: Color = hex(0x568fb7);
/// Its text: box (1100,1338)-(1203,1348), sampled #fcfdfe.
pub const STRIP_TEXT: Color = hex(0xffffff);
/// The selection tray, left: column x=128, rows 1357 to 1434.
pub const TRAY: Color = hex(0xf8f8f8);
/// The action half of the tray: column x=1280, rows 1353 to 1385.
pub const TRAY_ACTIONS: Color = hex(0xeaeaea);
/// The word `Selection`. Sampled #c3c3c3 in box (435,1390)-(484,1400); on
/// the tray that is 1.66:1. Darkened to #707070, 4.66:1.
pub const TRAY_LABEL: Color = hex(0x707070);
/// The labels under Email, Print and Export: box (1089,1417)-(1114,1427).
pub const BUTTON_LABEL: Color = hex(0x5d5d5d);
/// The Share button: box (935,1398)-(1069,1428).
pub const SHARE: Color = hex(0x3b8f00);

// The Edit screen, `edit-basic-fixes.png`.

/// The stage behind the photo: box (320,200)-(700,600).
pub const STAGE: Color = hex(0x808080);
/// An unselected sidebar tab: box (85,125)-(140,145).
pub const TAB_OFF: Color = hex(0xcac5bc);
/// Tool names under the tiles: darkest in box (40,205)-(75,215).
pub const TOOL_TEXT: Color = hex(0x2f2f2f);
/// The camera information text: box (32,1265)-(140,1282).
pub const HIST_TEXT: Color = hex(0x777777);
/// The caption field: box (1300,1316)-(1500,1332).
pub const CAPTION_FIELD: Color = hex(0xf5f5f5);
/// Disabled text. Sampled #b9b9b9 on Undo in box (20,415)-(120,430); on the
/// sidebar that is 1.60:1, which the disabled Undo can afford in Picasa
/// because nothing explains it. Here every disabled control carries a
/// reason on hover that is worth finding, so it is darkened to #8c8c8c,
/// 2.74:1 on the sidebar, still plainly off.
pub const DISABLED: Color = hex(0x8c8c8c);

/// A placeholder cell while its thumbnail decodes: between the canvas and
/// the rule, not sampled (Picasa draws nothing).
pub const PLACEHOLDER: Color = hex(0xd0d0d0);
/// A cell whose thumbnail failed: not in any capture.
pub const FAILED: Color = hex(0xd9b3b3);
/// The STRIP badge: not in any capture; grainfold's own mark.
pub const STRIP_BADGE: Color = hex(0xc62828);
/// A held photo's frame in the tray: the Share green.
pub const HELD: Color = SHARE;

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

/// The iced theme: Picasa's palette, so the stock widgets (text inputs,
/// sliders, scrollbars, tooltips) come out pale grey without restyling each.
pub fn picasa() -> Theme {
    Theme::custom(
        "Picasa 3.9",
        iced::theme::Palette {
            background: TOOLBAR,
            text: INK,
            primary: SELECTION,
            success: SHARE,
            warning: hex(0xf2c230),
            danger: STRIP_BADGE,
        },
    )
}

/// A band of solid colour.
pub fn fill(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style::default().background(color)
}

/// A tooltip or popup box: white, one rule-grey line.
pub fn popup(_: &Theme) -> container::Style {
    container::Style::default()
        .background(MENU_BAR)
        .color(INK)
        .border(Border {
            color: RULE,
            width: 1.0,
            radius: 2.0.into(),
        })
}

/// Picasa's flat tool button: no fill until hovered, then a light raised
/// box. Disabled ones keep the flat look; their content is dimmed by the
/// caller, since a button cannot dim an icon it does not draw.
pub fn tool(_: &Theme, status: button::Status) -> button::Style {
    let raised = |bg: Color| button::Style {
        background: Some(bg.into()),
        text_color: INK,
        border: Border {
            color: RULE,
            width: 1.0,
            radius: 3.0.into(),
        },
        ..button::Style::default()
    };
    match status {
        button::Status::Hovered => raised(hex(0xf6f6f6)),
        button::Status::Pressed => raised(hex(0xdadada)),
        button::Status::Active => button::Style {
            text_color: INK,
            ..button::Style::default()
        },
        button::Status::Disabled => button::Style {
            text_color: DISABLED,
            ..button::Style::default()
        },
    }
}

/// A tool button shown as on: the flat view toggle, the open menu title.
pub fn tool_on(_: &Theme, _: button::Status) -> button::Style {
    button::Style {
        background: Some(hex(0xd4dde6).into()),
        text_color: INK,
        border: Border {
            color: FIELD_BORDER,
            width: 1.0,
            radius: 3.0.into(),
        },
        ..button::Style::default()
    }
}

/// A menu item: flat, the selection blue under the pointer.
pub fn menu_item(_: &Theme, status: button::Status) -> button::Style {
    match status {
        button::Status::Hovered | button::Status::Pressed => button::Style {
            background: Some(SELECTION.into()),
            text_color: hex(0xffffff),
            ..button::Style::default()
        },
        button::Status::Disabled => button::Style {
            text_color: DISABLED,
            ..button::Style::default()
        },
        button::Status::Active => button::Style {
            text_color: INK,
            ..button::Style::default()
        },
    }
}

/// A folder row in the rail, selected or not.
pub fn rail_row(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let background = match (selected, status) {
            (true, _) => RAIL_SELECTED,
            (false, button::Status::Hovered) => hex(0xfafafa),
            (false, _) => RAIL_ROW,
        };
        button::Style {
            background: Some(background.into()),
            text_color: if selected {
                RAIL_SELECTED_TEXT
            } else {
                RAIL_TEXT
            },
            ..button::Style::default()
        }
    }
}

/// The green Share button, and the Edit screen's green Play.
pub fn share(_: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered => hex(0x46a300),
        button::Status::Disabled => hex(0x7fb35a),
        _ => SHARE,
    };
    button::Style {
        background: Some(bg.into()),
        text_color: hex(0xffffff),
        border: Border {
            color: hex(0x2d6e00),
            width: 1.0,
            radius: 2.0.into(),
        },
        ..button::Style::default()
    }
}

/// A raised box button: Back to Library, Undo, Redo, the sidebar tabs.
pub fn raised(_: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered => hex(0xfafafa),
        button::Status::Pressed => hex(0xdadada),
        _ => hex(0xf0f0f0),
    };
    button::Style {
        background: Some(bg.into()),
        text_color: if status == button::Status::Disabled {
            DISABLED
        } else {
            INK
        },
        border: Border {
            color: RULE,
            width: 1.0,
            radius: 3.0.into(),
        },
        ..button::Style::default()
    }
}

/// A sidebar tab: the selected one merges into the sidebar, the rest are
/// Picasa's warm grey.
pub fn tab(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| button::Style {
        background: Some(if selected { TOOLBAR } else { TAB_OFF }.into()),
        text_color: if status == button::Status::Disabled {
            DISABLED
        } else {
            INK
        },
        border: Border {
            color: RULE,
            width: 1.0,
            radius: 2.0.into(),
        },
        ..button::Style::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pairs the shell actually draws, with the floor each must meet:
    /// 4.5 for body text, 3 where Picasa's own value was kept as large or
    /// bold text, and the disabled floor where a reason sits on hover.
    #[test]
    fn drawn_text_pairs_meet_their_floor() {
        let pairs = [
            ("menu", INK, MENU_BAR, 4.5),
            ("rail", RAIL_TEXT, RAIL_ROW, 4.5),
            ("rail selected", RAIL_SELECTED_TEXT, RAIL_SELECTED, 4.5),
            ("title", TITLE, ACTIVE_HEADER, 4.5),
            ("title, other folders", TITLE, HEADER_BAND, 4.5),
            ("prompt", PROMPT, ACTIVE_BODY, 4.5),
            ("tray label", TRAY_LABEL, TRAY, 4.5),
            ("button label", BUTTON_LABEL, TRAY_ACTIONS, 4.5),
            ("tool", TOOL_TEXT, TOOLBAR, 4.5),
            ("strip, kept", STRIP_TEXT, STRIP, 3.0),
            ("share, kept", hex(0xffffff), SHARE, 3.0),
            ("camera info, kept", HIST_TEXT, TOOLBAR, 3.0),
            ("faint, kept", FAINT, ACTIVE_HEADER, 3.0),
            ("disabled", DISABLED, TOOLBAR, 2.5),
        ];
        for (name, fg, bg, floor) in pairs {
            let c = contrast(fg, bg);
            assert!(c >= floor, "{name}: {c:.2} < {floor}");
        }
    }

    #[test]
    fn contrast_matches_the_wcag_reference_points() {
        assert!((contrast(INK, MENU_BAR) - 21.0).abs() < 0.01);
        assert!((contrast(STRIP, STRIP) - 1.0).abs() < 0.001);
        // The sampled values that were replaced really do fail badly.
        assert!(contrast(hex(0xffffff), hex(0x97a0a5)) < 3.0);
        assert!(contrast(hex(0xc3c3c3), TRAY) < 3.0);
    }
}
