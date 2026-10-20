//! The presentation preferences the toolbar settings menu toggles: button
//! labels and file-name captions. Both are off by default, as Josh asked on
//! 2026-10-17: icons alone, no captions under the thumbnails.
//!
//! Stored in the ONE settings file, beside the performance settings, so the
//! toolbar settings menu has a single file behind it. The `key=value` text form
//! is kept only for reading a preference file written before that unification;
//! everything now goes through serde JSON via `fotella_core::Settings`.

use std::io;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Presentation {
    /// Show a text label beside every icon button.
    pub labels: bool,
    /// Show each photo's file name under its thumbnail.
    pub captions: bool,
}

const LABELS: &str = "button_labels";
const CAPTIONS: &str = "filename_captions";

impl Presentation {
    /// Read `text`. Unknown keys and malformed lines are ignored, and a key
    /// with a value other than on or off keeps its default, so an old or
    /// hand-edited file never stops the app opening.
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
        }
    }

    /// Write these preferences into the shared settings file, leaving the
    /// performance settings in it untouched.
    pub fn save(self, path: &Path) -> io::Result<()> {
        let mut settings = fotella_core::Settings::load(path);
        settings.presentation.button_labels = self.labels;
        settings.presentation.filename_captions = self.captions;
        settings.save(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        };
        assert_eq!(Presentation::parse(&p.to_text()), p);
        let junk = "garbage\nbutton_labels=maybe\nfilename_captions = on \n";
        let parsed = Presentation::parse(junk);
        assert!(!parsed.labels, "an unparseable value leaves the default");
        assert!(parsed.captions, "a padded on is still on");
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
}
