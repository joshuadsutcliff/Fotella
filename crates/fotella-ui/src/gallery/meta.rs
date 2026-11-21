//! The library's stars, captions, keywords and hidden state: read and saved
//! through [`MetadataStore`], one field per save, and the star and hidden
//! filter that narrows the grid through the same `shown` subset a search
//! does, so folder grouping holds.

use iced::Task;

use super::{file_name, Gallery, Message};
use crate::metadata::{MetaField, MetaFilter, PhotoMeta};

impl Gallery {
    /// Photo `i`'s metadata, read from the store if it is not held yet. A
    /// failed read is stated on the status line and reads as the default.
    pub(super) fn ensure_meta(&mut self, i: usize) -> PhotoMeta {
        if let Some(m) = &self.meta[i] {
            return m.clone();
        }
        match self.config.metadata.load(&self.config.entries[i].path) {
            Ok(m) => {
                self.meta[i] = Some(m.clone());
                m
            }
            Err(e) => {
                let name = file_name(&self.config.entries[i].path);
                self.set_status(format!("Could not read the metadata of {name}: {e}"));
                PhotoMeta::default()
            }
        }
    }

    /// Photo `i`'s held metadata, without reading the store.
    pub(super) fn meta_held(&self, i: usize) -> Option<&PhotoMeta> {
        self.meta.get(i).and_then(Option::as_ref)
    }

    /// Put `s` on the status line the user sees: the Edit screen's while it
    /// is open, the library's otherwise.
    pub(super) fn set_status(&mut self, s: String) {
        match self.lightbox.as_mut() {
            Some(lb) => lb.status = s,
            None => self.status = s,
        }
    }

    /// Save `meta`'s `field` for photo `i`. On success the held value is
    /// `meta`; on failure the reason goes on the status line and the held
    /// value is read back from the store, so nothing unsaved is shown.
    pub(super) fn save_meta(&mut self, i: usize, field: MetaField, meta: PhotoMeta) -> bool {
        let path = self.config.entries[i].path.clone();
        match self.config.metadata.save(&path, field, &meta) {
            Ok(()) => {
                self.meta[i] = Some(meta);
                // A caption or keyword can change what the search finds.
                if matches!(field, MetaField::Caption | MetaField::Keywords) {
                    self.requery();
                }
                self.refresh_conflicts();
                true
            }
            Err(e) => {
                let name = file_name(&path);
                self.meta[i] = self.config.metadata.load(&path).ok();
                self.set_status(format!(
                    "Could not save the {} of {name}: {e}",
                    field.name()
                ));
                false
            }
        }
    }

    /// The photos a star or hidden change applies to: the open photo on the
    /// Edit screen, the selection in the library.
    fn meta_targets(&self) -> Vec<usize> {
        match &self.lightbox {
            Some(lb) => vec![lb.index],
            None => self.selected_set(),
        }
    }

    /// Whether the star control reads as on: every target is starred.
    pub(super) fn star_on(&self) -> bool {
        let t = self.meta_targets();
        !t.is_empty() && t.iter().all(|&i| self.meta_held(i).is_some_and(|m| m.star))
    }

    /// Whether every target is hidden, so the hide control reads Unhide.
    pub(super) fn hidden_on(&self) -> bool {
        let t = self.meta_targets();
        !t.is_empty()
            && t.iter()
                .all(|&i| self.meta_held(i).is_some_and(|m| m.hidden))
    }

    /// Set one boolean field on every target: off if every target has it
    /// on, on otherwise. Each photo is one save; then the filter is asked
    /// again.
    fn toggle_flag(&mut self, field: MetaField) -> Task<Message> {
        let targets = self.meta_targets();
        if targets.is_empty() {
            return Task::none();
        }
        let metas: Vec<PhotoMeta> = targets.iter().map(|&i| self.ensure_meta(i)).collect();
        let get = |m: &PhotoMeta| match field {
            MetaField::Hidden => m.hidden,
            _ => m.star,
        };
        let to = !metas.iter().all(get);
        let mut saved = 0;
        for (&i, mut m) in targets.iter().zip(metas) {
            match field {
                MetaField::Hidden => m.hidden = to,
                _ => m.star = to,
            }
            if self.save_meta(i, field, m) {
                saved += 1;
            }
        }
        if saved == targets.len() {
            let what = match (field, to) {
                (MetaField::Hidden, true) => "Hid",
                (MetaField::Hidden, false) => "Unhid",
                (_, true) => "Starred",
                (_, false) => "Unstarred",
            };
            self.set_status(format!("{what} {}", super::photos(saved)));
        }
        self.apply_meta_filter()
    }

    pub(super) fn toggle_star(&mut self) -> Task<Message> {
        self.toggle_flag(MetaField::Star)
    }

    pub(super) fn toggle_hidden(&mut self) -> Task<Message> {
        self.toggle_flag(MetaField::Hidden)
    }

    /// Per photo, whether `filter` admits it: from the store's index when it
    /// has one, else from the held metadata, unread photos as the default.
    fn admitted_by(&self, filter: MetaFilter) -> Result<Vec<bool>, String> {
        let entries = &self.config.entries;
        match self.config.metadata.matching(filter)? {
            Some(paths) => {
                let set: std::collections::HashSet<_> = paths.into_iter().collect();
                Ok(entries.iter().map(|e| set.contains(&e.path)).collect())
            }
            None => Ok((0..entries.len())
                .map(|i| match self.meta_held(i) {
                    Some(m) => filter.admits(m),
                    None => filter.admits(&PhotoMeta::default()),
                })
                .collect()),
        }
    }

    /// Ask the store which photos the filter admits and narrow the grid to
    /// them. On an error the reason goes on the status line and the grid
    /// keeps its last view.
    pub(super) fn apply_meta_filter(&mut self) -> Task<Message> {
        match self.admitted_by(self.meta_filter) {
            Ok(a) => {
                self.admitted = a;
                self.filter_changed()
            }
            Err(e) => {
                self.set_status(format!("Could not filter the library: {e}"));
                Task::none()
            }
        }
    }

    /// Ask the store for its exact-duplicate groups and hold their union.
    /// No index, or an error, leaves the chip disabled; an error also goes
    /// on the status line.
    pub(super) fn load_duplicates(&mut self) {
        self.dupes = match self.config.metadata.duplicates() {
            Ok(groups) => groups.map(|g| g.into_iter().flatten().collect()),
            Err(e) => {
                self.set_status(format!("Could not find the duplicates: {e}"));
                None
            }
        };
        if self.dupes.is_none() {
            self.dupes_only = false;
        }
    }

    /// The duplicate chip. Turning it on asks the store afresh, so a photo
    /// copied since launch counts. It writes nothing.
    pub(super) fn duplicates_only(&mut self, on: bool) -> Task<Message> {
        if on {
            self.load_duplicates();
        }
        self.dupes_only = on && self.dupes.is_some();
        self.filter_changed()
    }

    /// Recompute the cached conflict set for all library entries once per
    /// library adoption or metadata change, without running disk I/O inside
    /// `refilter()`.
    pub(super) fn refresh_conflicts(&mut self) {
        let all: Vec<std::path::PathBuf> = self
            .config
            .entries
            .iter()
            .map(|e| e.path.clone())
            .collect();
        match self.config.metadata.conflicts(&all) {
            Ok(c) => {
                self.conflict_paths = c.into_iter().collect();
                self.conflict_error = None;
            }
            Err(e) => {
                self.conflict_paths.clear();
                self.conflict_error = Some(e);
            }
        }
        self.check_conflicts();
    }

    /// Update the status bar's conflict line from the cached conflict set for
    /// the currently shown photos. Pure in-memory lookup; never touches disk.
    pub(super) fn check_conflicts(&mut self) {
        if let Some(e) = &self.conflict_error {
            self.conflict_status = format!("Could not check for conflicts: {e}");
            return;
        }
        let count = self
            .shown
            .iter()
            .filter(|&&i| {
                self.config
                    .entries
                    .get(i)
                    .is_some_and(|e| self.conflict_paths.contains(&e.path))
            })
            .count();
        self.conflict_status = if count == 0 {
            String::new()
        } else {
            format!("{count} in conflict, Fotella values kept")
        };
    }

    /// Edit > Select Starred: select the starred photos the grid shows.
    pub(super) fn select_starred(&mut self) {
        let filter = MetaFilter {
            starred_only: true,
            ..self.meta_filter
        };
        let starred = match self.admitted_by(filter) {
            Ok(a) => a,
            Err(e) => {
                self.set_status(format!("Could not find the starred photos: {e}"));
                return;
            }
        };
        let picked: Vec<usize> = self.shown.iter().copied().filter(|&i| starred[i]).collect();
        match picked.first().copied() {
            Some(first) => {
                self.selection = picked;
                self.selection.sort_unstable();
                self.anchor = Some(first);
                self.focus(first);
            }
            None => {
                (self.selected, self.picked) = (None, None);
                self.selection.clear();
                self.set_status("No starred photos are shown".into());
            }
        }
    }

    /// The Edit screen moved onto photo `i`: save the last photo's changed
    /// caption, then read this one's.
    pub(super) fn meta_enter(&mut self, i: usize) {
        self.meta_leave();
        // Read fresh: another photo's save may have refreshed it, and the
        // field must show what is stored.
        self.meta[i] = None;
        let m = self.ensure_meta(i);
        self.caption_draft = m.caption;
        self.keyword_draft.clear();
        self.meta_open = Some(i);
    }

    /// Leaving the Edit screen's photo: save its caption if the draft changed.
    pub(super) fn meta_leave(&mut self) {
        if self.meta_open.is_some() {
            self.save_caption();
        }
        self.meta_open = None;
        self.keyword_draft.clear();
    }

    /// Save the caption draft for the open photo, when it differs from the
    /// held caption. An empty caption is a cleared one.
    pub(super) fn save_caption(&mut self) {
        let Some(i) = self.meta_open else {
            return;
        };
        let mut m = self.ensure_meta(i);
        if m.caption == self.caption_draft {
            return;
        }
        m.caption = self.caption_draft.clone();
        if !self.save_meta(i, MetaField::Caption, m) {
            self.caption_draft = self
                .meta_held(i)
                .map(|m| m.caption.clone())
                .unwrap_or_default();
        }
    }

    /// Add the Add keyword field's keywords to the open photo: split on
    /// commas, trimmed, empties dropped, and ones already there (in any
    /// case) skipped. One save.
    pub(super) fn add_keywords(&mut self) {
        let Some(i) = self.meta_open else {
            return;
        };
        let mut m = self.ensure_meta(i);
        let before = m.keywords.len();
        for k in self.keyword_draft.split(',').map(str::trim) {
            if !k.is_empty()
                && !m
                    .keywords
                    .iter()
                    .any(|h| h.to_lowercase() == k.to_lowercase())
            {
                m.keywords.push(k.to_owned());
            }
        }
        if m.keywords.len() == before {
            self.keyword_draft.clear();
            return;
        }
        if self.save_meta(i, MetaField::Keywords, m) {
            self.keyword_draft.clear();
        }
    }

    /// Remove the open photo's keyword at `k`. One save.
    pub(super) fn remove_keyword(&mut self, k: usize) {
        let Some(i) = self.meta_open else {
            return;
        };
        let mut m = self.ensure_meta(i);
        if k >= m.keywords.len() {
            return;
        }
        m.keywords.remove(k);
        self.save_meta(i, MetaField::Keywords, m);
    }

    /// The open photo's keywords, as held.
    pub(super) fn open_keywords(&self) -> &[String] {
        self.meta_open
            .and_then(|i| self.meta_held(i))
            .map_or(&[], |m| m.keywords.as_slice())
    }

    /// The `caption=` script step: save `caption` for the open photo through
    /// the store, as the Edit screen's caption field does, and print what the
    /// store holds afterwards.
    pub(super) fn script_caption(&mut self, caption: String) -> Task<Message> {
        let Some(i) = self.lightbox.as_ref().map(|lb| lb.index) else {
            return self.script_idle();
        };
        let mut m = self.ensure_meta(i);
        m.caption = caption;
        let saved = self.save_meta(i, MetaField::Caption, m);
        let held = self.meta_held(i).map(|m| m.caption.clone());
        if saved {
            self.caption_draft = held.clone().unwrap_or_default();
        }
        println!(
            "EDIT caption saved={saved} photo={} caption={:?}",
            self.config.entries[i].caption,
            held.unwrap_or_default()
        );
        self.script_idle()
    }

    /// The `keywords=` script step: replace the open photo's keywords through
    /// the store (one save), and print what the store holds afterwards.
    pub(super) fn script_keywords(&mut self, keywords: Vec<String>) -> Task<Message> {
        let Some(i) = self.lightbox.as_ref().map(|lb| lb.index) else {
            return self.script_idle();
        };
        let mut m = self.ensure_meta(i);
        m.keywords = keywords;
        let saved = self.save_meta(i, MetaField::Keywords, m);
        println!(
            "EDIT keywords saved={saved} photo={} keywords={:?}",
            self.config.entries[i].caption,
            self.meta_held(i)
                .map(|m| m.keywords.clone())
                .unwrap_or_default()
        );
        self.script_idle()
    }
}
