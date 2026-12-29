//! The settings panel: searchable two-column settings with live Appearance
//! style switching (`Classic Picasa` default + opt-in `Darkroom Gallery`),
//! capsule toggles, per-card `"Reset to defaults"`, and full `Tab` / `Shift+Tab`
//! keyboard navigation with `2px` focus rings.

use iced::widget::{
    button, column, container, mouse_area, opaque, row, scrollable, space, text, text_input,
};
use iced::{Alignment, Color, Element, Length};

use fotella_core::{
    ComputeBackend, MotionChoice, ThemeChoice, UiStyle, GPU_CHOICE_FACE, GPU_NOT_IN_BUILD_REASON,
};

use super::commands::COMMAND_KEY;
use super::{
    budget_step, Gallery, Message, PanelRow, SettingsCard, SettingsTab, BUDGET_MAX, BUDGET_MIN,
    WORKERS_MAX,
};
use crate::edit::PerfSet;
use crate::screenshot::{display_hotkey, ScreenshotMsg, MAC_ONLY};
use crate::theme;
use crate::update::UpdateMsg;

impl Gallery {
    pub(super) fn settings_panel<'a>(&'a self, focus: PanelRow) -> Element<'a, Message> {
        let m = self.m();
        let small = |s: String| text(s).size(m.text.small).color(theme::tokens().hist_text);
        let heading = |s: &'static str| text(s).size(m.text.header).color(theme::tokens().title);
        let mib = |b: u64| format!("{:.1} MiB", b as f64 / (1024.0 * 1024.0));
        let rule = || {
            container(space().width(Length::Fill).height(m.hairline))
                .style(theme::fill(theme::tokens().rule))
        };
        let card_header = |title: &'static str, reset_card: Option<SettingsCard>| {
            let mut h =
                row![heading(title), space().width(Length::Fill)].align_y(Alignment::Center);
            if let Some(c) = reset_card {
                h = h.push(
                    button(text("Reset to defaults").size(m.text.small))
                        .padding([m.pad * 0.25, m.pad])
                        .style(theme::raised)
                        .on_press(Message::ResetSettingsCard(c)),
                );
            }
            h
        };
        let card_box = |inner: iced::widget::Column<'a, Message>| {
            container(inner.spacing(m.pad * 0.75))
                .width(Length::Fill)
                .padding(m.pad * 1.5)
                .style(theme::card)
        };

        let inner_r = theme::inner_radius(theme::popup_radius(), m.pad);

        // One row: framed in a 2px selection focus ring when keyboard focus is on it.
        let framed = |r: PanelRow, body: Element<'a, Message>| -> Element<'a, Message> {
            let on = focus == r;
            mouse_area(
                container(body)
                    .padding([m.pad * 0.75, m.pad])
                    .width(Length::Fill)
                    .style(move |_| container::Style {
                        border: iced::Border {
                            color: if on {
                                theme::tokens().selection
                            } else {
                                Color::TRANSPARENT
                            },
                            width: if on { 2.0 } else { 0.0 },
                            radius: inner_r.into(),
                        },
                        ..container::Style::default()
                    }),
            )
            .on_press(Message::PanelFocus(r))
            .into()
        };
        let name_w = (m.side_w * 0.5).min(180.0);
        let label = move |s: &'static str| text(s).size(m.text.body).width(name_w);

        // Capsule toggle switch replacing plain On/Off buttons and stock checkboxes.
        let capsule = |on: bool, focused: bool, msg: Message| {
            let face = if on { "On  \u{25cf}" } else { "\u{25cb}  Off" };
            button(text(face).size(m.text.small).wrapping(text::Wrapping::None))
                .padding([m.pad * 0.35, m.pad * 1.25])
                .style(theme::capsule_toggle(on, focused))
                .on_press(msg)
        };

        let stepper =
            |value: String, down: Option<Message>, up: Option<Message>, reset: Option<Message>| {
                row![
                    button(text("\u{2212}").size(m.text.body))
                        .padding([m.pad * 0.25, m.pad])
                        .style(theme::raised)
                        .on_press_maybe(down),
                    text(value)
                        .size(m.text.body)
                        .width(m.side_w * 0.35)
                        .center(),
                    button(text("+").size(m.text.body))
                        .padding([m.pad * 0.25, m.pad])
                        .style(theme::raised)
                        .on_press_maybe(up),
                    button(text("Default").size(m.text.small))
                        .padding([m.pad * 0.25, m.pad])
                        .style(theme::raised)
                        .on_press_maybe(reset),
                ]
                .spacing(m.pad * 0.5)
                .align_y(Alignment::Center)
            };

        let style_btn = |face: &'static str, style: UiStyle| {
            let chosen = self.prefs.ui_style == style;
            button(
                container(text(face).size(m.text.small).wrapping(text::Wrapping::None))
                    .center_x(Length::Fill),
            )
            .width(Length::Fill)
            .padding([m.pad * 0.5, m.pad])
            .style(theme::segmented(
                chosen,
                focus == PanelRow::UiStyle && chosen,
            ))
            .on_press(Message::UiStyle(style))
        };
        let ui_style = framed(
            PanelRow::UiStyle,
            column![
                row![
                    label("Appearance style"),
                    container(
                        row![
                            style_btn("Classic Picasa (Default)", UiStyle::ClassicPicasa),
                            style_btn("Darkroom Gallery", UiStyle::DarkroomGallery),
                        ]
                        .spacing(m.pad * 0.5)
                    )
                    .width(Length::Fill)
                    .padding(m.pad * 0.4)
                    .style(theme::card),
                ]
                .spacing(m.pad * 0.5)
                .align_y(Alignment::Center),
                small(
                    "Switches live without restart. Works with all color palettes, theme.toml, \
                     Reduce Motion, and Reduce Transparency."
                        .into()
                ),
            ]
            .spacing(m.pad * 0.5)
            .into(),
        );

        let labels = framed(
            PanelRow::Labels,
            row![
                label("Show button labels"),
                capsule(
                    self.prefs.labels,
                    focus == PanelRow::Labels,
                    Message::Labels(!self.prefs.labels),
                )
            ]
            .align_y(Alignment::Center)
            .into(),
        );
        let captions = framed(
            PanelRow::Captions,
            row![
                label("Show file names under thumbnails"),
                capsule(
                    self.prefs.caption_mode == fotella_core::CaptionMode::Filename,
                    focus == PanelRow::Captions,
                    Message::Captions(
                        self.prefs.caption_mode != fotella_core::CaptionMode::Filename
                    ),
                )
            ]
            .align_y(Alignment::Center)
            .into(),
        );

        let pick = |face: &'static str, chosen: bool, focused: bool, msg: Message| {
            button(text(face).size(m.text.small))
                .padding([m.pad * 0.25, m.pad])
                .style(move |t, s| {
                    if chosen {
                        theme::tool_on_focused(focused)(t, s)
                    } else {
                        theme::raised_focused(false)(t, s)
                    }
                })
                .on_press(msg)
        };
        let theme_pick = |face: &'static str, c: ThemeChoice| {
            pick(
                face,
                self.prefs.theme == c,
                focus == PanelRow::Theme && self.prefs.theme == c,
                Message::ThemeChoice(c),
            )
        };
        let palette = framed(
            PanelRow::Theme,
            column![
                row![
                    label("Theme"),
                    theme_pick("Follow system", ThemeChoice::Auto),
                    theme_pick("Classic Light", ThemeChoice::ClassicLight),
                ]
                .spacing(m.pad * 0.5)
                .align_y(Alignment::Center),
                row![
                    space().width(name_w),
                    theme_pick("Dark", ThemeChoice::Dark),
                    theme_pick("Pro grey", ThemeChoice::Pro),
                    theme_pick("OLED Black", ThemeChoice::Oled),
                ]
                .spacing(m.pad * 0.5),
            ]
            .spacing(m.pad * 0.5)
            .into(),
        );
        let motion_pick = |face: &'static str, c: MotionChoice| {
            pick(
                face,
                self.prefs.reduced_motion == c,
                focus == PanelRow::Motion && self.prefs.reduced_motion == c,
                Message::MotionChoice(c),
            )
        };
        let reduced_motion = framed(
            PanelRow::Motion,
            column![
                row![
                    label("Reduce motion"),
                    motion_pick("Follow system", MotionChoice::Auto),
                    motion_pick("On", MotionChoice::On),
                    motion_pick("Off", MotionChoice::Off),
                ]
                .spacing(m.pad * 0.5)
                .align_y(Alignment::Center),
                small(
                    "Slideshow and micro-transitions switch instantly instead of animating.".into()
                ),
            ]
            .spacing(m.pad * 0.5)
            .into(),
        );

        let sel = self.perf.backend_selection();
        let choice = |b: ComputeBackend, face: String| {
            let chosen = self.perf.backend == b;
            let gpu = b == ComputeBackend::Gpu;
            let face = button(text(face).size(m.text.small).color(if gpu {
                theme::tokens().hist_text
            } else {
                theme::tokens().ink
            }))
            .padding([m.pad * 0.25, m.pad])
            .style(move |t, s| {
                if chosen {
                    theme::tool_on_focused(focus == PanelRow::Backend)(t, s)
                } else {
                    theme::raised_focused(false)(t, s)
                }
            });
            if gpu {
                face
            } else {
                face.on_press(Message::Perf(PerfSet::Backend(b)))
            }
        };
        let gpu_face = GPU_CHOICE_FACE.to_string();
        let backend_line = match self.perf.backend {
            ComputeBackend::Gpu => text(format!(
                "{} The Backends section lists each node as CPU.",
                sel.status_line()
            ))
            .size(m.text.small)
            .color(theme::tokens().warn),
            _ => small(format!(
                "{} Every render node, export and thumbnail runs on the CPU. GPU: {}. The Backends \
                 section lists each node.",
                sel.status_line(),
                GPU_NOT_IN_BUILD_REASON
            )),
        };
        let backend = framed(
            PanelRow::Backend,
            column![
                row![
                    label("Compute backend"),
                    choice(ComputeBackend::Auto, "Automatic".into()),
                    choice(ComputeBackend::Cpu, "CPU".into()),
                ]
                .spacing(m.pad * 0.5)
                .align_y(Alignment::Center),
                row![space().width(name_w), choice(ComputeBackend::Gpu, gpu_face)],
                backend_line,
            ]
            .spacing(m.pad * 0.5)
            .into(),
        );

        let mb = self.perf.memory_budget_mb;
        let cache = self.config.loader.cache_status();
        let usage = match cache {
            Some(c) => format!(
                "In use now: {} of {} on disk, {} in memory, {} thumbnails, {} evicted to fit.",
                mib(c.live_bytes),
                c.budget_bytes.map_or("no ceiling".into(), mib),
                mib(c.resident_bytes),
                c.entries,
                c.evictions
            ),
            None => "This run has no thumbnail cache, so the budget has nothing to cap.".into(),
        };
        let budget = framed(
            PanelRow::Budget,
            column![
                row![
                    label("Memory budget"),
                    stepper(
                        format!("{mb} MiB"),
                        (mb > BUDGET_MIN)
                            .then(|| Message::Perf(PerfSet::Budget(Some(budget_step(mb, false))))),
                        (mb < BUDGET_MAX)
                            .then(|| Message::Perf(PerfSet::Budget(Some(budget_step(mb, true))))),
                        (mb != self.perf_default.memory_budget_mb)
                            .then_some(Message::Perf(PerfSet::Budget(None))),
                    ),
                ]
                .align_y(Alignment::Center),
                small(format!(
                    "Default {} MiB: an eighth of this machine's memory, kept within 256 to 4096 MiB. \
                     Thumbnails receive a {} MiB share. Applies at once.",
                    self.perf_default.memory_budget_mb,
                    mb / fotella_core::THUMBNAIL_SHARE_DIVISOR
                )),
                small(usage),
            ]
            .spacing(m.pad * 0.5)
            .into(),
        );

        let n = self.perf.worker_threads;
        let (target, alive) = self.pipeline.workers();
        let running = if target == alive {
            format!("Running now: {alive} threads.")
        } else {
            format!("Running now: {alive} threads, settling to {target} as decodes finish.")
        };
        let workers = framed(
            PanelRow::Workers,
            column![
                row![
                    label("Decode threads"),
                    stepper(
                        n.to_string(),
                        (n > 1).then(|| Message::Perf(PerfSet::Workers(Some(n - 1)))),
                        (n < WORKERS_MAX).then(|| Message::Perf(PerfSet::Workers(Some(n + 1)))),
                        (n != self.perf_default.worker_threads)
                            .then_some(Message::Perf(PerfSet::Workers(None))),
                    ),
                ]
                .align_y(Alignment::Center),
                small(format!(
                    "Default {}, one per core where the core count can be read. Applies at once. {running}",
                    self.perf_default.worker_threads
                )),
            ]
            .spacing(m.pad * 0.5)
            .into(),
        );

        let size_pick = |size: u32| {
            let face: String = if size == 0 {
                "Original".into()
            } else {
                size.to_string()
            };
            let selected = self.email_prefs.size == size;
            button(text(face).size(m.text.small))
                .padding([m.pad * 0.25, m.pad])
                .style(move |t, s| {
                    if selected {
                        theme::tool_on_focused(focus == PanelRow::EmailSize)(t, s)
                    } else {
                        theme::raised_focused(false)(t, s)
                    }
                })
                .on_press(Message::EmailSize(size))
        };
        let mut sizes = row![label("E-mail size")]
            .spacing(m.pad * 0.5)
            .align_y(Alignment::Center);
        for size in fotella_core::EmailPrefs::SIZES {
            sizes = sizes.push(size_pick(size));
        }
        let email_size = framed(
            PanelRow::EmailSize,
            column![
                sizes,
                small(
                    "The long edge, in pixels, of the copies File > E-mail attaches (default 480). \
                     Originals are never changed."
                        .into()
                ),
            ]
            .spacing(m.pad * 0.5)
            .into(),
        );

        let slideshow_loop = framed(
            PanelRow::SlideshowLoop,
            column![
                row![
                    label("Slideshow loop"),
                    capsule(
                        self.slideshow_prefs.loop_show,
                        focus == PanelRow::SlideshowLoop,
                        Message::SlideshowLoop(!self.slideshow_prefs.loop_show),
                    )
                ]
                .align_y(Alignment::Center),
                small(
                    "On (default): wraps from the last photo back to the first. Press L during a show to toggle."
                        .into()
                ),
            ]
            .spacing(m.pad * 0.5)
            .into(),
        );

        let detect_duplicates = framed(
            PanelRow::DetectDuplicates,
            column![
                row![
                    label("Detect duplicates while importing"),
                    capsule(
                        self.import_prefs.detect_duplicates,
                        focus == PanelRow::DetectDuplicates,
                        Message::DetectDuplicates(!self.import_prefs.detect_duplicates),
                    )
                ]
                .align_y(Alignment::Center),
                small(
                    "On (default): a photo whose bytes are already in the library is not copied again."
                        .into()
                ),
            ]
            .spacing(m.pad * 0.5)
            .into(),
        );

        let mut file_types_list = column![small(
            "JPEG is always included. A type switched off is left out of the library; \
             files stay on disk and return when switched back on."
                .into()
        )]
        .spacing(m.pad * 0.25);
        for kind in fotella_core::FileKind::ALL {
            let on = self.file_types.get(kind);
            file_types_list = file_types_list.push(framed(
                PanelRow::FileType(kind),
                row![
                    label(kind.label()),
                    capsule(
                        on,
                        focus == PanelRow::FileType(kind),
                        Message::FileType(kind, !on),
                    )
                ]
                .align_y(Alignment::Center)
                .into(),
            ));
        }

        let mut watched_inner = column![small(
            "The folders in the library, kept in the library's roots file. \
             Adding or removing one here matches the Folder Manager."
                .into()
        )]
        .spacing(m.pad * 0.25);
        match &self.library_snapshot {
            None => watched_inner = watched_inner.push(small("No library is open.".into())),
            Some(snapshot) if snapshot.roots.is_empty() => {
                watched_inner = watched_inner.push(small("No folders are in this library.".into()))
            }
            Some(snapshot) => {
                for root in &snapshot.roots {
                    let mut line = row![text(format!(
                        "{}  [{}]",
                        root.path.display(),
                        root.status.label()
                    ))
                    .size(m.text.body)
                    .width(Length::Fill)]
                    .spacing(m.pad)
                    .align_y(Alignment::Center);
                    if !root.id.is_empty() {
                        line = line.push(
                            button(text("Remove").size(m.text.small))
                                .padding([m.pad * 0.25, m.pad])
                                .style(theme::raised)
                                .on_press(Message::LibraryRemoveRoot(root.id.clone())),
                        );
                    }
                    watched_inner = watched_inner.push(line);
                }
            }
        }
        watched_inner = watched_inner.push(
            button(text("Add Folder...").size(m.text.body))
                .padding([m.pad * 0.25, m.pad])
                .style(theme::raised_focused(focus == PanelRow::WatchedFolders))
                .on_press_maybe(
                    self.config
                        .library
                        .as_ref()
                        .map(|_| Message::LibraryAddFolder),
                ),
        );
        let watched = framed(PanelRow::WatchedFolders, watched_inner.into());

        let display_rows = self.display_rows();
        let mut display = column![].spacing(m.pad * 0.25);
        for row_text in display_rows {
            let warn = row_text.contains("fallback")
                || row_text.contains("refused")
                || row_text.contains("unreadable")
                || row_text.contains("unmanaged");
            display = display.push(text(row_text).size(m.text.small).color(if warn {
                theme::tokens().warn
            } else {
                theme::tokens().hist_text
            }));
        }

        let mut backends = column![].spacing(m.pad * 0.25);
        for row_text in self.backend_rows() {
            let warn = row_text.contains("(fallback:");
            backends = backends.push(text(row_text).size(m.text.small).color(if warn {
                theme::tokens().warn
            } else {
                theme::tokens().hist_text
            }));
        }

        let mut quarantine = column![].spacing(m.pad * 0.25);
        if self.quarantine.is_empty() {
            quarantine = quarantine.push(small("No old quarantined index files.".into()));
        }
        for file in &self.quarantine {
            quarantine = quarantine.push(
                row![
                    text(format!("{} (set aside {})", file.name, file.date))
                        .size(m.text.small)
                        .color(theme::tokens().hist_text)
                        .width(Length::Fill),
                    button(text("Remove").size(m.text.small))
                        .padding([m.pad * 0.25, m.pad])
                        .style(theme::raised)
                        .on_press(Message::QuarantineRemove(file.path.clone())),
                ]
                .spacing(m.pad * 0.5)
                .align_y(Alignment::Center),
            );
        }
        if !self.quarantine_note.is_empty() {
            quarantine =
                quarantine.push(text(self.quarantine_note.clone()).size(m.text.small).color(
                    if self.quarantine_note.starts_with("Could not") {
                        theme::tokens().warn
                    } else {
                        theme::tokens().ink
                    },
                ));
        }

        let mut screenshots_inner = column![].spacing(m.pad);
        if !crate::screenshot::SUPPORTED {
            screenshots_inner = screenshots_inner.push(small(MAC_ONLY.into()));
        } else {
            let shots = &self.shots;
            let saved = &shots.settings;
            let apply = ScreenshotMsg::ApplyHotkey;
            screenshots_inner = screenshots_inner
                .push(
                    row![
                        label("Screenshot hotkey"),
                        capsule(
                            saved.hotkey_enabled,
                            focus == PanelRow::Screenshots,
                            Message::Screenshot(ScreenshotMsg::Enabled(!saved.hotkey_enabled)),
                        ),
                    ]
                    .align_y(Alignment::Center),
                )
                .push(
                    row![
                        label("Hotkey"),
                        if shots.recording {
                            Element::from(
                                text("Press the new hotkey (Esc to stop)...").size(m.text.body),
                            )
                        } else {
                            text_input(
                                if cfg!(target_os = "macos") {
                                    "\u{2318}\u{2325}\u{21e7}S"
                                } else {
                                    "Cmd+Option+Shift+S"
                                },
                                &shots.hotkey_draft,
                            )
                            .size(m.text.body)
                            .width(Length::Fill)
                            .on_input(|t| Message::Screenshot(ScreenshotMsg::HotkeyDraft(t)))
                            .on_submit(Message::Screenshot(apply.clone()))
                            .into()
                        },
                        button(
                            text(if shots.recording { "Stop" } else { "Record" }).size(m.text.body)
                        )
                        .padding([m.pad * 0.25, m.pad])
                        .style(if shots.recording {
                            theme::tool_on
                        } else {
                            theme::raised
                        })
                        .on_press(Message::Screenshot(ScreenshotMsg::Record)),
                        button(text("Apply").size(m.text.body))
                            .padding([m.pad * 0.25, m.pad])
                            .style(theme::raised)
                            .on_press(Message::Screenshot(apply)),
                    ]
                    .spacing(m.pad * 0.5)
                    .align_y(Alignment::Center),
                );
            let (line, bad) = shots.hotkey_status();
            screenshots_inner = screenshots_inner.push(if bad {
                text(line).size(m.text.small).color(theme::tokens().warn)
            } else {
                small(line)
            });
            screenshots_inner = screenshots_inner.push(
                row![
                    label("Save screenshots to"),
                    text(match &saved.folder {
                        Some(p) => p.display().to_string(),
                        None => "Not chosen yet".to_owned(),
                    })
                    .size(m.text.small)
                    .width(Length::Fill),
                    button(text("Choose...").size(m.text.body))
                        .padding([m.pad * 0.25, m.pad])
                        .style(theme::raised)
                        .on_press(Message::Screenshot(ScreenshotMsg::ChooseFolder)),
                ]
                .spacing(m.pad * 0.5)
                .align_y(Alignment::Center),
            );
            if !shots.notice.is_empty() {
                screenshots_inner = screenshots_inner.push(small(shots.notice.clone()));
            }
        }
        let screenshots = framed(PanelRow::Screenshots, screenshots_inner.into());

        let setup_row = framed(
            PanelRow::Setup,
            row![
                text("Theme, screenshots and watched folders.")
                    .size(m.text.small)
                    .color(theme::tokens().hist_text)
                    .width(Length::Fill),
                button(text("Run Setup Again...").size(m.text.body))
                    .padding([m.pad * 0.25, m.pad])
                    .style(theme::raised_focused(focus == PanelRow::Setup))
                    .on_press(Message::OpenSetupWizard),
            ]
            .spacing(m.pad * 0.5)
            .align_y(Alignment::Center)
            .into(),
        );

        let updates_row = framed(
            PanelRow::Updates,
            row![
                label("Check for updates on launch"),
                capsule(
                    self.updates.state.auto_check,
                    focus == PanelRow::Updates,
                    Message::Update(UpdateMsg::AutoCheck(!self.updates.state.auto_check)),
                ),
                space().width(Length::Fill),
                button(text("Check for Updates...").size(m.text.body))
                    .padding([m.pad * 0.25, m.pad])
                    .style(theme::raised)
                    .on_press(Message::Update(UpdateMsg::Check { manual: true })),
            ]
            .spacing(m.pad * 0.5)
            .align_y(Alignment::Center)
            .into(),
        );

        let saved_to = |what: &str, p: Option<&std::path::PathBuf>| match p {
            Some(p) => format!("{what} are saved to {}.", p.display()),
            None => format!("{what} are kept for this session only."),
        };

        let diag_arrow = if self.diagnostics_open {
            "\u{25be}"
        } else {
            "\u{25b8}"
        };
        let mut diagnostics_inner = column![button(
            text(format!("{diag_arrow} Diagnostics"))
                .size(m.text.header)
                .color(theme::tokens().title),
        )
        .padding([m.pad * 0.25, m.pad * 0.5])
        .style(theme::tool_focused(focus == PanelRow::Diagnostics))
        .on_press(Message::ToggleDiagnostics)]
        .spacing(m.pad * 0.5);
        if self.diagnostics_open {
            diagnostics_inner = diagnostics_inner
                .push(small(saved_to(
                    "Performance settings",
                    self.config.performance.path.as_ref(),
                )))
                .push(small(saved_to(
                    "Presentation choices",
                    self.config.prefs_path.as_ref(),
                )))
                .push(small(format!(
                    "Hotkey display: {}.",
                    display_hotkey(&self.shots.settings.hotkey)
                )));
        }
        let diagnostics = framed(PanelRow::Diagnostics, diagnostics_inner.into());

        // Header + top search filter box.
        let mut search_bar = row![text_input("Search settings...", &self.settings_search)
            .size(m.text.body)
            .padding([m.pad * 0.4, m.pad])
            .width(Length::Fill)
            .on_input(Message::SettingsSearch)]
        .spacing(m.pad * 0.5)
        .align_y(Alignment::Center);
        if !self.settings_search.is_empty() {
            search_bar = search_bar.push(
                button(text("\u{00d7}").size(m.text.body))
                    .padding([m.pad * 0.25, m.pad * 0.75])
                    .style(theme::raised)
                    .on_press(Message::SettingsSearch(String::new())),
            );
        }

        let header = row![
            text("Settings").size(m.text.title + 2.0),
            space().width(m.gutter),
            container(search_bar).width(Length::FillPortion(3)),
            space().width(m.gutter),
            button(text("Close").size(m.text.body))
                .style(theme::raised_focused(focus == PanelRow::Close))
                .padding([m.pad * 0.5, m.pad * 2.0])
                .on_press(Message::Panel(false)),
        ]
        .align_y(Alignment::Center);

        let rail_w = (m.side_w * 0.72).clamp(150.0, 210.0);
        let mut rail = column![].spacing(m.hairline * 2.0);
        for tab in SettingsTab::ALL {
            let active = self.settings_tab == tab && self.settings_search.trim().is_empty();
            rail = rail.push(
                button(
                    text(tab.label())
                        .size(m.text.body)
                        .wrapping(text::Wrapping::None)
                        .color(if active {
                            theme::tokens().rail_selected_text
                        } else {
                            theme::tokens().rail_text
                        }),
                )
                .width(Length::Fill)
                .padding([m.pad * 1.1, m.gutter])
                .style(theme::rail_row_focused(active, false))
                .on_press(Message::SettingsTab(tab)),
            );
        }

        let query = self.settings_search.trim().to_ascii_lowercase();
        let mut tab_body = if !query.is_empty() {
            let mut results = column![small(format!(
                "Filtering all settings for \"{}\"",
                self.settings_search.trim()
            ))]
            .spacing(m.pad * 0.75);
            let mut hits = 0usize;
            let matches = |r: PanelRow| r.search_text().to_ascii_lowercase().contains(&query);
            if matches(PanelRow::UiStyle) {
                results = results.push(ui_style);
                hits += 1;
            }
            if matches(PanelRow::Labels) {
                results = results.push(labels);
                hits += 1;
            }
            if matches(PanelRow::Captions) {
                results = results.push(captions);
                hits += 1;
            }
            if matches(PanelRow::Theme) {
                results = results.push(palette);
                hits += 1;
            }
            if matches(PanelRow::Motion) {
                results = results.push(reduced_motion);
                hits += 1;
            }
            if matches(PanelRow::DetectDuplicates) {
                results = results.push(detect_duplicates);
                hits += 1;
            }
            if matches(PanelRow::WatchedFolders) {
                results = results.push(watched);
                hits += 1;
            }
            if fotella_core::FileKind::ALL
                .iter()
                .any(|&k| matches(PanelRow::FileType(k)))
                || "file types".contains(&query)
            {
                results = results.push(card_box(column![
                    card_header("File Types", Some(SettingsCard::FileTypes)),
                    file_types_list,
                ]));
                hits += 1;
            }
            if matches(PanelRow::Screenshots) {
                results = results.push(screenshots);
                hits += 1;
            }
            if matches(PanelRow::SlideshowLoop) {
                results = results.push(slideshow_loop);
                hits += 1;
            }
            if matches(PanelRow::EmailSize) {
                results = results.push(email_size);
                hits += 1;
            }
            if matches(PanelRow::Backend) {
                results = results.push(backend);
                hits += 1;
            }
            if matches(PanelRow::Budget) {
                results = results.push(budget);
                hits += 1;
            }
            if matches(PanelRow::Workers) {
                results = results.push(workers);
                hits += 1;
            }
            if matches(PanelRow::Setup) {
                results = results.push(setup_row);
                hits += 1;
            }
            if matches(PanelRow::Updates) {
                results = results.push(updates_row);
                hits += 1;
            }
            if matches(PanelRow::Diagnostics) {
                results = results.push(diagnostics);
                hits += 1;
            }
            if hits == 0 {
                results = results.push(
                    container(small(format!(
                        "No settings match \"{}\". Clear the search to see every section.",
                        self.settings_search.trim()
                    )))
                    .padding(m.gutter),
                );
            }
            results
        } else {
            match self.settings_tab {
                SettingsTab::General => column![card_box(column![
                    card_header("Appearance", Some(SettingsCard::Appearance)),
                    ui_style,
                    labels,
                    captions,
                    palette,
                    reduced_motion,
                ])],
                SettingsTab::Library => column![
                    card_box(column![
                        card_header("Import", Some(SettingsCard::Import)),
                        detect_duplicates,
                    ]),
                    card_box(column![heading("Watched Folders"), watched]),
                    card_box(column![
                        card_header("File Types", Some(SettingsCard::FileTypes)),
                        file_types_list,
                    ]),
                ],
                SettingsTab::ScreenshotsOutput => column![
                    card_box(column![heading("Screenshots"), screenshots]),
                    card_box(column![
                        card_header("Slideshow & E-mail", Some(SettingsCard::Output)),
                        slideshow_loop,
                        email_size,
                    ]),
                ],
                SettingsTab::Advanced => column![
                    card_box(column![
                        card_header("Performance", Some(SettingsCard::Performance)),
                        backend,
                        budget,
                        workers,
                    ]),
                    card_box(column![heading("Setup"), setup_row]),
                    card_box(column![heading("Updates"), updates_row]),
                    card_box(column![
                        heading("Old index files"),
                        small(
                            "Damaged library indexes older than 30 days are listed here. \
                             Fotella removes one only when you press Remove."
                                .into()
                        ),
                        quarantine,
                    ]),
                    card_box(column![heading("Backends"), backends]),
                    card_box(column![heading("Display"), display]),
                    card_box(column![diagnostics]),
                ],
            }
            .spacing(m.pad)
        };

        if (self.settings_tab == SettingsTab::Advanced || !query.is_empty())
            && !self.perf_note.is_empty()
            && !self.perf_note.contains(" requested.")
        {
            let warn = self.perf_note.contains("unreadable")
                || self.perf_note.contains("Could not")
                || self.perf_note.contains("not applied");
            tab_body = tab_body.push(text(self.perf_note.clone()).size(m.text.small).color(
                if warn {
                    theme::tokens().warn
                } else {
                    theme::tokens().ink
                },
            ));
        }
        if (self.settings_tab == SettingsTab::General || !query.is_empty())
            && !self.theme_note.is_empty()
        {
            tab_body = tab_body.push(
                text(self.theme_note.clone())
                    .size(m.text.small)
                    .color(theme::tokens().warn),
            );
        }

        let scroll_right = (m.gutter * 1.5).max(16.0);
        let scroll_content = scrollable(
            container(tab_body)
                .padding(iced::Padding {
                    top: 0.0,
                    right: scroll_right,
                    bottom: m.gutter,
                    left: 0.0,
                })
                .width(Length::Fill),
        )
        .id(super::PANEL_SCROLL_ID)
        .width(Length::Fill)
        .height(Length::Fill);

        let split = row![
            container(rail)
                .width(rail_w)
                .height(Length::Fill)
                .padding(if theme::is_modern() { m.pad * 0.5 } else { 0.0 })
                .style(theme::fill(theme::tokens().rail)),
            container(space().width(m.hairline).height(Length::Fill))
                .style(theme::fill(theme::tokens().rule)),
            scroll_content,
        ]
        .spacing(m.gutter)
        .height(Length::Fill);

        let footer = small(format!(
            "Keys: {COMMAND_KEY}, opens Settings. Tab / Shift+Tab / Up / Down move, \
             Left / Right / Space change, D restores default, Esc closes."
        ));

        let max_w = (self.window.width - m.gutter * 4.0).max(280.0);
        let modal_w = (m.side_w * 3.1).min(max_w);
        let max_h = (self.window.height - m.menu_h * 2.0).max(280.0);
        let modal_h = (self.window.height * 0.78).clamp(320.0, 720.0).min(max_h);

        opaque(
            mouse_area(
                container(
                    mouse_area(
                        container(
                            column![header, rule(), split, rule(), footer]
                                .spacing(m.pad * 1.5)
                                .height(Length::Fill),
                        )
                        .width(modal_w)
                        .height(modal_h)
                        .padding(m.gutter * 1.5)
                        .style(theme::popup),
                    )
                    .on_press(Message::PanelFocus(focus)),
                )
                .center(Length::Fill)
                .style(|_| container::Style::default().background(theme::tokens().scrim)),
            )
            .on_press(Message::Panel(false)),
        )
    }
}
