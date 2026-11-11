//! Startup recovery for the library index (`library.sqlite`).
//!
//! The index is a projection of the sidecars and the files, so it can always
//! be rebuilt. A damaged index is moved aside, never deleted, under the name
//! `<name>.quarantine-<unix-seconds>` (its `-wal` and `-shm` siblings get the
//! same suffix after their own names), and a fresh index is created; the
//! controller's first tick rescans every root into it. An index written by a
//! newer Fotella is not moved without the user's word. Nothing here ends the
//! process: every outcome is something the window shows.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fotella_catalog::{CatalogError, CatalogIndex};

/// How old a quarantined index must be before it is offered for removal.
pub const QUARANTINE_RETENTION: Duration = Duration::from_secs(30 * 24 * 60 * 60);

const QUARANTINE_TAG: &str = ".quarantine-";
const SIBLINGS: [&str; 3] = ["", "-wal", "-shm"];

/// What startup found at the index path and did about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexStartup {
    /// The index opened and passed the integrity check (or did not exist and
    /// was created).
    Healthy,
    /// The index was damaged; it was moved aside and a fresh one created.
    Rebuilt {
        /// The quarantined files, the main file first.
        quarantined: Vec<PathBuf>,
        /// Why the old index was refused.
        reason: String,
    },
    /// The index was written by a newer Fotella. Nothing was changed.
    NewerSchema { found: i32, supported: i32 },
    /// The index could not be opened or rebuilt. The old file is in place.
    RebuildFailed { reason: String },
}

/// Test seams for [`open_or_rebuild_index_with`]. Not an API.
#[doc(hidden)]
#[derive(Debug, Default, Clone)]
pub struct RecoveryFaults {
    /// Refuse every quarantine rename, as a read-only directory would.
    pub fail_rename: bool,
    /// Use this as the integrity check's result instead of running it.
    pub integrity: Option<String>,
}

/// Open the index at `index_path` once at startup, quarantining and
/// rebuilding it if it is damaged. Runs `PRAGMA integrity_check` once.
pub fn open_or_rebuild_index(index_path: &Path, now: SystemTime) -> IndexStartup {
    open_or_rebuild_index_with(index_path, now, &RecoveryFaults::default())
}

/// [`open_or_rebuild_index`] with test seams.
#[doc(hidden)]
pub fn open_or_rebuild_index_with(
    index_path: &Path,
    now: SystemTime,
    faults: &RecoveryFaults,
) -> IndexStartup {
    // Read-only first, so a refused file is judged before any write, and so
    // no read-write close checkpoints the -wal away before it is quarantined.
    match fotella_catalog::probe_index(index_path) {
        Ok(()) => {}
        Err(CatalogError::SchemaTooNew { found, supported }) => {
            return IndexStartup::NewerSchema { found, supported }
        }
        Err(error) if is_damage(&error) => {
            return quarantine_and_rebuild(index_path, now, error.to_string(), faults)
        }
        Err(error) => {
            return IndexStartup::RebuildFailed {
                reason: format!("cannot read the library index: {error}"),
            }
        }
    }
    let exists = std::fs::metadata(index_path).is_ok_and(|m| m.len() > 0);
    if exists {
        let integrity = match &faults.integrity {
            Some(result) => Ok(result.clone()),
            None => fotella_catalog::integrity_check_file(index_path),
        };
        match integrity {
            Ok(result) if result == "ok" => {}
            Ok(result) => {
                let reason = format!("integrity check failed: {result}");
                return quarantine_and_rebuild(index_path, now, reason, faults);
            }
            // The check hit the damage itself. Busy, locked or I/O errors are
            // not damage: the read-write open below decides those.
            Err(error) if error.is_corruption() => {
                let reason = format!("integrity check failed: {error}");
                return quarantine_and_rebuild(index_path, now, reason, faults);
            }
            Err(_) => {}
        }
    }
    match CatalogIndex::open(index_path) {
        Ok(_) => IndexStartup::Healthy,
        Err(CatalogError::SchemaTooNew { found, supported }) => {
            IndexStartup::NewerSchema { found, supported }
        }
        Err(error) if is_damage(&error) => {
            quarantine_and_rebuild(index_path, now, error.to_string(), faults)
        }
        Err(error) => IndexStartup::RebuildFailed {
            reason: format!("cannot open the library index: {error}"),
        },
    }
}

/// The Rebuild action for an index written by a newer Fotella: quarantine it
/// (the newer file is kept) and create a fresh one.
pub fn rebuild_after_newer(index_path: &Path, now: SystemTime) -> IndexStartup {
    rebuild_after_newer_with(index_path, now, &RecoveryFaults::default())
}

/// [`rebuild_after_newer`] with test seams.
#[doc(hidden)]
pub fn rebuild_after_newer_with(
    index_path: &Path,
    now: SystemTime,
    faults: &RecoveryFaults,
) -> IndexStartup {
    quarantine_and_rebuild(
        index_path,
        now,
        "written by a newer Fotella; rebuilt on request".to_owned(),
        faults,
    )
}

/// Damage that a rebuild answers: an unusable file or a corrupt database.
fn is_damage(error: &CatalogError) -> bool {
    matches!(error, CatalogError::SchemaUnusable { .. }) || error.is_corruption()
}

fn sibling(index_path: &Path, ext: &str) -> PathBuf {
    let mut name = index_path.as_os_str().to_owned();
    name.push(ext);
    PathBuf::from(name)
}

fn quarantine_name(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn quarantine_and_rebuild(
    index_path: &Path,
    now: SystemTime,
    reason: String,
    faults: &RecoveryFaults,
) -> IndexStartup {
    let present: Vec<PathBuf> = SIBLINGS
        .iter()
        .map(|ext| sibling(index_path, ext))
        .filter(|p| p.symlink_metadata().is_ok())
        .collect();
    let secs = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    // One suffix free for every file, so the set stays together.
    let mut suffix = format!("{QUARANTINE_TAG}{secs}");
    let mut counter = 1u32;
    while present
        .iter()
        .any(|p| quarantine_name(p, &suffix).symlink_metadata().is_ok())
    {
        suffix = format!("{QUARANTINE_TAG}{secs}-{counter}");
        counter += 1;
    }
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    for from in &present {
        let to = quarantine_name(from, &suffix);
        let renamed = fotella_core::rename_no_replace_with(from, &to, || {
            if faults.fail_rename {
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "rename refused by the test seam",
                ))
            } else {
                Ok(())
            }
        });
        if let Err(error) = renamed {
            let undo = undo_moves(&moved);
            return IndexStartup::RebuildFailed {
                reason: format!(
                    "the damaged library index ({reason}) could not be moved aside: cannot rename \
                     {} to {}: {error}{undo}",
                    from.display(),
                    to.display()
                ),
            };
        }
        moved.push((from.clone(), to));
    }
    match CatalogIndex::open(index_path) {
        Ok(_) => IndexStartup::Rebuilt {
            quarantined: moved.into_iter().map(|(_, to)| to).collect(),
            reason,
        },
        Err(error) => {
            // Every file that was there has been moved, so anything at these
            // names now is what the failed open just created. Remove that,
            // then put the old files back where they were.
            for ext in SIBLINGS {
                let _ = std::fs::remove_file(sibling(index_path, ext));
            }
            let undo = undo_moves(&moved);
            IndexStartup::RebuildFailed {
                reason: format!("a fresh library index could not be created: {error}{undo}"),
            }
        }
    }
}

/// Put moved files back, last first. Returns a note naming any that stayed.
fn undo_moves(moved: &[(PathBuf, PathBuf)]) -> String {
    let mut stuck = Vec::new();
    for (from, to) in moved.iter().rev() {
        if fotella_core::rename_no_replace(to, from).is_err() {
            stuck.push(to.display().to_string());
        }
    }
    if stuck.is_empty() {
        String::new()
    } else {
        format!("; still quarantined: {}", stuck.join(", "))
    }
}

/// The quarantine time encoded in `path`'s name, if `path` is a quarantine
/// sibling of `index_path` in the same directory.
fn quarantine_secs(index_path: &Path, path: &Path) -> Option<u64> {
    if path.parent()? != index_path.parent()? {
        return None;
    }
    let base = index_path.file_name()?.to_str()?;
    let name = path.file_name()?.to_str()?;
    let rest = SIBLINGS
        .iter()
        .find_map(|ext| name.strip_prefix(&format!("{base}{ext}{QUARANTINE_TAG}")))?;
    let digits = rest.split('-').next()?;
    let tail = &rest[digits.len()..];
    let counter_ok =
        tail.is_empty() || (tail.len() > 1 && tail[1..].bytes().all(|b| b.is_ascii_digit()));
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) || !counter_ok {
        return None;
    }
    digits.parse().ok()
}

/// Quarantined index files older than [`QUARANTINE_RETENTION`], with their
/// age, oldest first. The age comes from the time in the name, because a
/// rename keeps the file's modification time.
pub fn list_quarantined(index_path: &Path) -> Vec<(PathBuf, Duration)> {
    list_quarantined_at(index_path, SystemTime::now(), QUARANTINE_RETENTION)
}

/// [`list_quarantined`] at `now`, for files at least `min_age` old.
pub fn list_quarantined_at(
    index_path: &Path,
    now: SystemTime,
    min_age: Duration,
) -> Vec<(PathBuf, Duration)> {
    let Some(dir) = index_path.parent() else {
        return Vec::new();
    };
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    let now_secs = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<(PathBuf, Duration)> = read
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let path = index_path.with_file_name(entry.file_name());
            let secs = quarantine_secs(index_path, &path)?;
            let age = Duration::from_secs(now_secs.saturating_sub(secs));
            (age >= min_age).then_some((path, age))
        })
        .collect();
    found.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    found
}

/// The UTC day `age` before `now`, as YYYY-MM-DD.
pub fn quarantine_date(now: SystemTime, age: Duration) -> String {
    let secs = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let days = (secs.saturating_sub(age.as_secs()) / 86_400) as i64;
    // Civil date from a day count since 1970-01-01 (Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Remove one quarantined file, on the user's action. Refuses any path that
/// is not a quarantine sibling of `index_path`.
pub fn remove_quarantined(index_path: &Path, path: &Path) -> io::Result<()> {
    if quarantine_secs(index_path, path).is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "{} is not a quarantined copy of {}",
                path.display(),
                index_path.display()
            ),
        ));
    }
    std::fs::remove_file(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "fotella-index-recovery-unit-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    const DAY: u64 = 24 * 60 * 60;

    #[test]
    fn quarantine_date_is_the_utc_day() {
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        assert_eq!(quarantine_date(now, Duration::ZERO), "2023-11-14");
        assert_eq!(quarantine_date(now, Duration::from_secs(DAY)), "2023-11-13");
        assert_eq!(quarantine_date(UNIX_EPOCH, Duration::ZERO), "1970-01-01");
    }

    #[test]
    fn list_quarantined_lists_only_old_siblings() {
        let dir = tempdir("list");
        let index = dir.join("library.sqlite");
        let now = UNIX_EPOCH + Duration::from_secs(100 * DAY);
        let old = format!("library.sqlite.quarantine-{}", 60 * DAY);
        let old_wal = format!("library.sqlite-wal.quarantine-{}-1", 60 * DAY);
        let young = format!("library.sqlite.quarantine-{}", 90 * DAY);
        for name in [&old, &old_wal, &young] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        // Not quarantine siblings.
        std::fs::write(dir.join("other.sqlite.quarantine-1"), b"x").unwrap();
        std::fs::write(dir.join("library.sqlite.quarantine-abc"), b"x").unwrap();
        std::fs::write(&index, b"x").unwrap();
        let listed = list_quarantined_at(&index, now, QUARANTINE_RETENTION);
        let names: Vec<_> = listed
            .iter()
            .map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        // Same age, so path order: "-wal" sorts before ".quarantine".
        assert_eq!(names, vec![old_wal.clone(), old.clone()]);
        assert_eq!(listed[0].1, Duration::from_secs(40 * DAY));
        let all = list_quarantined_at(&index, now, Duration::ZERO);
        assert_eq!(all.len(), 3);
    }

    #[test]
    fn remove_quarantined_refuses_non_siblings() {
        let dir = tempdir("remove");
        let index = dir.join("library.sqlite");
        std::fs::write(&index, b"live").unwrap();
        let q = dir.join("library.sqlite.quarantine-5");
        std::fs::write(&q, b"old").unwrap();
        let other = dir.join("notes.txt");
        std::fs::write(&other, b"keep").unwrap();
        let elsewhere = tempdir("remove-elsewhere").join("library.sqlite.quarantine-5");
        std::fs::write(&elsewhere, b"keep").unwrap();

        assert!(remove_quarantined(&index, &index).is_err());
        assert!(remove_quarantined(&index, &other).is_err());
        assert!(remove_quarantined(&index, &elsewhere).is_err());
        assert!(index.exists() && other.exists() && elsewhere.exists());
        remove_quarantined(&index, &q).unwrap();
        assert!(!q.exists());
    }
}
