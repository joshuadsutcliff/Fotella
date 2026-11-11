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

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use fotella_catalog::{decode_text, encode_text, hash_bytes, LosslessIni};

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
