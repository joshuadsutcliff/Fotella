//! The lightbox's edit seam.
//!
//! The gallery owns the interaction: an exposure slider whose preview is
//! rendered with [`grainfold_edit::apply`], one undo journal entry per
//! gesture, undo and redo buttons, an export button, and album export.
//! Every export carries a [`MetadataChoice`]. Everything that touches a
//! file sits behind [`EditStore`], which `grainfold-app` supplies, the same
//! way [`Loader`](crate::loader::Loader) keeps decode out of this crate. That
//! keeps the user's `.picasa.ini` and the export codecs out of the UI layer.

use std::path::{Path, PathBuf};

use grainfold_edit::EditStack;

/// Whether an export keeps the source photo's EXIF and XMP or writes pixels
/// only. Keep is the default: losing a date, camera and location by accident
/// is worse than keeping them, and stripping is a deliberate choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MetadataChoice {
    #[default]
    Keep,
    Strip,
}

/// Reads, saves and exports a photo's non-destructive edit stack.
///
/// `load` and `save` run on the UI thread when the lightbox opens a photo or
/// commits an edit, so they must be a small file read or write. `export`
/// decodes and renders at full resolution and runs on its own thread.
pub trait EditStore: Send + Sync + 'static {
    /// The stored stack for `photo`, with its undo journal, or an empty stack
    /// if the photo has never been edited.
    fn load(&self, photo: &Path) -> Result<EditStack, String>;
    /// Persist `stack`, journal included, for `photo`.
    fn save(&self, photo: &Path, stack: &EditStack) -> Result<(), String>;
    /// Render `stack` over `photo` at full resolution and write it to a new
    /// file, never over an existing one, with or without the source's
    /// metadata. A metadata failure under [`MetadataChoice::Keep`] is an error,
    /// never a silent strip. Returns the path written.
    fn export(
        &self,
        photo: &Path,
        stack: &EditStack,
        metadata: MetadataChoice,
    ) -> Result<PathBuf, String>;
}

/// One photo's outcome in an album export.
#[derive(Debug, Clone, PartialEq)]
pub struct AlbumResult {
    pub photo: PathBuf,
    pub metadata: MetadataChoice,
    /// The file written, or why this photo was not exported.
    pub outcome: Result<PathBuf, String>,
}

/// Export every photo in `plan` with its own edits and its own metadata
/// choice. A failure is recorded and the run moves on to the next photo, so
/// one bad file never costs the rest of the album.
pub fn export_album(store: &dyn EditStore, plan: &[(PathBuf, MetadataChoice)]) -> Vec<AlbumResult> {
    plan.iter()
        .map(|(photo, metadata)| AlbumResult {
            photo: photo.clone(),
            metadata: *metadata,
            outcome: store
                .load(photo)
                .and_then(|stack| store.export(photo, &stack, *metadata)),
        })
        .collect()
}

/// One step of a scripted edit run, for verifying the edit path end to end
/// without a person at the mouse. The script runs against the first photo
/// unless it starts with [`EditStep::Open`].
///
/// The library shell verbs (`folder`, `search`, `rotate`, `hold`, `clear`,
/// `library`) drive the same handlers as the shell's controls, so the left
/// panel, the search field, the rotate buttons and the photo tray can be
/// checked headlessly too. The Edit screen verbs (`open`, `tab`, `back`,
/// `edit`) do the same for the Edit screen, and `stay` ends a script with the
/// window left open, for screenshots.
#[derive(Debug, Clone, PartialEq)]
pub enum EditStep {
    /// Open the lightbox on this item; later steps act on it.
    Open(usize),
    /// Print the stored exposure, the journal length and the preview's mean.
    Show,
    /// Move the exposure slider to this many stops and release it.
    Exposure(f32),
    /// Press Undo.
    Undo,
    /// Press Redo.
    Redo,
    /// Press Export and wait for the file to be written.
    Export,
    /// Set the "Keep metadata" toggle: `metadata=keep` or `metadata=strip`.
    Metadata(MetadataChoice),
    /// Mark item n to have its metadata stripped on export.
    Mark(usize),
    /// Clear item n's strip mark.
    Unmark(usize),
    /// Press Export Album and wait for every file, printing one line each.
    Album,
    /// Select folder n in the left panel (`folder=<n>`), or every folder
    /// (`folder=all`), filtering the lightbox.
    Folder(Option<usize>),
    /// Type this into the search field; `search=` clears it.
    Search(String),
    /// Press Rotate Left (`rotate=left`) or Rotate Right (`rotate=right`) on
    /// the current photo.
    Rotate(RotateDir),
    /// Press Hold: keep the current photo in the photo tray.
    Hold,
    /// Press Clear: empty the photo tray.
    Clear,
    /// Print the library shell's state: folders, what the lightbox shows,
    /// the tray, and the current photo's rotation.
    Library,
    /// Switch the Edit screen's sidebar to this tab
    /// (`tab=basic|tuning|effects`).
    Tab(EditTab),
    /// Press Back to Library: leave the Edit screen for the grid.
    Back,
    /// Print the Edit screen's state: the tab, which of its controls are
    /// enabled and which are disabled, and why.
    Edit,
    /// End the script and leave the window open instead of exiting.
    Stay,
    /// Turn the toolbar settings menu's button labels on or off
    /// (`labels=on|off`), saving the preference as the menu does.
    Labels(bool),
    /// Turn file-name captions under the thumbnails on or off
    /// (`captions=on|off`), saving the preference as the menu does.
    Captions(bool),
    /// Print the presentation preferences and the current metrics.
    Prefs,
    /// Resize the window (`window=1280x800`), or go full screen
    /// (`window=full`), and wait for the resize to land.
    Window(WindowStep),
    /// Save a screenshot of the window to this path once the screen has
    /// settled (`screenshot=<path>`).
    Screenshot(std::path::PathBuf),
    /// `perf` prints the performance settings, what is running now and the
    /// thumbnail cache's usage; `perf=<key>:<value>` changes one setting as the
    /// Performance panel does, applying it and saving it, then prints.
    Perf(Option<PerfSet>),
    /// Open or close the settings panel (`panel=open|close`).
    Panel(bool),
}

/// One performance setting change, as `perf=<key>:<value>` writes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PerfSet {
    /// `backend:auto|cpu|gpu`.
    Backend(grainfold_core::ComputeBackend),
    /// `budget:<MiB>`, or `budget:default` for the machine default.
    Budget(Option<u64>),
    /// `workers:<n>`, or `workers:default`.
    Workers(Option<usize>),
}

impl PerfSet {
    fn parse(v: &str) -> Result<PerfSet, String> {
        use grainfold_core::ComputeBackend;
        let positive = |n: &str| n.parse::<u64>().ok().filter(|&n| n > 0);
        match v.split_once(':') {
            Some(("backend", "auto")) => Ok(PerfSet::Backend(ComputeBackend::Auto)),
            Some(("backend", "cpu")) => Ok(PerfSet::Backend(ComputeBackend::Cpu)),
            Some(("backend", "gpu")) => Ok(PerfSet::Backend(ComputeBackend::Gpu)),
            Some(("budget", "default")) => Ok(PerfSet::Budget(None)),
            Some(("workers", "default")) => Ok(PerfSet::Workers(None)),
            Some(("budget", n)) => positive(n)
                .map(|n| PerfSet::Budget(Some(n)))
                .ok_or_else(|| format!("bad budget {n}; want a whole number of MiB above 0")),
            Some(("workers", n)) => positive(n)
                .map(|n| PerfSet::Workers(Some(n as usize)))
                .ok_or_else(|| format!("bad workers {n}; want a whole number above 0")),
            _ => Err(format!(
                "bad perf setting {v}; want backend:auto|cpu|gpu, budget:<MiB> or workers:<n>"
            )),
        }
    }
}

/// What a `window=` step asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WindowStep {
    /// Logical width and height.
    Size(f32, f32),
    /// Toggle full screen.
    Full,
}

fn on_off(v: &str) -> Result<bool, String> {
    match v {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err(format!("expected on or off, not {v}")),
    }
}

/// The Edit screen's sidebar tabs that have content. Picasa 3.9 shows two
/// more effects pages after these; grainfold draws them disabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EditTab {
    #[default]
    BasicFixes,
    Tuning,
    Effects,
}

impl EditTab {
    pub const ALL: [EditTab; 3] = [EditTab::BasicFixes, EditTab::Tuning, EditTab::Effects];

    /// The tab's label, as Picasa names it.
    pub fn label(self) -> &'static str {
        match self {
            EditTab::BasicFixes => "Basic Fixes",
            EditTab::Tuning => "Tuning",
            EditTab::Effects => "Effects",
        }
    }

    /// The script's name for the tab.
    pub fn key(self) -> &'static str {
        match self {
            EditTab::BasicFixes => "basic",
            EditTab::Tuning => "tuning",
            EditTab::Effects => "effects",
        }
    }
}

/// Which way a Rotate button turns the photo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RotateDir {
    /// Counter-clockwise, a quarter turn.
    Left,
    /// Clockwise, a quarter turn.
    Right,
}

impl EditStep {
    /// Parse a comma separated script such as `open=1,show,exposure=1.5,export`
    /// or `metadata=keep,mark=0,mark=2,album`.
    pub fn parse_script(s: &str) -> Result<Vec<EditStep>, String> {
        s.split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(|t| match t.split_once('=') {
                None if t == "show" => Ok(EditStep::Show),
                None if t == "undo" => Ok(EditStep::Undo),
                None if t == "redo" => Ok(EditStep::Redo),
                None if t == "export" => Ok(EditStep::Export),
                None if t == "album" => Ok(EditStep::Album),
                None if t == "hold" => Ok(EditStep::Hold),
                None if t == "clear" => Ok(EditStep::Clear),
                None if t == "library" => Ok(EditStep::Library),
                None if t == "back" => Ok(EditStep::Back),
                None if t == "edit" => Ok(EditStep::Edit),
                None if t == "stay" => Ok(EditStep::Stay),
                None if t == "prefs" => Ok(EditStep::Prefs),
                None if t == "perf" => Ok(EditStep::Perf(None)),
                Some(("perf", v)) => PerfSet::parse(v).map(|p| EditStep::Perf(Some(p))),
                Some(("panel", "open")) => Ok(EditStep::Panel(true)),
                Some(("panel", "close")) => Ok(EditStep::Panel(false)),
                Some(("labels", v)) => on_off(v).map(EditStep::Labels),
                Some(("captions", v)) => on_off(v).map(EditStep::Captions),
                Some(("window", "full")) => Ok(EditStep::Window(WindowStep::Full)),
                Some(("window", v)) => v
                    .split_once('x')
                    .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
                    .filter(|&(w, h): &(f32, f32)| w >= 320.0 && h >= 240.0)
                    .map(|(w, h)| EditStep::Window(WindowStep::Size(w, h)))
                    .ok_or_else(|| format!("bad window size {v}; want WxH, at least 320x240")),
                Some(("screenshot", v)) if !v.is_empty() => Ok(EditStep::Screenshot(v.into())),
                Some(("tab", v)) => EditTab::ALL
                    .into_iter()
                    .find(|tab| tab.key() == v)
                    .map(EditStep::Tab)
                    .ok_or_else(|| format!("bad tab {v}")),
                Some(("folder", "all")) => Ok(EditStep::Folder(None)),
                Some(("folder", v)) => v
                    .parse()
                    .map(|n| EditStep::Folder(Some(n)))
                    .map_err(|_| format!("bad folder {v}")),
                Some(("search", v)) => Ok(EditStep::Search(v.to_owned())),
                Some(("rotate", "left")) => Ok(EditStep::Rotate(RotateDir::Left)),
                Some(("rotate", "right")) => Ok(EditStep::Rotate(RotateDir::Right)),
                Some(("open", v)) => v
                    .parse()
                    .map(EditStep::Open)
                    .map_err(|_| format!("bad index {v}")),
                Some(("mark", v)) => v
                    .parse()
                    .map(EditStep::Mark)
                    .map_err(|_| format!("bad index {v}")),
                Some(("unmark", v)) => v
                    .parse()
                    .map(EditStep::Unmark)
                    .map_err(|_| format!("bad index {v}")),
                Some(("metadata", "keep")) => Ok(EditStep::Metadata(MetadataChoice::Keep)),
                Some(("metadata", "strip")) => Ok(EditStep::Metadata(MetadataChoice::Strip)),
                Some(("exposure", v)) => v
                    .parse()
                    .map(EditStep::Exposure)
                    .map_err(|_| format!("bad exposure {v}")),
                _ => Err(format!("unknown edit step {t}")),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_parse_and_reject_unknown_steps() {
        assert_eq!(
            EditStep::parse_script("open=2,show, exposure=1.5,undo,export").unwrap(),
            [
                EditStep::Open(2),
                EditStep::Show,
                EditStep::Exposure(1.5),
                EditStep::Undo,
                EditStep::Export
            ]
        );
        assert!(EditStep::parse_script("exposure=lots").is_err());
        assert_eq!(
            EditStep::parse_script("perf,perf=workers:2,perf=budget:16,perf=backend:gpu,perf=budget:default,panel=open")
                .unwrap(),
            [
                EditStep::Perf(None),
                EditStep::Perf(Some(PerfSet::Workers(Some(2)))),
                EditStep::Perf(Some(PerfSet::Budget(Some(16)))),
                EditStep::Perf(Some(PerfSet::Backend(grainfold_core::ComputeBackend::Gpu))),
                EditStep::Perf(Some(PerfSet::Budget(None))),
                EditStep::Panel(true),
            ]
        );
        for bad in [
            "perf=workers:0",
            "perf=budget:-1",
            "perf=backend:metal",
            "perf=speed:9",
            "panel=maybe",
        ] {
            assert!(EditStep::parse_script(bad).is_err(), "{bad}");
        }
        assert_eq!(
            EditStep::parse_script("undo,redo,metadata=strip,metadata=keep,mark=0,unmark=2,album")
                .unwrap(),
            [
                EditStep::Undo,
                EditStep::Redo,
                EditStep::Metadata(MetadataChoice::Strip),
                EditStep::Metadata(MetadataChoice::Keep),
                EditStep::Mark(0),
                EditStep::Unmark(2),
                EditStep::Album
            ]
        );
        assert!(EditStep::parse_script("metadata=maybe").is_err());
        assert!(EditStep::parse_script("mark=x").is_err());
        assert_eq!(
            EditStep::parse_script("folder=1,folder=all,search=beach,search=,rotate=left,rotate=right,hold,clear,library")
                .unwrap(),
            [
                EditStep::Folder(Some(1)),
                EditStep::Folder(None),
                EditStep::Search("beach".into()),
                EditStep::Search(String::new()),
                EditStep::Rotate(RotateDir::Left),
                EditStep::Rotate(RotateDir::Right),
                EditStep::Hold,
                EditStep::Clear,
                EditStep::Library
            ]
        );
        assert!(EditStep::parse_script("rotate=up").is_err());
        assert!(EditStep::parse_script("folder=x").is_err());
        assert_eq!(
            EditStep::parse_script(
                "open=3,tab=tuning,tab=effects,tab=basic,edit,back,library,stay"
            )
            .unwrap(),
            [
                EditStep::Open(3),
                EditStep::Tab(EditTab::Tuning),
                EditStep::Tab(EditTab::Effects),
                EditStep::Tab(EditTab::BasicFixes),
                EditStep::Edit,
                EditStep::Back,
                EditStep::Library,
                EditStep::Stay
            ]
        );
        assert!(EditStep::parse_script("tab=filters").is_err());
        assert_eq!(
            EditStep::parse_script(
                "labels=on,captions=off,prefs,window=1280x800,window=full,screenshot=/tmp/a.png"
            )
            .unwrap(),
            [
                EditStep::Labels(true),
                EditStep::Captions(false),
                EditStep::Prefs,
                EditStep::Window(WindowStep::Size(1280.0, 800.0)),
                EditStep::Window(WindowStep::Full),
                EditStep::Screenshot("/tmp/a.png".into())
            ]
        );
        for bad in [
            "labels=yes",
            "captions=",
            "window=big",
            "window=10x10",
            "screenshot=",
        ] {
            assert!(EditStep::parse_script(bad).is_err(), "{bad}");
        }
    }

    /// Records each export's choice; `bad.png` fails to load, `odd.png` fails
    /// to export.
    struct Fake(std::sync::Mutex<Vec<(PathBuf, MetadataChoice)>>);

    impl EditStore for Fake {
        fn load(&self, photo: &Path) -> Result<EditStack, String> {
            if photo.ends_with("bad.png") {
                Err("unreadable sidecar".into())
            } else {
                Ok(EditStack::new())
            }
        }
        fn save(&self, _: &Path, _: &EditStack) -> Result<(), String> {
            Ok(())
        }
        fn export(
            &self,
            photo: &Path,
            _: &EditStack,
            metadata: MetadataChoice,
        ) -> Result<PathBuf, String> {
            self.0.lock().unwrap().push((photo.to_owned(), metadata));
            if photo.ends_with("odd.png") {
                Err("no metadata".into())
            } else {
                Ok(photo.with_extension("out"))
            }
        }
    }

    #[test]
    fn album_export_keeps_going_past_failures_and_passes_each_choice() {
        use MetadataChoice::{Keep, Strip};
        let plan: Vec<(PathBuf, MetadataChoice)> = [
            ("a.png", Keep),
            ("bad.png", Strip),
            ("odd.png", Keep),
            ("d.png", Strip),
        ]
        .map(|(p, m)| (PathBuf::from(p), m))
        .into();
        let store = Fake(Default::default());
        let r = export_album(&store, &plan);
        let outcomes: Vec<_> = r.iter().map(|r| r.outcome.is_ok()).collect();
        assert_eq!(
            outcomes,
            [true, false, false, true],
            "every photo is attempted"
        );
        assert_eq!(r[3].outcome, Ok(PathBuf::from("d.out")));
        assert_eq!(
            *store.0.lock().unwrap(),
            [
                (PathBuf::from("a.png"), Keep),
                (PathBuf::from("odd.png"), Keep),
                (PathBuf::from("d.png"), Strip)
            ]
        );
        assert!(export_album(&store, &[]).is_empty());
    }
}
