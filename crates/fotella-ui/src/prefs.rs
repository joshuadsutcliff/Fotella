//! The presentation preferences the toolbar settings menu toggles: button
//! labels and file-name captions. Both are off by default, as Josh asked on
//! 2026-10-17: icons alone, no captions under the thumbnails. The settings
//! panel adds the theme and reduced-motion choices.
//!
//! Stored in the ONE settings file, beside the performance settings, so the
//! toolbar settings menu has a single file behind it. The `key=value` text form
//! is kept only for reading a preference file written before that unification;
//! everything now goes through serde JSON via `fotella_core::Settings`.

use std::io;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Presentation {
    /// Show a text label beside every icon button.
    pub labels: bool,
    /// Show each photo's file name under its thumbnail.
    pub captions: bool,
    /// The palette, Classic Light by default.
    pub theme: fotella_core::ThemeChoice,
    /// Whether to reduce motion, following the system by default.
    pub reduced_motion: fotella_core::MotionChoice,
    /// View > Use Color Management, on by default. It changes the display
    /// path only on a surface a compositor observation proves.
    pub color_management: bool,
}

impl Default for Presentation {
    fn default() -> Self {
        Presentation {
            labels: false,
            captions: false,
            theme: fotella_core::ThemeChoice::default(),
            reduced_motion: fotella_core::MotionChoice::default(),
            color_management: true,
        }
    }
}

const LABELS: &str = "button_labels";
const CAPTIONS: &str = "filename_captions";

impl Presentation {
    /// Read `text`. Unknown keys and malformed lines are ignored, and a key
    /// with a value other than on or off keeps its default, so an old or
    /// hand-edited file never stops the app opening. This older format has no
    /// theme or motion keys, so both keep their defaults.
    pub fn parse(text: &str) -> Presentation {
        let mut p = Presentation::default();
        for line in text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let on = match v.trim() {
                "on" | "true" | "1" => true,
                "off" | "false" | "0" => false,
                _ => continue,
            };
            match k.trim() {
                LABELS => p.labels = on,
                CAPTIONS => p.captions = on,
                _ => {}
            }
        }
        p
    }

    pub fn to_text(self) -> String {
        let v = |on| if on { "on" } else { "off" };
        format!(
            "# fotella presentation preferences, set from the toolbar settings menu\n{LABELS}={}\n{CAPTIONS}={}\n",
            v(self.labels),
            v(self.captions)
        )
    }

    /// The preferences stored at `path`, or the defaults if there are none.
    ///
    /// `path` is the shared settings file, the same one the performance settings
    /// live in, so the toolbar settings menu has a single file behind it.
    pub fn load(path: &Path) -> Presentation {
        let settings = fotella_core::Settings::load(path);
        Presentation {
            labels: settings.presentation.button_labels,
            captions: settings.presentation.filename_captions,
            theme: settings.presentation.theme,
            reduced_motion: settings.presentation.reduced_motion,
            color_management: settings.presentation.color_management,
        }
    }

    /// Write these preferences into the shared settings file, leaving the
    /// performance settings in it untouched.
    pub fn save(self, path: &Path) -> io::Result<()> {
        let mut settings = fotella_core::Settings::load(path);
        settings.presentation.button_labels = self.labels;
        settings.presentation.filename_captions = self.captions;
        settings.presentation.theme = self.theme;
        settings.presentation.reduced_motion = self.reduced_motion;
        settings.presentation.color_management = self.color_management;
        settings.save(path)
    }

    /// Carry a `presentation.ini` written before the settings were unified
    /// into the settings file at `settings`, once. Nothing happens unless the
    /// ini exists and the settings file holds no presentation preferences
    /// yet; then the ini is read, saved through [`Presentation::save`] and
    /// renamed to `presentation.ini.migrated` so it is never read again.
    pub fn migrate_legacy(ini: &Path, settings: &Path) -> io::Result<Option<Presentation>> {
        if !ini.is_file() || fotella_core::Settings::has_presentation(settings) {
            return Ok(None);
        }
        let p = Presentation::parse(&std::fs::read_to_string(ini)?);
        p.save(settings)?;
        std::fs::rename(ini, ini.with_extension("ini.migrated"))?;
        Ok(Some(p))
    }
}

/// A display's visible area, logical points, top left origin, in the
/// coordinates the window position uses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Display {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// The smallest window the gallery opens at, as `--window` enforces.
pub const MIN_WINDOW: (f32, f32) = (320.0, 240.0);

/// How much of a window must lie on a display, each way, for it to count as
/// reachable there: enough to grab its title bar.
const ON_SCREEN: f32 = 64.0;

/// The last session: window, full screen, folder and view. Stored in the
/// same settings file as [`Presentation`], under `session`.
pub type Session = fotella_core::SessionSettings;

/// The session stored at `path`, or the defaults. A missing, corrupt or
/// hand-edited file never stops the app opening.
pub fn load_session(path: &Path) -> Session {
    fotella_core::Settings::load(path).session
}

/// Write `session` into the settings file at `path`, leaving the
/// performance and presentation settings in it untouched.
pub fn save_session(path: &Path, session: &Session) -> io::Result<()> {
    let mut settings = fotella_core::Settings::load(path);
    settings.session = session.clone();
    settings.save(path)
}

/// Write `screenshot` into the settings file at `path`, leaving everything
/// else in it untouched.
pub fn save_screenshot(
    path: &Path,
    screenshot: &fotella_core::screenshot::ScreenshotSettings,
) -> io::Result<()> {
    let mut settings = fotella_core::Settings::load(path);
    settings.screenshot = screenshot.clone();
    settings.save(path)
}

/// A window's size, and its top left when one is known.
pub type Placed = ((f32, f32), Option<(f32, f32)>);

/// A saved frame made safe to open on `displays`: `None` when it is not a
/// usable frame. A frame that still lies on one of the displays keeps its
/// place and is shrunk to fit it; one that lies on none (its display was
/// unplugged, or the file was hand edited) is centred on the first
/// display, the main one. With no displays known only the size is kept,
/// as `None` position.
pub fn place_window(frame: fotella_core::WindowFrame, displays: &[Display]) -> Option<Placed> {
    let fotella_core::WindowFrame {
        x,
        y,
        width,
        height,
    } = frame;
    if ![x, y, width, height].iter().all(|v| v.is_finite()) {
        return None;
    }
    let (w, h) = (width.max(MIN_WINDOW.0), height.max(MIN_WINDOW.1));
    let overlap = |d: &Display| {
        let ox = (x + w).min(d.x + d.width) - x.max(d.x);
        let oy = (y + h).min(d.y + d.height) - y.max(d.y);
        ox.min(oy)
    };
    let Some(first) = displays.first() else {
        return Some(((w, h), None));
    };
    let on = displays
        .iter()
        .find(|d| overlap(d) >= ON_SCREEN.min(w).min(h));
    let d = on.unwrap_or(first);
    let (w, h) = (
        w.min(d.width.max(MIN_WINDOW.0)),
        h.min(d.height.max(MIN_WINDOW.1)),
    );
    let (px, py) = match on {
        Some(d) => (
            x.clamp(d.x, d.x + d.width - w),
            y.clamp(d.y, d.y + d.height - h),
        ),
        None => (d.x + (d.width - w) / 2.0, d.y + (d.height - h) / 2.0),
    };
    Some(((w, h), Some((px, py))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-scratch")
            .join(format!("prefs-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// E3: window frame, full screen, folder and view survive a save and a
    /// load through the settings file, beside the other settings.
    #[test]
    fn the_session_round_trips_through_the_settings_file() {
        let dir = scratch("session");
        let path = dir.join("settings.json");
        let p = Presentation {
            labels: true,
            captions: true,
            ..Presentation::default()
        };
        p.save(&path).unwrap();
        let s = Session {
            window: Some(fotella_core::WindowFrame {
                x: 40.0,
                y: 60.0,
                width: 900.0,
                height: 700.0,
            }),
            fullscreen: true,
            folder: Some(dir.join("trip")),
            view: fotella_core::SessionView::Edit,
            photo: Some(dir.join("trip/a.png")),
            thumbnail_size: Some(96.0),
            ..Default::default()
        };
        save_session(&path, &s).unwrap();
        assert_eq!(load_session(&path), s);
        assert_eq!(
            Presentation::load(&path),
            p,
            "the presentation half is kept"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// E3: a corrupt file, a damaged session section and nonsense values
    /// read as defaults; a damaged session keeps the rest of the file.
    #[test]
    fn a_corrupt_or_hand_edited_session_reads_as_defaults() {
        let dir = scratch("corrupt");
        let path = dir.join("settings.json");
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(load_session(&path), Session::default());
        std::fs::write(
            &path,
            r#"{"presentation":{"button_labels":true},"session":{"window":"huge","view":"sideways"}}"#,
        )
        .unwrap();
        assert_eq!(load_session(&path), Session::default());
        assert!(
            Presentation::load(&path).labels,
            "the rest of the file still reads"
        );
        assert_eq!(load_session(&dir.join("absent.json")), Session::default());
        let nan = fotella_core::WindowFrame {
            x: f32::NAN,
            y: 0.0,
            width: 800.0,
            height: 600.0,
        };
        assert_eq!(place_window(nan, &[]), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// E3: a frame on an attached display keeps its place; one off every
    /// display is centred on the main display; one larger than its display
    /// is shrunk to it; a tiny one grows to the minimum.
    #[test]
    fn an_off_screen_frame_is_brought_onto_a_display() {
        let main = Display {
            x: 0.0,
            y: 0.0,
            width: 1440.0,
            height: 900.0,
        };
        let side = Display {
            x: 1440.0,
            y: 0.0,
            width: 1920.0,
            height: 1080.0,
        };
        let f = |x, y, width, height| fotella_core::WindowFrame {
            x,
            y,
            width,
            height,
        };
        assert_eq!(
            place_window(f(1600.0, 100.0, 800.0, 600.0), &[main, side]),
            Some(((800.0, 600.0), Some((1600.0, 100.0)))),
            "on the second display, kept"
        );
        assert_eq!(
            place_window(f(1600.0, 100.0, 800.0, 600.0), &[main]),
            Some(((800.0, 600.0), Some((320.0, 150.0)))),
            "its display is gone: centred on the main one"
        );
        assert_eq!(
            place_window(f(-5000.0, -5000.0, 3000.0, 2000.0), &[main]),
            Some(((1440.0, 900.0), Some((0.0, 0.0)))),
            "off every display and too big: fitted to the main one"
        );
        assert_eq!(
            place_window(f(1400.0, 850.0, 800.0, 600.0), &[main]),
            Some(((800.0, 600.0), Some((320.0, 150.0)))),
            "a corner sliver is not reachable"
        );
        assert_eq!(
            place_window(f(10.0, 10.0, 5.0, 5.0), &[main]),
            Some(((320.0, 240.0), Some((10.0, 10.0))))
        );
        assert_eq!(
            place_window(f(10.0, 10.0, 800.0, 600.0), &[]),
            Some(((800.0, 600.0), None))
        );
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("fotella-prefs-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn defaults_are_icons_only_and_no_captions() {
        let p = Presentation::default();
        assert!(!p.labels, "labels are off by default");
        assert!(!p.captions, "captions are off by default");
    }

    #[test]
    fn round_trips_and_tolerates_junk() {
        let p = Presentation {
            labels: true,
            captions: false,
            ..Presentation::default()
        };
        assert_eq!(Presentation::parse(&p.to_text()), p);
        let junk = "garbage\nbutton_labels=maybe\nfilename_captions = on \n";
        let parsed = Presentation::parse(junk);
        assert!(!parsed.labels, "an unparseable value leaves the default");
        assert!(parsed.captions, "a padded on is still on");
    }

    #[test]
    fn theme_and_motion_survive_a_save_and_other_saves() {
        use fotella_core::{MotionChoice, ThemeChoice};
        let dir = temp_dir("theme");
        let path = dir.join("settings.json");
        assert_eq!(Presentation::default().theme, ThemeChoice::ClassicLight);
        assert_eq!(Presentation::default().reduced_motion, MotionChoice::Auto);
        let p = Presentation {
            theme: ThemeChoice::Pro,
            reduced_motion: MotionChoice::Off,
            ..Presentation::default()
        };
        p.save(&path).unwrap();
        assert_eq!(Presentation::load(&path), p);
        save_session(&path, &Session::default()).unwrap();
        assert_eq!(Presentation::load(&path), p, "a session save keeps them");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_and_loads_from_the_shared_settings_file() {
        let dir = temp_dir("shared");
        let path = dir.join("settings.json");
        // A performance setting already in the file must survive a preference save.
        let mut settings = fotella_core::Settings::default();
        settings.performance.memory_budget_mb = 4096;
        settings.save(&path).unwrap();

        let p = Presentation {
            labels: true,
            captions: true,
            ..Presentation::default()
        };
        p.save(&path).unwrap();
        assert_eq!(Presentation::load(&path), p, "preferences round-trip");

        let after = fotella_core::Settings::load(&path);
        assert_eq!(
            after.performance.memory_budget_mb, 4096,
            "the preference save leaves the performance settings alone"
        );
        assert_eq!(
            Presentation::load(&path.join("missing.json")),
            Presentation::default()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_legacy_ini_migrates_once_and_keeps_the_performance_half() {
        let dir = temp_dir("migrate");
        let (ini, path) = (dir.join("presentation.ini"), dir.join("settings.json"));
        std::fs::write(&ini, "button_labels=on\nfilename_captions=off\n").unwrap();
        // Written before the unification: performance only, no presentation key.
        std::fs::write(
            &path,
            r#"{"performance":{"backend":"cpu","memory_budget_mb":4096,"worker_threads":3}}"#,
        )
        .unwrap();

        let got = Presentation::migrate_legacy(&ini, &path).unwrap();
        let want = Presentation {
            labels: true,
            captions: false,
            ..Presentation::default()
        };
        assert_eq!(got, Some(want));
        assert_eq!(Presentation::load(&path), want);
        assert!(!ini.exists() && dir.join("presentation.ini.migrated").exists());
        assert_eq!(
            fotella_core::Settings::load(&path)
                .performance
                .memory_budget_mb,
            4096
        );
        // A second run has nothing to do.
        assert_eq!(Presentation::migrate_legacy(&ini, &path).unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_legacy_ini_migrates_when_there_is_no_settings_file() {
        let dir = temp_dir("migrate-fresh");
        let (ini, path) = (dir.join("presentation.ini"), dir.join("settings.json"));
        std::fs::write(&ini, "filename_captions=on\n").unwrap();
        let got = Presentation::migrate_legacy(&ini, &path).unwrap();
        assert_eq!(got.map(|p| p.captions), Some(true));
        assert!(Presentation::load(&path).captions);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_settings_file_with_preferences_wins_over_a_legacy_ini() {
        let dir = temp_dir("migrate-skip");
        let (ini, path) = (dir.join("presentation.ini"), dir.join("settings.json"));
        Presentation::default().save(&path).unwrap();
        std::fs::write(&ini, "button_labels=on\n").unwrap();
        assert_eq!(Presentation::migrate_legacy(&ini, &path).unwrap(), None);
        assert!(ini.exists(), "the ini is left alone");
        assert_eq!(Presentation::load(&path), Presentation::default());
        // And with no ini there is nothing to do.
        let none = dir.join("absent.ini");
        assert_eq!(Presentation::migrate_legacy(&none, &path).unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
