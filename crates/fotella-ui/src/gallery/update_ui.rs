//! The update dialog and its messages: Help > Check for Updates..., the
//! settings panel's Updates row and the launch check. The decisions live in
//! [`crate::update`]; this module runs the jobs off the UI thread and draws
//! the in-window modal.

use std::path::PathBuf;

use iced::widget::{button, column, container, opaque, row, scrollable, space, text};
use iced::{Alignment, Element, Length, Task};

use fotella_update::install::InstallKind;
use fotella_update::CURRENT_VERSION;

use super::{Gallery, Message};
use crate::theme;
use crate::update::{self, Phase, UpdateMsg};

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Gallery {
    /// The launch check, when the throttle says one is due.
    pub(super) fn launch_update_check(&mut self) -> Task<Message> {
        if self.updates.auto_check_due(now_unix()) {
            self.update_msg(UpdateMsg::Check { manual: false })
        } else {
            Task::none()
        }
    }

    pub(super) fn update_msg(&mut self, msg: UpdateMsg) -> Task<Message> {
        match msg {
            UpdateMsg::Check { manual } => {
                if !self.updates.begin_check(manual) {
                    return Task::none();
                }
                let (tx, rx) = iced::futures::channel::oneshot::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(update::check_job());
                });
                Task::perform(rx, move |r| {
                    let (kind, result) = r.unwrap_or_else(|_| {
                        (InstallKind::Unknown, Err("the update check stopped".into()))
                    });
                    Message::Update(UpdateMsg::Checked {
                        manual,
                        outcome: Box::new((kind, result)),
                    })
                })
            }
            UpdateMsg::Checked { manual, outcome } => {
                let (kind, result) = *outcome;
                self.updates.finish_check(manual, kind, result, now_unix());
                Task::none()
            }
            UpdateMsg::Install => {
                let Phase::Available { feed } = self.updates.phase.clone() else {
                    return Task::none();
                };
                // The app must be able to exit once the hand-off starts.
                self.commit();
                if self.unsaved_open() {
                    self.updates
                        .install_failed("Save or discard the open edit first, then try again.");
                    return Task::none();
                }
                let kind = self.updates.kind.clone().unwrap_or(InstallKind::Unknown);
                self.updates.phase = Phase::Downloading { feed: feed.clone() };
                let (tx, rx) = iced::futures::channel::oneshot::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(update::download_job(&feed, &kind));
                });
                Task::perform(rx, |r| {
                    Message::Update(UpdateMsg::Downloaded(
                        r.unwrap_or_else(|_| Err("the download stopped".into())),
                    ))
                })
            }
            UpdateMsg::Downloaded(Err(reason)) => {
                eprintln!("update: download failed: {reason}");
                self.updates.install_failed(&reason);
                Task::none()
            }
            UpdateMsg::Downloaded(Ok(payload)) => self.start_hand_off(payload),
            UpdateMsg::Later => {
                if !self.updates.busy() {
                    self.updates.phase = Phase::Idle;
                }
                Task::none()
            }
            UpdateMsg::Skip => {
                self.updates.skip();
                Task::none()
            }
            UpdateMsg::OpenReleases => {
                if let Err(e) = self.desk.open(&[PathBuf::from(update::RELEASES_URL)]) {
                    self.say(format!("Could not open {}: {e}", update::RELEASES_URL));
                }
                self.updates.phase = Phase::Idle;
                Task::none()
            }
            UpdateMsg::AutoCheck(on) => {
                self.updates.set_auto_check(on);
                Task::none()
            }
        }
    }

    /// The verified download is in place: start the hand-off, then leave
    /// through the normal exit so settings and journals flush.
    fn start_hand_off(&mut self, payload: PathBuf) -> Task<Message> {
        let Phase::Downloading { feed } = self.updates.phase.clone() else {
            return Task::none();
        };
        self.updates.phase = Phase::ReadyToInstall { feed };
        self.commit();
        if self.unsaved_open() {
            self.updates
                .install_failed("Save or discard the open edit first, then try again.");
            return Task::none();
        }
        let kind = self.updates.kind.clone().unwrap_or(InstallKind::Unknown);
        match update::hand_off(&kind, &payload) {
            Ok(()) => {
                println!("update: hand-off started for {}", payload.display());
                self.request_exit()
            }
            Err(reason) => {
                eprintln!("update: hand-off failed: {reason}");
                self.updates.install_failed(&reason);
                Task::none()
            }
        }
    }

    /// The modal for the current phase, if it shows one.
    pub(super) fn update_dialog_layer(&self) -> Option<Element<'_, Message>> {
        let m = self.m();
        let action = |face: &'static str, msg: UpdateMsg| {
            button(text(face).size(m.text.body))
                .style(theme::raised)
                .padding([m.pad * 0.5, m.pad * 2.0])
                .on_press(Message::Update(msg))
        };
        let body = |s: String| text(s).size(m.text.body);
        let notes = |s: &str| {
            container(scrollable(text(s.to_owned()).size(m.text.small)).height(Length::Fill))
                .height(m.side_w)
                .width(Length::Fill)
        };
        let content: iced::widget::Column<'_, Message> = match &self.updates.phase {
            Phase::Idle | Phase::Checking { manual: false } => return None,
            Phase::Checking { manual: true } => column![body("Checking for updates...".into())],
            Phase::UpToDate => column![
                body(update::up_to_date_text(CURRENT_VERSION)),
                action("OK", UpdateMsg::Later),
            ],
            Phase::Error(reason) => column![body(reason.clone()), action("OK", UpdateMsg::Later)],
            Phase::Available { feed } => column![
                text("Update available").size(m.text.title + 2.0),
                body(update::available_text(&feed.version, CURRENT_VERSION)),
                notes(&feed.notes),
                row![
                    action("Install and Restart", UpdateMsg::Install),
                    space().width(Length::Fill),
                    action("Later", UpdateMsg::Later),
                    action("Skip This Version", UpdateMsg::Skip),
                ]
                .spacing(m.pad)
                .align_y(Alignment::Center),
            ],
            Phase::NoticeOnly { feed } => column![
                text("Update available").size(m.text.title + 2.0),
                body(update::notice_text(&feed.version)),
                notes(&feed.notes),
                row![
                    action("Open Releases Page", UpdateMsg::OpenReleases),
                    space().width(Length::Fill),
                    action("Later", UpdateMsg::Later),
                    action("Skip This Version", UpdateMsg::Skip),
                ]
                .spacing(m.pad)
                .align_y(Alignment::Center),
            ],
            Phase::Downloading { .. } => column![body("Downloading update...".into())],
            Phase::ReadyToInstall { .. } => column![body("Installing update...".into())],
        };
        Some(opaque(
            container(
                container(content.spacing(m.pad * 2.0))
                    .width(m.side_w * 2.2)
                    .padding(m.gutter * 2.0)
                    .style(theme::popup),
            )
            .center(Length::Fill)
            .style(|_| container::Style::default().background(theme::tokens().scrim)),
        ))
    }
}
