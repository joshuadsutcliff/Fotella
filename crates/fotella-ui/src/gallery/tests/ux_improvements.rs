use super::*;
use crate::edit::HtmlExported;
use fotella_edit::{Op, OpKind};

#[test]
fn basic_fixes_tiles_have_eight_distinct_tool_glyphs() {
    assert_eq!(edit_screen::BASIC.len(), 8);
    let glyphs: Vec<crate::icons::Glyph> = edit_screen::BASIC
        .iter()
        .map(|&(name, _)| edit_screen::basic_glyph(name))
        .collect();
    for (i, &g) in glyphs.iter().enumerate() {
        assert_ne!(g, crate::icons::Glyph::Wrench);
        assert!(
            !glyphs[i + 1..].contains(&g),
            "duplicate Basic Fixes glyph {g:?} in {glyphs:?}"
        );
    }
}

#[test]
fn exposure_is_in_tuning_and_persists_with_undo_and_redo() {
    assert!(
        edit_screen::TUNING.contains(&("Exposure", OpKind::Exposure)),
        "Exposure must be listed in TUNING"
    );

    let store = Arc::new(Memory(Default::default()));
    let (mut g, _) = Gallery::new(Config {
        title: String::new(),
        entries: vec![Entry {
            path: "a.png".into(),
            caption: "a.png".into(),
        }],
        folders: Vec::new(),
        loader: Arc::new(Budgeted(std::sync::Mutex::new(64))),
        edits: store.clone(),
        workers: 1,
        smoke: false,
        root: None,
        edit_script: Vec::new(),
        prefs_path: None,
        performance: Performance::default(),
        window: None,
        snapshot: None,
        display: None,
        metadata: Arc::new(crate::metadata::NoMetadata),
        library: None,
        output: None,
        viewer: None,
    });
    let _ = g.open(0);
    let lb = g.lightbox.as_ref().unwrap();
    let controls = g.edit_controls(lb);
    assert!(
        controls
            .iter()
            .any(|c| c.name == "Exposure" && c.why.is_none()),
        "Exposure should be enabled in edit_controls"
    );

    let _ = g.update(Message::Tab(EditTab::Tuning));
    let _ = g.update(Message::Slide(OpKind::Exposure, 1.25));
    let _ = g.update(Message::Commit);
    assert_eq!(
        store.0.lock().unwrap().get(OpKind::Exposure),
        Some(Op::Exposure(1.25))
    );
    let _ = g.view();

    let _ = g.update(Message::Reset(OpKind::Exposure));
    assert_eq!(store.0.lock().unwrap().get(OpKind::Exposure), None);

    let _ = g.update(Message::Undo);
    assert_eq!(
        store.0.lock().unwrap().get(OpKind::Exposure),
        Some(Op::Exposure(1.25))
    );

    let _ = g.update(Message::Redo);
    assert_eq!(store.0.lock().unwrap().get(OpKind::Exposure), None);
}

#[test]
fn shape_text_and_retouch_slider_resets_restore_defaults_and_preserve_other_edits() {
    let store = Arc::new(Memory(Default::default()));
    let (mut g, _) = Gallery::new(Config {
        title: String::new(),
        entries: vec![Entry {
            path: "a.png".into(),
            caption: "a.png".into(),
        }],
        folders: Vec::new(),
        loader: Arc::new(Budgeted(std::sync::Mutex::new(64))),
        edits: store.clone(),
        workers: 1,
        smoke: false,
        root: None,
        edit_script: Vec::new(),
        prefs_path: None,
        performance: Performance::default(),
        window: None,
        snapshot: None,
        display: None,
        metadata: Arc::new(crate::metadata::NoMetadata),
        library: None,
        output: None,
        viewer: None,
    });
    let _ = g.open(0);

    // Unrelated edit that must survive every per-slider reset.
    let _ = g.update(Message::Slide(OpKind::Exposure, 0.75));
    let _ = g.update(Message::Commit);

    // Shape sliders: FocalBw, SoftFocus, Glow, GraduatedTint.
    let _ = g.update(Message::Slide(OpKind::FocalBw, 0.8));
    let _ = g.update(Message::Commit);
    let _ = g.update(Message::FocalShape(FocalField::Size, 0.91));
    let _ = g.update(Message::Commit);
    assert!(
        (g.lightbox.as_ref().unwrap().focal.size() - 0.91).abs() < 1e-4,
        "FocalBw size updated before reset"
    );
    let _ = g.update(Message::ResetShape(ShapeReset::Focal(FocalField::Size)));
    assert!(
        (g.lightbox.as_ref().unwrap().focal.size() - FocalBw::DEFAULT.size()).abs() < 1e-4,
        "FocalBw size reset to default"
    );
    assert_eq!(
        store.0.lock().unwrap().get(OpKind::Exposure),
        Some(Op::Exposure(0.75))
    );
    assert!(
        (value_of(g.lightbox.as_ref().unwrap(), OpKind::FocalBw) - 0.8).abs() < 1e-4,
        "FocalBw amount preserved across shape reset"
    );
    let _ = g.update(Message::Undo);
    assert!(
        (g.lightbox.as_ref().unwrap().focal.size() - 0.91).abs() < 1e-4,
        "Undo restores pre-reset FocalBw size"
    );

    let _ = g.update(Message::Slide(OpKind::SoftFocus, 0.6));
    let _ = g.update(Message::Commit);
    let _ = g.update(Message::SoftShape(FocalField::Sharpness, 0.15));
    let _ = g.update(Message::Commit);
    let _ = g.update(Message::ResetShape(ShapeReset::Soft(FocalField::Sharpness)));
    assert!(
        (g.lightbox.as_ref().unwrap().soft.sharpness() - SoftFocus::DEFAULT.sharpness()).abs()
            < 1e-4
    );

    let _ = g.update(Message::Slide(OpKind::Glow, 0.5));
    let _ = g.update(Message::Commit);
    let _ = g.update(Message::GlowRadius(0.95));
    let _ = g.update(Message::Commit);
    let _ = g.update(Message::ResetShape(ShapeReset::GlowRadius));
    assert!((g.lightbox.as_ref().unwrap().glow.radius() - Glow::DEFAULT.radius()).abs() < 1e-4);

    let _ = g.update(Message::Slide(OpKind::GraduatedTint, 0.5));
    let _ = g.update(Message::Commit);
    let _ = g.update(Message::GradShape(GradField::Feather, 0.9));
    let _ = g.update(Message::Commit);
    let _ = g.update(Message::ResetShape(ShapeReset::Grad(GradField::Feather)));
    assert!(
        (g.lightbox.as_ref().unwrap().grad.feather() - GraduatedTint::DEFAULT.feather()).abs()
            < 1e-4
    );

    // Text panel sliders: Size, Rotation, Outline.
    let _ = g.update(Message::TextTool(true));
    let _ = g.update(Message::TextInput("Hello".into()));
    let _ = g.update(Message::TextSubmit);
    let _ = g.update(Message::TextSlide(TextField::Size, 72.0));
    let _ = g.update(Message::Commit);
    let _ = g.update(Message::TextSlide(TextField::Rotation, 25.0));
    let _ = g.update(Message::Commit);
    let _ = g.update(Message::TextSlide(TextField::Outline, 0.18));
    let _ = g.update(Message::Commit);

    let _ = g.update(Message::ResetTextField(TextField::Size));
    let _ = g.update(Message::ResetTextField(TextField::Rotation));
    let _ = g.update(Message::ResetTextField(TextField::Outline));
    let tb = match store.0.lock().unwrap().get(OpKind::Text) {
        Some(Op::Text(t)) => t,
        other => panic!("expected Text op, got {other:?}"),
    };
    assert_eq!(tb.text(), "Hello");
    assert!((tb.size() - TextBox::DEFAULT_SIZE).abs() < 1e-4);
    assert!(tb.rotation().abs() < 1e-4);
    assert!((tb.outline_width() - 0.06).abs() < 1e-4);

    // Undo reverts the Outline reset.
    let _ = g.update(Message::Undo);
    let tb_after_undo = match store.0.lock().unwrap().get(OpKind::Text) {
        Some(Op::Text(t)) => t,
        other => panic!("expected Text op after undo, got {other:?}"),
    };
    assert!((tb_after_undo.outline_width() - 0.18).abs() < 1e-4);

    // Retouch panel sliders: Radius, Feather, Opacity.
    let _ = g.update(Message::RetouchTool(true));
    let _ = g.update(Message::RetouchSlide(RetouchField::Radius, 0.08));
    let _ = g.update(Message::RetouchSlide(RetouchField::Feather, 0.9));
    let _ = g.update(Message::RetouchSlide(RetouchField::Opacity, 0.4));
    let _ = g.update(Message::ResetRetouchField(RetouchField::Radius));
    let _ = g.update(Message::ResetRetouchField(RetouchField::Feather));
    let _ = g.update(Message::ResetRetouchField(RetouchField::Opacity));
    let lb = g.lightbox.as_ref().unwrap();
    assert!((lb.retouch_radius - Patch::RADIUS_BOUNDS.identity).abs() < 1e-4);
    assert!((lb.retouch_feather - Patch::FEATHER_BOUNDS.identity).abs() < 1e-4);
    assert!((lb.retouch_opacity - Patch::OPACITY_BOUNDS.identity).abs() < 1e-4);
}

#[test]
fn zoom_presets_track_active_mode_and_percentage_readout() {
    let mut g = open_large();
    let _ = land_render(&mut g);

    {
        let lb = g.lightbox.as_ref().unwrap();
        assert_eq!(g.active_zoom_preset(lb), Some(ScaleMode::Fit));
        let readout = g.zoom_readout(lb);
        assert!(
            readout.starts_with("Fit (") && readout.ends_with("%)"),
            "expected Fit (<pct>%), got {readout}"
        );
    }

    let _ = g.update(Message::ViewMode(ScaleMode::Fill));
    {
        let lb = g.lightbox.as_ref().unwrap();
        assert_eq!(g.active_zoom_preset(lb), Some(ScaleMode::Fill));
        let readout = g.zoom_readout(lb);
        assert!(
            readout.starts_with("Fill (") && readout.ends_with("%)"),
            "expected Fill (<pct>%), got {readout}"
        );
    }

    let _ = g.update(Message::ViewMode(ScaleMode::Pixel1To1));
    {
        let lb = g.lightbox.as_ref().unwrap();
        assert_eq!(g.active_zoom_preset(lb), Some(ScaleMode::Pixel1To1));
        assert_eq!(g.zoom_readout(lb), "100%");
    }

    let _ = g.update(Message::ViewRelative(1.75));
    {
        let lb = g.lightbox.as_ref().unwrap();
        assert_eq!(g.active_zoom_preset(lb), None);
        let readout = g.zoom_readout(lb);
        assert!(
            readout.ends_with('%') && !readout.starts_with("Fit") && !readout.starts_with("Fill"),
            "expected numeric <pct>%, got {readout}"
        );
    }
    let _ = g.view();
}

#[test]
fn backslash_key_holds_before_on_press_releases_on_release_and_respects_focus_and_modals() {
    let mut g = open_large();
    let _ = land_render(&mut g);

    let bs_press = Message::Key(keyboard::Event::KeyPressed {
        key: Key::Character("\\".into()),
        modified_key: Key::Character("\\".into()),
        physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Backslash),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::empty(),
        text: Some("\\".into()),
        repeat: false,
    });
    let bs_release = Message::Key(keyboard::Event::KeyReleased {
        key: Key::Character("\\".into()),
        modified_key: Key::Character("\\".into()),
        physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Backslash),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::empty(),
    });

    // Press holds before and shows the badge view without crashing.
    let _ = g.update(bs_press.clone());
    assert!(g.lightbox.as_ref().unwrap().hold);
    let _ = g.view();

    // Release clears hold before.
    let _ = g.update(bs_release);
    assert!(!g.lightbox.as_ref().unwrap().hold);

    // Focused text input (Event::Status::Captured) blocks KeyPressed, while
    // KeyReleased passes through so releasing over an input never sticks.
    let captured_press = key_message(
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Character("\\".into()),
            modified_key: Key::Character("\\".into()),
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Backslash),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: Some("\\".into()),
            repeat: false,
        }),
        iced::event::Status::Captured,
        window::Id::unique(),
    );
    assert!(captured_press.is_none());

    let captured_release = key_message(
        Event::Keyboard(keyboard::Event::KeyReleased {
            key: Key::Character("\\".into()),
            modified_key: Key::Character("\\".into()),
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Backslash),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
        }),
        iced::event::Status::Captured,
        window::Id::unique(),
    );
    assert!(captured_release.is_some());

    // Open menu or open modal blocks HoldBefore.
    let _ = g.update(Message::Menu(Some(MenuId::File)));
    let _ = g.update(bs_press.clone());
    assert!(!g.lightbox.as_ref().unwrap().hold);
    let _ = g.update(Message::Menu(None));

    let _ = g.update(Message::About(true));
    let _ = g.update(bs_press);
    assert!(!g.lightbox.as_ref().unwrap().hold);
}

#[test]
fn filmstrip_window_grows_and_shrinks_with_window_width() {
    let mut g = menu_gallery(20);
    let _ = g.update(Message::Resized(Size::new(720.0, 700.0)));
    let _ = g.open(10);
    let narrow_count = g.filmstrip_count();
    let narrow_win = g.filmstrip_window(10);
    assert!(narrow_win.contains(&10));
    assert_eq!(narrow_win.len(), narrow_count);

    let _ = g.update(Message::Resized(Size::new(1800.0, 1000.0)));
    let wide_count = g.filmstrip_count();
    let wide_win = g.filmstrip_window(10);
    assert!(
        wide_count > narrow_count,
        "wider window ({wide_count}) should fit more filmstrip thumbnails than narrow ({narrow_count})"
    );
    assert!(wide_win.contains(&10));
    assert_eq!(wide_win.len(), wide_count);
    let _ = g.view();
}

#[test]
fn single_key_culling_and_rotation_work_in_library_and_edit_and_respect_guards() {
    let store = Arc::new(MemMeta::default());
    let mut g = meta_gallery(store.clone());
    let key = |ch: &str| press(Key::Character(ch.into()), false);
    g.focus(0);

    // Library view: s, h, [, ].
    let _ = g.update(key("s"));
    assert!(
        g.star_on() && store.get("/lib/A/a1.jpg").star,
        "S stars photo"
    );
    let _ = g.update(key("s"));
    assert!(
        !g.star_on() && !store.get("/lib/A/a1.jpg").star,
        "S unstars photo"
    );

    let _ = g.update(key("h"));
    assert_eq!(g.held, vec![0], "H holds photo");
    let _ = g.update(key("h"));
    assert!(g.held.is_empty(), "H unholds photo");

    let _ = g.update(key("]"));
    assert_eq!(g.turns[0], 1, "] rotates CW");
    let _ = g.update(key("["));
    assert_eq!(g.turns[0], 0, "[ rotates CCW");

    // Captured keys (e.g. typing in Search or Caption text field) never trigger single-key shortcuts.
    for ch in ["s", "h", "[", "]"] {
        let ev = Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Character(ch.into()),
            modified_key: Key::Character(ch.into()),
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::KeyS),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: Some(ch.into()),
            repeat: false,
        });
        assert!(
            key_message(ev, iced::event::Status::Captured, window::Id::unique()).is_none(),
            "Captured '{ch}' must be ignored"
        );
    }

    // Alt+S (non-command modifier) never triggers plain 's'.
    let _ = g.update(Message::Key(keyboard::Event::KeyPressed {
        key: Key::Character("s".into()),
        modified_key: Key::Character("s".into()),
        physical_key: keyboard::key::Physical::Code(keyboard::key::Code::KeyS),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::ALT,
        text: None,
        repeat: false,
    }));
    assert!(!g.star_on() && !store.get("/lib/A/a1.jpg").star);

    // Open menu and open modal block single-key shortcuts.
    let _ = g.update(Message::Menu(Some(MenuId::File)));
    let _ = g.update(key("s"));
    assert!(!g.star_on() && !store.get("/lib/A/a1.jpg").star);
    let _ = g.update(Message::Menu(None));

    let _ = g.update(Message::About(true));
    let _ = g.update(key("h"));
    assert!(g.held.is_empty());
    let _ = g.update(Message::About(false));

    // Edit view: s, h, [, ] target the open photo.
    let _ = g.open(1);
    let _ = g.update(key("s"));
    assert!(g.star_on() && store.get("/lib/A/a2.jpg").star);
    let _ = g.update(key("h"));
    assert_eq!(g.held, vec![1]);
    let _ = g.update(key("]"));
    assert_eq!(g.turns[1], 1);
    let _ = g.update(key("["));
    assert_eq!(g.turns[1], 0);
}

#[test]
fn export_toasts_show_reveal_in_finder_dismiss_and_auto_expire() {
    let (mut g, fake) = desk_gallery(2, None);
    let _ = g.open(0);
    let serial = g.lightbox.as_ref().unwrap().serial;
    let exported = PathBuf::from("/tmp/fotella-exported/0.jpg");

    // Single Edit export shows toast, views cleanly, and "Show in Finder" invokes Desk::reveal.
    let _ = g.update(Message::ExportedReported(
        serial,
        Ok(ExportedFile::confirmed(exported.clone())),
        MetadataChoice::Keep,
    ));
    assert_eq!(
        g.toast.as_ref().and_then(|t| t.reveal.as_ref()),
        Some(&exported)
    );
    let _ = g.view();
    let _ = g.update(Message::ToastReveal);
    assert!(g.toast.is_none(), "ToastReveal clears toast");
    assert_eq!(calls(&fake), vec![format!("reveal {}", exported.display())]);

    // Batch export shows toast and Dismiss clears it.
    let batch_out = PathBuf::from("/tmp/fotella-batch/1.jpg");
    let _ = g.update(Message::AlbumDone(
        Batch::Album,
        vec![AlbumResult {
            photo: "0.png".into(),
            outcome: Ok(batch_out.clone()),
            metadata: MetadataChoice::Keep,
            durability: Durability::Confirmed,
        }],
    ));
    assert_eq!(
        g.toast.as_ref().and_then(|t| t.reveal.as_ref()),
        Some(&batch_out)
    );
    let _ = g.update(Message::ToastDismiss);
    assert!(g.toast.is_none());

    // HTML export shows toast pointing at index.html.
    let html_index = PathBuf::from("/tmp/fotella-html/index.html");
    let _ = g.update(Message::HtmlExportDone(Ok(HtmlExported {
        index: html_index.clone(),
        dir: PathBuf::from("/tmp/fotella-html"),
        photos: 2,
    })));
    assert_eq!(
        g.toast.as_ref().and_then(|t| t.reveal.as_ref()),
        Some(&html_index)
    );
    let _ = g.update(Message::ToastDismiss);

    // Poster export shows toast pointing at first tile.
    let tile = PathBuf::from("/tmp/fotella-poster/tile_1.jpg");
    let _ = g.update(Message::PosterDone(Ok(vec![tile.clone()])));
    assert_eq!(
        g.toast.as_ref().and_then(|t| t.reveal.as_ref()),
        Some(&tile)
    );
    let _ = g.update(Message::ToastDismiss);

    // Output jobs (Print PDF / Collage PDF): restored jobs not in session_output_jobs do
    // not toast; session jobs toast once upon Published.
    let (mut og, out_fake) = output_gallery(1);
    let restored_pdf = PathBuf::from("/tmp/old.pdf");
    let session_pdf = PathBuf::from("/tmp/collage.pdf");
    og.session_output_jobs.insert(OutputJobId(2));
    out_fake.set_jobs(vec![
        job(
            1,
            "done",
            Some(OutputOutcome::Published {
                path: restored_pdf,
                pages: 1,
            }),
            false,
        ),
        job(
            2,
            "done",
            Some(OutputOutcome::Published {
                path: session_pdf.clone(),
                pages: 1,
            }),
            false,
        ),
    ]);
    let _ = og.poll_output();
    assert_eq!(
        og.toast.as_ref().and_then(|t| t.reveal.as_ref()),
        Some(&session_pdf)
    );
    let _ = og.update(Message::ToastDismiss);
    // Polling again must not re-toast the same job.
    let _ = og.poll_output();
    assert!(og.toast.is_none());

    // Auto-expiry on Message::Frame past TOAST_LIFETIME.
    og.show_toast("Done".into(), Some(session_pdf));
    if let Some(t) = og.toast.as_mut() {
        t.shown_at = Instant::now() - TOAST_LIFETIME - std::time::Duration::from_secs(1);
    }
    let _ = og.update(Message::Frame);
    assert!(og.toast.is_none(), "expired toast clears on Frame tick");
}

#[test]
fn session4_dual_appearance_switches_live_across_library_and_edit() {
    let mut g = menu_gallery(4);
    assert_eq!(g.prefs.ui_style, fotella_core::UiStyle::ClassicPicasa);
    let _ = g.view();

    // Switch live to DarkroomGallery across all palettes and both library & edit views.
    let _ = g.update(Message::UiStyle(fotella_core::UiStyle::DarkroomGallery));
    assert_eq!(g.prefs.ui_style, fotella_core::UiStyle::DarkroomGallery);
    for choice in [
        fotella_core::ThemeChoice::ClassicLight,
        fotella_core::ThemeChoice::Dark,
        fotella_core::ThemeChoice::Pro,
        fotella_core::ThemeChoice::Oled,
    ] {
        let _ = g.update(Message::ThemeChoice(choice));
        let _ = g.view();
    }

    // Sidebar toggle works cleanly in Darkroom Gallery.
    assert!(g.sidebar_open);
    let _ = g.update(Message::ToggleSidebar);
    assert!(!g.sidebar_open);
    let _ = g.view();
    let _ = g.update(Message::ToggleSidebar);
    assert!(g.sidebar_open);

    // Edit view renders cleanly in Darkroom Gallery and Classic Picasa.
    let _ = g.open(0);
    let _ = g.view();
    let _ = g.update(Message::UiStyle(fotella_core::UiStyle::ClassicPicasa));
    assert_eq!(g.prefs.ui_style, fotella_core::UiStyle::ClassicPicasa);
    let _ = g.view();
}

#[test]
fn session4_settings_search_shift_tab_and_card_reset() {
    let mut g = menu_gallery(2);
    let _ = g.update(Message::Panel(true));
    assert_eq!(g.panel, Some(PanelRow::UiStyle));

    // Tab advances forward; Shift+Tab steps backward and wraps cleanly.
    let tab_press = |shift: bool| {
        Message::Key(keyboard::Event::KeyPressed {
            key: Key::Named(keyboard::key::Named::Tab),
            modified_key: Key::Named(keyboard::key::Named::Tab),
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Tab),
            location: keyboard::Location::Standard,
            modifiers: if shift {
                keyboard::Modifiers::SHIFT
            } else {
                keyboard::Modifiers::empty()
            },
            text: None,
            repeat: false,
        })
    };
    let _ = g.update(tab_press(false));
    let after_first = g.panel.unwrap();
    assert_ne!(after_first, PanelRow::UiStyle);
    let _ = g.update(tab_press(true));
    assert_eq!(g.panel, Some(PanelRow::UiStyle));
    let _ = g.update(tab_press(true));
    assert_eq!(g.panel, Some(PanelRow::Close));

    // Search filters Settings rows and renders without panic.
    let _ = g.update(Message::SettingsSearch("appearance".into()));
    assert_eq!(g.settings_search, "appearance");
    let _ = g.view();

    // Mutate Appearance card settings, then Reset to defaults restores ClassicPicasa.
    let _ = g.update(Message::UiStyle(fotella_core::UiStyle::DarkroomGallery));
    let _ = g.update(Message::ThemeChoice(fotella_core::ThemeChoice::Oled));
    let _ = g.update(Message::ResetSettingsCard(SettingsCard::Appearance));
    assert_eq!(g.prefs.ui_style, fotella_core::UiStyle::ClassicPicasa);
    assert_eq!(g.prefs.theme, fotella_core::ThemeChoice::ClassicLight);
}

#[test]
fn session4_debounced_settings_save_flushes_on_exit() {
    let dir = std::env::temp_dir().join(format!("fotella-debounce-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let prefs_file = dir.join("settings.json");

    let store: Arc<dyn EditStore> = Arc::new(Memory(Default::default()));
    let mut cfg = three_photos(store);
    cfg.prefs_path = Some(prefs_file.clone());
    let (mut g, _) = Gallery::new(cfg);
    g.debounce_saves = true;

    let _ = g.update(Message::UiStyle(fotella_core::UiStyle::DarkroomGallery));
    assert!(
        g.prefs_dirty_at.is_some(),
        "debounced edit marks prefs_dirty_at without immediate write"
    );
    assert!(
        !prefs_file.exists(),
        "file should not be written before debounce flush"
    );

    // Closing settings flushes the debounced write to disk.
    let _ = g.update(Message::Panel(false));
    assert!(g.prefs_dirty_at.is_none());
    let loaded = fotella_core::Settings::try_load(&prefs_file).unwrap();
    assert_eq!(
        loaded.presentation.ui_style,
        fotella_core::UiStyle::DarkroomGallery
    );

    // Another edit flushed via flush_settings also persists cleanly.
    let _ = g.update(Message::UiStyle(fotella_core::UiStyle::ClassicPicasa));
    assert!(g.prefs_dirty_at.is_some());
    g.flush_settings();
    assert!(g.prefs_dirty_at.is_none());
    let loaded2 = fotella_core::Settings::try_load(&prefs_file).unwrap();
    assert_eq!(
        loaded2.presentation.ui_style,
        fotella_core::UiStyle::ClassicPicasa
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn session4_minimized_suspends_ticks_and_guided_import_evicts_lru() {
    let mut g = menu_gallery(2);
    assert!(!g.minimized);
    let _ = g.update(Message::Unfocused);
    assert!(!g.window_focused);
    assert!(g.unfocused_since.is_some());
    let _ = g.update(Message::MinimizedCheck(Some(true)));
    assert!(g.minimized);
    let _ = g.update(Message::Focused);
    assert!(g.window_focused);
    assert!(!g.minimized);

    // Guided Import thumbnail cache evicts LRU when exceeding byte budget.
    let dir = std::env::temp_dir().join(format!("fotella-import-lru-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.jpg"), b"x").unwrap();
    let library = Arc::new(FakeLibrary::default());
    let mut ig = library_gallery(&library);
    let _ = ig.update(Message::Import(import_panel::ImportMsg::Open(dir.clone())));
    let source = ig.import.source.as_mut().expect("import source open");
    let handle = iced::widget::image::Handle::from_rgba(1, 1, vec![0, 0, 0, 255]);
    source.insert_thumb_capped(PathBuf::from("p1.jpg"), handle.clone(), 400, 1_000);
    source.insert_thumb_capped(PathBuf::from("p2.jpg"), handle.clone(), 400, 1_000);
    source.insert_thumb_capped(PathBuf::from("p3.jpg"), handle, 400, 1_000);
    assert!(source.thumb_total_bytes <= 1_000);
    assert!(
        !source.thumbs.contains_key(&PathBuf::from("p1.jpg")),
        "oldest evicted"
    );
    assert!(
        source.thumbs.contains_key(&PathBuf::from("p3.jpg")),
        "newest kept"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn session4_erase_hold_requires_duration_and_cancels_cleanly() {
    let mut g = menu_gallery(2);
    let _ = g.update(Message::EraseHoldStart("shoot-1".into()));
    assert!(g.erase_hold_progress("shoot-1").is_some());
    assert!(g.erase_hold.is_some());
    let _ = g.update(Message::EraseHoldCancel);
    assert!(g.erase_hold_progress("shoot-1").is_none());
    assert!(g.erase_hold.is_none());
}
