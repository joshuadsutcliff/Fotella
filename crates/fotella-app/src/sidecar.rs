//! Fotella's own per-folder sidecar, `.fotella.ini`, and its durable publish.
//!
//! Fotella keeps a photo's edit records in `.fotella.ini` beside the photo and
//! creates or modifies no other file in the folder. The recognized records are
//! the sections `fotella_edit` reads and writes for a photo:
//! `fotella.edit:<file>`, `fotella.undo:<file>` and `fotella.redo:<file>`, plus
//! the pre-rename spellings `grainfold.edit:`, `grainfold.undo:` and
//! `grainfold.redo:` that its reader still falls back to. A folder with no
//! `.fotella.ini` has an empty store.
//!
//! # The publish
//!
//! Every write of `.fotella.ini` passes through two named states, and the
//! fault hook is called as each is reached:
//!
//! 1. [`Stage::Staged`]: the intended text is written to a temp file in the
//!    same folder and fsynced. Nothing is published yet.
//! 2. [`Stage::Published`]: the temp file is renamed over `.fotella.ini` and
//!    the folder is fsynced.
//!
//! An interruption at `Staged` leaves the previous `.fotella.ini` intact and
//! a temp file behind; the next save in the folder removes it.
//!
//! Inference, not tested: saves within one process are serialized per folder
//! by the store's slot lock, but two Fotella processes saving in the same
//! folder at once are not coordinated; each publishes atomically, so the file
//! is never torn, but one may remove the other's temp file and fail its rename.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The Fotella-owned edit sidecar, one per folder beside the photos.
/// Chosen on 2026-10-30 (Phase 0 item 0.1): hidden so it travels with the
/// folder, the INI grammar so `LosslessIni` reads and writes it losslessly,
/// and a name of Fotella's own.
pub const FOTELLA_SIDECAR: &str = ".fotella.ini";

/// A state of the publish, passed to the fault hook as it is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// The intended text is in a fsynced temp file; nothing is published.
    Staged,
    /// The temp file was renamed into place and the folder fsynced.
    Published,
}

/// A hook called at each [`Stage`]. An `Err` aborts the save there, leaving
/// the disk exactly as a crash at that point would.
pub type FaultHook = dyn Fn(Stage) -> Result<(), String> + Send + Sync;

/// The hook that never faults.
// [claude-code 2026-10-31] Only tests call this (here and through lib.rs in
// tests/phase0_integrity_e2e.rs), so the binary target sees it unused.
#[allow(dead_code)]
pub fn no_fault(_: Stage) -> Result<(), String> {
    Ok(())
}

/// The file's bytes, or `None` if it does not exist.
pub fn read_optional(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

/// The bytes as UTF-8 text; a sidecar is never guessed at.
pub fn utf8<'a>(path: &Path, bytes: &'a [u8]) -> Result<&'a str, String> {
    std::str::from_utf8(bytes).map_err(|e| {
        format!(
            "{} is not UTF-8 ({e}); leaving it untouched",
            path.display()
        )
    })
}

/// The folder a sidecar path lives in, `.` for a bare name.
fn folder_of(path: &Path) -> PathBuf {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

static TEMPS: AtomicU64 = AtomicU64::new(0);

/// Write `text` to `path` durably: a same-folder temp file, fsynced, renamed
/// into place, and the folder fsynced, calling `fault` at each [`Stage`]. An
/// `Err` from `fault` returns at once with its reason and leaves the disk as
/// a crash there would: at `Staged` the temp file stays behind.
pub fn publish_with(
    path: &Path,
    text: &str,
    fault: &dyn Fn(Stage) -> Result<(), String>,
) -> Result<(), String> {
    let at = |stage: Stage| {
        fault(stage).map_err(|reason| {
            format!(
                "{}: the save stopped at {stage:?}: {reason}",
                path.display()
            )
        })
    };
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("{} has no file name", path.display()))?;
    let tmp = path.with_file_name(format!(
        "{name}.{}-{}.tmp",
        std::process::id(),
        TEMPS.fetch_add(1, Ordering::Relaxed)
    ));
    let io = |e: std::io::Error| format!("cannot write {}: {e}", path.display());
    let written = std::fs::File::create(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()).and_then(|()| f.sync_all()));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(io(e));
    }
    at(Stage::Staged)?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(io(e));
    }
    sync_folder(&folder_of(path)).map_err(io)?;
    at(Stage::Published)
}

/// Write `text` to `path` with the durable publish and no fault hook.
// [claude-code 2026-10-31] Only tests call this now that saves go through
// `publish_with`, so the binary target sees it unused.
#[allow(dead_code)]
pub fn publish(path: &Path, text: &str) -> Result<(), String> {
    publish_with(path, text, &no_fault)
}

/// Make a rename in `dir` durable. On Unix the directory itself is fsynced.
/// Inference: Windows cannot open a directory for fsync through `std`, and
/// NTFS journals the rename's metadata, so there it is a no-op.
fn sync_folder(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::fs::File::open(dir)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

/// Remove temp files an interrupted publish of `.fotella.ini` left in `dir`.
/// Only names of the form `.fotella.ini.<pid>-<n>.tmp` are touched.
pub fn remove_stale_temps(dir: &Path) -> Result<(), String> {
    let prefix = format!("{FOTELLA_SIDECAR}.");
    let entries =
        std::fs::read_dir(dir).map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(&prefix) && name.ends_with(".tmp") {
            std::fs::remove_file(entry.path())
                .map_err(|e| format!("cannot remove stale {}: {e}", entry.path().display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gf-sidecar-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A file of someone else's in the folder. Fotella must never touch it.
    const NOTES: &str = "[album]\r\nname=Trip\r\n[a.jpg]\r\nstar=yes\r\n";

    fn temps(dir: &Path) -> usize {
        std::fs::read_dir(dir)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".tmp")
            })
            .count()
    }

    #[test]
    fn a_publish_writes_only_its_own_file_and_leaves_no_temp() {
        let dir = tempdir("clean");
        std::fs::write(dir.join("notes.ini"), NOTES).unwrap();
        let path = dir.join(FOTELLA_SIDECAR);
        publish(&path, "[fotella.edit:a.jpg]\r\nexposure=1\r\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[fotella.edit:a.jpg]\r\nexposure=1\r\n"
        );
        assert_eq!(
            std::fs::read(dir.join("notes.ini")).unwrap(),
            NOTES.as_bytes()
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_publish_stopped_at_each_stage_leaves_other_files_identical() {
        for stage in [Stage::Staged, Stage::Published] {
            let dir = tempdir(&format!("fault-{stage:?}"));
            std::fs::write(dir.join("notes.ini"), NOTES).unwrap();
            let path = dir.join(FOTELLA_SIDECAR);
            publish(&path, "old\r\n").unwrap();
            let stop = |s: Stage| {
                if s == stage {
                    Err("injected".to_string())
                } else {
                    Ok(())
                }
            };
            let err = publish_with(&path, "new\r\n", &stop).unwrap_err();
            assert!(err.contains("injected"), "{err}");
            let want = match stage {
                Stage::Staged => "old\r\n",
                Stage::Published => "new\r\n",
            };
            assert_eq!(std::fs::read_to_string(&path).unwrap(), want, "{stage:?}");
            assert_eq!(
                temps(&dir),
                usize::from(stage == Stage::Staged),
                "{stage:?}"
            );
            assert_eq!(
                std::fs::read(dir.join("notes.ini")).unwrap(),
                NOTES.as_bytes(),
                "{stage:?}"
            );
            remove_stale_temps(&dir).unwrap();
            assert_eq!(temps(&dir), 0);
            assert_eq!(
                std::fs::read(dir.join("notes.ini")).unwrap(),
                NOTES.as_bytes()
            );
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn stale_temp_removal_touches_only_its_own_temp_files() {
        let dir = tempdir("stale");
        std::fs::write(dir.join("keep.txt.1-1.tmp"), "theirs").unwrap();
        std::fs::write(dir.join(".fotella.ini.1-1.tmp"), "ours").unwrap();
        remove_stale_temps(&dir).unwrap();
        assert!(dir.join("keep.txt.1-1.tmp").exists());
        assert!(!dir.join(".fotella.ini.1-1.tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
