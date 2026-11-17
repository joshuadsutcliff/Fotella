//! File > Import Picasa Library... (WI-17 point 3).
//!
//! The import reads a Picasa 3 `db3` folder through `fotella-legacy`, matches
//! its photos to library photos by path, and fills only the star, caption and
//! keyword fields Fotella does not hold yet. Picasa albums become Fotella
//! albums: an album with the same title is reused, else one is created. Every
//! write goes through the sidecar store's one write path (WI-08).
//!
//! Each import appends one block to the Picasa-import log in the state
//! directory. The block names every field and membership it wrote and every
//! album it created, so Undo Picasa Import removes exactly that import and
//! nothing else. A field the user changed since is kept. Running the import
//! twice writes nothing the second time and logs no block.
//!
//! The import never opens a `db3` file for write. Face tags are counted and
//! not imported, because People is not in 1.0.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};

use fotella_catalog::{DurableMetadata, HiddenFilter, Query};
use fotella_legacy::library::PicasaLibrary;
use fotella_ui::metadata::{MetadataStore, PicasaImportReport};

use crate::metadata::SidecarMetadata;
use crate::sidecar::{no_fault, read_optional, with_file_lock};

/// The log's file name, beside the index database.
pub const PICASA_IMPORT_LOG: &str = "picasa-import.log";

/// The description an album the import creates carries.
pub const IMPORTED_ALBUM_DESCRIPTION: &str = "Imported from Picasa";

/// Where the Picasa-import log lives: the state directory (WI-41), which is
/// machine-local and follows the `--index` override.
pub fn log_path(state_dir: &Path) -> PathBuf {
    state_dir.join(PICASA_IMPORT_LOG)
}

/// The well-known Picasa 3 `db3` folders that exist on this machine.
pub fn suggested_db3_folders() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        out.push(
            PathBuf::from(local)
                .join("Google")
                .join("Picasa2")
                .join("db3"),
        );
    }
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        out.push(home.join("Library/Application Support/Google/Picasa3/db3"));
    }
    out.retain(|p| p.is_dir());
    out
}

/// One photo's planned writes.
struct Step {
    photo: PathBuf,
    offer: DurableMetadata,
    /// Album titles the photo joins.
    albums: Vec<String>,
}

/// What an import would write, worked out without writing.
struct Plan {
    report: PicasaImportReport,
    steps: Vec<Step>,
    /// Title to existing Fotella token. Titles absent here are created.
    existing: BTreeMap<String, String>,
}

fn canon(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

fn open_library(db3: &Path) -> Result<PicasaLibrary, String> {
    PicasaLibrary::open(db3)
        .map_err(|e| format!("{}: not a readable Picasa database: {e}", db3.display()))
}

fn plan(store: &SidecarMetadata, db3: &Path) -> Result<Plan, String> {
    let library = open_library(db3)?;
    let rows = store.query(&Query {
        hidden: HiddenFilter::Include,
        ..Query::default()
    })?;
    let mut by_path: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    for row in rows {
        let path = PathBuf::from(row.path);
        by_path.insert(canon(&path), path.clone());
        by_path.insert(path.clone(), path);
    }
    let mut existing = BTreeMap::new();
    if let Some(book) = store.album_book() {
        for record in book.records()? {
            existing.entry(record.title).or_insert(record.token);
        }
    }
    let mut report = PicasaImportReport {
        db3: db3.to_path_buf(),
        ..PicasaImportReport::default()
    };
    let mut steps = Vec::new();
    let mut joined: BTreeSet<String> = BTreeSet::new();
    for photo in &library.photos {
        report.face_tags += photo.face_tags;
        let Some(path) = by_path
            .get(&photo.path)
            .or_else(|| by_path.get(&canon(&photo.path)))
        else {
            report.unmatched += 1;
            continue;
        };
        report.matched += 1;
        let have = store.read(path)?;
        let mut offer = DurableMetadata::default();
        if photo.star {
            if have.star.is_none() {
                offer.star = Some(true);
                report.stars += 1;
            } else {
                report.kept += 1;
            }
        }
        if let Some(caption) = &photo.caption {
            if have.caption.is_none() {
                offer.caption = Some(caption.clone());
                report.captions += 1;
            } else {
                report.kept += 1;
            }
        }
        if !photo.keywords.is_empty() {
            if have.keywords.is_none() {
                offer.keywords = Some(photo.keywords.clone());
                report.keywords += 1;
            } else {
                report.kept += 1;
            }
        }
        let mut albums = Vec::new();
        for token in &photo.albums {
            let Some(title) = library.album_title(token) else {
                continue;
            };
            let title = title.trim();
            if title.is_empty() || albums.iter().any(|t| t == title) {
                continue;
            }
            let member = match existing.get(title) {
                Some(fotella) => store.in_album(path, fotella)?,
                None => false,
            };
            if !member {
                albums.push(title.to_owned());
                joined.insert(title.to_owned());
                report.memberships += 1;
            }
        }
        steps.push(Step {
            photo: path.clone(),
            offer,
            albums,
        });
    }
    report.new_albums = joined.iter().filter(|t| !existing.contains_key(*t)).count();
    report.albums = joined.into_iter().collect();
    Ok(Plan {
        report,
        steps,
        existing,
    })
}

/// What an import of `db3` would write into `store`. Writes nothing.
pub fn preview(store: &SidecarMetadata, db3: &Path) -> Result<PicasaImportReport, String> {
    plan(store, db3).map(|p| p.report)
}

/// Escape a log field: `\` `\\`, tab `\t`, newline `\n`, CR `\r`.
fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out
}

fn unesc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// Keywords in one log field, separated by the unit separator.
const KEYWORD_SEP: char = '\u{1f}';

/// The log, appended a line at a time under its lock.
struct LogWriter {
    file: std::fs::File,
}

impl LogWriter {
    fn line(&mut self, fields: &[&str]) -> Result<(), String> {
        let text: Vec<String> = fields.iter().map(|f| esc(f)).collect();
        writeln!(self.file, "{}", text.join("\t")).map_err(|e| format!("Picasa-import log: {e}"))
    }
}

/// Import `db3` into `store`: fill absent fields, add memberships, create
/// missing albums, and log every write in the log at `log`. Returns what
/// was written. A second run over the same database writes nothing and
/// logs nothing.
pub fn apply(
    store: &SidecarMetadata,
    db3: &Path,
    log: &Path,
) -> Result<PicasaImportReport, String> {
    let plan = plan(store, db3)?;
    if plan.report.writes() == 0 {
        return Ok(plan.report);
    }
    if !plan.report.albums.is_empty() && store.album_book().is_none() {
        return Err("albums are not stored in this session; nothing was imported".into());
    }
    if let Some(dir) = log.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("Picasa-import log {}: {e}", log.display()))?;
    }
    with_file_lock(log, |_guard| {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
            .map_err(|e| format!("Picasa-import log {}: {e}", log.display()))?;
        let mut w = LogWriter { file };
        let when = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or_default()
            .to_string();
        w.line(&["begin", &when, &db3.to_string_lossy()])?;
        let mut tokens = plan.existing.clone();
        let mut report = PicasaImportReport {
            db3: plan.report.db3.clone(),
            matched: plan.report.matched,
            unmatched: plan.report.unmatched,
            kept: plan.report.kept,
            face_tags: plan.report.face_tags,
            ..PicasaImportReport::default()
        };
        let mut joined = BTreeSet::new();
        for title in &plan.report.albums {
            if !tokens.contains_key(title) {
                let info = store.create_album(title, IMPORTED_ALBUM_DESCRIPTION)?;
                w.line(&["album", &info.token])?;
                tokens.insert(title.clone(), info.token);
                report.new_albums += 1;
            }
        }
        for step in &plan.steps {
            let photo = step.photo.to_string_lossy();
            let wrote = store.fill_absent(&step.photo, &step.offer)?;
            if let Some(star) = wrote.star {
                w.line(&["star", &photo, if star { "yes" } else { "no" }])?;
                report.stars += 1;
            }
            if let Some(caption) = &wrote.caption {
                w.line(&["caption", &photo, caption])?;
                report.captions += 1;
            }
            if let Some(words) = &wrote.keywords {
                let joined_words = words.join(&KEYWORD_SEP.to_string());
                w.line(&["keywords", &photo, &joined_words])?;
                report.keywords += 1;
            }
            let offered = usize::from(step.offer.star.is_some())
                + usize::from(step.offer.caption.is_some())
                + usize::from(step.offer.keywords.is_some());
            let written = usize::from(wrote.star.is_some())
                + usize::from(wrote.caption.is_some())
                + usize::from(wrote.keywords.is_some());
            report.kept += offered - written;
            for title in &step.albums {
                let token = &tokens[title];
                if store.in_album(&step.photo, token)? {
                    continue;
                }
                store.add_to_album(&step.photo, token)?;
                w.line(&["member", &photo, token])?;
                report.memberships += 1;
                joined.insert(title.clone());
            }
        }
        w.line(&["end"])?;
        w.file
            .sync_all()
            .map_err(|e| format!("Picasa-import log {}: {e}", log.display()))?;
        report.albums = joined.into_iter().collect();
        Ok(report)
    })
}

/// What Undo Picasa Import did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct UndoReport {
    /// Fields and memberships removed.
    pub removed: usize,
    /// Fields kept because they changed after the import.
    pub kept: usize,
    /// Albums the import created that are now removed.
    pub albums_removed: usize,
}

/// Undo the last import in the log at `log`: remove each field it wrote that
/// still holds the written value, each membership it added, and each album it
/// created that is empty again. Then drop its block from the log. `Err` when
/// the log holds no import.
pub fn undo_last(store: &SidecarMetadata, log: &Path) -> Result<UndoReport, String> {
    with_file_lock(log, |guard| {
        let bytes = read_optional(log)?.unwrap_or_default();
        let text = String::from_utf8(bytes).map_err(|_| {
            format!(
                "Picasa-import log {}: not UTF-8; left untouched",
                log.display()
            )
        })?;
        let mut start = None;
        let mut offset = 0;
        for line in text.split_inclusive('\n') {
            if line.starts_with("begin\t") {
                start = Some(offset);
            }
            offset += line.len();
        }
        let Some(start) = start else {
            return Err("No Picasa import to undo".to_string());
        };
        let mut report = UndoReport::default();
        let mut created = Vec::new();
        let mut members = Vec::new();
        let mut fields: BTreeMap<PathBuf, DurableMetadata> = BTreeMap::new();
        for line in text[start..].lines() {
            let parts: Vec<String> = line.split('\t').map(unesc).collect();
            match parts.as_slice() {
                [kind, token] if kind == "album" => created.push(token.clone()),
                [kind, photo, token] if kind == "member" => {
                    members.push((PathBuf::from(photo), token.clone()))
                }
                [kind, photo, value] if kind == "star" => {
                    fields.entry(PathBuf::from(photo)).or_default().star = Some(value == "yes")
                }
                [kind, photo, value] if kind == "caption" => {
                    fields.entry(PathBuf::from(photo)).or_default().caption = Some(value.clone())
                }
                [kind, photo, value] if kind == "keywords" => {
                    fields.entry(PathBuf::from(photo)).or_default().keywords =
                        Some(value.split(KEYWORD_SEP).map(str::to_owned).collect())
                }
                _ => {}
            }
        }
        for (photo, token) in &members {
            if store.in_album(photo, token)? {
                store.remove_from_album(photo, token)?;
                report.removed += 1;
            }
        }
        for (photo, wrote) in &fields {
            let n = usize::from(wrote.star.is_some())
                + usize::from(wrote.caption.is_some())
                + usize::from(wrote.keywords.is_some());
            let removed = store.clear_if_unchanged(photo, wrote)?;
            report.removed += removed;
            report.kept += n - removed;
        }
        if !created.is_empty() {
            let counts: BTreeMap<String, usize> = store
                .albums()?
                .into_iter()
                .map(|a| (a.token, a.members))
                .collect();
            if let Some(book) = store.album_book() {
                for token in &created {
                    if counts.get(token).copied().unwrap_or(0) == 0 && book.remove(token)? {
                        report.albums_removed += 1;
                    }
                }
            }
        }
        guard.commit(&text[..start], &no_fault)?;
        Ok(report)
    })
}

/// Whether the log at `log` holds an import Undo can remove.
pub fn has_import(log: &Path) -> bool {
    read_optional(log)
        .ok()
        .flatten()
        .is_some_and(|b| b.split(|&c| c == b'\n').any(|l| l.starts_with(b"begin\t")))
}
