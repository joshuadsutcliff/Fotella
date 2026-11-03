//! Library root identity (Phase 3 contract section 8).
//!
//! A library root is recognised by a marker file, never by its mount path,
//! because mount paths change across a remount. This module holds the typed
//! form of the marker and its token. Generating a token and writing the marker
//! are P3-I1 and P3-I3 work; this module only validates and converts.

/// File name of the root marker placed at a library root (contract section 8).
pub const ROOT_MARKER_NAME: &str = ".fotella-root";

/// First line of the root marker contents, version 1 (contract section 8).
pub const ROOT_MARKER_HEADER: &str = "fotella-root v1";

/// Prefix of every root token (contract section 8).
pub const ROOT_TOKEN_PREFIX: &str = "fr-";

/// A validated library root token: `fr-` then 16 lowercase hex characters
/// (contract section 8). The token is opaque; equality of tokens is the only
/// meaning it carries.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RootId(String);

impl RootId {
    /// Parse a token, accepting only `fr-` followed by exactly 16 lowercase
    /// hex characters (contract section 8). Anything else returns `None`.
    pub fn parse(token: &str) -> Option<RootId> {
        let hex = token.strip_prefix(ROOT_TOKEN_PREFIX)?;
        if hex.len() == 16 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            Some(RootId(token.to_string()))
        } else {
            None
        }
    }

    /// The token text (contract section 8).
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The exact marker file contents for this root:
    /// `fotella-root v1\n<token>\n` (contract section 8).
    pub fn marker_contents(&self) -> String {
        format!("{ROOT_MARKER_HEADER}\n{}\n", self.0)
    }

    /// Parse marker file contents strictly (contract section 8). The contents
    /// must be exactly the header line, the token line and a final newline,
    /// with no carriage returns, extra lines or surrounding space.
    pub fn from_marker_contents(contents: &str) -> Option<RootId> {
        let rest = contents.strip_prefix(ROOT_MARKER_HEADER)?;
        let rest = rest.strip_prefix('\n')?;
        let token = rest.strip_suffix('\n')?;
        RootId::parse(token)
    }
}

impl std::fmt::Display for RootId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
