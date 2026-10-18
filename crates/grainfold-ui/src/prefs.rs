//! The presentation preferences the toolbar settings menu toggles: button
//! labels and file-name captions. Both are off by default, as Josh asked on
//! 2026-10-17: icons alone, no captions under the thumbnails.
//!
//! Kept to this crate on purpose. The performance settings are being built in
//! `grainfold-core` separately; once both exist they should be unified into
//! one settings file, and this module's two keys moved across. Until then the
//! file is a few `key=value` lines, written beside the app's index and
//! thumbnail cache (the app passes the path in), so it needs no serde.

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
            "# grainfold presentation preferences, set from the toolbar settings menu\n{LABELS}={}\n{CAPTIONS}={}\n",
            v(self.labels),
            v(self.captions)
        )
    }

    /// The preferences stored at `path`, or the defaults if there are none.
    pub fn load(path: &Path) -> Presentation {
        std::fs::read_to_string(path)
            .map(|t| Presentation::parse(&t))
            .unwrap_or_default()
    }

    /// Write to `path` through a temporary file, so a crash mid-write never
    /// leaves half a file.
    pub fn save(self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, self.to_text())?;
        std::fs::rename(&tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_icons_only_and_no_captions() {
        assert_eq!(
            Presentation::default(),
            Presentation {
                labels: false,
                captions: false
            }
        );
        assert_eq!(Presentation::parse(""), Presentation::default());
    }

    #[test]
    fn round_trips_and_tolerates_junk() {
        for labels in [false, true] {
            for captions in [false, true] {
                let p = Presentation { labels, captions };
                assert_eq!(Presentation::parse(&p.to_text()), p);
            }
        }
        let junk = "garbage\nbutton_labels=maybe\nfilename_captions = on \nperf_gpu=on\n";
        assert_eq!(
            Presentation::parse(junk),
            Presentation {
                labels: false,
                captions: true
            }
        );
    }

    #[test]
    fn saves_and_loads_from_disk() {
        let dir = std::env::temp_dir().join(format!("gf-prefs-{}", std::process::id()));
        let path = dir.join("nested").join("presentation.ini");
        assert_eq!(
            Presentation::load(&path),
            Presentation::default(),
            "missing file"
        );
        let p = Presentation {
            labels: true,
            captions: false,
        };
        p.save(&path).unwrap();
        assert_eq!(Presentation::load(&path), p);
        assert!(!path.with_extension("tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
