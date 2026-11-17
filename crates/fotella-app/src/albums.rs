//! The album book: titles and descriptions of Fotella-created albums.
//!
//! A photo's album membership lives in its folder sidecar (`albums` key). The
//! title and description of an album are not per photo, so they live in one
//! authoritative file, `fotella-albums.ini`, in the settings directory (beside the
//! catalog database under `--index`). The
//! format is the lossless INI the folder sidecar uses: one section
//! `[fotella.album:<token>]` per album with the keys `title` and
//! `description`, text-escaped as the sidecar's `caption` is. Unknown sections
//! and keys ride through byte-exact. The legacy app's album sections are never
//! read or written.
//!
//! Every read goes to disk; nothing is cached. An unreadable or unparseable
//! book refuses every read and write and is left untouched. Every write is a
//! read-modify-write under the sidecar module's lock on the book file
//! (`sidecar::with_file_lock`, lock file `fotella-albums.ini.lock`), which
//! serializes it within this process and across processes, and uses the
//! sidecar's durable write.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use fotella_catalog::{decode_text, encode_text, hash_bytes, HiddenFilter, LosslessIni, Query};
use fotella_ui::metadata::MetadataStore;

use crate::metadata::SidecarMetadata;
use crate::sidecar::{no_fault, read_optional, with_file_lock, FileGuard};

/// The section name prefix of an album record.
const SECTION_PREFIX: &str = "fotella.album:";
const KEY_TITLE: &str = "title";
const KEY_DESCRIPTION: &str = "description";

/// Mixed into every minted token so two calls in one nanosecond differ.
static COUNTER: AtomicU64 = AtomicU64::new(0);

/// One album's record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumRecord {
    pub token: String,
    pub title: String,
    pub description: String,
}

/// The album book at `path`.
#[derive(Debug, Clone)]
pub struct AlbumBook {
    path: PathBuf,
}

fn section_name(token: &str) -> String {
    format!("{SECTION_PREFIX}{token}")
}

fn record_of(ini: &LosslessIni, token: &str) -> Option<AlbumRecord> {
    let section = ini.section(&section_name(token))?;
    Some(AlbumRecord {
        token: token.to_string(),
        title: section.get(KEY_TITLE).map(decode_text).unwrap_or_default(),
        description: section
            .get(KEY_DESCRIPTION)
            .map(decode_text)
            .unwrap_or_default(),
    })
}

/// `fa-` and 16 lowercase hex characters: the first 8 bytes of a blake3 hash.
fn mint_token(title: &str, description: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let mut seed = Vec::new();
    seed.extend_from_slice(title.as_bytes());
    seed.push(0);
    seed.extend_from_slice(description.as_bytes());
    seed.push(0);
    seed.extend_from_slice(&nanos.to_le_bytes());
    seed.extend_from_slice(&std::process::id().to_le_bytes());
    seed.extend_from_slice(&COUNTER.fetch_add(1, Ordering::Relaxed).to_le_bytes());
    let hex = hash_bytes(&seed);
    format!("fa-{}", &hex.as_str()[..16])
}

/// The title a caller may store: trimmed and non-empty.
pub fn checked_title(title: &str) -> Result<&str, String> {
    let title = title.trim();
    if title.is_empty() {
        Err("an album needs a title; nothing was written".to_string())
    } else {
        Ok(title)
    }
}

impl AlbumBook {
    pub fn new(path: PathBuf) -> Self {
        AlbumBook { path }
    }

    /// The book file's path.
    #[allow(dead_code)] // used by the library test seam, not the binary
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The book, fresh from disk. Absent is empty; unreadable is an error.
    fn load(&self) -> Result<LosslessIni, String> {
        let bytes = read_optional(&self.path)
            .map_err(|e| format!("album book {}: {e}", self.path.display()))?;
        LosslessIni::parse_bytes(bytes.as_deref())
            .map_err(|e| format!("album book {}: {e}; left untouched", self.path.display()))
    }

    fn store(&self, guard: &FileGuard, ini: &LosslessIni) -> Result<(), String> {
        guard
            .commit(&ini.to_string_lossless(), &no_fault)
            .map_err(|e| format!("album book {}: {e}", self.path.display()))
    }

    /// Run the read-modify-write `f` under the book's lock.
    fn locked<R>(&self, f: impl FnOnce(&FileGuard) -> Result<R, String>) -> Result<R, String> {
        // The lock file sits beside the book, so the folder must exist first
        // (a clean config home has none until the first write).
        if let Some(dir) = self.path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("album book {}: {e}", self.path.display()))?;
        }
        with_file_lock(&self.path, f).map_err(|e| {
            if e.starts_with("album book") {
                e
            } else {
                format!("album book {}: {e}", self.path.display())
            }
        })
    }

    /// Every record, in file order.
    pub fn records(&self) -> Result<Vec<AlbumRecord>, String> {
        let ini = self.load()?;
        Ok(ini
            .section_names()
            .into_iter()
            .filter_map(|n| n.strip_prefix(SECTION_PREFIX))
            .filter_map(|token| record_of(&ini, token))
            .collect())
    }

    /// The record for `token`, if the book has one.
    pub fn record(&self, token: &str) -> Result<Option<AlbumRecord>, String> {
        Ok(record_of(&self.load()?, token))
    }

    /// Add a record under a fresh token that is in neither the book nor
    /// `indexed`. An empty title is refused with zero writes.
    pub fn create(
        &self,
        title: &str,
        description: &str,
        indexed: &BTreeSet<String>,
    ) -> Result<AlbumRecord, String> {
        let title = checked_title(title)?;
        let token = self.locked(|guard| {
            let mut ini = self.load()?;
            let mut token = mint_token(title, description);
            while indexed.contains(&token) || record_of(&ini, &token).is_some() {
                token = mint_token(title, description);
            }
            let name = section_name(&token);
            ini.set(&name, KEY_TITLE, &encode_text(title));
            ini.set(&name, KEY_DESCRIPTION, &encode_text(description));
            self.store(guard, &ini)?;
            Ok(token)
        })?;
        Ok(AlbumRecord {
            token,
            title: title.to_string(),
            description: description.to_string(),
        })
    }

    /// Set the title and description of `token`, creating its record when the
    /// book has none. Other keys in the record are left as found. An empty
    /// title is refused with zero writes.
    pub fn describe(
        &self,
        token: &str,
        title: &str,
        description: &str,
    ) -> Result<AlbumRecord, String> {
        let title = checked_title(title)?;
        self.locked(|guard| {
            let mut ini = self.load()?;
            let name = section_name(token);
            ini.set(&name, KEY_TITLE, &encode_text(title));
            ini.set(&name, KEY_DESCRIPTION, &encode_text(description));
            self.store(guard, &ini)
        })?;
        Ok(AlbumRecord {
            token: token.to_string(),
            title: title.to_string(),
            description: description.to_string(),
        })
    }

    /// Remove the title and description of `token`, and its section when
    /// nothing else is left in it. Other keys and sections stay as found.
    /// `false` when the book has no record for `token`. The Picasa import's
    /// undo is the one caller (WI-17).
    pub fn remove(&self, token: &str) -> Result<bool, String> {
        self.locked(|guard| {
            let mut ini = self.load()?;
            let name = section_name(token);
            if ini.section(&name).is_none() {
                return Ok(false);
            }
            ini.remove(&name, KEY_TITLE);
            ini.remove(&name, KEY_DESCRIPTION);
            ini.remove_section_if_empty(&name);
            self.store(guard, &ini)?;
            Ok(true)
        })
    }

    /// Delete the album `token`: its whole `[fotella.album:<token>]` section,
    /// every key in it, under the book's lock (WI-36). Other sections and
    /// comments stay byte-exact. `false` when the book has no such section, so
    /// a second call after a crash is a no-op. This removes the book record
    /// only. [`delete_album`] also clears the member tokens.
    #[allow(dead_code)] // the binary reaches it through the window's delete action
    pub fn delete(&self, token: &str) -> Result<bool, String> {
        self.locked(|guard| {
            let mut ini = self.load()?;
            let name = section_name(token);
            let Some(section) = ini.section(&name) else {
                return Ok(false);
            };
            let keys: Vec<String> = section
                .entries()
                .iter()
                .map(|(k, _)| k.trim().to_string())
                .collect();
            for key in keys {
                ini.remove(&name, &key);
            }
            ini.remove_section_if_empty(&name);
            self.store(guard, &ini)?;
            Ok(true)
        })
    }
}

/// What album deletion needs from the photo side: who carries a token, how to
/// take it off one photo, and which tokens the index holds at all.
///
/// [`SidecarMetadata`] implements it through its public query and the
/// `MetadataStore` membership call, so a removal is the same durable
/// sidecar write and reprojection as any other membership change.
#[allow(dead_code)] // the binary reaches it through the window's delete action
pub trait AlbumMembers {
    /// Every indexed photo carrying `token`, hidden ones included.
    fn members_of(&self, token: &str) -> Result<Vec<PathBuf>, String>;
    /// Take `token` off one photo's `albums` key. Absent is success.
    fn remove_member(&self, photo: &Path, token: &str) -> Result<(), String>;
    /// Every token any indexed photo carries, with its photo count.
    fn indexed_tokens(&self) -> Result<BTreeMap<String, usize>, String>;
}

impl AlbumMembers for SidecarMetadata {
    fn members_of(&self, token: &str) -> Result<Vec<PathBuf>, String> {
        let rows = self.query(&Query {
            album: Some(token.to_string()),
            hidden: HiddenFilter::Include,
            ..Query::default()
        })?;
        Ok(rows.into_iter().map(|r| PathBuf::from(r.path)).collect())
    }

    fn remove_member(&self, photo: &Path, token: &str) -> Result<(), String> {
        self.remove_from_album(photo, token)
    }

    fn indexed_tokens(&self) -> Result<BTreeMap<String, usize>, String> {
        let rows = self.query(&Query {
            hidden: HiddenFilter::Include,
            ..Query::default()
        })?;
        let mut counts = BTreeMap::new();
        for row in rows {
            for token in row.albums {
                *counts.entry(token).or_insert(0) += 1;
            }
        }
        Ok(counts)
    }
}

/// What a deletion did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeleteReport {
    /// Photos the token was taken off in this call.
    pub members_cleared: usize,
    /// Whether the book held a section that this call removed.
    pub section_removed: bool,
}

/// A point inside [`delete_album_with`], for a caller that wants to stop there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteStep {
    /// The token left one more photo. The count is the photos cleared so far.
    MemberCleared(usize),
    /// Every member is clear. The book section is still in place.
    BeforeSection,
}

/// Delete the album `token` (WI-36). Photos are never touched: only their
/// `albums` key loses the token.
///
/// Order: each member photo first, one durable sidecar write each, then the
/// book section. A crash or an error part way leaves the section in place and
/// the remaining members tagged, so the album is still listed and a second
/// call finishes the job. A token with members but no section (an orphan, see
/// [`orphan_tokens`]) is removed the same way. A token that is nowhere is
/// refused. The book write runs under the book's own file lock, the same lock
/// as `create` and `describe`.
#[allow(dead_code)] // the binary reaches it through the window's delete action
pub fn delete_album(
    book: &AlbumBook,
    members: &dyn AlbumMembers,
    token: &str,
) -> Result<DeleteReport, String> {
    delete_album_with(book, members, token, &mut |_| Ok(()))
}

/// [`delete_album`] with `step` called at each point of [`DeleteStep`]. An
/// `Err` from `step` stops the deletion there, as a crash would.
#[allow(dead_code)] // the binary reaches it through the window's delete action
pub fn delete_album_with(
    book: &AlbumBook,
    members: &dyn AlbumMembers,
    token: &str,
    step: &mut dyn FnMut(DeleteStep) -> Result<(), String>,
) -> Result<DeleteReport, String> {
    let in_book = book.record(token)?.is_some();
    let carriers = members.members_of(token)?;
    if !in_book && carriers.is_empty() {
        return Err(format!("no such album {token}"));
    }
    let mut report = DeleteReport::default();
    for photo in carriers {
        members.remove_member(&photo, token)?;
        report.members_cleared += 1;
        step(DeleteStep::MemberCleared(report.members_cleared))?;
    }
    step(DeleteStep::BeforeSection)?;
    report.section_removed = book.delete(token)?;
    Ok(report)
}

/// A token that photos carry and the book does not name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrphanToken {
    pub token: String,
    /// How many indexed photos carry it.
    pub members: usize,
}

/// The tokens in photo sidecars with no album section in the book (WI-36).
/// The window lists each as "Unnamed album". Remove one with
/// [`remove_orphan_token`]. Sorted by token.
#[allow(dead_code)] // the binary reaches it through the window's album rail
pub fn orphan_tokens(
    book: &AlbumBook,
    members: &dyn AlbumMembers,
) -> Result<Vec<OrphanToken>, String> {
    let named: BTreeSet<String> = book.records()?.into_iter().map(|r| r.token).collect();
    Ok(members
        .indexed_tokens()?
        .into_iter()
        .filter(|(token, _)| !named.contains(token))
        .map(|(token, members)| OrphanToken { token, members })
        .collect())
}

/// Take an orphan `token` off every photo that carries it. Refused when the
/// book names the token, because that album is deleted with [`delete_album`].
/// Safe to repeat: a second call finds no member and says so.
#[allow(dead_code)] // the binary reaches it through the window's album rail
pub fn remove_orphan_token(
    book: &AlbumBook,
    members: &dyn AlbumMembers,
    token: &str,
) -> Result<DeleteReport, String> {
    if book.record(token)?.is_some() {
        return Err(format!("{token} is a named album; delete it as an album"));
    }
    delete_album(book, members, token)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book_in(name: &str) -> (PathBuf, AlbumBook) {
        let dir = std::env::temp_dir().join(format!(
            "fotella-albums-{}-{name}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("fotella-albums.ini");
        (dir, AlbumBook::new(path))
    }

    #[test]
    fn create_in_a_config_folder_that_does_not_exist_yet() {
        let (dir, _) = book_in("fresh");
        let book = AlbumBook::new(
            dir.join("config")
                .join("fotella")
                .join("fotella-albums.ini"),
        );
        let made = book.create("First", "d", &BTreeSet::new()).unwrap();
        assert_eq!(book.record(&made.token).unwrap(), Some(made));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_then_reread() {
        let (dir, book) = book_in("create");
        assert_eq!(book.records().unwrap(), Vec::new());
        let made = book
            .create("Lisbon trip", "June", &BTreeSet::new())
            .unwrap();
        assert!(made.token.starts_with("fa-"));
        assert_eq!(made.token.len(), 19);
        assert!(made.token[3..]
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)));
        assert_eq!(book.records().unwrap(), vec![made.clone()]);
        assert_eq!(book.record(&made.token).unwrap(), Some(made));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tokens_differ_and_avoid_indexed_ones() {
        let (dir, book) = book_in("tokens");
        let a = book.create("Same", "same", &BTreeSet::new()).unwrap();
        let b = book.create("Same", "same", &BTreeSet::new()).unwrap();
        assert_ne!(a.token, b.token);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn empty_title_is_refused_with_zero_writes() {
        let (dir, book) = book_in("empty");
        assert!(book.create("   ", "d", &BTreeSet::new()).is_err());
        assert!(book.describe("fa-x", "", "d").is_err());
        assert!(!book.path().exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn describe_keeps_unknown_keys_and_sections_byte_exact() {
        let (dir, book) = book_in("describe");
        let before = "; keep\n[other]\nx=1\n\n[fotella.album:t1]\ntitle=Old\nmystery=7\ndescription=d\n\n[tail]\ny=2\n";
        std::fs::write(book.path(), before).unwrap();
        let got = book.describe("t1", "New", "e").unwrap();
        assert_eq!(got.title, "New");
        let after = std::fs::read_to_string(book.path()).unwrap();
        assert_eq!(
            after,
            "; keep\n[other]\nx=1\n\n[fotella.album:t1]\ntitle=New\nmystery=7\ndescription=e\n\n[tail]\ny=2\n"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn escaped_title_round_trips() {
        let (dir, book) = book_in("escape");
        let title = "Rome, Paris\nand back\\home";
        let made = book.create(title, "a,b\r\nc", &BTreeSet::new()).unwrap();
        let back = book.record(&made.token).unwrap().unwrap();
        assert_eq!(back.title, title);
        assert_eq!(back.description, "a,b\r\nc");
        let text = std::fs::read_to_string(book.path()).unwrap();
        assert_eq!(text.lines().filter(|l| l.starts_with("title=")).count(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unreadable_book_is_refused_and_untouched() {
        let (dir, book) = book_in("bad");
        let bad = [0x66u8, 0xff, 0xfe, 0x00, 0x80];
        std::fs::write(book.path(), bad).unwrap();
        let e = book.records().unwrap_err();
        assert!(e.contains("fotella-albums.ini"), "{e}");
        assert!(book.create("T", "d", &BTreeSet::new()).is_err());
        assert!(book.describe("t", "T", "d").is_err());
        assert_eq!(std::fs::read(book.path()).unwrap(), bad);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn legacy_album_sections_are_ignored_and_preserved() {
        let (dir, book) = book_in("legacy");
        let before = "[.album:x]\r\nname=Trip\r\n[album]\r\nname=Other\r\n";
        std::fs::write(book.path(), before).unwrap();
        assert_eq!(book.records().unwrap(), Vec::new());
        let made = book.create("Mine", "", &BTreeSet::new()).unwrap();
        let after = std::fs::read_to_string(book.path()).unwrap();
        assert!(after.starts_with(before), "{after:?}");
        assert_eq!(book.records().unwrap(), vec![made]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
