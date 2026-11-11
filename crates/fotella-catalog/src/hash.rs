//! Content hashing.
//!
//! A photo's blake3 hash is a derived, index-only fact (authority table row
//! `ContentHash`): it is never written to a sidecar and is always rebuildable
//! from the bytes. It confirms a scan relink and groups exact duplicates.
//! Hashing is bounded (package
//! `Areas/Work/Projects/Fotella/Prep/2026-10-31-Phase-2-Work-Package.md:46`):
//! files are read in fixed chunks and the index hashes in limited batches.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use crate::error::{CatalogError, Result};

/// Read chunk size for streaming hashes.
const CHUNK: usize = 64 * 1024;

/// A blake3 content hash as 64 lowercase hex characters.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContentHash(String);

impl ContentHash {
    /// Parse 64 lowercase hexadecimal characters.
    pub fn parse(text: &str) -> Option<Self> {
        if text.len() != 64
            || !text
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return None;
        }
        Some(ContentHash(text.to_owned()))
    }

    /// The hex text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn from_blake3(h: blake3::Hash) -> Self {
        ContentHash(h.to_hex().to_string())
    }
}

impl std::fmt::Display for ContentHash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Hash a reader by streaming it in 64 KiB chunks.
pub fn hash_reader(mut r: impl Read) -> io::Result<ContentHash> {
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = match r.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        hasher.update(&buf[..n]);
    }
    Ok(ContentHash::from_blake3(hasher.finalize()))
}

/// Hash the file at `path`.
pub fn hash_file(path: impl AsRef<Path>) -> Result<ContentHash> {
    let path = path.as_ref();
    let file = File::open(path).map_err(|e| CatalogError::io(path, e))?;
    hash_reader(file).map_err(|e| CatalogError::io(path, e))
}

/// Hash bytes already in memory (the eager path while import holds them).
pub fn hash_bytes(bytes: &[u8]) -> ContentHash {
    ContentHash::from_blake3(blake3::hash(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_input_matches_the_known_vector() {
        let want = "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262";
        assert_eq!(hash_bytes(b"").as_str(), want);
        assert_eq!(hash_reader(&b""[..]).unwrap().as_str(), want);
    }

    #[test]
    fn abc_bytes_and_reader_agree() {
        let h = hash_bytes(b"abc");
        assert_eq!(h, hash_reader(&b"abc"[..]).unwrap());
        assert_eq!(ContentHash::parse(h.as_str()), Some(h.clone()));
        assert_eq!(h.as_str().len(), 64);
        assert!(h
            .as_str()
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert!(ContentHash::parse(&h.as_str().to_ascii_uppercase()).is_none());
        assert!(ContentHash::parse("abc").is_none());
    }

    #[test]
    fn multi_chunk_reader_matches_eager() {
        let data: Vec<u8> = (0..(CHUNK * 3 + 17)).map(|i| (i % 251) as u8).collect();
        assert_eq!(hash_bytes(&data), hash_reader(&data[..]).unwrap());
    }
}
