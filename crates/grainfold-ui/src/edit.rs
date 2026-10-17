//! The lightbox's edit seam.
//!
//! The gallery owns the interaction: an exposure slider whose preview is
//! rendered with [`grainfold_edit::apply`], one undo journal entry per
//! gesture, an undo button and an export button. Everything that touches a
//! file sits behind [`EditStore`], which `grainfold-app` supplies, the same
//! way [`Loader`](crate::loader::Loader) keeps decode out of this crate. That
//! keeps the user's `.picasa.ini` and the export codecs out of the UI layer.

use std::path::{Path, PathBuf};

use grainfold_edit::EditStack;

/// Reads, saves and exports a photo's non-destructive edit stack.
///
/// `load` and `save` run on the UI thread when the lightbox opens a photo or
/// commits an edit, so they must be a small file read or write. `export`
/// decodes and renders at full resolution and runs on its own thread.
pub trait EditStore: Send + Sync + 'static {
    /// The stored stack for `photo`, with its undo journal, or an empty stack
    /// if the photo has never been edited.
    fn load(&self, photo: &Path) -> Result<EditStack, String>;
    /// Persist `stack`, journal included, for `photo`.
    fn save(&self, photo: &Path, stack: &EditStack) -> Result<(), String>;
    /// Render `stack` over `photo` at full resolution and write it to a new
    /// file, never over an existing one. Returns the path written.
    fn export(&self, photo: &Path, stack: &EditStack) -> Result<PathBuf, String>;
}

/// One step of a scripted edit run, for verifying the edit path end to end
/// without a person at the mouse. The script runs against the first photo
/// unless it starts with [`EditStep::Open`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EditStep {
    /// Open the lightbox on this item; later steps act on it.
    Open(usize),
    /// Print the stored exposure, the journal length and the preview's mean.
    Show,
    /// Move the exposure slider to this many stops and release it.
    Exposure(f32),
    /// Press Undo.
    Undo,
    /// Press Export and wait for the file to be written.
    Export,
}

impl EditStep {
    /// Parse a comma separated script such as `open=1,show,exposure=1.5,export`.
    pub fn parse_script(s: &str) -> Result<Vec<EditStep>, String> {
        s.split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(|t| match t.split_once('=') {
                None if t == "show" => Ok(EditStep::Show),
                None if t == "undo" => Ok(EditStep::Undo),
                None if t == "export" => Ok(EditStep::Export),
                Some(("open", v)) => v.parse().map(EditStep::Open).map_err(|_| format!("bad index {v}")),
                Some(("exposure", v)) => v.parse().map(EditStep::Exposure).map_err(|_| format!("bad exposure {v}")),
                _ => Err(format!("unknown edit step {t}")),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_parse_and_reject_unknown_steps() {
        assert_eq!(
            EditStep::parse_script("open=2,show, exposure=1.5,undo,export").unwrap(),
            [EditStep::Open(2), EditStep::Show, EditStep::Exposure(1.5), EditStep::Undo, EditStep::Export]
        );
        assert!(EditStep::parse_script("exposure=lots").is_err());
        assert!(EditStep::parse_script("redo").is_err());
    }
}
