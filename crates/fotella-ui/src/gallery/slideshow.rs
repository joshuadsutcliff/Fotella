//! The slideshow: a chromeless layer over the screen it started from, which it
//! leaves untouched, so leaving the show is removing the layer.
//!
//! [`Slideshow`] is the plain state machine: durations go in, positions to
//! load come out, and it holds at most three images (the slide being faded
//! from, the slide showing, the one fetched ahead). [`Slideshow::tick`] is the
//! single advancement function. The rest of the file wires it to the gallery.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use iced::keyboard::{key::Named, Key};
use iced::widget::{container, image, mouse_area, opaque, space, stack, text};
use iced::{ContentFit, Element, Length, Task};

use super::commands::Cmd;
use super::{file_name, to_thumb, Gallery, Message, FULL_EDGE};
use crate::loader::{Decoded, SlideLoader};
use crate::photo_grid::Thumb;
use crate::theme;

/// The crossfade between two slides, at full motion. Live durations come from
/// [`theme::motion`] when a slide changes, so reduced motion lands it at once.
pub(super) const TRANSITION: Duration = Duration::from_millis(400);
pub(super) const DWELL_DEFAULT: Duration = Duration::from_secs(3);
pub(super) const DWELL_MIN: Duration = Duration::from_secs(1);
pub(super) const DWELL_MAX: Duration = Duration::from_secs(30);
const DWELL_STEP: Duration = Duration::from_secs(1);
/// How long a wanted slide may keep loading before it counts as failed, so a
/// stuck disk cannot stall the show.
const LOAD_PATIENCE: Duration = Duration::from_secs(30);

/// The slide to land next.
struct Target<T> {
    pos: usize,
    image: Option<T>,
    /// A step key, or the first slide: land as soon as it loads, not at the
    /// end of the dwell.
    now: bool,
    /// Moving forward or back, for skipping a slide that fails.
    forward: bool,
}

/// The state of one show, over positions `0..len`.
pub(super) struct Slideshow<T> {
    len: usize,
    at: usize,
    showing: Option<T>,
    previous: Option<T>,
    target: Option<Target<T>>,
    /// Positions that failed to load, not tried again in this show.
    failed: Vec<bool>,
    /// The position being loaded now; one at a time.
    in_flight: Option<usize>,
    /// Failures not yet reported, as (position, reason).
    failures: Vec<(usize, String)>,
    dwell: Duration,
    elapsed: Duration,
    /// How long the wanted slide has been overdue.
    waited: Duration,
    paused: bool,
    fade_total: Duration,
    fade_left: Duration,
    /// Wrap from the last slide to the first (and the first to the last on a
    /// step back). Off: the dwell ends the show after the last slide, and a
    /// step key stops at either end.
    looping: bool,
    /// The dwell ran out on the last slide of a show that does not loop.
    ended: bool,
}

impl<T> Slideshow<T> {
    pub(super) fn new(len: usize, start: usize) -> Slideshow<T> {
        Slideshow {
            len,
            at: start,
            showing: None,
            previous: None,
            target: Some(Target {
                pos: start,
                image: None,
                now: true,
                forward: true,
            }),
            failed: vec![false; len],
            in_flight: None,
            failures: Vec::new(),
            dwell: DWELL_DEFAULT,
            elapsed: Duration::ZERO,
            waited: Duration::ZERO,
            paused: false,
            fade_total: Duration::ZERO,
            fade_left: Duration::ZERO,
            looping: true,
            ended: false,
        }
    }

    /// Choose whether the show wraps. A slide aimed at across the end is
    /// dropped when looping goes off, and the one past the end is aimed at
    /// when it goes on.
    pub(super) fn set_loop(&mut self, on: bool) {
        if self.looping == on {
            return;
        }
        self.looping = on;
        self.ended = false;
        if self.showing.is_some() {
            let forward = self.target.as_ref().is_none_or(|t| t.forward);
            let now = self.target.as_ref().is_some_and(|t| t.now);
            self.aim(self.at, forward, now);
        }
    }

    #[cfg(test)]
    pub(super) fn looping(&self) -> bool {
        self.looping
    }

    /// A show that does not loop has shown its last slide for the dwell.
    pub(super) fn ended(&self) -> bool {
        self.ended
    }

    /// Advance the show by `dt`. Only the dwell moves to the next slide, at
    /// most one slide per call, and a slide still loading is waited for.
    pub(super) fn tick(&mut self, dt: Duration) {
        self.fade_left = self.fade_left.saturating_sub(dt);
        if self.fade_left.is_zero() {
            self.previous = None;
        }
        // Only a wait someone can see counts towards giving up on a load.
        let overdue = self.target.as_ref().is_some_and(|t| {
            t.image.is_none() && (t.now || (!self.paused && self.elapsed >= self.dwell))
        });
        if overdue {
            self.waited += dt;
            if self.waited >= LOAD_PATIENCE {
                if let Some(pos) = self.target.as_ref().map(|t| t.pos) {
                    self.in_flight = None;
                    self.fail(pos, "it took too long to load".into());
                }
            }
        }
        if self.paused || self.showing.is_none() {
            return;
        }
        self.elapsed += dt;
        if self.elapsed < self.dwell {
            return;
        }
        if self.target.as_ref().is_some_and(|t| t.image.is_some()) {
            self.land();
        } else if self.target.is_none() {
            // Nothing to move to: the only photo left, or the end of a show
            // that does not loop.
            self.elapsed = Duration::ZERO;
            if !self.looping {
                self.ended = true;
            }
        }
    }

    /// Show the target. The one place a slide changes, so the one place the
    /// transition's length is read, and a changed preference applies from the
    /// next slide on without restarting the show.
    fn land(&mut self) {
        let Some(Target {
            pos,
            image: Some(image),
            ..
        }) = self.target.take()
        else {
            return;
        };
        let replaced = self.showing.replace(image);
        self.at = pos;
        self.elapsed = Duration::ZERO;
        self.waited = Duration::ZERO;
        self.fade_total = if replaced.is_some() {
            theme::motion(TRANSITION)
        } else {
            Duration::ZERO
        };
        self.fade_left = self.fade_total;
        self.previous = replaced.filter(|_| !self.fade_left.is_zero());
        self.aim(self.at, true, false);
    }

    /// Aim at the nearest slide from `from` that has not failed. Aiming at the
    /// slide already showing means there is nothing to move to.
    fn aim(&mut self, from: usize, forward: bool, now: bool) {
        // A show with nothing on screen yet may wrap, so a start in the
        // middle whose later slides fail still finds the earlier ones.
        let candidates: Vec<usize> = if self.looping || self.showing.is_none() {
            (1..=self.len)
                .map(|k| {
                    if forward {
                        (from + k) % self.len
                    } else {
                        (from + self.len - k % self.len) % self.len
                    }
                })
                .collect()
        } else if forward {
            (from + 1..self.len).collect()
        } else {
            (0..from).rev().collect()
        };
        let next = candidates.into_iter().find(|&p| !self.failed[p]);
        self.target = next
            .filter(|&p| p != self.at || self.showing.is_none())
            .map(|pos| Target {
                pos,
                image: None,
                now,
                forward,
            });
    }

    fn fail(&mut self, pos: usize, why: String) {
        self.failed[pos] = true;
        self.failures.push((pos, why));
        self.waited = Duration::ZERO;
        let (forward, now) = self
            .target
            .as_ref()
            .map_or((true, false), |t| (t.forward, t.now));
        self.aim(pos, forward, now);
    }

    /// A load finished. A slide no longer wanted is dropped.
    pub(super) fn deliver(&mut self, pos: usize, result: Result<T, String>) {
        if self.in_flight == Some(pos) {
            self.in_flight = None;
        }
        match result {
            Err(why) => {
                if self.target.as_ref().is_some_and(|t| t.pos == pos) {
                    self.fail(pos, why);
                } else {
                    self.failed[pos] = true;
                    self.failures.push((pos, why));
                }
            }
            Ok(image) => {
                if let Some(t) = self.target.as_mut().filter(|t| t.pos == pos) {
                    t.image = Some(image);
                    if t.now {
                        self.land();
                    }
                }
            }
        }
    }

    /// The position to start loading, if one is wanted and none is running.
    pub(super) fn request(&mut self) -> Option<usize> {
        if self.in_flight.is_some() {
            return None;
        }
        let pos = self.target.as_ref().filter(|t| t.image.is_none())?.pos;
        self.in_flight = Some(pos);
        Some(pos)
    }

    /// A step key: move one slide now, from the showing slide, wrapping when
    /// the show loops.
    pub(super) fn step(&mut self, forward: bool) {
        self.elapsed = Duration::ZERO;
        self.waited = Duration::ZERO;
        let ahead = self.showing.is_some()
            && self
                .target
                .as_ref()
                .is_some_and(|t| t.image.is_some() && t.forward == forward);
        if ahead {
            self.land();
        } else {
            self.aim(self.at, forward, true);
            // A step past either end of a show that does not loop stays put,
            // and the show goes on towards its end.
            if self.target.is_none() && !self.looping && self.showing.is_some() {
                self.aim(self.at, true, false);
            }
        }
    }

    pub(super) fn toggle_pause(&mut self) {
        self.paused = !self.paused;
    }

    /// Change the dwell by a step, within bounds.
    pub(super) fn change_dwell(&mut self, longer: bool) {
        let d = if longer {
            self.dwell + DWELL_STEP
        } else {
            self.dwell.saturating_sub(DWELL_STEP)
        };
        self.dwell = d.clamp(DWELL_MIN, DWELL_MAX);
    }

    /// Every slide failed, so there is nothing to show.
    pub(super) fn exhausted(&self) -> bool {
        self.showing.is_none() && self.target.is_none()
    }

    pub(super) fn take_failures(&mut self) -> Vec<(usize, String)> {
        std::mem::take(&mut self.failures)
    }

    /// Whether anything is moving: a playing dwell, a fade or a load.
    pub(super) fn wants_frames(&self) -> bool {
        !self.paused
            || !self.fade_left.is_zero()
            || self.in_flight.is_some()
            || self.target.as_ref().is_some_and(|t| t.image.is_none())
    }

    /// The incoming slide's opacity: from 0 to 1 over the fade, 1 when settled.
    pub(super) fn opacity(&self) -> f32 {
        if self.fade_total.is_zero() || self.fade_left.is_zero() {
            1.0
        } else {
            1.0 - self.fade_left.as_secs_f32() / self.fade_total.as_secs_f32()
        }
    }

    pub(super) fn transition_remaining(&self) -> Duration {
        self.fade_left
    }

    pub(super) fn at(&self) -> usize {
        self.at
    }

    pub(super) fn paused(&self) -> bool {
        self.paused
    }

    pub(super) fn dwell(&self) -> Duration {
        self.dwell
    }

    pub(super) fn elapsed(&self) -> Duration {
        self.elapsed
    }

    pub(super) fn loading(&self) -> bool {
        self.in_flight.is_some()
    }

    pub(super) fn showing(&self) -> Option<&T> {
        self.showing.as_ref()
    }

    pub(super) fn previous(&self) -> Option<&T> {
        self.previous.as_ref()
    }
}

/// What a show plays, chosen by the control that started it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SlideSource {
    /// The open photo, the selection or the current folder.
    Current,
    Folder(usize),
}

/// A running show with what connects it to the window: its entries, its
/// loads' results and the time of the last frame.
pub(super) struct SlideRun {
    pub(super) show: Slideshow<Thumb>,
    /// Entry index by position.
    pub(super) order: Vec<usize>,
    results: mpsc::Receiver<(usize, Result<Decoded, String>)>,
    sender: mpsc::Sender<(usize, Result<Decoded, String>)>,
    loader: SlideLoader,
    last_frame: Instant,
}

impl Gallery {
    /// What a show from `source` plays, in the order shown, and its first
    /// position. The grid's `shown` already holds the filter, search and
    /// hidden state. An open photo the filter hides still starts the show.
    fn slide_order(&self, source: SlideSource) -> (Vec<usize>, usize) {
        let in_folder = |f: usize| -> Vec<usize> {
            let folder_of = &self.folder_of;
            self.shown
                .iter()
                .copied()
                .filter(|&i| folder_of[i] == f)
                .collect()
        };
        match source {
            SlideSource::Folder(f) => (in_folder(f), 0),
            SlideSource::Current => {
                if let Some(open) = self.lightbox.as_ref().map(|lb| lb.index) {
                    let mut order = self.shown.clone();
                    let start = order.iter().position(|&i| i == open).unwrap_or_else(|| {
                        order.insert(0, open);
                        0
                    });
                    return (order, start);
                }
                let picked = self.selected_set();
                if picked.len() >= 2 {
                    let order = self
                        .shown
                        .iter()
                        .copied()
                        .filter(|i| picked.contains(i))
                        .collect();
                    return (order, 0);
                }
                let folder = self.selected.map(|i| self.folder_of[i]).or(self.folder);
                let order = match folder.map(in_folder) {
                    Some(order) if !order.is_empty() => order,
                    _ => self.shown.clone(),
                };
                let start = self
                    .selected
                    .and_then(|s| order.iter().position(|&i| i == s))
                    .unwrap_or(0);
                (order, start)
            }
        }
    }

    /// Start a show. A released or unreleased edit is saved as leaving a photo
    /// saves it; an edit the store refused keeps the user on the Edit screen.
    pub(super) fn slideshow_start(&mut self, source: SlideSource) -> Task<Message> {
        self.commit();
        if self.blocked_by_unsaved() {
            return Task::none();
        }
        (self.menu, self.menu_cursor) = (None, None);
        let (order, start) = self.slide_order(source);
        if order.is_empty() {
            self.say("No photos are showing".into());
            return Task::none();
        }
        let (sender, results) = mpsc::channel();
        let mut show = Slideshow::new(order.len(), start);
        show.set_loop(self.slideshow_prefs.loop_show);
        self.slideshow = Some(SlideRun {
            show,
            order,
            results,
            sender,
            loader: self.pipeline.slide_loader(),
            last_frame: Instant::now(),
        });
        self.slideshow_pump();
        // A focused text field would take the show's keys before the listener.
        iced::advanced::widget::operate(iced::advanced::widget::operation::focusable::unfocus())
    }

    /// Take in finished loads, report failures, start the next load, and leave
    /// the show if nothing can be shown.
    pub(super) fn slideshow_pump(&mut self) {
        let Some(run) = self.slideshow.as_mut() else {
            return;
        };
        while let Ok((pos, result)) = run.results.try_recv() {
            run.show.deliver(pos, result.map(to_thumb));
        }
        let failures = run.show.take_failures();
        if let Some(pos) = run.show.request() {
            let path = self.config.entries[run.order[pos]].path.clone();
            let (loader, sender) = (run.loader.clone(), run.sender.clone());
            std::thread::spawn(move || {
                let _ = sender.send((pos, loader.load(&path, FULL_EDGE)));
            });
        }
        let exhausted = run.show.exhausted();
        let ended = run.show.ended();
        let notes: Vec<String> = failures
            .iter()
            .map(|(pos, why)| {
                let entry = run.order[*pos];
                format!(
                    "Skipped {}: {why}",
                    file_name(&self.config.entries[entry].path)
                )
            })
            .collect();
        for note in notes {
            self.say(note);
        }
        if ended && !exhausted {
            self.slideshow = None;
            self.say("The slideshow ended".into());
            return;
        }
        if exhausted {
            self.slideshow = None;
            self.say("The slideshow ended: none of its photos could be shown".into());
        }
    }

    /// The single path the show's time takes: the Frame handler passes real
    /// elapsed time, the harness passes hand-driven durations.
    pub(super) fn slideshow_tick(&mut self, dt: Duration) {
        self.slideshow_pump();
        if let Some(run) = self.slideshow.as_mut() {
            run.show.tick(dt);
        }
        self.slideshow_pump();
    }

    /// A window frame while a show runs.
    pub(super) fn slideshow_frame(&mut self) {
        let Some(run) = self.slideshow.as_mut() else {
            return;
        };
        let now = Instant::now();
        let dt = now.duration_since(run.last_frame);
        run.last_frame = now;
        self.slideshow_tick(dt);
    }

    /// Keep the Loop choice in memory, apply it to a running show and, except
    /// in a scripted or smoke run, save it to the settings file now.
    pub(super) fn remember_slideshow_loop(&mut self, on: bool) {
        self.slideshow_prefs = fotella_core::SlideshowPrefs { loop_show: on };
        if let Some(run) = self.slideshow.as_mut() {
            run.show.set_loop(on);
        }
        self.slideshow_pump();
        if self.config.smoke || !self.config.edit_script.is_empty() {
            return;
        }
        if let Some(path) = &self.config.prefs_path {
            if let Err(e) = crate::prefs::save_slideshow_prefs(path, &self.slideshow_prefs) {
                eprintln!(
                    "slideshow: could not remember the loop choice in {}: {e}",
                    path.display()
                );
            }
        }
    }

    /// Keep a File Types choice in memory, apply it to the scanner, the watcher
    /// and the import candidates, ask the library for a rescan so rows of a
    /// type just switched off drop out (the files stay) and rows of one just
    /// switched on appear, and save it (not in a scripted or smoke run).
    pub(super) fn remember_file_type(&mut self, kind: fotella_core::FileKind, on: bool) {
        self.file_types.set(kind, on);
        fotella_core::set_active_file_types(self.file_types);
        self.say(format!(
            "{} files {}",
            kind.label(),
            if on {
                "included"
            } else {
                "left out of the library"
            }
        ));
        if let Some(surface) = self.config.library.clone() {
            if let Err(e) = surface.rescan() {
                self.say(format!("{}. The library did not rescan: {e}", self.status));
            }
        }
        self.save_import_side_prefs();
    }

    /// Keep the duplicate-detection choice, apply it to the next import and
    /// save it (not in a scripted or smoke run).
    pub(super) fn remember_detect_duplicates(&mut self, on: bool) {
        self.import_prefs.detect_duplicates = on;
        fotella_core::set_detect_duplicates_active(on);
        self.save_import_side_prefs();
    }

    fn save_import_side_prefs(&mut self) {
        if self.config.smoke || !self.config.edit_script.is_empty() {
            return;
        }
        if let Some(path) = &self.config.prefs_path {
            if let Err(e) =
                crate::prefs::save_file_type_prefs(path, &self.file_types, &self.import_prefs)
            {
                eprintln!(
                    "options: could not remember the File Types choices in {}: {e}",
                    path.display()
                );
            }
        }
    }

    pub(super) fn slideshow_wants_frames(&self) -> bool {
        self.slideshow
            .as_ref()
            .is_some_and(|run| run.show.wants_frames())
    }

    /// A key while a show runs. Nothing reaches the screen behind it; Quit
    /// still quits, so the show cannot trap the user.
    pub(super) fn slideshow_key(&mut self, key: &Key, quit: bool) -> Task<Message> {
        if quit {
            return match self.command(Cmd::Quit).1 {
                Some(message) => self.update(message),
                None => Task::none(),
            };
        }
        if matches!(key, Key::Character(c) if c.eq_ignore_ascii_case("l")) {
            let on = !self.slideshow_prefs.loop_show;
            let task = self.update(Message::SlideshowLoop(on));
            self.say(format!("Slideshow loop {}", if on { "on" } else { "off" }));
            return task;
        }
        let Key::Named(named) = key else {
            return Task::none();
        };
        if *named == Named::Escape {
            self.slideshow = None;
            return Task::none();
        }
        if let Some(run) = self.slideshow.as_mut() {
            match named {
                Named::Space => {
                    run.show.toggle_pause();
                    // No frames came while settled, so the gap is not play time.
                    run.last_frame = Instant::now();
                }
                Named::ArrowLeft => run.show.step(false),
                Named::ArrowRight => run.show.step(true),
                Named::ArrowUp => run.show.change_dwell(true),
                Named::ArrowDown => run.show.change_dwell(false),
                _ => {}
            }
        }
        self.slideshow_pump();
        Task::none()
    }

    /// The chromeless layer: the slide over the one it fades from.
    pub(super) fn slideshow_layer<'a>(&'a self, run: &'a SlideRun) -> Element<'a, Message> {
        let picture = |t: &Thumb, opacity: f32| -> Element<'a, Message> {
            image(t.handle.clone())
                .width(Length::Fill)
                .height(Length::Fill)
                .content_fit(ContentFit::Contain)
                .opacity(opacity)
                .into()
        };
        let mut layers = stack![space().width(Length::Fill).height(Length::Fill)];
        if let Some(t) = run.show.previous() {
            layers = layers.push(picture(t, 1.0));
        }
        match run.show.showing() {
            Some(t) => layers = layers.push(picture(t, run.show.opacity())),
            None => {
                let say = text("Loading the slideshow").color(theme::tokens().stage_text);
                layers = layers.push(container(say).center(Length::Fill));
            }
        }
        opaque(mouse_area(
            container(layers)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(theme::fill(theme::tokens().stage)),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A show of `len` slides with its first slide landed.
    fn started(len: usize) -> Slideshow<usize> {
        let mut s = Slideshow::new(len, 0);
        assert_eq!(s.request(), Some(0));
        s.deliver(0, Ok(0));
        s
    }

    #[test]
    fn a_slide_still_loading_is_waited_for_and_then_gives_up() {
        let mut s = started(3);
        assert_eq!(s.request(), Some(1));
        s.tick(DWELL_DEFAULT);
        assert_eq!(s.at(), 0, "the next slide has not loaded");
        s.tick(LOAD_PATIENCE);
        assert_eq!(s.take_failures().len(), 1, "it counted as failed");
        assert_eq!(s.request(), Some(2), "the show moved on");
        s.deliver(1, Ok(1));
        assert_eq!(s.at(), 0, "a late result for a skipped slide is dropped");
        s.deliver(2, Ok(2));
        s.tick(Duration::ZERO);
        assert_eq!(s.at(), 2);
    }

    #[test]
    fn at_most_one_load_runs() {
        let mut s = started(3);
        assert_eq!(s.request(), Some(1));
        assert_eq!(s.request(), None);
        s.step(false);
        assert_eq!(s.request(), None, "the running load finishes first");
        s.deliver(1, Ok(1));
        assert_eq!(s.request(), Some(2), "the step's slide, wrapped");
        s.deliver(2, Ok(2));
        assert_eq!(s.at(), 2);
    }

    #[test]
    fn a_show_of_one_never_changes_or_reloads() {
        let mut s = started(1);
        assert_eq!(s.request(), None);
        s.tick(DWELL_DEFAULT);
        assert_eq!((s.at(), s.request()), (0, None));
        assert!(!s.exhausted());
    }

    /// Load whatever the show asks for until it asks for nothing.
    fn load_all(s: &mut Slideshow<usize>) {
        while let Some(p) = s.request() {
            s.deliver(p, Ok(p));
        }
    }

    /// Land on slide `n` of a show of `len`, stepping forward.
    fn at_slide(len: usize, n: usize, looping: bool) -> Slideshow<usize> {
        let mut s = started(len);
        s.set_loop(looping);
        for _ in 0..n {
            load_all(&mut s);
            s.step(true);
            load_all(&mut s);
        }
        assert_eq!(s.at(), n);
        s
    }

    /// E16: with Loop on, the next slide after the last is the first, by the
    /// dwell and by the step key, and a step back from the first goes to the
    /// last. (Today's behaviour, kept as the default.)
    #[test]
    fn loop_on_wraps_from_the_last_slide_to_the_first() {
        assert!(started(3).looping(), "looping is the default");
        let mut s = at_slide(3, 2, true);
        load_all(&mut s);
        s.tick(DWELL_DEFAULT);
        assert_eq!(s.at(), 0, "the dwell wrapped");
        assert!(!s.ended());
        let mut s = at_slide(3, 2, true);
        load_all(&mut s);
        s.step(true);
        load_all(&mut s);
        assert_eq!(s.at(), 0, "the step key wrapped");
        let mut s = at_slide(3, 0, true);
        s.step(false);
        load_all(&mut s);
        assert_eq!(s.at(), 2, "a step back wrapped");
    }

    /// E16: with Loop off, the dwell on the last slide ends the show, and a
    /// step key stops at either end.
    #[test]
    fn loop_off_ends_at_the_last_slide_and_steps_stop_at_the_ends() {
        let mut s = at_slide(3, 2, false);
        load_all(&mut s);
        assert_eq!(s.request(), None, "nothing is fetched past the end");
        s.step(true);
        load_all(&mut s);
        assert_eq!(s.at(), 2, "a step forward stays on the last slide");
        assert!(!s.ended());
        s.tick(DWELL_DEFAULT - Duration::from_millis(1));
        assert!(!s.ended(), "the last slide still has its dwell");
        s.tick(Duration::from_millis(1));
        assert!(s.ended(), "the dwell ended the show");
        assert_eq!(s.at(), 2);

        let mut s = at_slide(3, 0, false);
        s.step(false);
        load_all(&mut s);
        assert_eq!(s.at(), 0, "a step back stays on the first slide");
        s.tick(DWELL_DEFAULT);
        load_all(&mut s);
        assert_eq!(
            s.at(),
            1,
            "the show still moves forward after a refused step"
        );
        assert!(!s.ended());
    }

    /// E16: turning Loop on at the end of a running show gives it a slide to
    /// go to, and turning it off drops the wrap.
    #[test]
    fn changing_loop_in_a_running_show_re_aims() {
        let mut s = at_slide(3, 2, false);
        s.set_loop(true);
        load_all(&mut s);
        s.tick(DWELL_DEFAULT);
        assert_eq!(s.at(), 0);
        let mut s = at_slide(3, 2, true);
        load_all(&mut s);
        s.set_loop(false);
        assert_eq!(s.request(), None, "the wrap target is gone");
        s.tick(DWELL_DEFAULT);
        assert!(s.ended());
    }

    #[test]
    fn every_slide_failing_exhausts_the_show() {
        let mut s = Slideshow::<usize>::new(2, 0);
        s.request();
        s.deliver(0, Err("no".into()));
        assert!(!s.exhausted());
        assert_eq!(s.request(), Some(1));
        s.deliver(1, Err("no".into()));
        assert!(s.exhausted());
        assert_eq!(s.take_failures().len(), 2);
    }
}
