//! File > Save, Save As, Save a Copy and Revert: writing an edited photo to
//! disk as a file (Picasa dossier 06).
//!
//! Save a Copy and Save As never touch the original. Save (in place) rewrites
//! the original JPEG, which Fotella's README guarantees it does not do ("the
//! original file is not rewritten"), so the menu keeps Save off until the
//! product owner rules on it. The engine below is complete and tested so the
//! ruling is a one-line change.
//!
//! Save protocol, backup first:
//! 1. copy the original bytes to `<folder>/.fotellaoriginals/<name>` (fsync,
//!    size verified, never over an existing backup: the first original wins);
//! 2. copy the edit record into `<folder>/.fotellaoriginals/.fotella.ini`
//!    (also first wins);
//! 3. bake the edits into a temp file in the folder and rename it over the
//!    original;
//! 4. clear the photo's edit stack in the main sidecar.
//!
//! Revert restores the backup bytes by atomic rename, puts the edit record
//! back in the main sidecar, and then removes the backup. A crash leaves the
//! backup in place until the original is restored.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use fotella_catalog::{is_export_directory, LosslessIni};
use fotella_edit::{EditStack, StackRecord};
use fotella_export::{EXPORT_DIR_NAME, EXPORT_MARKER_NAME};
use fotella_ui::edit::{EditStore, MetadataChoice};

use super::{locate, SidecarEdits};
use crate::sidecar::{self, FOTELLA_SIDECAR};

/// The folder beside a saved photo that holds its first original.
pub const BACKUP_DIR: &str = ".fotellaoriginals";

/// Copies tried before giving up: `-001` through `-999`.
const COPY_NAMES: u32 = 999;

static TEMPS: AtomicU64 = AtomicU64::new(0);

fn record_is_empty(record: &StackRecord) -> bool {
    match record {
        StackRecord::V1(s) => s.is_empty(),
        StackRecord::V2(s) => s.is_empty(),
        StackRecord::V3(s) => s.is_empty(),
    }
}

fn is_jpeg(path: &Path) -> bool {
    matches!(
        path.extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .as_deref(),
        Some("jpg" | "jpeg")
    )
}

/// Remove the backup directory if nothing but its sidecar lock is left.
fn remove_backup_dir(dir: &Path) {
    if !dir.join(FOTELLA_SIDECAR).exists() {
        let _ =
            std::fs::remove_file(dir.join(format!("{FOTELLA_SIDECAR}{}", sidecar::LOCK_SUFFIX)));
    }
    let _ = std::fs::remove_dir(dir);
}

fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    {
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
    }
}

/// A unique hidden temp name in `dir`.
fn temp_in(dir: &Path) -> PathBuf {
    dir.join(format!(
        ".fotella-save-{}-{}.tmp",
        std::process::id(),
        TEMPS.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Write `bytes` to a new temp file in `dir` and fsync it.
fn stage(dir: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    let temp = temp_in(dir);
    let result = (|| {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        f.write_all(bytes)?;
        f.sync_all()
    })();
    match result {
        Ok(()) => Ok(temp),
        Err(e) => {
            let _ = std::fs::remove_file(&temp);
            Err(format!("{}: {e}", temp.display()))
        }
    }
}

/// Atomically replace `dest` with the staged `temp`.
fn publish_over(temp: &Path, dest: &Path) -> Result<(), String> {
    std::fs::rename(temp, dest).map_err(|e| {
        let _ = std::fs::remove_file(temp);
        format!("{}: {e}", dest.display())
    })?;
    if let Some(dir) = dest.parent() {
        sync_dir(dir);
    }
    fotella_catalog::note_own_write(dest);
    Ok(())
}

/// Create `dest` as a new file holding `bytes`; `Ok(false)` if the name is
/// taken. A failed write removes the partial file.
fn create_new(dest: &Path, bytes: &[u8]) -> Result<bool, String> {
    let mut f = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dest)
    {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(false),
        Err(e) => return Err(format!("{}: {e}", dest.display())),
    };
    if let Err(e) = f.write_all(bytes).and_then(|_| f.sync_all()) {
        drop(f);
        let _ = std::fs::remove_file(dest);
        return Err(format!("{}: {e}", dest.display()));
    }
    if let Some(dir) = dest.parent() {
        sync_dir(dir);
    }
    fotella_catalog::note_own_write(dest);
    Ok(true)
}

impl SidecarEdits {
    /// The saved record baked into encoded bytes, with the photo's metadata
    /// carried as the export does. The export goes through the export
    /// directory; that file is read and removed, and a directory this call
    /// created is removed with it. Returns the bytes and the extension.
    fn bake(&self, photo: &Path) -> Result<(Vec<u8>, String), String> {
        let folder = photo.parent().ok_or("photo has no folder")?;
        let existed = is_export_directory(folder) || folder.join(EXPORT_DIR_NAME).exists();
        let file = self.export_saved_reported(photo, MetadataChoice::Keep)?;
        let bytes = std::fs::read(&file.path).map_err(|e| format!("{}: {e}", file.path.display()));
        let ext = file
            .path
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_else(|| "jpg".into());
        let _ = std::fs::remove_file(&file.path);
        if !existed {
            if let Some(dir) = file.path.parent() {
                let _ = std::fs::remove_file(dir.join(EXPORT_MARKER_NAME));
                let _ = std::fs::remove_dir(dir);
            }
        }
        Ok((bytes?, ext))
    }

    /// File > Save a Copy: `<stem>-001.<ext>` beside the photo, re-encoded with
    /// the edits baked in; the first free `-NNN`. The original is untouched.
    pub fn save_a_copy(&self, photo: &Path) -> Result<PathBuf, String> {
        let (bytes, ext) = self.bake(photo)?;
        let dir = photo.parent().ok_or("photo has no folder")?;
        let stem = photo
            .file_stem()
            .ok_or("photo has no file name")?
            .to_string_lossy();
        for n in 1..=COPY_NAMES {
            let out = dir.join(format!("{stem}-{n:03}.{ext}"));
            if create_new(&out, &bytes)? {
                return Ok(out);
            }
        }
        Err(format!("{COPY_NAMES} copies of {stem} already exist"))
    }

    /// File > Save As: the edited photo written to `dest`. The original is
    /// never `dest`. An existing `dest` is replaced only when `replace` is
    /// true, which the caller passes after the platform's own confirm.
    pub fn save_as(&self, photo: &Path, dest: &Path, replace: bool) -> Result<PathBuf, String> {
        let same = |a: &Path, b: &Path| match (a.canonicalize(), b.canonicalize()) {
            (Ok(a), Ok(b)) => a == b,
            _ => a == b,
        };
        if same(photo, dest) {
            return Err("Save As cannot write over the original; choose a new name".into());
        }
        let (bytes, ext) = self.bake(photo)?;
        let mut dest = dest.to_path_buf();
        match dest
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
        {
            None => {
                dest.set_extension(&ext);
            }
            Some(have) => {
                let norm = |e: &str| {
                    if e == "jpeg" {
                        "jpg".to_owned()
                    } else {
                        e.to_owned()
                    }
                };
                if norm(&have) != norm(&ext) {
                    return Err(format!(
                        "The saved file is a .{ext}; name it .{ext}, not .{have}"
                    ));
                }
            }
        }
        if same(photo, &dest) {
            return Err("Save As cannot write over the original; choose a new name".into());
        }
        let folder = dest.parent().filter(|p| !p.as_os_str().is_empty());
        let folder = folder.unwrap_or(Path::new("."));
        if replace {
            let temp = stage(folder, &bytes)?;
            publish_over(&temp, &dest)?;
        } else if !create_new(&dest, &bytes)? {
            return Err(format!("{} already exists", dest.display()));
        }
        Ok(dest)
    }

    /// File > Save, in place, backup first (see the module docs). The photo
    /// must be a JPEG with edits. Returns the backup's path.
    pub fn save_in_place(&self, photo: &Path) -> Result<PathBuf, String> {
        if !is_jpeg(photo) {
            return Err("Save rewrites JPEG files only; use Save a Copy".into());
        }
        let record = self.record(photo)?;
        if record_is_empty(&record) {
            return Err("This photo has no edits to save".into());
        }
        let (folder, name) = locate(photo)?;
        let backup_dir = folder.join(BACKUP_DIR);
        let backup = backup_dir.join(name);
        let backup_ini = backup_dir.join(FOTELLA_SIDECAR);
        let made_dir = !backup_dir.exists();
        let made_backup = !backup.exists();
        // Bake first: nothing on disk has changed yet if this fails.
        let (bytes, _) = self.bake(photo)?;
        let undo = |ini_written: bool| {
            if made_backup {
                let _ = std::fs::remove_file(&backup);
            }
            if ini_written {
                let _ = self.take_backup_record(&backup_ini, name);
            }
            if made_dir {
                remove_backup_dir(&backup_dir);
            }
        };
        std::fs::create_dir_all(&backup_dir)
            .map_err(|e| format!("{}: {e}", backup_dir.display()))?;
        // 1. The first original wins: an existing backup is never replaced.
        if made_backup {
            let original = std::fs::read(photo).map_err(|e| format!("{}: {e}", photo.display()))?;
            let result = create_new(&backup, &original).and_then(|_| {
                let size = std::fs::metadata(&backup).map(|m| m.len()).unwrap_or(0);
                if size == original.len() as u64 {
                    Ok(())
                } else {
                    Err(format!(
                        "{}: backup is {size} bytes, expected {}",
                        backup.display(),
                        original.len()
                    ))
                }
            });
            if let Err(e) = result {
                undo(false);
                return Err(e);
            }
        }
        // 2. The edit record moves with it, also first wins.
        let mut ini_written = false;
        if made_backup {
            let put = sidecar::with_file_lock(&backup_ini, |guard| {
                let bytes = sidecar::read_optional(&backup_ini)?;
                let mut ini = LosslessIni::parse(&match &bytes {
                    Some(b) => sidecar::utf8(&backup_ini, b)?.to_owned(),
                    None => String::new(),
                });
                fotella_edit::write_record(&mut ini, name, &record);
                guard.commit(&ini.to_string_lossless(), &sidecar::no_fault)
            });
            if let Err(e) = put {
                undo(false);
                return Err(e);
            }
            ini_written = true;
        }
        // 3. Atomic replace of the original.
        let published = stage(&folder, &bytes).and_then(|t| publish_over(&t, photo));
        if let Err(e) = published {
            undo(ini_written);
            return Err(e);
        }
        // 4. The edits are now in the pixels.
        self.persist(photo, |ini, name| {
            fotella_edit::write_record(ini, name, &StackRecord::V1(EditStack::new()));
        })?;
        Ok(backup)
    }

    /// Remove `name`'s record from the backup sidecar and return it; the file
    /// is deleted when nothing is left.
    fn take_backup_record(
        &self,
        backup_ini: &Path,
        name: &str,
    ) -> Result<Option<StackRecord>, String> {
        let Some(bytes) = sidecar::read_optional(backup_ini)? else {
            return Ok(None);
        };
        let mut ini = LosslessIni::parse(sidecar::utf8(backup_ini, &bytes)?);
        let record = fotella_edit::read_record(&ini, name).map_err(|e| e.to_string())?;
        sidecar::with_file_lock(backup_ini, |guard| {
            fotella_edit::write_record(&mut ini, name, &StackRecord::V1(EditStack::new()));
            let text = ini.to_string_lossless();
            if text.trim().is_empty() {
                std::fs::remove_file(backup_ini)
                    .map_err(|e| format!("{}: {e}", backup_ini.display()))
            } else {
                guard.commit(&text, &sidecar::no_fault)
            }
        })?;
        Ok((!record_is_empty(&record)).then_some(record))
    }

    /// File > Revert and Undo Save: restore the first original from
    /// `.fotellaoriginals`, put its edit record back in the main sidecar and
    /// remove the backup. Returns the restored photo.
    pub fn revert_saved(&self, photo: &Path) -> Result<PathBuf, String> {
        let (folder, name) = locate(photo)?;
        let backup_dir = folder.join(BACKUP_DIR);
        let backup = backup_dir.join(name);
        let backup_ini = backup_dir.join(FOTELLA_SIDECAR);
        let original = std::fs::read(&backup).map_err(|e| {
            format!(
                "No saved original for this photo ({}: {e})",
                backup.display()
            )
        })?;
        // The edit record first read, written only after the bytes are back.
        let record = match sidecar::read_optional(&backup_ini)? {
            Some(bytes) => {
                let ini = LosslessIni::parse(sidecar::utf8(&backup_ini, &bytes)?);
                Some(fotella_edit::read_record(&ini, name).map_err(|e| e.to_string())?)
            }
            None => None,
        };
        let temp = stage(&folder, &original)?;
        publish_over(&temp, photo)?;
        if let Some(record) = record.filter(|r| !record_is_empty(r)) {
            self.persist(photo, |ini, name| {
                fotella_edit::write_record(ini, name, &record)
            })?;
        }
        // Only now is the backup redundant.
        std::fs::remove_file(&backup).map_err(|e| format!("{}: {e}", backup.display()))?;
        self.take_backup_record(&backup_ini, name)?;
        remove_backup_dir(&backup_dir);
        Ok(photo.to_path_buf())
    }

    /// Whether `photo` has a saved original to revert to.
    pub fn has_saved_original(&self, photo: &Path) -> bool {
        locate(photo)
            .map(|(folder, name)| folder.join(BACKUP_DIR).join(name).is_file())
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fotella_edit::Op;

    fn tempdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gf-savefile-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A gradient JPEG, so a brightness edit moves real pixels.
    fn jpeg(dir: &Path, name: &str) -> PathBuf {
        let p = dir.join(name);
        let img = image::RgbImage::from_fn(48, 32, |x, y| {
            image::Rgb([(x * 4) as u8, (y * 6) as u8, 90])
        });
        img.save(&p).unwrap();
        p
    }

    fn edit(store: &SidecarEdits, p: &Path) {
        let mut s = store.load(p).unwrap();
        s.set(Op::Exposure(1.0)).unwrap();
        store.save(p, &s).unwrap();
    }

    fn pixels(p: &Path) -> Vec<u8> {
        image::open(p).unwrap().to_rgb8().into_raw()
    }

    fn mad(a: &[u8], b: &[u8]) -> f64 {
        assert_eq!(a.len(), b.len());
        a.iter()
            .zip(b)
            .map(|(x, y)| (*x as f64 - *y as f64).abs())
            .sum::<f64>()
            / a.len() as f64
    }

    /// The edited render, taken from the export path that produced it.
    fn render(store: &SidecarEdits, p: &Path) -> Vec<u8> {
        let f = store
            .export_saved_reported(p, MetadataChoice::Keep)
            .unwrap();
        let px = pixels(&f.path);
        std::fs::remove_dir_all(f.path.parent().unwrap()).unwrap();
        px
    }

    #[test]
    fn save_a_copy_writes_numbered_edited_copies_and_leaves_the_original() {
        let dir = tempdir("copy");
        let p = jpeg(&dir, "a.jpg");
        let original = std::fs::read(&p).unwrap();
        let store = SidecarEdits::new();
        edit(&store, &p);
        let want = render(&store, &p);
        let one = store.save_a_copy(&p).unwrap();
        assert_eq!(one, dir.join("a-001.jpg"));
        let two = store.save_a_copy(&p).unwrap();
        assert_eq!(two, dir.join("a-002.jpg"));
        assert!(mad(&pixels(&one), &want) < 3.0);
        assert!(
            mad(&pixels(&one), &pixels(&p)) > 5.0,
            "the copy carries the edit"
        );
        assert_eq!(std::fs::read(&p).unwrap(), original);
        assert!(
            !dir.join(EXPORT_DIR_NAME).exists(),
            "no export directory left"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn save_as_writes_the_given_path_and_refuses_the_original_and_silent_replacement() {
        let dir = tempdir("saveas");
        let p = jpeg(&dir, "a.jpg");
        let original = std::fs::read(&p).unwrap();
        let store = SidecarEdits::new();
        edit(&store, &p);
        let want = render(&store, &p);
        let other = tempdir("saveas-elsewhere");
        let dest = other.join("renamed.jpg");
        assert_eq!(store.save_as(&p, &dest, false).unwrap(), dest);
        assert!(mad(&pixels(&dest), &want) < 3.0);
        let first = std::fs::read(&dest).unwrap();
        assert!(store
            .save_as(&p, &dest, false)
            .unwrap_err()
            .contains("already exists"));
        assert_eq!(std::fs::read(&dest).unwrap(), first);
        assert!(store
            .save_as(&p, &p, true)
            .unwrap_err()
            .contains("over the original"));
        assert!(store.save_as(&p, &other.join("x.png"), false).is_err());
        // A confirmed replacement is allowed.
        std::fs::write(&dest, b"old").unwrap();
        store.save_as(&p, &dest, true).unwrap();
        assert!(mad(&pixels(&dest), &want) < 3.0);
        assert_eq!(std::fs::read(&p).unwrap(), original);
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&other).unwrap();
    }

    #[test]
    fn save_backs_up_the_original_bakes_the_edit_and_empties_the_stack() {
        let dir = tempdir("save");
        let p = jpeg(&dir, "a.jpg");
        let original = std::fs::read(&p).unwrap();
        let store = SidecarEdits::new();
        edit(&store, &p);
        let want = render(&store, &p);
        let backup = store.save_in_place(&p).unwrap();
        assert_eq!(backup, dir.join(BACKUP_DIR).join("a.jpg"));
        assert_eq!(std::fs::read(&backup).unwrap(), original);
        assert!(mad(&pixels(&p), &want) < 3.0);
        assert_ne!(std::fs::read(&p).unwrap(), original);
        let fresh = SidecarEdits::new();
        assert!(record_is_empty(&fresh.load_record(&p).unwrap()));
        let ini = std::fs::read_to_string(dir.join(BACKUP_DIR).join(FOTELLA_SIDECAR)).unwrap();
        assert!(ini.contains("[fotella.edit:a.jpg]"), "{ini}");
        assert!(!dir.join(EXPORT_DIR_NAME).exists());
        assert!(!dir.read_dir().unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn revert_restores_the_original_bytes_the_edit_and_removes_the_backup() {
        let dir = tempdir("revert");
        let p = jpeg(&dir, "a.jpg");
        let original = std::fs::read(&p).unwrap();
        let store = SidecarEdits::new();
        edit(&store, &p);
        let edited = store.load(&p).unwrap();
        store.save_in_place(&p).unwrap();
        assert!(store.has_saved_original(&p));
        store.revert_saved(&p).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), original);
        assert_eq!(SidecarEdits::new().load(&p).unwrap().ops(), edited.ops());
        assert!(
            !dir.join(BACKUP_DIR).exists(),
            "backup and its directory are gone"
        );
        assert!(!store.has_saved_original(&p));
        assert!(store.revert_saved(&p).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn saving_twice_keeps_the_first_original() {
        let dir = tempdir("twice");
        let p = jpeg(&dir, "a.jpg");
        let original = std::fs::read(&p).unwrap();
        let store = SidecarEdits::new();
        edit(&store, &p);
        let first_edit = store.load(&p).unwrap();
        store.save_in_place(&p).unwrap();
        let after_first = std::fs::read(&p).unwrap();
        let mut s = store.load(&p).unwrap();
        s.set(Op::Exposure(-0.5)).unwrap();
        store.save(&p, &s).unwrap();
        store.save_in_place(&p).unwrap();
        assert_ne!(
            std::fs::read(&p).unwrap(),
            after_first,
            "the second save rewrote the file"
        );
        assert_eq!(
            std::fs::read(dir.join(BACKUP_DIR).join("a.jpg")).unwrap(),
            original
        );
        store.revert_saved(&p).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), original);
        assert_eq!(store.load(&p).unwrap().ops(), first_edit.ops());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn save_refuses_a_photo_with_no_edits_and_a_non_jpeg_and_writes_nothing() {
        let dir = tempdir("refuse");
        let p = jpeg(&dir, "a.jpg");
        let store = SidecarEdits::new();
        assert!(store.save_in_place(&p).unwrap_err().contains("no edits"));
        let png = dir.join("b.png");
        image::RgbImage::new(4, 4).save(&png).unwrap();
        assert!(store.save_in_place(&png).unwrap_err().contains("JPEG"));
        assert!(!dir.join(BACKUP_DIR).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
