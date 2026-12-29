//! The first-run setup window: four pages (theme, screenshot folder and
//! hotkey, watched folders, done) shown as a modal over the gallery.
//!
//! [`SetupWizard::update`] is pure with respect to the window: it changes the
//! wizard, the screenshot state it is handed and the settings file at `path`,
//! and returns a [`SetupEffect`] for what only the gallery can do (apply the
//! theme to the running UI, open a folder dialog, add library roots). Theme
//! and screenshot answers are saved at once. Nothing sets `setup_version`
//! except Done and Use Recommended Settings, so closing the window leaves
//! setup to run again at the next launch.

use std::path::{Path, PathBuf};

use fotella_core::{recommended_setup_answers, Settings, SetupAnswers, ThemeChoice};
use iced::widget::{
    button, checkbox, column, container, mouse_area, opaque, row, scrollable, space, text,
    text_input,
};
use iced::{Alignment, Element, Length, Task};

use super::{Gallery, Message};
use crate::screenshot::{settle_capture, Capture, ScreenshotState};
use crate::theme;

/// The pages, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupPage {
    Theme,
    Screenshot,
    Folders,
    Done,
}

impl SetupPage {
    fn next(self) -> Self {
        match self {
            Self::Theme => Self::Screenshot,
            Self::Screenshot => Self::Folders,
            Self::Folders | Self::Done => Self::Done,
        }
    }

    fn back(self) -> Self {
        match self {
            Self::Theme | Self::Screenshot => Self::Theme,
            Self::Folders => Self::Screenshot,
            Self::Done => Self::Folders,
        }
    }
}

/// What the setup window's controls say.
#[derive(Debug, Clone)]
pub enum SetupMsg {
    Theme(ThemeChoice),
    Back,
    Next,
    UseRecommended,
    /// Close the window without finishing.
    Close,
    Done,
    FolderText(String),
    ChooseFolder,
    FolderPicked(Option<PathBuf>),
    HotkeyOn(bool),
    /// The always-visible "Change..." control: show the key field.
    ChangeHotkey,
    HotkeyDraft(String),
    ApplyHotkey,
    /// The "Record" button: the next key press becomes the hotkey.
    Record,
    /// A key press while recording, read by `capture_hotkey`.
    Captured(Capture),
    ToggleFolder(usize),
    AddFolder,
    FolderAdded(Option<PathBuf>),
}

/// What the gallery must do after an update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetupEffect {
    None,
    /// Apply this theme to the running UI (it is already saved).
    Theme(ThemeChoice),
    /// Open the screenshot folder dialog, starting near this folder.
    PickScreenshotFolder(Option<PathBuf>),
    /// Open the folder dialog for the folders page.
    PickWatchedFolder,
    /// Setup is finished and saved. Add `watched` to the library roots and
    /// apply `theme`.
    Finished {
        watched: Vec<PathBuf>,
        theme: ThemeChoice,
    },
    /// The window closed without finishing; `setup_version` is unchanged.
    /// Apply `theme`, the one active before the window opened (it is
    /// already saved again).
    Closed {
        theme: ThemeChoice,
    },
}

/// The setup window's state.
#[derive(Debug, Clone)]
pub struct SetupWizard {
    pub page: SetupPage,
    /// The theme in force now; all five themes are selectable.
    pub theme: ThemeChoice,
    /// The theme active when the window opened; Close puts it back.
    pub original_theme: ThemeChoice,
    /// No settings file existed when the window opened.
    pub new_profile: bool,
    pub home: Option<PathBuf>,
    pub folder_text: String,
    pub hotkey_enabled: bool,
    pub hotkey: String,
    pub hotkey_draft: String,
    pub editing_hotkey: bool,
    /// The next key press becomes the hotkey.
    pub recording: bool,
    /// Why the hotkey is not registered, shown in red. Never blocks Next.
    pub hotkey_error: Option<String>,
    /// The folders page: each folder and whether it is ticked.
    pub folders: Vec<(PathBuf, bool)>,
    /// A settings file that could not be written.
    pub error: Option<String>,
}

impl SetupWizard {
    /// The window for the settings `settings` (the saved ones, or the
    /// defaults for a new profile), filled in with what is there now.
    pub fn open(
        settings: &Settings,
        new_profile: bool,
        home: Option<PathBuf>,
        shots: &ScreenshotState,
    ) -> Self {
        let folder = settings.screenshot.folder.clone().or_else(|| {
            home.as_deref()
                .map(fotella_core::screenshot::default_folder)
        });
        let mut folders: Vec<(PathBuf, bool)> = Vec::new();
        if let Some(h) = &home {
            let watched = &settings.watched_folders;
            for (name, default_on) in [("Pictures", true), ("Desktop", false), ("Documents", false)]
            {
                let p = h.join(name);
                let on = if watched.is_empty() {
                    default_on
                } else {
                    watched.contains(&p)
                };
                folders.push((p, on));
            }
        }
        for w in &settings.watched_folders {
            if !folders.iter().any(|(p, _)| p == w) {
                folders.push((w.clone(), true));
            }
        }
        Self {
            page: SetupPage::Theme,
            theme: settings.presentation.theme,
            original_theme: settings.presentation.theme,
            new_profile,
            home,
            folder_text: folder.map(|p| p.display().to_string()).unwrap_or_default(),
            hotkey_enabled: settings.screenshot.hotkey_enabled,
            hotkey: settings.screenshot.hotkey.clone(),
            hotkey_draft: settings.screenshot.hotkey.clone(),
            editing_hotkey: false,
            recording: false,
            hotkey_error: shots.hotkey_error.clone(),
            folders,
            error: None,
        }
    }

    /// The theme button that is selected.
    pub fn selected_theme(&self) -> Option<ThemeChoice> {
        Some(self.theme)
    }

    /// The text of the hotkey status line and whether it is an error.
    pub fn hotkey_line(&self) -> (String, bool) {
        if !self.hotkey_enabled {
            ("Off".to_owned(), false)
        } else if let Some(e) = &self.hotkey_error {
            (e.clone(), true)
        } else {
            ("Registered".to_owned(), false)
        }
    }

    /// The folders ticked on the folders page.
    pub fn watched(&self) -> Vec<PathBuf> {
        self.folders
            .iter()
            .filter(|(_, on)| *on)
            .map(|(p, _)| p.clone())
            .collect()
    }

    fn folder_path(&self) -> Option<PathBuf> {
        let t = self.folder_text.trim();
        if t.is_empty() {
            return None;
        }
        if let (Some(rest), Some(home)) = (t.strip_prefix("~/"), &self.home) {
            return Some(home.join(rest));
        }
        Some(PathBuf::from(t))
    }

    /// Write the screenshot settings now; a failure is kept in `error`.
    fn save_shots(&mut self, shots: &ScreenshotState, path: Option<&Path>) {
        self.save(path, |s| s.screenshot = shots.settings.clone());
    }

    fn save(&mut self, path: Option<&Path>, change: impl FnOnce(&mut Settings)) -> bool {
        let Some(path) = path else {
            return true;
        };
        let mut settings = Settings::load(path);
        change(&mut settings);
        match settings.save(path) {
            Ok(()) => {
                self.error = None;
                true
            }
            Err(e) => {
                self.error = Some(format!("Could not save to {}: {e}.", path.display()));
                false
            }
        }
    }

    /// Store `answers`, mark setup done and report what the gallery applies.
    fn finish(&mut self, answers: &SetupAnswers, path: Option<&Path>) -> SetupEffect {
        if !self.save(path, |s| s.commit_setup(answers)) {
            return SetupEffect::None;
        }
        SetupEffect::Finished {
            watched: answers.watched_folders.clone(),
            theme: answers.theme,
        }
    }

    /// Add the chosen folders through the library. When any add fails (or the
    /// library cannot add from setup) the wizard stays on its Done page with
    /// the reasons in `error`, and `setup_version` goes back to 0 so setup
    /// opens again; the folders stay saved. Returns true when all were added.
    fn add_folders(
        &mut self,
        surface: Option<&dyn super::LibrarySurface>,
        watched: &[PathBuf],
        path: Option<&Path>,
    ) -> bool {
        let mut failed = Vec::new();
        match surface {
            Some(surface) => {
                for folder in watched {
                    if let Err(e) = surface.add_watched_folder(folder) {
                        failed.push(format!("{}: {e}", folder.display()));
                    }
                }
            }
            None if !watched.is_empty() => {
                failed.push("This library cannot add a folder from setup".to_owned());
            }
            None => {}
        }
        if failed.is_empty() {
            return true;
        }
        let saved = self.save(path, |s| s.setup_version = 0);
        let mut message = format!(
            "Could not add: {}. Press Done to try again, or Back to change the folders.",
            failed.join("; ")
        );
        if !saved {
            if let Some(e) = &self.error {
                message = format!("{message} {e}");
            }
        }
        self.error = Some(message);
        self.page = SetupPage::Done;
        false
    }

    /// Apply one message. `shots` is the gallery's screenshot state (its
    /// registrar is the existing hotkey registration path); `path` the
    /// settings file, `None` for a session that saves nothing.
    pub fn update(
        &mut self,
        msg: SetupMsg,
        shots: &mut ScreenshotState,
        path: Option<&Path>,
    ) -> SetupEffect {
        match msg {
            SetupMsg::Theme(choice) => {
                self.theme = choice;
                self.save(path, |s| s.presentation.theme = choice);
                SetupEffect::Theme(choice)
            }
            SetupMsg::Back => {
                self.page = self.page.back();
                SetupEffect::None
            }
            SetupMsg::Next => {
                self.page = self.page.next();
                SetupEffect::None
            }
            SetupMsg::Close => {
                let original = self.original_theme;
                self.theme = original;
                self.save(path, |s| s.presentation.theme = original);
                SetupEffect::Closed { theme: original }
            }
            SetupMsg::FolderText(t) => {
                self.folder_text = t;
                shots.settings.folder = self.folder_path();
                self.save_shots(shots, path);
                SetupEffect::None
            }
            SetupMsg::ChooseFolder => SetupEffect::PickScreenshotFolder(self.folder_path()),
            SetupMsg::FolderPicked(Some(p)) => {
                self.folder_text = p.display().to_string();
                shots.settings.folder = Some(p);
                self.save_shots(shots, path);
                SetupEffect::None
            }
            SetupMsg::FolderPicked(None) | SetupMsg::FolderAdded(None) => SetupEffect::None,
            SetupMsg::HotkeyOn(on) => {
                shots.set_enabled(on);
                self.sync_hotkey(shots);
                self.save_shots(shots, path);
                SetupEffect::None
            }
            SetupMsg::ChangeHotkey => {
                self.editing_hotkey = !self.editing_hotkey;
                self.recording = false;
                SetupEffect::None
            }
            SetupMsg::Record => {
                self.recording = !self.recording;
                self.hotkey_error = None;
                SetupEffect::None
            }
            SetupMsg::Captured(capture) => {
                if settle_capture(
                    &mut self.recording,
                    &mut self.hotkey_draft,
                    &mut self.hotkey_error,
                    capture,
                ) {
                    return self.update(SetupMsg::ApplyHotkey, shots, path);
                }
                SetupEffect::None
            }
            SetupMsg::HotkeyDraft(t) => {
                self.hotkey_draft = t;
                SetupEffect::None
            }
            SetupMsg::ApplyHotkey => {
                let draft = self.hotkey_draft.clone();
                if shots.apply_hotkey(&draft).is_ok() {
                    self.editing_hotkey = false;
                    self.save_shots(shots, path);
                }
                self.sync_hotkey(shots);
                SetupEffect::None
            }
            SetupMsg::ToggleFolder(i) => {
                if let Some((_, on)) = self.folders.get_mut(i) {
                    *on = !*on;
                }
                SetupEffect::None
            }
            SetupMsg::AddFolder => SetupEffect::PickWatchedFolder,
            SetupMsg::FolderAdded(Some(p)) => {
                match self.folders.iter_mut().find(|(f, _)| *f == p) {
                    Some((_, on)) => *on = true,
                    None => self.folders.push((p, true)),
                }
                SetupEffect::None
            }
            SetupMsg::Done => {
                let answers = self.answers(shots);
                self.finish(&answers, path)
            }
            SetupMsg::UseRecommended => {
                let Some(home) = self.home.clone() else {
                    // No home folder to build the recommendation from: keep
                    // what is on screen.
                    let answers = self.answers(shots);
                    return self.finish(&answers, path);
                };
                let mut answers = recommended_setup_answers(&home);
                if !self.new_profile {
                    // An existing profile keeps the theme it has.
                    answers.theme = self.theme;
                }
                shots.set_enabled(false);
                shots.settings.hotkey = answers.hotkey.clone();
                shots.settings.folder = Some(answers.screenshot_folder.clone());
                shots.set_enabled(answers.hotkey_enabled);
                self.sync_hotkey(shots);
                self.theme = answers.theme;
                self.folder_text = answers.screenshot_folder.display().to_string();
                self.folders = self
                    .folders
                    .iter()
                    .map(|(p, _)| (p.clone(), answers.watched_folders.contains(p)))
                    .collect();
                self.finish(&answers, path)
            }
        }
    }

    fn sync_hotkey(&mut self, shots: &ScreenshotState) {
        self.hotkey_enabled = shots.settings.hotkey_enabled;
        self.hotkey = shots.settings.hotkey.clone();
        self.hotkey_draft = shots.settings.hotkey.clone();
        self.hotkey_error = shots.hotkey_error.clone();
    }

    /// The answers on screen now.
    fn answers(&self, shots: &ScreenshotState) -> SetupAnswers {
        SetupAnswers {
            theme: self.theme,
            screenshot_folder: self
                .folder_path()
                .or_else(|| shots.settings.folder.clone())
                .unwrap_or_default(),
            hotkey_enabled: shots.settings.hotkey_enabled,
            hotkey: shots.settings.hotkey.clone(),
            watched_folders: self.watched(),
        }
    }
}

impl Gallery {
    /// Open the setup window, filled in from the saved settings. Worker code
    /// calls this at startup while setup is not done, and from Preferences.
    pub(super) fn open_setup_wizard(&mut self) {
        let path = self.setup_settings_path();
        let new_profile = path.as_ref().is_none_or(|p| !p.exists());
        let settings = path.as_deref().map(Settings::load).unwrap_or_default();
        if self.shots.home.is_none() {
            self.shots.home = std::env::var_os("HOME")
                .filter(|h| !h.is_empty())
                .map(PathBuf::from);
        }
        self.shots.settings = settings.screenshot.clone();
        self.shots.hotkey_draft = settings.screenshot.hotkey.clone();
        self.shots.first_run = false;
        self.setup = Some(SetupWizard::open(
            &settings,
            new_profile,
            self.shots.home.clone(),
            &self.shots,
        ));
    }

    /// Keep `watched_folders` in the settings file equal to the library's
    /// roots file. The roots file is the one source of truth (it carries each
    /// root's identity and the add, remove and relocate rules); the settings
    /// copy is derived from it after every change, so setup reads a list that
    /// is current. Nothing is written when the library has not been read
    /// (no roots yet, never seen any), when the settings file does not exist
    /// (a new profile stays new) or cannot be read (it is never overwritten),
    /// or when the copy already matches.
    pub(super) fn mirror_watched_folders(&mut self) {
        // The setup window keeps the folders it could not add saved, so the
        // user can retry; it is left alone while it is open.
        if self.setup.is_some() {
            return;
        }
        let Some(snapshot) = &self.library_snapshot else {
            return;
        };
        // A row with no id is the library's read-failure row, not a root.
        if snapshot.roots.iter().any(|r| r.id.is_empty()) {
            return;
        }
        let paths = super::watched_folder_paths(snapshot);
        if self.watched_mirror.as_ref() == Some(&paths) {
            return;
        }
        let seen_roots = self.watched_mirror.as_ref().is_some_and(|p| !p.is_empty());
        if paths.is_empty() && !seen_roots {
            return;
        }
        let Some(path) = self.setup_settings_path().filter(|p| p.exists()) else {
            return;
        };
        let Ok(mut settings) = Settings::try_load(&path) else {
            return;
        };
        if settings.watched_folders != paths {
            settings.watched_folders = paths.clone();
            if settings.save(&path).is_err() {
                return;
            }
        }
        self.watched_mirror = Some(paths);
    }

    fn setup_settings_path(&self) -> Option<PathBuf> {
        self.config
            .performance
            .path
            .clone()
            .or_else(|| self.config.prefs_path.clone())
    }

    pub(super) fn setup_update(&mut self, msg: SetupMsg) -> Task<Message> {
        let path = self.setup_settings_path();
        let Some(wizard) = self.setup.as_mut() else {
            return Task::none();
        };
        match wizard.update(msg, &mut self.shots, path.as_deref()) {
            SetupEffect::None => Task::none(),
            SetupEffect::Theme(choice) => self.update(Message::ThemeChoice(choice)),
            SetupEffect::Closed { theme } => {
                self.setup = None;
                self.update(Message::ThemeChoice(theme))
            }
            SetupEffect::PickScreenshotFolder(start) => {
                Task::perform(pick_folder("Screenshot folder", start), |p| {
                    Message::Setup(SetupMsg::FolderPicked(p))
                })
            }
            SetupEffect::PickWatchedFolder => Task::perform(pick_folder("Add Folder", None), |p| {
                Message::Setup(SetupMsg::FolderAdded(p))
            }),
            SetupEffect::Finished { watched, theme } => {
                let surface = self.config.library.clone();
                let closed = wizard.add_folders(surface.as_deref(), &watched, path.as_deref());
                if !closed {
                    // The wizard stays open on its Done page with the error.
                    return self.update(Message::ThemeChoice(theme));
                }
                self.setup = None;
                self.shots.first_run = false;
                let theme_task = self.update(Message::ThemeChoice(theme));
                Task::batch([theme_task, self.library_tick()])
            }
        }
    }

    /// The setup window as a layer over the gallery.
    pub(super) fn setup_wizard_layer(&self) -> Option<Element<'_, Message>> {
        let w = self.setup.as_ref()?;
        let m = self.m();
        let t = theme::tokens();
        let small = |s: &str| text(s.to_owned()).size(m.text.small).color(t.hist_text);
        let btn = |label: &str, msg: SetupMsg| {
            button(text(label.to_owned()).size(m.text.body))
                .style(theme::raised)
                .padding([m.pad * 0.5, m.pad * 2.0])
                .on_press(Message::Setup(msg))
        };
        let pick = |face: &str, on: bool, msg: SetupMsg| {
            button(text(face.to_owned()).size(m.text.body))
                .style(if on { theme::tool_on } else { theme::raised })
                .padding([m.pad * 0.5, m.pad * 2.0])
                .on_press(Message::Setup(msg))
        };
        let (title, desc, body): (&str, &str, Element<'_, Message>) = match w.page {
            SetupPage::Theme => {
                let sel = w.selected_theme();
                let c = column![row![
                    pick(
                        "Follow system",
                        sel == Some(ThemeChoice::Auto),
                        SetupMsg::Theme(ThemeChoice::Auto)
                    ),
                    pick(
                        "Classic Light",
                        sel == Some(ThemeChoice::ClassicLight),
                        SetupMsg::Theme(ThemeChoice::ClassicLight)
                    ),
                    pick(
                        "Dark",
                        sel == Some(ThemeChoice::Dark),
                        SetupMsg::Theme(ThemeChoice::Dark)
                    ),
                    pick(
                        "Pro grey",
                        sel == Some(ThemeChoice::Pro),
                        SetupMsg::Theme(ThemeChoice::Pro)
                    ),
                    pick(
                        "OLED Black",
                        sel == Some(ThemeChoice::Oled),
                        SetupMsg::Theme(ThemeChoice::Oled)
                    ),
                ]
                .spacing(m.pad)
                .wrap()]
                .spacing(m.pad);
                (
                    "Choose a look",
                    "Pick how Fotella looks. You can change it later in Settings.",
                    c.into(),
                )
            }
            SetupPage::Screenshot => {
                let (line, bad) = w.hotkey_line();
                let status =
                    text(line)
                        .size(m.text.small)
                        .color(if bad { t.warn } else { t.hist_text });
                let mut c = column![
                    small("Screenshot folder"),
                    row![
                        text_input("~/Pictures/Fotella/Screenshots/", &w.folder_text)
                            .size(m.text.body)
                            .on_input(|s| Message::Setup(SetupMsg::FolderText(s))),
                        btn("Choose...", SetupMsg::ChooseFolder),
                    ]
                    .spacing(m.pad)
                    .align_y(Alignment::Center),
                    small("Fotella makes the folder if it is not there."),
                    row![
                        small("Hotkey"),
                        pick("On", w.hotkey_enabled, SetupMsg::HotkeyOn(true)),
                        pick("Off", !w.hotkey_enabled, SetupMsg::HotkeyOn(false)),
                        text(w.hotkey.clone()).size(m.text.body),
                        btn("Change...", SetupMsg::ChangeHotkey),
                    ]
                    .spacing(m.pad)
                    .align_y(Alignment::Center),
                ]
                .spacing(m.pad);
                if w.editing_hotkey {
                    let field: Element<'_, Message> = if w.recording {
                        text("Press the new hotkey (Esc to stop)...")
                            .size(m.text.body)
                            .into()
                    } else {
                        text_input("Cmd+Option+Shift+S", &w.hotkey_draft)
                            .size(m.text.body)
                            .on_input(|s| Message::Setup(SetupMsg::HotkeyDraft(s)))
                            .on_submit(Message::Setup(SetupMsg::ApplyHotkey))
                            .into()
                    };
                    c = c.push(
                        row![
                            field,
                            pick(
                                if w.recording { "Stop" } else { "Record" },
                                w.recording,
                                SetupMsg::Record
                            ),
                            btn("Apply", SetupMsg::ApplyHotkey),
                        ]
                        .spacing(m.pad)
                        .align_y(Alignment::Center),
                    );
                }
                c = c
                    .push(status)
                    .push(small("The hotkey works while Fotella is running."));
                (
                    "Screenshots",
                    "Choose where screenshots are saved and the hotkey that takes them.",
                    c.into(),
                )
            }
            SetupPage::Folders => {
                let mut c = column![small(
                    "Fotella scans the ticked folders each time it starts."
                )]
                .spacing(m.pad);
                for (i, (p, on)) in w.folders.iter().enumerate() {
                    c = c.push(
                        checkbox(*on)
                            .label(p.display().to_string())
                            .on_toggle(move |_| Message::Setup(SetupMsg::ToggleFolder(i)))
                            .size(m.text.body)
                            .text_size(m.text.body),
                    );
                }
                c = c
                    .push(btn("Add Folder...", SetupMsg::AddFolder))
                    .push(small(
                        "Fotella puts a hidden .fotella-root file in each folder.",
                    ));
                (
                    "Folders to scan",
                    "Choose the folders Fotella keeps in your library.",
                    c.into(),
                )
            }
            SetupPage::Done => {
                let watched = w.watched();
                let folders = if watched.is_empty() {
                    "none".to_owned()
                } else {
                    watched
                        .iter()
                        .map(|p| p.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let (hk, _) = w.hotkey_line();
                let c = column![
                    text(format!("Look: {}", theme_name(w.theme))).size(m.text.body),
                    text(format!("Screenshots: {}", w.folder_text)).size(m.text.body),
                    text(format!("Hotkey: {} ({hk})", w.hotkey)).size(m.text.body),
                    text(format!("Folders: {folders}")).size(m.text.body),
                ]
                .spacing(m.pad);
                (
                    "All set",
                    "Check your choices, then press Done to start using Fotella.",
                    c.into(),
                )
            }
        };
        let last = w.page == SetupPage::Done;
        let step = match w.page {
            SetupPage::Theme => 1,
            SetupPage::Screenshot => 2,
            SetupPage::Folders => 3,
            SetupPage::Done => 4,
        };
        let primary = |label: &str, msg: SetupMsg| {
            button(text(label.to_owned()).size(m.text.body))
                .style(theme::share)
                .padding([m.pad * 0.5, m.pad * 3.0])
                .on_press(Message::Setup(msg))
        };
        let nav = row![
            btn("Back", SetupMsg::Back),
            space().width(Length::Fill),
            btn("Close", SetupMsg::Close),
            btn("Use Recommended Settings", SetupMsg::UseRecommended),
            if last {
                primary("Done", SetupMsg::Done)
            } else {
                primary("Next", SetupMsg::Next)
            },
        ]
        .spacing(m.pad)
        .align_y(Alignment::Center);
        let group = container(body)
            .padding(m.pad * 1.5)
            .width(Length::Fill)
            .style(theme::popup);
        let mut top = column![
            small(&format!("Step {step} of 4")),
            text(title).size(m.text.title + 8.0),
            text(desc).size(m.text.body).color(t.hist_text),
            group,
        ]
        .spacing(m.pad);
        if let Some(e) = &w.error {
            top = top.push(text(e.clone()).size(m.text.small).color(t.warn));
        }
        // The card fills the width up to a cap, so the centred outer
        // container places it; the top part scrolls when the window is short.
        let card = column![scrollable(top.width(Length::Fill)).width(Length::Fill), nav]
            .spacing(m.pad * 2.0)
            .width(Length::Fill);
        let card_w = (m.side_w * 2.0).clamp(520.0, 640.0);
        Some(opaque(mouse_area(
            container(
                container(card)
                    .padding(m.gutter * 2.0)
                    .width(Length::Fill)
                    .max_width(card_w)
                    .style(theme::popup),
            )
            .padding(m.gutter)
            .center(Length::Fill)
            .style(|_| container::Style::default().background(theme::tokens().canvas)),
        )))
    }
}

fn theme_name(t: ThemeChoice) -> &'static str {
    match t {
        ThemeChoice::Auto => "Follow system",
        ThemeChoice::ClassicLight => "Classic Light",
        ThemeChoice::Dark => "Dark",
        ThemeChoice::Pro => "Pro grey",
        ThemeChoice::Oled => "OLED Black",
    }
}

pub(super) async fn pick_folder(title: &'static str, start: Option<PathBuf>) -> Option<PathBuf> {
    let mut dialog = rfd::AsyncFileDialog::new().set_title(title);
    if let Some(dir) = start
        .as_deref()
        .and_then(|p| p.ancestors().find(|a| a.is_dir()))
    {
        dialog = dialog.set_directory(dir);
    }
    dialog.pick_folder().await.map(|h| h.path().to_path_buf())
}

pub(super) async fn pick_save_pdf(
    title: &'static str,
    current: Option<PathBuf>,
    default_name: &str,
) -> Option<PathBuf> {
    let mut dialog = rfd::AsyncFileDialog::new()
        .set_title(title)
        .add_filter("PDF", &["pdf"]);
    let file_name = current
        .as_deref()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .unwrap_or(default_name);
    dialog = dialog.set_file_name(file_name);
    if let Some(dir) = current
        .as_deref()
        .and_then(|p| p.ancestors().find(|a| a.is_dir()))
    {
        dialog = dialog.set_directory(dir);
    }
    dialog.save_file().await.map(|h| h.path().to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screenshot::{RegisterError, Registrar};
    use fotella_core::CURRENT_SETUP_VERSION;

    struct Fake {
        fail: bool,
    }

    impl Registrar for Fake {
        fn register(&mut self, _: &str) -> Result<u32, RegisterError> {
            if self.fail {
                Err(RegisterError::Taken)
            } else {
                Ok(7)
            }
        }
        fn unregister(&mut self, _: &str) -> Result<(), String> {
            Ok(())
        }
    }

    struct Rig {
        dir: PathBuf,
        path: PathBuf,
        shots: ScreenshotState,
        w: SetupWizard,
    }

    fn rig(tag: &str, fail: bool, hotkey_on: bool) -> Rig {
        let dir = std::env::temp_dir().join(format!("fotella-setup-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let path = dir.join("settings.json");
        let mut settings = Settings::default();
        settings.screenshot.hotkey_enabled = hotkey_on;
        let mut shots = ScreenshotState::live(settings.screenshot.clone(), Some(home.clone()));
        shots.boot(Ok(Box::new(Fake { fail })));
        let w = SetupWizard::open(&settings, true, Some(home), &shots);
        Rig {
            dir,
            path,
            shots,
            w,
        }
    }

    impl Rig {
        fn send(&mut self, m: SetupMsg) -> SetupEffect {
            self.w.update(m, &mut self.shots, Some(&self.path))
        }
        fn disk(&self) -> Settings {
            Settings::try_load(&self.path).unwrap()
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn theme_click_is_saved() {
        let mut r = rig("theme", false, true);
        assert_eq!(
            r.send(SetupMsg::Theme(ThemeChoice::Dark)),
            SetupEffect::Theme(ThemeChoice::Dark)
        );
        assert_eq!(r.disk().presentation.theme, ThemeChoice::Dark);
        r.send(SetupMsg::Theme(ThemeChoice::Auto));
        assert_eq!(r.disk().presentation.theme, ThemeChoice::Auto);
        assert_eq!(r.disk().setup_version, 0);
    }

    #[test]
    fn all_five_themes_are_selectable_in_setup() {
        let mut r = rig("pro", false, true);
        for choice in [
            ThemeChoice::Auto,
            ThemeChoice::ClassicLight,
            ThemeChoice::Dark,
            ThemeChoice::Pro,
            ThemeChoice::Oled,
        ] {
            r.w.theme = choice;
            assert_eq!(r.w.selected_theme(), Some(choice));
        }
        r.send(SetupMsg::Theme(ThemeChoice::Oled));
        assert_eq!(r.disk().presentation.theme, ThemeChoice::Oled);
    }

    #[test]
    fn folder_edit_and_hotkey_off_are_saved() {
        let mut r = rig("shots", false, true);
        let typed = r.dir.join("shots-here");
        r.send(SetupMsg::FolderText(typed.display().to_string()));
        r.send(SetupMsg::HotkeyOn(false));
        let d = r.disk();
        assert_eq!(d.screenshot.folder, Some(typed));
        assert!(!d.screenshot.hotkey_enabled);
        assert_eq!(r.w.hotkey_line(), ("Off".to_owned(), false));
    }

    #[test]
    fn registration_failure_shows_text_and_does_not_block_next() {
        let mut r = rig("fail", true, false);
        r.send(SetupMsg::Next);
        assert_eq!(r.w.page, SetupPage::Screenshot);
        r.send(SetupMsg::HotkeyOn(true));
        let (line, bad) = r.w.hotkey_line();
        assert!(bad && line.contains("already used"), "{line}");
        r.send(SetupMsg::Next);
        assert_eq!(r.w.page, SetupPage::Folders);
    }

    #[test]
    fn done_saves_folders_and_version() {
        let mut r = rig("done", false, true);
        let extra = r.dir.join("extra");
        r.send(SetupMsg::FolderAdded(Some(extra.clone())));
        r.send(SetupMsg::ToggleFolder(1)); // Desktop on
        let fx = r.send(SetupMsg::Done);
        assert!(matches!(fx, SetupEffect::Finished { .. }));
        let d = r.disk();
        assert_eq!(d.setup_version, CURRENT_SETUP_VERSION);
        let home = r.w.home.clone().unwrap();
        assert_eq!(
            d.watched_folders,
            vec![home.join("Pictures"), home.join("Desktop"), extra]
        );
    }

    #[test]
    fn closing_without_done_leaves_version_zero() {
        let mut r = rig("close", false, true);
        let original = r.w.original_theme;
        r.send(SetupMsg::Theme(ThemeChoice::Dark));
        r.send(SetupMsg::Next);
        assert_eq!(
            r.send(SetupMsg::Close),
            SetupEffect::Closed { theme: original }
        );
        assert_eq!(r.disk().setup_version, 0);
    }

    #[test]
    fn close_restores_the_theme_active_before_the_window_opened() {
        let mut r = rig("closetheme", false, true);
        // Start from a saved Light theme, then preview two others.
        r.w.original_theme = ThemeChoice::ClassicLight;
        r.w.theme = ThemeChoice::ClassicLight;
        r.send(SetupMsg::Theme(ThemeChoice::ClassicLight));
        r.send(SetupMsg::Theme(ThemeChoice::Dark));
        r.send(SetupMsg::Theme(ThemeChoice::Auto));
        assert_eq!(r.disk().presentation.theme, ThemeChoice::Auto);
        let fx = r.send(SetupMsg::Close);
        assert_eq!(
            fx,
            SetupEffect::Closed {
                theme: ThemeChoice::ClassicLight
            }
        );
        assert_eq!(r.w.theme, ThemeChoice::ClassicLight);
        assert_eq!(r.disk().presentation.theme, ThemeChoice::ClassicLight);
        assert_eq!(r.disk().setup_version, 0);
    }

    #[test]
    fn use_recommended_saves_recommended_values() {
        let mut r = rig("rec", false, false);
        r.send(SetupMsg::Theme(ThemeChoice::Dark));
        let home = r.w.home.clone().unwrap();
        let fx = r.send(SetupMsg::UseRecommended);
        assert!(matches!(fx, SetupEffect::Finished { .. }));
        let d = r.disk();
        let rec = recommended_setup_answers(&home);
        assert_eq!(d.setup_version, 1);
        assert_eq!(d.presentation.theme, ThemeChoice::Auto);
        assert_eq!(d.screenshot.folder, Some(rec.screenshot_folder));
        assert!(d.screenshot.hotkey_enabled);
        assert_eq!(d.screenshot.hotkey, rec.hotkey);
        assert_eq!(d.watched_folders, rec.watched_folders);
    }

    #[test]
    fn recording_a_key_sets_applies_and_saves_the_hotkey() {
        let mut r = rig("record", false, true);
        r.send(SetupMsg::ChangeHotkey);
        r.send(SetupMsg::Record);
        assert!(r.w.recording);
        // Keys that do not finish: a modifier, a bad key.
        r.send(SetupMsg::Captured(Capture::Ignore));
        assert!(r.w.recording);
        r.send(SetupMsg::Captured(Capture::Rejected("nope".to_owned())));
        assert!(r.w.recording);
        assert_eq!(r.w.hotkey_error.as_deref(), Some("nope"));
        r.send(SetupMsg::Captured(Capture::Got("Cmd+Ctrl+K".to_owned())));
        assert!(!r.w.recording);
        assert!(!r.w.editing_hotkey, "applied, so the field closes");
        assert_eq!(r.w.hotkey, "Cmd+Ctrl+K");
        assert_eq!(r.w.hotkey_error, None);
        assert_eq!(r.disk().screenshot.hotkey, "Cmd+Ctrl+K");
    }

    #[test]
    fn recording_cancel_and_ignored_keys_change_nothing() {
        let mut r = rig("recordcancel", false, true);
        let before = r.w.hotkey.clone();
        r.send(SetupMsg::ChangeHotkey);
        r.send(SetupMsg::Record);
        r.send(SetupMsg::Captured(Capture::Cancel));
        assert!(!r.w.recording);
        assert_eq!(r.w.hotkey, before);
        // Keys while not recording are ignored.
        r.send(SetupMsg::Captured(Capture::Got("Cmd+J".to_owned())));
        assert_eq!(r.w.hotkey, before);
        // Record twice stops.
        r.send(SetupMsg::Record);
        r.send(SetupMsg::Record);
        assert!(!r.w.recording);
    }

    #[test]
    fn recording_a_taken_key_keeps_the_old_hotkey_and_shows_the_error() {
        let mut r = rig("recordfail", true, true);
        let before = r.w.hotkey.clone();
        r.send(SetupMsg::ChangeHotkey);
        r.send(SetupMsg::Record);
        r.send(SetupMsg::Captured(Capture::Got("Cmd+Ctrl+K".to_owned())));
        assert!(!r.w.recording);
        assert!(r.w.editing_hotkey, "the apply failed, so the field stays");
        assert_eq!(r.w.hotkey, before);
        let (line, bad) = r.w.hotkey_line();
        assert!(bad && line.contains("already used"), "{line}");
    }

    #[test]
    fn off_then_done_is_stored_false_and_reloads_false() {
        let mut r = rig("offdone", false, true);
        r.send(SetupMsg::HotkeyOn(false));
        assert!(!r.disk().screenshot.hotkey_enabled, "saved at once");
        let fx = r.send(SetupMsg::Done);
        assert!(matches!(fx, SetupEffect::Finished { .. }));
        let d = r.disk();
        assert!(!d.screenshot.hotkey_enabled);
        assert_eq!(d.setup_version, CURRENT_SETUP_VERSION);
        // Reload: a new state and a new window from the file.
        let shots = ScreenshotState::live(d.screenshot.clone(), r.w.home.clone());
        assert!(!shots.settings.hotkey_enabled);
        assert!(shots.menu_shortcut().is_none());
        let w = SetupWizard::open(&d, false, r.w.home.clone(), &shots);
        assert!(!w.hotkey_enabled);
        assert_eq!(w.hotkey_line(), ("Off".to_owned(), false));
    }

    #[test]
    fn off_with_a_changed_hotkey_text_stays_off() {
        let mut r = rig("offchange", false, true);
        r.send(SetupMsg::HotkeyOn(false));
        r.send(SetupMsg::ChangeHotkey);
        r.send(SetupMsg::HotkeyDraft("Cmd+Ctrl+K".to_owned()));
        r.send(SetupMsg::ApplyHotkey);
        let d = r.disk();
        assert!(!d.screenshot.hotkey_enabled);
        assert_eq!(d.screenshot.hotkey, "Cmd+Ctrl+K");
        r.send(SetupMsg::Done);
        assert!(!r.disk().screenshot.hotkey_enabled);
    }

    struct Adder(Option<&'static str>);

    impl crate::gallery::LibrarySurface for Adder {
        fn snapshot(&self) -> crate::gallery::LibrarySnapshot {
            Default::default()
        }
        fn start_scan(&self) -> Result<(), String> {
            Ok(())
        }
        fn reread(&self) {}
        fn pick_add_folder(&self) -> Result<(), String> {
            Ok(())
        }
        fn add_watched_folder(&self, _: &Path) -> Result<(), String> {
            self.0.map_or(Ok(()), |e| Err(e.to_owned()))
        }
        fn pick_add_file(&self) -> Result<(), String> {
            Ok(())
        }
        fn remove_root(&self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn pick_root(&self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn refresh_sources(&self) -> Result<(), String> {
            Ok(())
        }
        fn import_folder(&self, _: &Path, _: bool) -> Result<(), String> {
            Ok(())
        }
        fn erase_shoot(&self, _: &str) -> Result<(), String> {
            Ok(())
        }
    }

    /// Press Done, then apply the finish the way the gallery does.
    fn finish_with(r: &mut Rig, surface: Option<&dyn crate::gallery::LibrarySurface>) -> bool {
        let SetupEffect::Finished { watched, .. } = r.send(SetupMsg::Done) else {
            panic!("Done finishes");
        };
        let path = r.path.clone();
        r.w.add_folders(surface, &watched, Some(&path))
    }

    #[test]
    fn failed_folder_add_keeps_wizard_open_and_reopens_setup() {
        let mut r = rig("addfail", false, true);
        let home = r.w.home.clone().unwrap();
        let closed = finish_with(&mut r, Some(&Adder(Some("disk full"))));
        assert!(!closed);
        assert_eq!(r.w.page, SetupPage::Done);
        let e = r.w.error.clone().unwrap();
        assert!(
            e.contains(&home.join("Pictures").display().to_string()),
            "{e}"
        );
        assert!(e.contains("disk full"), "{e}");
        let d = r.disk();
        assert_eq!(d.setup_version, 0);
        assert_eq!(d.watched_folders, r.w.watched());
        // Retry with a library that works.
        assert!(finish_with(&mut r, Some(&Adder(None))));
        assert_eq!(
            r.disk().setup_version,
            CURRENT_SETUP_VERSION,
            "Done again marks setup done"
        );
    }

    #[test]
    fn missing_library_surface_says_so_and_stays_open() {
        let mut r = rig("nolib", false, true);
        assert!(!finish_with(&mut r, None));
        let e = r.w.error.clone().unwrap();
        assert!(
            e.contains("This library cannot add a folder from setup"),
            "{e}"
        );
        assert_eq!(r.disk().setup_version, 0);
    }

    #[test]
    fn successful_folder_add_closes_and_keeps_version() {
        let mut r = rig("addok", false, true);
        assert!(finish_with(&mut r, Some(&Adder(None))));
        assert_eq!(r.disk().setup_version, CURRENT_SETUP_VERSION);
        assert!(r.w.error.is_none());
    }
}
