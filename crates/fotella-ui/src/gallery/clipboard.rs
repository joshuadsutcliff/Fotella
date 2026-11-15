//! Edit > Cut, Copy, Paste and Invert Selection. The clipboard is fotella's
//! own, held by the gallery: it is NOT the operating system's clipboard, so
//! nothing is placed on or read from the system pasteboard. Paste hands each
//! photo to the metadata store, which does every file and metadata write; the
//! gallery only regroups its grid to match the paths the store returns.

use std::path::{Path, PathBuf};

use iced::Task;

use super::{file_name, photos, Entry, Gallery, Message, Slot};

/// Whether Paste moves the photos or copies them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClipMode {
    Cut,
    Copy,
}

/// The in-app clipboard: photo paths captured by Cut or Copy. Not the OS
/// clipboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Clipboard {
    pub mode: ClipMode,
    pub photos: Vec<PathBuf>,
}

impl Gallery {
    /// Edit > Invert Selection: every shown photo not selected now. Focus and
    /// the anchor land on the first of them in display order; with none,
    /// nothing is selected.
    pub(super) fn invert_selection(&mut self) -> Task<Message> {
        if self.lightbox.is_some() {
            return Task::none();
        }
        let had = self.selected_set();
        let picked: Vec<usize> = self
            .shown
            .iter()
            .copied()
            .filter(|i| had.binary_search(i).is_err())
            .collect();
        match picked.first().copied() {
            Some(first) => {
                self.selection = picked;
                self.selection.sort_unstable();
                self.anchor = Some(first);
                self.focus(first);
                self.read_facts(first)
            }
            None => {
                (self.selected, self.picked) = (None, None);
                self.selection.clear();
                self.anchor = None;
                Task::none()
            }
        }
    }

    /// Edit > Cut or Copy: hold the targets' paths. Nothing leaves the grid
    /// until Paste.
    pub(super) fn clip(&mut self, mode: ClipMode) {
        if self.lightbox.is_some() {
            return;
        }
        let targets = self.targets();
        if targets.is_empty() {
            return;
        }
        let verb = match mode {
            ClipMode::Cut => "cut",
            ClipMode::Copy => "copied",
        };
        self.status = format!("{} {verb}", photos(targets.len()));
        self.clipboard = Some(Clipboard {
            mode,
            photos: self.paths_of(&targets),
        });
    }

    /// Edit > Paste: move or copy each clipboard photo, in order, into the
    /// focused photo's folder through the store. The first refusal stops the
    /// paste and is stated with how many went before it; those stay done.
    pub(super) fn paste(&mut self) -> Task<Message> {
        if self.lightbox.is_some() {
            return Task::none();
        }
        let Some(dest) = self
            .selected
            .and_then(|i| self.config.entries[i].path.parent().map(Path::to_path_buf))
        else {
            return Task::none();
        };
        let Some(clip) = self.clipboard.clone() else {
            return Task::none();
        };
        let dest_folder = self.folders.iter().position(|f| f.path == dest);
        let store = self.config.metadata.clone();
        let (verb, total) = match clip.mode {
            ClipMode::Cut => ("Moved", clip.photos.len()),
            ClipMode::Copy => ("Copied", clip.photos.len()),
        };
        let mut done = 0;
        let mut failure = None;
        let mut copied = false;
        for path in &clip.photos {
            let r = match clip.mode {
                ClipMode::Cut => store.move_photo(path, &dest),
                ClipMode::Copy => store.copy_photo(path, &dest),
            };
            match r {
                Ok(at) => {
                    done += 1;
                    let source = self.entry_at(path);
                    match clip.mode {
                        ClipMode::Cut => {
                            // WI-25: a move after a batch ends its revert offer.
                            self.last_batch = None;
                            if let Some(i) = source {
                                self.moved(i, at, dest_folder);
                            }
                        }
                        ClipMode::Copy => {
                            if let Some(f) = dest_folder {
                                self.add_copy(source, at, f);
                                copied = true;
                            }
                        }
                    }
                }
                Err(e) => {
                    failure = Some(format!("{}: {e}", file_name(path)));
                    break;
                }
            }
        }
        if clip.mode == ClipMode::Cut {
            self.clipboard = None;
        }
        let name = dest.file_name().map_or_else(
            || dest.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        self.status = match failure {
            None => format!("{verb} {} to {name}", photos(done)),
            Some(why) => format!("{verb} {done} of {total}; {why}"),
        };
        let task = if copied {
            self.apply_meta_filter()
        } else {
            Task::none()
        };
        self.refilter();
        self.request_visible();
        task
    }

    /// The library entry showing `path` now, if one does.
    fn entry_at(&self, path: &Path) -> Option<usize> {
        (0..self.config.entries.len())
            .find(|&i| !self.trashed[i] && self.config.entries[i].path == path)
    }

    /// Entry `i` was moved to `at`. It keeps its index, so its held
    /// metadata, thumbnail and marks follow it; it joins folder `dest` last,
    /// or, with that folder not in the gallery, leaves the grid as a deleted
    /// photo does.
    pub(super) fn moved(&mut self, i: usize, at: PathBuf, dest: Option<usize>) {
        // The loader decodes from the new path from now on.
        self.pipeline.set_path(i, at.clone());
        let old = std::mem::replace(&mut self.config.entries[i].path, at.clone());
        self.date.rekey(&old, &at);
        if self.facts.as_ref().is_some_and(|(f, _)| *f == i) {
            self.facts = None;
        }
        match dest {
            Some(f) => {
                self.folder_of[i] = f;
                self.regroup(i);
            }
            None => {
                self.trashed[i] = true;
                self.held.retain(|&h| h != i);
            }
        }
    }

    /// A copy landed at `at` in folder `f`: a new entry, last in that folder,
    /// its metadata read from the store. It shows the source's thumbnail
    /// when that is ready, since the file is the same.
    fn add_copy(&mut self, source: Option<usize>, at: PathBuf, f: usize) {
        let i = self.config.entries.len();
        let caption = source.map_or_else(String::new, |s| self.config.entries[s].caption.clone());
        let meta = self.config.metadata.load(&at).ok();
        // The copy carries the source's capture date (WI-24).
        if let Some(day) =
            source.and_then(|s| self.date.days.get(&self.config.entries[s].path).copied())
        {
            self.date.days.insert(at.clone(), day);
        }
        self.pipeline.set_path(i, at.clone());
        self.config.entries.push(Entry { path: at, caption });
        let slot = match source.map(|s| &self.slots[s]) {
            Some(Slot::Ready(t)) => {
                self.ready += 1;
                Slot::Ready(t.clone())
            }
            _ => Slot::Empty,
        };
        self.slots.push(slot);
        self.strip.push(false);
        self.trashed.push(false);
        self.turns.push(source.map_or(0, |s| self.turns[s]));
        self.turns_known
            .push(source.is_some_and(|s| self.turns_known[s]));
        self.meta.push(meta);
        self.admitted.push(true);
        self.folder_of.push(f);
        self.rank.push(i);
        self.regroup(i);
    }

    /// Rebuild the display ranks folder by folder, keeping each folder's
    /// order, with entry `last` placed last in its folder.
    fn regroup(&mut self, last: usize) {
        let mut order: Vec<usize> = (0..self.rank.len()).collect();
        let (folder_of, rank) = (&self.folder_of, &self.rank);
        order.sort_by_key(|&i| (folder_of[i], i == last, rank[i]));
        for (k, i) in order.into_iter().enumerate() {
            self.rank[i] = k;
        }
    }

    /// How many entries folder `f` holds, deleted ones included, as its
    /// `range` gave before photos could move between folders.
    pub(super) fn folder_size(&self, f: usize) -> usize {
        self.folder_of.iter().filter(|&&g| g == f).count()
    }

    /// How many library photos folder `f` holds.
    pub(super) fn folder_library_count(&self, f: usize) -> usize {
        (0..self.folder_of.len())
            .filter(|&i| self.folder_of[i] == f && !self.trashed[i])
            .count()
    }
}
