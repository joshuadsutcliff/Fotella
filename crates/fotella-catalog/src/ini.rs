//! Lossless legacy sidecar reader and writer.
//!
//! # Why not a generic INI crate
//!
//! The legacy app's per-folder sidecar is INI-shaped but order-, comment- and
//! unknown-key-sensitive. The RE dossier
//! (the reverse-engineering dossier in the vault,
//! section 5) shows the live format: an `[encoding]` header with `utf8=1`, a
//! `[album]` section with album-level keys, and one section *per filename*
//! carrying `crop=rect64(...)`, `star=yes`, `caption=`, `keywords=`,
//! `filters=`, `rotate(...)`, `redeye=1;` and `IIDLIST_...` entries, with face
//! rectangles serialised as `rect64(...)`.
//!
//! Generic INI libraries (configparser, rust-ini) normalise whitespace,
//! reorder keys, collapse duplicate keys, drop comments, and know nothing of
//! keys they were not told about. The ratified design (section 10) requires a
//! *custom, lossless* writer precisely because of this. Migration promises to
//! keep a user's stars, captions, keywords, crops, albums and face names, and
//! an unknown key today may be a key a future fotella version models, or one
//! another tool wrote. Dropping it is data loss.
//!
//! # The model
//!
//! A [`LosslessIni`] is an ordered list of [`Line`]s. Every byte of a line we did
//! not deliberately change is preserved: leading section comments, blank lines,
//! exact key spelling and spacing, and keys we have no typed accessor for. The
//! structure (which section a key belongs to, what its value is) is derived on
//! demand, not stored destructively. Writing a document that was only read back
//! out reproduces the input exactly.

use std::collections::BTreeSet;

use crate::error::{CatalogError, Result};

/// One physical line of a legacy sidecar, preserved verbatim on read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    /// A `[section]` header. `raw` keeps the exact original text including any
    /// surrounding spaces; `name` is the trimmed section name for lookup.
    Section {
        /// Trimmed section name, e.g. `album` or `IMG_0001.JPG`.
        name: String,
        /// Exact original line text, without the line terminator.
        raw: String,
    },
    /// A `key=value` entry. `raw` is the exact original text; `key`/`value` are
    /// the split halves. Only the first `=` splits, so values may contain `=`.
    Entry {
        /// Key text exactly as written (not trimmed), so a round-trip is exact.
        key: String,
        /// Value text exactly as written (everything after the first `=`).
        value: String,
    },
    /// A blank line (possibly containing whitespace), preserved verbatim.
    Blank(String),
    /// A comment line. The legacy app itself does not emit these, but third-party
    /// tools and hand edits do, so we keep them. `;` and `#` lead comments.
    Comment(String),
}

/// A read-only view of one section's entries, in original order.
pub struct Section<'a> {
    name: &'a str,
    entries: Vec<(&'a str, &'a str)>,
}

impl<'a> Section<'a> {
    /// The section name.
    pub fn name(&self) -> &str {
        self.name
    }

    /// Look up the first value for a key, trimming the key for comparison but
    /// returning the value exactly as stored.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(k, _)| k.trim() == key)
            .map(|(_, v)| *v)
    }

    /// All `(key, value)` pairs in original order.
    pub fn entries(&self) -> &[(&'a str, &'a str)] {
        &self.entries
    }
}

/// A parsed legacy sidecar that preserves everything it did not change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LosslessIni {
    lines: Vec<Line>,
    /// Line terminator observed on read, reused on write. The legacy app under Windows
    /// writes CRLF; we honour whatever we saw so a round-trip is byte-exact.
    newline: Newline,
    /// Whether the input ended with a trailing newline.
    trailing_newline: bool,
}

/// Line terminator style, remembered so writing matches reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Newline {
    /// `\r\n`, the legacy app's native Windows style. Default for new documents.
    #[default]
    Crlf,
    /// `\n`.
    Lf,
}

impl Newline {
    fn as_str(self) -> &'static str {
        match self {
            Newline::Crlf => "\r\n",
            Newline::Lf => "\n",
        }
    }
}

impl LosslessIni {
    /// Parse a sidecar's raw bytes for a read-modify-write (row B2, ruled at
    /// inventory :102). `None` (no file) or whitespace-only bytes give a
    /// fresh document. Bytes that are not valid UTF-8 are refused with
    /// [`CatalogError::SidecarEncoding`]: the caller must not write, so an
    /// unreadable file is never replaced. Anything else goes to [`Self::parse`],
    /// which keeps malformed lines as opaque comments.
    pub fn parse_bytes(bytes: Option<&[u8]>) -> Result<Self> {
        let Some(bytes) = bytes else {
            return Ok(Self::parse(""));
        };
        let text = std::str::from_utf8(bytes).map_err(CatalogError::SidecarEncoding)?;
        if text.trim().is_empty() {
            return Ok(Self::parse(""));
        }
        Ok(Self::parse(text))
    }

    /// Parse legacy sidecar text. Never fails on content: anything that is not a
    /// section header or `key=value` is preserved as a blank or comment line.
    pub fn parse(text: &str) -> Self {
        // Line-ending detection, per the council's ratified decision
        // (docs/reviews/2026-10-17-decision-sidecar-line-endings.md):
        // legacy sidecar is a Win32 wire format whose canonical writer emits
        // CRLF, so CRLF is the default for any input with no line ending to
        // detect. Treat a zero-byte or zero-newline input as "no ending
        // detected" and default to CRLF; only when the input actually contains
        // a newline do we preserve what we saw, so the byte-exact round-trip
        // invariant still holds for every existing file on disk.
        let newline = if text.contains('\n') {
            if text.contains("\r\n") {
                Newline::Crlf
            } else {
                Newline::Lf
            }
        } else {
            Newline::Crlf
        };
        let trailing_newline = text.ends_with('\n');

        // An empty input is an empty document with no lines. Without this guard
        // `split('\n')` yields a single "" element that would become a stray
        // leading `Blank` line, so a sidecar created from nothing would open
        // with a blank line before its first section header. A created sidecar
        // must begin directly with its first header.
        if text.is_empty() {
            return LosslessIni {
                lines: Vec::new(),
                newline,
                trailing_newline,
            };
        }

        // Split on \n, then strip a trailing \r so both CRLF and LF work. We do
        // not use lines() because it discards the final-newline distinction.
        let mut raw_lines: Vec<&str> = text.split('\n').collect();
        // split('\n') on text ending in a newline yields a trailing "" element
        // that is not a real line; drop it so we do not invent a blank line.
        if trailing_newline {
            raw_lines.pop();
        }

        let mut lines = Vec::with_capacity(raw_lines.len());
        for raw in raw_lines {
            let line = raw.strip_suffix('\r').unwrap_or(raw);
            let trimmed = line.trim();
            if trimmed.is_empty() {
                lines.push(Line::Blank(line.to_string()));
            } else if trimmed.starts_with(';') || trimmed.starts_with('#') {
                lines.push(Line::Comment(line.to_string()));
            } else if trimmed.starts_with('[') && trimmed.ends_with(']') {
                let name = trimmed[1..trimmed.len() - 1].to_string();
                lines.push(Line::Section {
                    name,
                    raw: line.to_string(),
                });
            } else if let Some(eq) = line.find('=') {
                lines.push(Line::Entry {
                    key: line[..eq].to_string(),
                    value: line[eq + 1..].to_string(),
                });
            } else {
                // A non-empty line with no '=' and not a section: keep it so we
                // never drop bytes. Treated as a comment for structure purposes.
                lines.push(Line::Comment(line.to_string()));
            }
        }

        LosslessIni {
            lines,
            newline,
            trailing_newline,
        }
    }

    /// Serialise back to text, reproducing the input exactly when unchanged.
    pub fn to_string_lossless(&self) -> String {
        let nl = self.newline.as_str();
        let mut out = String::new();
        for (i, line) in self.lines.iter().enumerate() {
            match line {
                Line::Section { raw, .. } => out.push_str(raw),
                Line::Entry { key, value } => {
                    out.push_str(key);
                    out.push('=');
                    out.push_str(value);
                }
                Line::Blank(s) | Line::Comment(s) => out.push_str(s),
            }
            let is_last = i + 1 == self.lines.len();
            if !is_last || self.trailing_newline {
                out.push_str(nl);
            }
        }
        out
    }

    /// The raw ordered line list, for callers that need full fidelity.
    pub fn lines(&self) -> &[Line] {
        &self.lines
    }

    /// Section names in order of first appearance.
    pub fn section_names(&self) -> Vec<&str> {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for line in &self.lines {
            if let Line::Section { name, .. } = line {
                if seen.insert(name.as_str()) {
                    out.push(name.as_str());
                }
            }
        }
        out
    }

    /// A read-only view of a section's entries, or `None` if absent.
    ///
    /// Entries before the first section header belong to no section and are not
    /// returned here; the legacy app always opens with `[encoding]` so that is fine for
    /// real files, and the raw [`lines`](Self::lines) still expose them.
    pub fn section(&self, name: &str) -> Option<Section<'_>> {
        let mut entries = Vec::new();
        let mut in_section = false;
        let mut found = false;
        for line in &self.lines {
            match line {
                Line::Section { name: n, .. } => {
                    if n == name {
                        in_section = true;
                        found = true;
                    } else if in_section {
                        in_section = false;
                    }
                }
                Line::Entry { key, value } if in_section => {
                    entries.push((key.as_str(), value.as_str()));
                }
                _ => {}
            }
        }
        if found {
            Some(Section {
                name: self.lines_name(name)?,
                entries,
            })
        } else {
            None
        }
    }

    // Helper: return a &str to the stored section name so the Section borrow is
    // tied to self rather than the caller's argument.
    fn lines_name(&self, name: &str) -> Option<&str> {
        self.lines.iter().find_map(|l| match l {
            Line::Section { name: n, .. } if n == name => Some(n.as_str()),
            _ => None,
        })
    }

    /// Set `key=value` inside `section`, preserving everything else.
    ///
    /// If the key exists in that section its value is replaced in place, so key
    /// order and unknown siblings are untouched. If the key is absent it is
    /// appended as the last entry of that section. If the section itself is
    /// absent, a new section is appended at the end of the document.
    ///
    /// This is the only mutation path, and it is deliberately surgical: edits
    /// touch exactly the targeted line and nothing around it.
    pub fn set(&mut self, section: &str, key: &str, value: &str) {
        // Find the half-open line range [start, end) of the section body.
        let mut sec_header: Option<usize> = None;
        let mut sec_end = self.lines.len();
        for (i, line) in self.lines.iter().enumerate() {
            match (line, sec_header) {
                (Line::Section { name, .. }, None) if name == section => {
                    sec_header = Some(i);
                }
                (Line::Section { .. }, Some(_)) => {
                    sec_end = i;
                    break;
                }
                _ => {}
            }
        }

        match sec_header {
            Some(h) => {
                // Try to replace an existing entry with this key.
                for line in &mut self.lines[h + 1..sec_end] {
                    if let Line::Entry { key: k, value: v } = line {
                        if k.trim() == key {
                            *v = value.to_string();
                            return;
                        }
                    }
                }
                // Not found: insert as the last entry of the section body. We
                // insert before any trailing blank lines so the new key stays
                // grouped with its section rather than after a separator.
                let mut insert_at = sec_end;
                while insert_at > h + 1 {
                    match &self.lines[insert_at - 1] {
                        Line::Blank(_) => insert_at -= 1,
                        _ => break,
                    }
                }
                self.lines.insert(
                    insert_at,
                    Line::Entry {
                        key: key.to_string(),
                        value: value.to_string(),
                    },
                );
            }
            None => {
                // Append a fresh section at the end of the document.
                self.lines.push(Line::Section {
                    name: section.to_string(),
                    raw: format!("[{section}]"),
                });
                self.lines.push(Line::Entry {
                    key: key.to_string(),
                    value: value.to_string(),
                });
                // A file created from empty has no trailing newline flag set;
                // once it has content, honour a trailing newline on write.
                self.trailing_newline = true;
            }
        }
    }

    /// Remove the first `key` entry from `section`, preserving every other
    /// line, and return `true` if a line was removed.
    ///
    /// This is the surgical counterpart to [`set`](Self::set): it drops exactly
    /// the one targeted `key=value` line inside the named section and touches
    /// nothing else, so unknown siblings, comments, blank lines and other
    /// sections ride through untouched. It is needed so a caller can clear a
    /// key it previously wrote without leaving a dangling `key=` behind, which
    /// is what the non-destructive edit layer needs when an edit is undone.
    pub fn remove(&mut self, section: &str, key: &str) -> bool {
        let mut in_section = false;
        let mut target: Option<usize> = None;
        for (i, line) in self.lines.iter().enumerate() {
            match line {
                Line::Section { name, .. } => {
                    if in_section {
                        // Left the section without finding the key.
                        break;
                    }
                    in_section = name == section;
                }
                Line::Entry { key: k, .. } if in_section && k.trim() == key => {
                    target = Some(i);
                    break;
                }
                _ => {}
            }
        }
        match target {
            Some(i) => {
                self.lines.remove(i);
                true
            }
            None => false,
        }
    }

    /// Remove the header line of `section` if the section exists and has no
    /// `key=value` entries left, returning `true` if a header was removed.
    ///
    /// This is the surgical cleanup the non-destructive edit layer needs: when
    /// fotella empties its own section (for example an undo back to no
    /// edits), the now-empty `[fotella.edit:<file>]` or `[fotella.undo:...]`
    /// header should not be left behind. It removes exactly the one header line
    /// of a section whose body carries no entries, so it never touches a
    /// section that still holds keys, and it leaves comments, blank lines and
    /// every other section untouched. A section that still has any `Entry` is
    /// left alone, so this can never drop a legacy app section with keys in it.
    pub fn remove_section_if_empty(&mut self, section: &str) -> bool {
        // Locate the header and the half-open body range [header+1, end).
        let mut header: Option<usize> = None;
        let mut end = self.lines.len();
        for (i, line) in self.lines.iter().enumerate() {
            match (line, header) {
                (Line::Section { name, .. }, None) if name == section => header = Some(i),
                (Line::Section { .. }, Some(_)) => {
                    end = i;
                    break;
                }
                _ => {}
            }
        }
        let h = match header {
            Some(h) => h,
            None => return false,
        };
        // Refuse to remove the header if the body still holds any entry.
        let has_entry = self.lines[h + 1..end]
            .iter()
            .any(|l| matches!(l, Line::Entry { .. }));
        if has_entry {
            return false;
        }
        self.lines.remove(h);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_bytes_none_and_whitespace_are_fresh() {
        assert!(LosslessIni::parse_bytes(None).unwrap().lines().is_empty());
        let ws = LosslessIni::parse_bytes(Some(b" \r\n\t\n")).unwrap();
        assert!(ws.lines().is_empty());
        assert_eq!(ws.to_string_lossless(), "");
    }

    #[test]
    fn parse_bytes_refuses_invalid_utf8() {
        let err = LosslessIni::parse_bytes(Some(b"[a]\r\nk=\xff\r\n")).unwrap_err();
        assert!(matches!(err, CatalogError::SidecarEncoding(_)));
    }

    #[test]
    fn parse_bytes_round_trips_valid_text_byte_exact() {
        let text = "; c\r\n[encoding]\r\nutf8=1\r\n\r\n[IMG.JPG]\r\nstar=yes\r\nodd line\r\n";
        let ini = LosslessIni::parse_bytes(Some(text.as_bytes())).unwrap();
        assert_eq!(ini.to_string_lossless().as_bytes(), text.as_bytes());
    }
}
