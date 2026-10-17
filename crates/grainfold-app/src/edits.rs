//! The lightbox's [`EditStore`], backed by the folder's `.picasa.ini`.
//!
//! A photo's edit stack and its undo journal go through
//! `grainfold_edit::{read_stack, write_stack}` into the `.picasa.ini` beside
//! the photo, keyed by the photo's file name. That file may be the user's real
//! Picasa sidecar, so it is read as UTF-8 and never guessed at, and a save
//! writes a temporary file in the same folder and renames it over, so a crash
//! mid-save leaves the old sidecar whole rather than half written.
//!
//! Export decodes the original at full resolution, applies the stack and
//! writes `<stem>-grainfold.<ext>` beside it, or `<stem>-grainfold-2.<ext>`
//! and so on when that name is taken. `export_rgba` refuses to overwrite, so
//! a race with another writer costs a number, never a photo.

use std::path::{Path, PathBuf};

use grainfold_catalog::PicasaIni;
use grainfold_edit::EditStack;
use grainfold_export::{export_rgba, ExportError, ExportFormat};
use grainfold_ui::edit::EditStore;

use crate::thumbs::decode;

const SIDECAR: &str = ".picasa.ini";
/// Export names tried before giving up, `-grainfold` through `-grainfold-999`.
const EXPORT_NAMES: u32 = 999;

pub struct SidecarEdits;

impl EditStore for SidecarEdits {
    fn load(&self, photo: &Path) -> Result<EditStack, String> {
        let (sidecar, name) = locate(photo)?;
        let ini = read_ini(&sidecar)?;
        grainfold_edit::read_stack(&ini, name).map_err(|e| format!("{}: {e}", sidecar.display()))
    }

    fn save(&self, photo: &Path, stack: &EditStack) -> Result<(), String> {
        let (sidecar, name) = locate(photo)?;
        let mut ini = read_ini(&sidecar)?;
        grainfold_edit::write_stack(&mut ini, name, stack);
        let tmp = sidecar.with_file_name(format!("{SIDECAR}.grainfold-{}.tmp", std::process::id()));
        std::fs::write(&tmp, ini.to_string_lossless())
            .and_then(|()| std::fs::rename(&tmp, &sidecar))
            .map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                format!("cannot write {}: {e}", sidecar.display())
            })
    }

    fn export(&self, photo: &Path, stack: &EditStack) -> Result<PathBuf, String> {
        let d = decode(photo, u32::MAX)?;
        let (width, height, rgba) = grainfold_edit::apply(stack, d.width, d.height, &d.rgba);
        let stem = photo.file_stem().ok_or("photo has no file name")?.to_string_lossy();
        let ext = photo.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        let (format, ext) = match ext.as_str() {
            "png" => (ExportFormat::Png, "png"),
            "jpeg" => (ExportFormat::Jpeg, "jpeg"),
            _ => (ExportFormat::Jpeg, "jpg"),
        };
        for n in 1..=EXPORT_NAMES {
            let suffix = if n == 1 { String::new() } else { format!("-{n}") };
            let out = photo.with_file_name(format!("{stem}-grainfold{suffix}.{ext}"));
            match export_rgba(width, height, &rgba, format, &out) {
                Ok(()) => return Ok(out),
                Err(ExportError::DestinationExists { .. }) => continue,
                Err(e) => return Err(e.to_string()),
            }
        }
        Err(format!("{EXPORT_NAMES} exports of {stem} already exist"))
    }
}

/// The sidecar beside `photo` and the section name the photo is keyed by.
fn locate(photo: &Path) -> Result<(PathBuf, &str), String> {
    let name = photo
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("{} has no UTF-8 file name", photo.display()))?;
    Ok((photo.with_file_name(SIDECAR), name))
}

/// The parsed sidecar, or an empty one if the folder has none yet.
fn read_ini(sidecar: &Path) -> Result<PicasaIni, String> {
    match std::fs::read(sidecar) {
        Ok(bytes) => std::str::from_utf8(&bytes)
            .map(PicasaIni::parse)
            .map_err(|e| format!("{} is not UTF-8 ({e}); leaving it untouched", sidecar.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(PicasaIni::parse("")),
        Err(e) => Err(format!("cannot read {}: {e}", sidecar.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use grainfold_edit::Op;

    fn tempdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gf-edits-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn photo(dir: &Path, name: &str) -> PathBuf {
        let p = dir.join(name);
        image::RgbImage::from_pixel(40, 20, image::Rgb([60, 60, 60])).save(&p).unwrap();
        p
    }

    #[test]
    fn an_edit_and_its_undo_survive_a_fresh_store_and_keep_picasa_keys() {
        let dir = tempdir("persist");
        let p = photo(&dir, "a.png");
        let picasa = "[a.png]\r\nstar=yes\r\n[.album:x]\r\nname=Trip\r\n";
        std::fs::write(dir.join(SIDECAR), picasa).unwrap();

        let mut stack = SidecarEdits.load(&p).unwrap();
        assert!(stack.is_empty() && stack.journal_is_empty());
        stack.set(Op::Exposure(1.5)).unwrap();
        SidecarEdits.save(&p, &stack).unwrap();
        drop(stack);

        // Nothing carried over but the file: a new store, a new read.
        let text = std::fs::read_to_string(dir.join(SIDECAR)).unwrap();
        assert!(text.starts_with(picasa), "Picasa's own lines are untouched:\n{text}");
        let mut again = SidecarEdits.load(&p).unwrap();
        assert_eq!(again.get(grainfold_edit::OpKind::Exposure), Some(Op::Exposure(1.5)));
        assert_eq!(again.journal().len(), 1);
        assert!(again.undo().unwrap().is_some());
        assert!(again.is_empty());
        SidecarEdits.save(&p, &again).unwrap();
        let undone = SidecarEdits.load(&p).unwrap();
        assert!(undone.is_empty() && undone.journal_is_empty());
        assert!(!dir.read_dir().unwrap().any(|e| e.unwrap().file_name().to_string_lossy().ends_with(".tmp")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_non_utf8_sidecar_is_an_error_and_is_not_rewritten() {
        let dir = tempdir("latin1");
        let p = photo(&dir, "a.png");
        let bytes = b"[a.png]\r\ncaption=caf\xe9\r\n";
        std::fs::write(dir.join(SIDECAR), bytes).unwrap();
        assert!(SidecarEdits.load(&p).is_err());
        assert!(SidecarEdits.save(&p, &EditStack::new()).is_err());
        assert_eq!(std::fs::read(dir.join(SIDECAR)).unwrap(), bytes);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn export_writes_a_brighter_new_file_and_never_overwrites() {
        let dir = tempdir("export");
        let p = photo(&dir, "a.png");
        let source = std::fs::read(&p).unwrap();
        let mut stack = EditStack::new();
        stack.set(Op::Exposure(1.0)).unwrap();

        let first = SidecarEdits.export(&p, &stack).unwrap();
        assert_eq!(first, dir.join("a-grainfold.png"));
        let second = SidecarEdits.export(&p, &stack).unwrap();
        assert_eq!(second, dir.join("a-grainfold-2.png"), "an existing export is skipped, not replaced");
        assert_eq!(std::fs::read(&p).unwrap(), source, "the source photo is unchanged");

        let out = grainfold_image::decode_file(&first).unwrap();
        assert_eq!((out.width, out.height), (40, 20));
        assert!(out.rgba[0] > 60, "one stop brighter, got {}", out.rgba[0]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
