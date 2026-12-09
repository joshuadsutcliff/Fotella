//! The settings panel: the presentation, library, screenshots/output, and
//! advanced settings, in one place, opened from Settings... or Cmd/Ctrl+comma.
//!
//! The panel says what each setting really does. The decode threads and the
//! memory budget apply at once, and the panel shows what is running and what
//! the cache holds so that can be checked. The budget caps the thumbnail
//! cache only, not the whole program, and the panel says that too. The GPU
//! choice is drawn disabled as "GPU (not available in this build)" with the
//! reason, and a GPU value kept from an older settings file reads as Using
//! CPU. The Backends section lists every node of the last preview and the
//! last export, as the executors recorded them, each on the CPU. The Display section reports the display path:
//! managed or the sRGB fallback with its reason, the transform that runs,
//! and the surface the window declares.

use iced::widget::{
    button, checkbox, column, container, mouse_area, opaque, row, scrollable, space, text, text_input,
};
use iced::{Alignment, Color, Element, Length};

use fotella_core::{
    ComputeBackend, MotionChoice, ThemeChoice, GPU_CHOICE_FACE, GPU_NOT_IN_BUILD_REASON,
};

use super::commands::COMMAND_KEY;
use super::{
    budget_step, Gallery, Message, PanelRow, SettingsTab, BUDGET_MAX, BUDGET_MIN, WORKERS_MAX,
};
use crate::edit::PerfSet;
use crate::screenshot::{display_hotkey, ScreenshotMsg, MAC_ONLY};
use crate::theme;
use crate::update::UpdateMsg;

impl Gallery {
    pub(super) fn settings_panel(&self, focus: PanelRow) -> Element<'_, Message> {
        let m = self.m();
        let small = |s: String| text(s).size(m.text.small).color(theme::tokens().hist_text);
        let heading = |s: &'static str| text(s).size(m.text.header).color(theme::tokens().title);
        let mib = |b: u64| format!("{:.1} MiB", b as f64 / (1024.0 * 1024.0));
        let rule = || {
            container(space().width(Length::Fill).height(m.hairline))
                .style(theme::fill(theme::tokens().rule))
        };

        // One row: its name, its control, and a line on what it does, framed
        // in the selection blue while the keyboard is on it.
        let framed = |r: PanelRow, body: Element<'static, Message>| -> Element<'static, Message> {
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
                            radius: 2.0.into(),
                        },
                        ..container::Style::default()
                    }),
            )
            .on_press(Message::PanelFocus(r))
            .into()
        };
        let name_w = m.side_w * 0.5;
        let label = move |s: &'static str| text(s).size(m.text.body).width(name_w);
        let toggle = |on: bool, msg: Message| {
            button(text(if on { "On" } else { "Off" }).size(m.text.body))
                .padding([m.pad * 0.25, m.pad])
                .style(if on { theme::tool_on } else { theme::raised })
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

        let labels = framed(
            PanelRow::Labels,
            row![
                label("Show button labels"),
                toggle(self.prefs.labels, Message::Labels(!self.prefs.labels))
            ]
            .align_y(Alignment::Center)
            .into(),
        );
        let captions = framed(
            PanelRow::Captions,
            row![
                label("Show file names under thumbnails"),
                toggle(
                    self.prefs.caption_mode == fotella_core::CaptionMode::Filename,
                    Message::Captions(
                        self.prefs.caption_mode != fotella_core::CaptionMode::Filename
                    )
                )
            ]
            .align_y(Alignment::Center)
            .into(),
        );

        // A choice among named values, shown like the backend row's buttons.
        let pick = |face: &'static str, chosen: bool, msg: Message| {
            button(text(face).size(m.text.small))
                .padding([m.pad * 0.25, m.pad])
                .style(if chosen {
                    theme::tool_on
                } else {
                    theme::raised
                })
                .on_press(msg)
        };
        let theme_pick = |face: &'static str, c: ThemeChoice| {
            pick(face, self.prefs.theme == c, Message::ThemeChoice(c))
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
                small("Slideshow transitions switch photos instantly instead of fading.".into()),
            ]
            .spacing(m.pad * 0.5)
            .into(),
        );

        // The backend: Automatic and CPU are real choices. GPU is drawn
        // disabled with the reason, since this build has no GPU path. A GPU
        // value kept from an older settings file reads as Using CPU.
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
            .style(if chosen {
                theme::tool_on
            } else {
                theme::raised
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
                        (mb > BUDGET_MIN).then(|| Message::Perf(PerfSet::Budget(Some(budget_step(mb, false))))),
                        (mb < BUDGET_MAX).then(|| Message::Perf(PerfSet::Budget(Some(budget_step(mb, true))))),
                        (mb != self.perf_default.memory_budget_mb).then_some(Message::Perf(PerfSet::Budget(None))),
                    ),
                ]
                .align_y(Alignment::Center),
                small(format!(
                    "Default {} MiB: an eighth of this machine's memory, kept within 256 to 4096 MiB. This is the one resident-pixel ceiling for decode, render, caches and queues. \
                     Thumbnails receive a {} MiB share. Applies at once: lowering it evicts the least recently used thumbnails first.",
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
                        (n != self.perf_default.worker_threads).then_some(Message::Perf(PerfSet::Workers(None))),
                    ),
                ]
                .align_y(Alignment::Center),
                small(format!(
                    "Default {}, one per core where the core count can be read. Threads that decode thumbnails; the Edit screen's preview renders \
                     on its own thread. Applies at once. {running}",
                    self.perf_default.worker_threads
                )),
            ]
            .spacing(m.pad * 0.5)
            .into(),
        );

        // E-mail: the long edge File > E-mail shrinks the copies to.
        let size_pick = |size: u32| {
            let face: String = if size == 0 {
                "Original".into()
            } else {
                size.to_string()
            };
            button(text(face).size(m.text.small))
                .padding([m.pad * 0.25, m.pad])
                .style(if self.email_prefs.size == size {
                    theme::tool_on
                } else {
                    theme::raised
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
                     Photos already smaller are not enlarged, and your originals are never changed. \
                     Fotella opens your system mail client; Google Mail is not supported yet."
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
                    toggle(
                        self.slideshow_prefs.loop_show,
                        Message::SlideshowLoop(!self.slideshow_prefs.loop_show)
                    )
                ]
                .align_y(Alignment::Center),
                small(
                    "On (the default): the slideshow goes from the last photo back to the first. \
                     Off: it ends after the last photo. Press L during a show to change it. \
                     Slideshow music is not built."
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
                    toggle(
                        self.import_prefs.detect_duplicates,
                        Message::DetectDuplicates(!self.import_prefs.detect_duplicates)
                    )
                ]
                .align_y(Alignment::Center),
                small(
                    "On (the default): a photo whose bytes are already in the library is not copied again. \
                     Off: it is copied under a free name."
                        .into()
                ),
            ]
            .spacing(m.pad * 0.5)
            .into(),
        );

        // File Types: one toggle per optional type. JPEG has none. Off keeps the
        // files on disk and takes them out of the library on the next scan.
        let mut file_types = column![small(
            "JPEG is always included. A type switched off is left out of the library; \
             the files stay on disk and come back when it is switched on."
                .into()
        )]
        .spacing(m.pad * 0.25);
        for kind in fotella_core::FileKind::ALL {
            let on = self.file_types.get(kind);
            file_types = file_types.push(framed(
                PanelRow::FileType(kind),
                row![
                    label(kind.label()),
                    toggle(on, Message::FileType(kind, !on))
                ]
                .align_y(Alignment::Center)
                .into(),
            ));
        }

        // Watched Folders: the library's roots, read from the same snapshot as
        // the Folder Manager and changed by the same messages, so an edit here
        // reaches the roots file and the index exactly as it does there.
        let mut watched = column![small(
            "The folders in the library, kept in the library's roots file. \
             Adding or removing one here is the same as in the Folder Manager."
                .into()
        )]
        .spacing(m.pad * 0.25);
        match &self.library_snapshot {
            None => watched = watched.push(small("No library is open.".into())),
            Some(snapshot) if snapshot.roots.is_empty() => {
                watched = watched.push(small("No folders are in this library.".into()))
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
                    // A library that could not be read has no row to act on.
                    if !root.id.is_empty() {
                        line = line.push(
                            button(text("Remove").size(m.text.small))
                                .padding([m.pad * 0.25, m.pad])
                                .style(theme::raised)
                                .on_press(Message::LibraryRemoveRoot(root.id.clone())),
                        );
                    }
                    watched = watched.push(line);
                }
            }
        }
        watched = watched.push(
            button(text("Add Folder...").size(m.text.body))
                .padding([m.pad * 0.25, m.pad])
                .style(theme::raised)
                .on_press_maybe(
                    self.config
                        .library
                        .as_ref()
                        .map(|_| Message::LibraryAddFolder),
                ),
        );

        // The display path names the transform that actually runs and, on a
        // fallback, why: one row each, as the backend report requires.
        let display_rows = self.display_rows();
        let mut display = column![].spacing(m.pad * 0.25);
        for row in display_rows {
            let warn = row.contains("fallback")
                || row.contains("refused")
                || row.contains("unreadable")
                || row.contains("unmanaged");
            display = display.push(text(row).size(m.text.small).color(if warn {
                theme::tokens().warn
            } else {
                theme::tokens().hist_text
            }));
        }

        // One row per node the last preview and export ran, from the
        // executors' own records; a row that fell back carries its reason.
        let mut backends = column![].spacing(m.pad * 0.25);
        for row in self.backend_rows() {
            let warn = row.contains("(fallback:");
            backends = backends.push(text(row).size(m.text.small).color(if warn {
                theme::tokens().warn
            } else {
                theme::tokens().hist_text
            }));
        }

        // Quarantined index files past retention: listed here, removed only
        // by the button on their row. An empty list is a normal state.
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
        // Screenshots: mouse-only rows, so the keyboard rows above are
        // unchanged. Off macOS the section says why it does nothing.
        let mut screenshots = column![].spacing(m.pad);
        if !crate::screenshot::SUPPORTED {
            screenshots = screenshots.push(small(MAC_ONLY.into()));
        } else {
            let shots = &self.shots;
            let saved = &shots.settings;
            let apply = ScreenshotMsg::ApplyHotkey;
            screenshots = screenshots
                .push(
                    row![
                        label("Screenshot hotkey"),
                        toggle(
                            saved.hotkey_enabled,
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
            screenshots = screenshots.push(if bad {
                text(line).size(m.text.small).color(theme::tokens().warn)
            } else {
                small(line)
            });
            screenshots = screenshots.push(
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
                screenshots = screenshots.push(small(shots.notice.clone()));
            }
        }
        let saved_to = |what: &str, p: Option<&std::path::PathBuf>| match p {
            Some(p) => format!("{what} are saved to {}.", p.display()),
            None => format!("{what} are kept for this session only."),
        };

        let header = row![
            text("Settings").size(m.text.title + 2.0),
            space().width(Length::Fill),
            button(text("Close").size(m.text.body))
                .style(theme::raised)
                .padding([m.pad * 0.5, m.pad * 2.0])
                .on_press(Message::Panel(false)),
        ]
        .align_y(Alignment::Center);

        let rail_w = (m.side_w * 0.72).max(168.0);
        let mut rail = column![].spacing(m.hairline);
        for tab in SettingsTab::ALL {
            let active = self.settings_tab == tab;
            rail = rail.push(
                button(
                    text(tab.label())
                        .size(m.text.body)
                        .wrapping(text::Wrapping::None)
                        .color(if active {
                            theme::tokens().ink
                        } else {
                            theme::tokens().rail_text
                        }),
                )
                .width(Length::Fill)
                .padding([m.pad * 1.25, m.gutter])
                .style(theme::rail_row(active))
                .on_press(Message::SettingsTab(tab)),
            );
        }

        let diag_arrow = if self.diagnostics_open {
            "\u{25be}"
        } else {
            "\u{25b8}"
        };
        let mut diagnostics = column![button(
            text(format!("{diag_arrow} Diagnostics"))
                .size(m.text.header)
                .color(theme::tokens().title),
        )
        .padding([m.pad * 0.25, 0.0])
        .style(theme::tool)
        .on_press(Message::ToggleDiagnostics)]
        .spacing(m.pad * 0.5);
        if self.diagnostics_open {
            diagnostics = diagnostics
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

        let mut tab_body = match self.settings_tab {
            SettingsTab::General => column![
                heading("Appearance"),
                labels,
                captions,
                palette,
                reduced_motion,
            ],
            SettingsTab::Library => column![
                heading("Import"),
                detect_duplicates,
                heading("Watched Folders"),
                watched,
                heading("File Types"),
                file_types,
            ],
            SettingsTab::ScreenshotsOutput => column![
                heading("Screenshots"),
                screenshots,
                heading("Slideshow"),
                slideshow_loop,
                heading("E-mail"),
                email_size,
            ],
            SettingsTab::Advanced => column![
                heading("Performance"),
                backend,
                budget,
                workers,
                heading("Setup"),
                row![
                    text("Theme, screenshots and watched folders.")
                        .size(m.text.small)
                        .width(Length::Fill),
                    button(text("Run Setup Again...").size(m.text.body))
                        .padding([m.pad * 0.25, m.pad])
                        .style(theme::raised)
                        .on_press(Message::OpenSetupWizard),
                ]
                .spacing(m.pad * 0.5)
                .align_y(Alignment::Center),
                heading("Updates"),
                row![
                    checkbox(self.updates.state.auto_check)
                        .label("Check for updates on launch")
                        .on_toggle(|on| Message::Update(UpdateMsg::AutoCheck(on)))
                        .size(m.text.body)
                        .text_size(m.text.body)
                        .width(Length::Fill),
                    button(text("Check for Updates...").size(m.text.body))
                        .padding([m.pad * 0.25, m.pad])
                        .style(theme::raised)
                        .on_press(Message::Update(UpdateMsg::Check { manual: true })),
                ]
                .spacing(m.pad * 0.5)
                .align_y(Alignment::Center),
                heading("Old index files"),
                small(
                    "Damaged library indexes are set aside and kept. Those older than 30 days are listed here. \
                     Fotella removes one only when you press Remove."
                        .into()
                ),
                quarantine,
                heading("Backends"),
                backends,
                heading("Display"),
                display,
                diagnostics,
            ],
        }
        .spacing(m.pad);

        // The last change's outcome. A backend change is already spelled out
        // under the backend row, so it is not said twice.
        if self.settings_tab == SettingsTab::Advanced
            && !self.perf_note.is_empty()
            && !self.perf_note.contains(" requested.")
        {
            let warn = self.perf_note.contains("unreadable")
                || self.perf_note.contains("Could not")
                || self.perf_note.contains("not applied");
            tab_body = tab_body.push(
                text(self.perf_note.clone())
                    .size(m.text.small)
                    .color(if warn {
                        theme::tokens().warn
                    } else {
                        theme::tokens().ink
                    }),
            );
        }
        if self.settings_tab == SettingsTab::General && !self.theme_note.is_empty() {
            tab_body = tab_body.push(
                text(self.theme_note.clone())
                    .size(m.text.small)
                    .color(theme::tokens().warn),
            );
        }

        let scroll_right = (m.gutter * 1.5).max(18.0);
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
                .style(theme::fill(theme::tokens().rail)),
            container(space().width(m.hairline).height(Length::Fill))
                .style(theme::fill(theme::tokens().rule)),
            scroll_content,
        ]
        .spacing(m.gutter)
        .height(Length::Fill);

        let footer = small(format!(
            "Keys: {COMMAND_KEY}, opens and closes Settings. Up and Down choose a row, \
             Left and Right change it, D restores its default, Esc closes."
        ));

        let modal_w = (m.side_w * 3.1).min((self.window.width - m.gutter * 4.0).max(480.0));
        let modal_h = (self.window.height * 0.72)
            .clamp(440.0, 680.0)
            .min((self.window.height - m.menu_h * 2.0).max(320.0));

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
