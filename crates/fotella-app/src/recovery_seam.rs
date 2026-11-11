//! Test-facing entry points to move recovery.
//!
//! The binary recovers through `SidecarMetadata::recover_move_expecting`,
//! called from `crate::moves` at startup with the journaled length and hash.
//! The integration tests call these two wrappers, which take no journal data,
//! and `read_journal`, which reads the move journal and changes nothing.
//! Only the library target declares this module, so the binary has no unused
//! entry point and needs no `dead_code` allowance.

use std::path::{Path, PathBuf};

use fotella_core::journal::{parse_journal, Parsed};

use crate::metadata::SidecarMetadata;
use crate::moves::Record;

impl SidecarMetadata {
    /// Finish a move of `photo` into `folder` that stopped part way, keeping
    /// its file name. See `recover_move_expecting` for the rules.
    pub fn recover_move(&self, photo: &Path, folder: &Path) -> Result<PathBuf, String> {
        let name = photo
            .file_name()
            .ok_or_else(|| format!("{} has no file name", photo.display()))?;
        self.recover_move_to(photo, &folder.join(name))
    }

    /// Finish a move of `photo` to the full path `dest`, which may be in the
    /// same folder under a new name (a rename). A file at both names is
    /// compared by size and streamed hash.
    pub fn recover_move_to(&self, photo: &Path, dest: &Path) -> Result<PathBuf, String> {
        self.recover_move_expecting(photo, dest, None, false)
    }
}

/// What reading the journal found.
#[derive(Debug, Default)]
pub struct JournalRead {
    /// Every record that checks.
    pub records: Vec<Record>,
    /// The journal is corrupt at this byte offset. Nothing was changed.
    pub corrupt_at: Option<u64>,
}

/// Read the journal at `path` and change nothing. A missing or empty file has
/// no records. A torn tail is left for the next open to keep and cut.
pub fn read_journal(path: &Path) -> Result<JournalRead, String> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(JournalRead::default()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    match parse_journal::<Record>(&bytes)? {
        Parsed::Clean { records, .. } => Ok(JournalRead {
            records,
            corrupt_at: None,
        }),
        Parsed::Corrupt { records, corrupt } => Ok(JournalRead {
            records,
            corrupt_at: Some(corrupt.at),
        }),
    }
}
