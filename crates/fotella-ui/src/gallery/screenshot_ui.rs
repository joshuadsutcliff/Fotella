//! The screenshot feature's side of the gallery: the update rules, the
//! first-run folder question and the alert layer. The hotkey, capture and
//! permission code is in [`crate::screenshot`]; the Tools menu items are in
//! `shell.rs` and the settings section is in `settings_panel.rs`.
//!
//! Everything here is inert unless [`Gallery::enable_screenshots`] ran, which
//! only [`super::run`] does. A gallery built by a test or a scripted run
//! registers no hotkey, shows no question and never captures.

use iced::widget::{button, column, container, mouse_area, opaque, row, space, text};
use iced::{Element, Length, Task};

use super::{Gallery, Message};
use crate::screenshot::{self, Prepared, ScreenshotMsg, ScreenshotState, MAC_ONLY};
use crate::theme;

fn wrap(msg: ScreenshotMsg) -> Message {
    Message::Screenshot(msg)
}

impl Gallery {
    /// Turn the screenshot service on for the running app: load the saved
    /// settings, ask for the first-run folder when none is saved, and start
    /// the hotkey from inside the event loop (a message, not a call here).
    pub(super) fn enable_screenshots(&mut self) -> Task<Message> {
        let viewer_alone = self.config.viewer.is_some() && self.config.library.is_none();
        if self.config.smoke || !self.config.edit_script.is_empty() || viewer_alone {
            return Task::none();
        }
        let settings = self
            .screenshot_path()
            .map(|p| fotella_core::Settings::load(&p).screenshot)
            .unwrap_or_default();
        let home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(std::path::PathBuf::from);
        self.shots = ScreenshotState::live(settings, home);
        // The setup window asks for the folder; the old modal is gone.
        self.shots.first_run = false;
        Task::done(wrap(ScreenshotMsg::Boot))
    }

    /// A key press while a hotkey field is recording: the setup window's
    /// field first, then the settings panel's. `None` when nothing records,
    /// so the key goes on to the shortcuts.
    pub(super) fn record_hotkey_key(
        &mut self,
        physical: &iced::keyboard::key::Physical,
        modifiers: iced::keyboard::Modifiers,
    ) -> Option<Task<Message>> {
        if self.panel.is_none() {
            // A closed panel cannot show that it is recording.
            self.shots.recording = false;
        }
        let setup = self.setup.as_ref().is_some_and(|w| w.recording);
        if !setup && !self.shots.recording {
            return None;
        }
        let capture = screenshot::capture_hotkey(physical, modifiers);
        Some(if setup {
            self.setup_update(super::setup_wizard::SetupMsg::Captured(capture))
        } else {
            self.screenshot_update(ScreenshotMsg::HotkeyCaptured(capture))
        })
    }

    /// Start the hotkey service with `registrar` (the OS one, or a fake in
    /// tests). A hotkey that does not register is reported in the status line
    /// and in an alert that needs a click.
    pub(super) fn boot_hotkey(
        &mut self,
        registrar: Result<Box<dyn screenshot::Registrar>, String>,
    ) {
        self.shots.boot(registrar);
        if let Some(e) = self.shots.hotkey_error.clone() {
            self.status = format!("Screenshot hotkey: {e}");
            self.shots.alert = Some(format!("The screenshot hotkey is off. {e}"));
        }
    }

    /// The settings file the screenshot settings are read from and saved to.
    fn screenshot_path(&self) -> Option<std::path::PathBuf> {
        self.config
            .performance
            .path
            .clone()
            .or_else(|| self.config.prefs_path.clone())
    }

    /// Say `message` in the status line and keep it for the settings panel.
    fn shot_say(&mut self, message: String) {
        self.status = message.clone();
        self.shots.notice = message;
    }

    /// Save the screenshot settings; the outcome joins the notice on failure.
    fn shot_save(&mut self) {
        let Some(path) = self.screenshot_path() else {
            return;
        };
        if let Err(e) = crate::prefs::save_screenshot(&path, &self.shots.settings) {
            self.shot_say(format!("Could not save to {}: {e}.", path.display()));
        }
    }

    /// The Take Screenshot menu item: live on macOS in the running app.
    pub(super) fn screenshot_offer(&self) -> (Option<Message>, &'static str) {
        if !screenshot::SUPPORTED {
            (None, MAC_ONLY)
        } else if !self.shots.live {
            (None, "Screenshots are off in this run")
        } else {
            (Some(wrap(ScreenshotMsg::Take)), "")
        }
    }

    pub(super) fn screenshot_update(&mut self, msg: ScreenshotMsg) -> Task<Message> {
        if !self.shots.live {
            return Task::none();
        }
        match msg {
            ScreenshotMsg::Boot => {
                self.boot_hotkey(screenshot::new_registrar());
                Task::none()
            }
            ScreenshotMsg::HotkeyPressed(id) => {
                if self.shots.is_hotkey(id) {
                    self.take_screenshot()
                } else {
                    Task::none()
                }
            }
            ScreenshotMsg::Take => self.take_screenshot(),
            ScreenshotMsg::Captured(result) => {
                self.shots.busy = false;
                match result {
                    Ok(path) => self.shot_say(format!("Screenshot saved to {}.", path.display())),
                    Err(e) => self.shot_say(format!("Screenshot failed: {e}")),
                }
                Task::none()
            }
            ScreenshotMsg::Enabled(on) => {
                self.shots.set_enabled(on);
                if let Some(e) = self.shots.hotkey_error.clone() {
                    self.status = format!("Screenshot hotkey: {e}");
                }
                self.shot_save();
                Task::none()
            }
            ScreenshotMsg::HotkeyDraft(text) => {
                self.shots.hotkey_draft = text;
                Task::none()
            }
            ScreenshotMsg::ApplyHotkey => {
                let draft = self.shots.hotkey_draft.clone();
                match self.shots.apply_hotkey(&draft) {
                    Ok(()) => {
                        self.shots.hotkey_draft = self.shots.settings.hotkey.clone();
                        self.shot_say(format!("Screenshot hotkey set to {}.", draft.trim()));
                        self.shot_save();
                    }
                    Err(e) => self.status = format!("Screenshot hotkey: {e}"),
                }
                Task::none()
            }
            ScreenshotMsg::ChooseFolder => {
                let start = self
                    .shots
                    .folder()
                    .map(std::path::Path::to_path_buf)
                    .or_else(|| self.shots.default_folder());
                Task::perform(
                    async move {
                        let mut dialog = rfd::AsyncFileDialog::new().set_title("Screenshot folder");
                        // The default folder may not exist yet; start at the
                        // nearest folder that does.
                        if let Some(dir) = start
                            .as_deref()
                            .and_then(|p| p.ancestors().find(|a| a.is_dir()))
                        {
                            dialog = dialog.set_directory(dir);
                        }
                        dialog.pick_folder().await.map(|h| h.path().to_path_buf())
                    },
                    |chosen| wrap(ScreenshotMsg::FolderChosen(chosen)),
                )
            }
            ScreenshotMsg::FolderChosen(Some(folder)) => {
                self.choose_folder(folder);
                Task::none()
            }
            ScreenshotMsg::FolderChosen(None) => Task::none(),
            ScreenshotMsg::UseDefaultFolder => {
                if let Some(folder) = self.shots.default_folder() {
                    self.choose_folder(folder);
                }
                Task::none()
            }
            ScreenshotMsg::Record => {
                self.shots.recording = !self.shots.recording;
                self.shots.hotkey_error = None;
                Task::none()
            }
            ScreenshotMsg::HotkeyCaptured(capture) => {
                let shots = &mut self.shots;
                if screenshot::settle_capture(
                    &mut shots.recording,
                    &mut shots.hotkey_draft,
                    &mut shots.hotkey_error,
                    capture,
                ) {
                    return self.screenshot_update(ScreenshotMsg::ApplyHotkey);
                }
                Task::none()
            }
            ScreenshotMsg::DismissAlert => {
                self.shots.alert = None;
                Task::none()
            }
        }
    }

    fn choose_folder(&mut self, folder: std::path::PathBuf) {
        self.shots.first_run = false;
        self.shot_say(format!(
            "Screenshots will be saved to {}.",
            folder.display()
        ));
        self.shots.settings.folder = Some(folder);
        self.shot_save();
    }

    /// Take a screenshot now: the checks, then the capture on its own thread.
    fn take_screenshot(&mut self) -> Task<Message> {
        if !screenshot::SUPPORTED {
            self.shot_say(MAC_ONLY.to_owned());
            return Task::none();
        }
        if self.shots.busy {
            return Task::none();
        }
        match self.shots.prepare_capture(
            screenshot::preflight,
            screenshot::request_access,
            screenshot::local_stamp(),
        ) {
            Prepared::NeedsFolder => {
                // One question, one time: the setup window asks for the folder.
                self.open_setup_wizard();
                self.shot_say("Choose a screenshot folder first.".to_owned());
                Task::none()
            }
            Prepared::NoPermission(message) => {
                self.shot_say(message.clone());
                self.shots.alert = Some(message);
                Task::none()
            }
            Prepared::Failed(message) => {
                self.shot_say(message);
                Task::none()
            }
            Prepared::Ready(path) => {
                self.shots.busy = true;
                Task::perform(
                    async move {
                        let (tx, rx) = iced::futures::channel::oneshot::channel();
                        let spawned = std::thread::Builder::new()
                            .name("fotella-screenshot".into())
                            .spawn(move || {
                                let _ = tx.send(screenshot::capture(&path).map(|()| path));
                            });
                        if let Err(e) = spawned {
                            return Err(format!("the capture thread did not start: {e}"));
                        }
                        rx.await
                            .unwrap_or_else(|_| Err("the capture thread ended early".to_owned()))
                    },
                    |result| wrap(ScreenshotMsg::Captured(result)),
                )
            }
        }
    }

    /// A centred card over a scrim that swallows clicks to what is below.
    fn shot_modal<'a>(&self, card: Element<'a, Message>) -> Element<'a, Message> {
        let m = self.m();
        opaque(
            mouse_area(
                container(container(card).padding(m.gutter * 2.0).style(theme::popup))
                    .center(Length::Fill)
                    .style(|_| container::Style::default().background(theme::tokens().scrim)),
            )
            .on_press(Message::Screenshot(ScreenshotMsg::FolderChosen(None))),
        )
    }

    /// A message that needs a click: no permission, or a hotkey that failed.
    pub(super) fn screenshot_alert(&self) -> Option<Element<'_, Message>> {
        let message = self.shots.alert.as_ref()?;
        let m = self.m();
        let card = column![
            text(message.clone()).size(m.text.body),
            row![
                space().width(Length::Fill),
                button(text("OK").size(m.text.body))
                    .style(theme::raised)
                    .padding([m.pad * 0.5, m.pad * 2.0])
                    .on_press(wrap(ScreenshotMsg::DismissAlert)),
            ],
        ]
        .spacing(m.pad * 2.0)
        .max_width(m.side_w * 2.0);
        Some(self.shot_modal(card.into()))
    }
}
