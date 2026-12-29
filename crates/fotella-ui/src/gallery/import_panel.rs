//! The Guided Import panel's per-photo half (WI-16 points 2, 3 and 5): the
//! source's photos as thumbnails with checkboxes grouped by shoot, the
//! destination chooser with its dated pattern and a preview of the first
//! resolved path, and the confirmation that guards erase after a finished
//! import.
//!
//! The copy, the duplicate lookup and the erase itself are the library's,
//! behind [`super::LibrarySurface`]. A library that cannot import a chosen
//! set keeps the whole-folder Import and the panel says why the selection
//! is off.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use bytes::Bytes;
use iced::futures::channel::mpsc;
use iced::widget::image::Handle;
use iced::widget::{button, checkbox, column, container, image, row, text, text_input};
use iced::{Alignment, Element, Length, Task};

use super::civil::CivilDate;
use super::import_plan::{import_destination, ImportPick, DEFAULT_IMPORT_PATTERN};
use super::{Gallery, ImportRequest, Message};
use crate::loader::Decoded;
use crate::theme;

/// The thumbnails' longer edge, in pixels, as decoded.
const THUMB_EDGE: u32 = 160;

/// Why the selection and destination are off in a library without them.
pub(super) const PHOTO_IMPORT_OFF: &str =
    "Choosing photos and a destination needs the WI-16 import backend in this build. Import All copies every photo into Imported Photos";

/// What the Guided Import panel's per-photo half does.
#[derive(Debug, Clone)]
pub(crate) enum ImportMsg {
    /// Open the photo list of one source folder.
    Open(PathBuf),
    /// Back to the source list.
    Back,
    Toggle(usize),
    All,
    None,
    /// The "Erase the card after import" checkbox.
    Erase(bool),
    Pattern(String),
    Destination(String),
    /// The Choose... button beside the destination.
    PickDestination,
    /// Import the checked photos.
    Run,
    /// One thumbnail decoded.
    Thumb(PathBuf, Arc<Result<Decoded, String>>),
    /// Ask before erasing a finished shoot's verified sources.
    EraseAsk(String),
    EraseCancel,
}

/// One source folder open in the panel.
pub(super) struct ImportSource {
    pub folder: PathBuf,
    pub pick: ImportPick,
    pub erase: bool,
    pub thumbs: HashMap<PathBuf, Handle>,
    /// Decoded RGBA byte size per cached thumbnail path, budgeted against the
    /// governor's thumbnail share with LRU eviction.
    pub thumb_bytes: HashMap<PathBuf, u64>,
    pub thumb_order: VecDeque<PathBuf>,
    pub thumb_total_bytes: u64,
    /// Set when the panel leaves this source, so the decode thread stops.
    stop: Arc<AtomicBool>,
}

impl ImportSource {
    /// Insert a decoded thumbnail while keeping total decoded bytes within `budget_bytes`.
    pub(super) fn insert_thumb_capped(
        &mut self,
        path: PathBuf,
        handle: Handle,
        bytes: u64,
        budget_bytes: u64,
    ) {
        if let Some(prev) = self.thumb_bytes.remove(&path) {
            self.thumb_total_bytes = self.thumb_total_bytes.saturating_sub(prev);
            if let Some(pos) = self.thumb_order.iter().position(|p| p == &path) {
                self.thumb_order.remove(pos);
            }
        }
        let target = (budget_bytes * 9) / 10;
        while self.thumb_total_bytes.saturating_add(bytes) > budget_bytes {
            let Some(oldest) = self.thumb_order.pop_front() else {
                break;
            };
            self.thumbs.remove(&oldest);
            if let Some(old_bytes) = self.thumb_bytes.remove(&oldest) {
                self.thumb_total_bytes = self.thumb_total_bytes.saturating_sub(old_bytes);
            }
            if self.thumb_total_bytes <= target
                && self.thumb_total_bytes.saturating_add(bytes) <= budget_bytes
            {
                break;
            }
        }
        if bytes <= budget_bytes {
            self.thumbs.insert(path.clone(), handle);
            self.thumb_bytes.insert(path.clone(), bytes);
            self.thumb_order.push_back(path);
            self.thumb_total_bytes = self.thumb_total_bytes.saturating_add(bytes);
        }
    }
}

impl Drop for ImportSource {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// The panel's state across opens. The destination and pattern start from
/// the remembered session values.
#[derive(Default)]
pub(super) struct ImportState {
    pub source: Option<ImportSource>,
    pub destination: String,
    pub pattern: String,
    /// The shoot whose erase waits for the user's confirmation.
    pub erase_ask: Option<String>,
    /// The destination and pattern of the last import, or of the session
    /// that restored them. Only these are saved at exit, so a value typed
    /// and never used is not remembered.
    pub remembered: (Option<PathBuf>, Option<String>),
}

impl ImportState {
    /// The panel's state from the remembered session values, or the
    /// defaults: the first library root and `{YYYY}/{YYYY-MM-DD}`.
    pub fn restored(destination: Option<&Path>, pattern: Option<&str>) -> ImportState {
        ImportState {
            source: None,
            destination: destination
                .map(|d| d.display().to_string())
                .unwrap_or_default(),
            pattern: pattern.unwrap_or(DEFAULT_IMPORT_PATTERN).to_owned(),
            erase_ask: None,
            remembered: (
                destination.map(Path::to_path_buf),
                pattern.map(str::to_owned),
            ),
        }
    }

    /// Where the first checked photo would land, or why there is no answer.
    /// The library resolves every photo with the same function.
    pub fn preview(&self, today: CivilDate) -> Result<PathBuf, String> {
        let dest = self.destination.trim();
        if dest.is_empty() {
            return Err("Choose a destination folder".into());
        }
        let date = self
            .source
            .as_ref()
            .and_then(|s| s.pick.first_checked_date())
            .unwrap_or(today);
        import_destination(Path::new(dest), &self.pattern, date)
    }
}

impl Gallery {
    /// Handle one message of the panel's per-photo half.
    pub(super) fn import_update(&mut self, msg: ImportMsg) -> Task<Message> {
        match msg {
            ImportMsg::Open(folder) => {
                let Some(surface) = self.config.library.clone() else {
                    return Task::none();
                };
                if self.import.destination.trim().is_empty() {
                    if let Some(root) = self.library_snapshot.as_ref().and_then(|s| s.roots.first())
                    {
                        self.import.destination = root.path.display().to_string();
                    }
                }
                match surface.import_candidates(&folder) {
                    Ok(candidates) => {
                        let paths: Vec<PathBuf> =
                            candidates.iter().map(|c| c.path.clone()).collect();
                        let stop = Arc::new(AtomicBool::new(false));
                        self.import.source = Some(ImportSource {
                            folder,
                            pick: ImportPick::new(candidates),
                            erase: false,
                            thumbs: HashMap::new(),
                            thumb_bytes: HashMap::new(),
                            thumb_order: VecDeque::new(),
                            thumb_total_bytes: 0,
                            stop: stop.clone(),
                        });
                        return self.import_thumbs(paths, stop);
                    }
                    Err(error) => self.say(error),
                }
                Task::none()
            }
            ImportMsg::Back => {
                self.import.source = None;
                Task::none()
            }
            ImportMsg::Toggle(i) => {
                if let Some(s) = &mut self.import.source {
                    s.pick.toggle(i);
                }
                Task::none()
            }
            ImportMsg::All => {
                if let Some(s) = &mut self.import.source {
                    s.pick.select_all();
                }
                Task::none()
            }
            ImportMsg::None => {
                if let Some(s) = &mut self.import.source {
                    s.pick.select_none();
                }
                Task::none()
            }
            ImportMsg::Erase(on) => {
                if let Some(s) = &mut self.import.source {
                    s.erase = on;
                }
                Task::none()
            }
            ImportMsg::Pattern(p) => {
                self.import.pattern = p;
                Task::none()
            }
            ImportMsg::Destination(d) => {
                self.import.destination = d;
                Task::none()
            }
            ImportMsg::PickDestination => {
                if let Some(surface) = self.config.library.clone() {
                    match surface.pick_import_destination() {
                        Ok(Some(d)) => self.import.destination = d.display().to_string(),
                        Ok(None) => {}
                        Err(error) => self.say(error),
                    }
                }
                Task::none()
            }
            ImportMsg::Run => self.import_run(),
            ImportMsg::Thumb(path, decoded) => {
                let budget = self.import_thumb_budget_bytes();
                if let (Some(s), Ok(d)) = (&mut self.import.source, decoded.as_ref()) {
                    let bytes = u64::from(d.width)
                        .saturating_mul(u64::from(d.height))
                        .saturating_mul(4);
                    let handle = Handle::from_rgba(d.width, d.height, Bytes::from(d.rgba.clone()));
                    s.insert_thumb_capped(path, handle, bytes, budget);
                }
                Task::none()
            }
            ImportMsg::EraseAsk(shoot) => {
                self.import.erase_ask = Some(shoot);
                Task::none()
            }
            ImportMsg::EraseCancel => {
                self.import.erase_ask = None;
                Task::none()
            }
        }
    }

    /// Decode the source's thumbnails one by one off the window's thread,
    /// through the same loader the grid uses (embedded previews for RAW).
    fn import_thumbs(&self, paths: Vec<PathBuf>, stop: Arc<AtomicBool>) -> Task<Message> {
        if paths.is_empty() {
            return Task::none();
        }
        let loader = self.config.loader.clone();
        let (tx, rx) = mpsc::unbounded();
        std::thread::spawn(move || {
            for path in paths {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let decoded = loader.load(&path, THUMB_EDGE);
                if tx.unbounded_send((path, Arc::new(decoded))).is_err() {
                    break;
                }
            }
        });
        Task::run(rx, |(path, decoded)| {
            Message::Import(ImportMsg::Thumb(path, decoded))
        })
    }

    /// Import the checked photos into the destination, then remember the
    /// destination and the pattern for the next import.
    fn import_run(&mut self) -> Task<Message> {
        let Some(surface) = self.config.library.clone() else {
            return Task::none();
        };
        if !surface.supports_photo_import() {
            self.say(PHOTO_IMPORT_OFF.into());
            return Task::none();
        }
        let today = CivilDate::from_system_time(std::time::SystemTime::now());
        if let Err(error) = self.import.preview(today) {
            self.say(error);
            return Task::none();
        }
        let Some(source) = &self.import.source else {
            return Task::none();
        };
        let photos = source.pick.checked_paths();
        if photos.is_empty() {
            self.say("No photos are checked".into());
            return Task::none();
        }
        let request = ImportRequest {
            source: source.folder.clone(),
            photos,
            destination: PathBuf::from(self.import.destination.trim()),
            pattern: self.import.pattern.trim().to_owned(),
            erase: source.erase,
        };
        match surface.import_photos(&request) {
            Ok(()) => {
                self.remember_import_destination(&request);
                self.import.source = None;
            }
            Err(error) => self.say(error),
        }
        self.library_tick()
    }

    /// Save the destination and pattern into the session settings now, not
    /// only at exit, so a crash does not lose the user's choice.
    fn remember_import_destination(&mut self, request: &ImportRequest) {
        self.import.remembered = (
            Some(request.destination.clone()),
            Some(request.pattern.clone()),
        );
        if self.config.smoke || !self.config.edit_script.is_empty() {
            return;
        }
        let Some(path) = &self.config.prefs_path else {
            return;
        };
        let mut session = crate::prefs::load_session(path);
        session.import_destination = Some(request.destination.clone());
        session.import_pattern = Some(request.pattern.clone());
        if let Err(e) = crate::prefs::save_session(path, &session) {
            eprintln!(
                "import: could not remember the destination in {}: {e}",
                path.display()
            );
        }
    }

    /// The open source's photos, checkboxes and destination, for the panel.
    pub(super) fn import_source_view<'a>(
        &'a self,
        source: &'a ImportSource,
        importing: bool,
        supported: bool,
    ) -> iced::widget::Column<'a, Message> {
        let m = self.m();
        let pick = &source.pick;
        let msg = |i: ImportMsg| Message::Import(i);
        let mut content = column![
            text(format!("Photos in {}", source.folder.display())).size(m.text.body),
            row![
                text(format!(
                    "{} of {} checked{}",
                    pick.count(),
                    pick.candidates().len(),
                    match pick.duplicates() {
                        0 => String::new(),
                        n => format!(", {n} already in your library"),
                    }
                ))
                .size(m.text.small)
                .width(Length::Fill),
                button(text("Select All").size(m.text.small))
                    .style(theme::raised)
                    .on_press(msg(ImportMsg::All)),
                button(text("Select None").size(m.text.small))
                    .style(theme::raised)
                    .on_press(msg(ImportMsg::None)),
            ]
            .spacing(m.pad)
            .align_y(Alignment::Center),
        ]
        .spacing(m.pad);
        let edge = (m.icon * 4.0).round();
        for (label, members) in pick.groups() {
            content = content.push(text(label).size(m.text.body));
            let mut cards = row![].spacing(m.pad);
            for i in members {
                let c = &pick.candidates()[i];
                let name = super::file_name(&c.path).to_owned();
                let thumb: Element<'_, Message> = match source.thumbs.get(&c.path) {
                    Some(h) => image(h.clone()).width(edge).height(edge).into(),
                    None => container(text("...").size(m.text.small))
                        .width(edge)
                        .height(edge)
                        .center(edge)
                        .into(),
                };
                let check = checkbox(pick.is_checked(i)).label(if c.duplicate {
                    format!("{name} (in library)")
                } else {
                    name
                });
                let check = if c.duplicate {
                    check
                } else {
                    check.on_toggle(move |_| Message::Import(ImportMsg::Toggle(i)))
                };
                cards = cards.push(
                    column![thumb, check.size(m.text.small).text_size(m.text.small)]
                        .spacing(m.hairline)
                        .width(edge + m.pad * 4.0),
                );
            }
            content = content.push(cards.wrap());
        }
        let today = CivilDate::from_system_time(std::time::SystemTime::now());
        let preview = match self.import.preview(today) {
            Ok(p) => format!("The first photo goes to {}", p.display()),
            Err(why) => why,
        };
        content = content.push(
            row![
                text("Destination").size(m.text.small),
                text_input("Folder", &self.import.destination)
                    .on_input(|d| Message::Import(ImportMsg::Destination(d)))
                    .size(m.text.small)
                    .width(Length::FillPortion(3)),
                button(text("Choose...").size(m.text.small))
                    .style(theme::raised)
                    .on_press(msg(ImportMsg::PickDestination)),
                text("Pattern").size(m.text.small),
                text_input(DEFAULT_IMPORT_PATTERN, &self.import.pattern)
                    .on_input(|p| Message::Import(ImportMsg::Pattern(p)))
                    .size(m.text.small)
                    .width(Length::FillPortion(2)),
            ]
            .spacing(m.pad)
            .align_y(Alignment::Center),
        );
        content = content.push(text(preview).size(m.text.small));
        content = content.push(
            checkbox(source.erase)
                .label("Offer to erase the card after a finished import")
                .on_toggle(|on| Message::Import(ImportMsg::Erase(on)))
                .size(m.text.small)
                .text_size(m.text.small),
        );
        if !supported {
            content = content.push(text(PHOTO_IMPORT_OFF).size(m.text.small));
        }
        let ready =
            supported && !importing && pick.count() > 0 && self.import.preview(today).is_ok();
        content.push(
            row![
                button(text(format!("Import {}", super::photos(pick.count()))).size(m.text.body))
                    .style(theme::raised)
                    .on_press_maybe(ready.then_some(msg(ImportMsg::Run))),
                button(text("Back").size(m.text.body))
                    .style(theme::raised)
                    .on_press(msg(ImportMsg::Back)),
            ]
            .spacing(m.pad),
        )
    }
}
