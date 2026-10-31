//! The cutover from Picasa's `.picasa.ini` to Fotella's own `.fotella.ini`.
//!
//! Fotella once stored its edit records inside the folder's `.picasa.ini`.
//! That file belongs to Picasa, so Fotella now keeps its records in a sidecar
//! of its own beside it and never writes `.picasa.ini` again. This module owns
//! the one-time move of a folder's records and the durable publish every later
//! write of `.fotella.ini` goes through.
//!
//! # What moves
//!
//! The recognized records are the sections `fotella_edit` reads and writes for
//! a photo: `fotella.edit:<file>`, `fotella.undo:<file>` and
//! `fotella.redo:<file>`, plus the pre-rename spellings `grainfold.edit:`,
//! `grainfold.undo:` and `grainfold.redo:` that its reader still falls back to.
//! Their lines are copied byte for byte (header, keys and values, version and
//! recipe keys included); only the line terminator follows the target file.
//! Picasa's own sections (stars, captions, faces, albums) are never copied:
//! they stay in `.picasa.ini` and are not Fotella's.
//!
//! # The state machine
//!
//! A cutover passes through four named states, and the fault hook is called as
//! each is reached:
//!
//! 1. [`Stage::Staged`]: the intended `.fotella.ini` text is written to a temp
//!    file in the same folder and fsynced. Nothing is published yet.
//! 2. [`Stage::Published`]: the temp file is renamed over `.fotella.ini` and
//!    the folder is fsynced.
//! 3. [`Stage::Verified`]: the published file is reopened, parsed, and its
//!    recognized records compared with what was intended, and `.picasa.ini` is
//!    re-read and found byte-identical to what the cutover started from.
//! 4. [`Stage::Complete`]: the completion marker is published.
//!
//! The completion marker is the key `cutover=complete` in a `[Fotella]`
//! section of `.fotella.ini` itself, republished by a second atomic write
//! (temp, fsync, rename, fsync folder). Keeping it in the same file means the
//! records and the marker can never disagree about which file they describe:
//! a marker file beside the sidecar could survive the sidecar's deletion and
//! vouch for records that are gone. Because the marker is written only after
//! the records were verified on disk, a marker on disk proves they were.
//!
//! An interruption at any state is resumed by running the cutover again. A
//! stale temp file is removed; a published but unmarked `.fotella.ini` whose
//! records match `.picasa.ini` is kept and republished with the marker; one
//! whose records differ is a conflict. Every stop point converges to the same
//! bytes.
//!
//! # Conflicts
//!
//! A conflict is never resolved silently. The folder's cutover refuses, writes
//! nothing, and returns [`CutoverError::Conflict`] naming the photos:
//! `.picasa.ini` holding both a current and a legacy section of one kind for a
//! photo with different payloads, or an unmarked `.fotella.ini` already
//! holding a record for a photo whose content differs from `.picasa.ini`'s.
//!
//! Inference, not tested: cutovers within one process are serialized by a
//! process-wide lock, but two Fotella processes cutting over the same folder at
//! once are not coordinated; each publishes atomically, so the file is never
//! torn, but one may remove the other's temp file and fail its rename.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use fotella_catalog::ini::Line;
use fotella_catalog::PicasaIni;

/// The Fotella-owned edit sidecar, one per folder beside the photos.
/// Chosen on 2026-10-30 (Phase 0 item 0.1): hidden like Picasa's own file so it
/// travels with the folder, the same INI grammar so `PicasaIni` reads and
/// writes it losslessly, and a distinct name so Fotella never writes
/// `.picasa.ini` again. Picasa ignores it.
pub const FOTELLA_SIDECAR: &str = ".fotella.ini";

/// Picasa's own sidecar. Fotella reads it and never writes it.
pub const PICASA_SIDECAR: &str = ".picasa.ini";

/// The section of `.fotella.ini` that holds the completion marker.
pub const MARKER_SECTION: &str = "Fotella";
/// The marker's key and value.
pub const MARKER_KEY: &str = "cutover";
pub const MARKER_DONE: &str = "complete";

/// The record prefixes, current then legacy, in the order edit, undo, redo.
/// The legacy spellings are private in `fotella_edit::sidecar`, so they are
/// repeated here; the current ones are its public constants.
const CURRENT: [&str; 3] = [
    fotella_edit::EDIT_SECTION_PREFIX,
    fotella_edit::UNDO_SECTION_PREFIX,
    fotella_edit::REDO_SECTION_PREFIX,
];
const LEGACY: [&str; 3] = ["grainfold.edit:", "grainfold.undo:", "grainfold.redo:"];
const KINDS: [&str; 3] = ["edit", "undo", "redo"];

/// A state of the cutover, passed to the fault hook as it is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// The intended text is in a fsynced temp file; nothing is published.
    Staged,
    /// The temp file was renamed into place and the folder fsynced.
    Published,
    /// The published file was reopened and its records checked.
    Verified,
    /// The completion marker was published.
    Complete,
}

/// A hook called at each [`Stage`]. An `Err` aborts the cutover there, leaving
/// the disk exactly as a crash at that point would.
pub type FaultHook = dyn Fn(Stage) -> Result<(), String> + Send + Sync;

/// The hook that never faults.
// [claude-code 2026-10-31] Only tests call this (here and through lib.rs in
// tests/phase0_integrity_e2e.rs), so the binary target sees it unused.
#[allow(dead_code)]
pub fn no_fault(_: Stage) -> Result<(), String> {
    Ok(())
}

/// What a successful cutover did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CutoverOutcome {
    /// `.fotella.ini` was already marked complete; nothing was read or written
    /// beyond that check.
    AlreadyComplete,
    /// The cutover ran to completion. `copied` names the photos whose records
    /// were copied out of `.picasa.ini` by this run.
    Completed { copied: Vec<String> },
}

/// One photo that blocks a folder's cutover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Conflict {
    /// `.picasa.ini` holds both the current and the legacy section of `kind`
    /// (`edit`, `undo` or `redo`) for `photo`, with different payloads.
    LegacyAndCurrent { photo: String, kind: &'static str },
    /// An unmarked `.fotella.ini` already holds a record for `photo` that
    /// differs from `.picasa.ini`'s.
    FotellaDiffers { photo: String },
}

/// Why a cutover did not complete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CutoverError {
    /// The folder refuses to cut over; nothing was written.
    Conflict(Vec<Conflict>),
    /// The fault hook stopped the cutover at `stage`.
    Fault { stage: Stage, reason: String },
    /// A read, write or verification failed.
    Io(String),
}

impl std::fmt::Display for Conflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Conflict::LegacyAndCurrent { photo, kind } => write!(
                f,
                "{photo}: {PICASA_SIDECAR} holds both a current and a legacy {kind} section with different contents"
            ),
            Conflict::FotellaDiffers { photo } => write!(
                f,
                "{photo}: {FOTELLA_SIDECAR} already holds a record that differs from {PICASA_SIDECAR}'s"
            ),
        }
    }
}

impl std::fmt::Display for CutoverError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CutoverError::Conflict(conflicts) => {
                write!(f, "sidecar cutover conflict, nothing was written: ")?;
                for (i, c) in conflicts.iter().enumerate() {
                    if i > 0 {
                        f.write_str("; ")?;
                    }
                    write!(f, "{c}")?;
                }
                Ok(())
            }
            CutoverError::Fault { stage, reason } => {
                write!(f, "sidecar cutover stopped at {stage:?}: {reason}")
            }
            CutoverError::Io(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for CutoverError {}

/// One section's payload: its keys, trimmed, and values, exactly as stored.
type Payload = Vec<(String, String)>;

/// One photo's recognized sections, current and legacy, per kind.
#[derive(Debug, Clone, Default, PartialEq)]
struct Record {
    current: [Option<Payload>; 3],
    legacy: [Option<Payload>; 3],
}

impl Record {
    /// What `fotella_edit` would read: the current section, else the legacy.
    fn resolved(&self) -> [Option<&Payload>; 3] {
        std::array::from_fn(|k| self.current[k].as_ref().or(self.legacy[k].as_ref()))
    }
}

/// `name`'s photo and kind, and whether it is a legacy spelling, if it is a
/// recognized record section.
fn recognized(name: &str) -> Option<(&str, usize, bool)> {
    for k in 0..3 {
        if let Some(photo) = name.strip_prefix(CURRENT[k]) {
            return Some((photo, k, false));
        }
        if let Some(photo) = name.strip_prefix(LEGACY[k]) {
            return Some((photo, k, true));
        }
    }
    None
}

/// Every photo's recognized record in `ini`.
fn records(ini: &PicasaIni) -> BTreeMap<String, Record> {
    let mut out: BTreeMap<String, Record> = BTreeMap::new();
    for name in ini.section_names() {
        let Some((photo, k, legacy)) = recognized(name) else {
            continue;
        };
        let Some(section) = ini.section(name) else {
            continue;
        };
        let payload: Payload = section
            .entries()
            .iter()
            .map(|(key, value)| (key.trim().to_string(), value.to_string()))
            .collect();
        let record = out.entry(photo.to_string()).or_default();
        if legacy {
            record.legacy[k] = Some(payload);
        } else {
            record.current[k] = Some(payload);
        }
    }
    out
}

/// The resolved records of every photo, for comparing two files.
fn resolved_all(records: &BTreeMap<String, Record>) -> BTreeMap<&str, [Option<&Payload>; 3]> {
    records
        .iter()
        .map(|(p, r)| (p.as_str(), r.resolved()))
        .collect()
}

/// Whether `ini` carries the completion marker.
pub fn is_complete(ini: &PicasaIni) -> bool {
    ini.section(MARKER_SECTION)
        .and_then(|s| s.get(MARKER_KEY).map(|v| v.trim() == MARKER_DONE))
        .unwrap_or(false)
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

/// The line terminator `PicasaIni::parse` would detect in `text`.
fn newline_of(text: &str) -> &'static str {
    if text.contains('\n') && !text.contains("\r\n") {
        "\n"
    } else {
        "\r\n"
    }
}

/// Append every line of `ini`'s recognized sections for the photos in `only`
/// to `out`, each line exactly as stored and terminated by `nl`.
fn append_sections(ini: &PicasaIni, only: &[String], nl: &str, out: &mut String) {
    let mut copying = false;
    for line in ini.lines() {
        match line {
            Line::Section { name, raw } => {
                copying =
                    recognized(name).is_some_and(|(photo, _, _)| only.iter().any(|o| o == photo));
                if copying {
                    out.push_str(raw);
                    out.push_str(nl);
                }
            }
            Line::Entry { key, value } if copying => {
                out.push_str(key);
                out.push('=');
                out.push_str(value);
                out.push_str(nl);
            }
            Line::Blank(s) | Line::Comment(s) if copying => {
                out.push_str(s);
                out.push_str(nl);
            }
            _ => {}
        }
    }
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
/// into place, and the folder fsynced. `staged` is called once the temp file
/// is durable and before the rename; an `Err` from it returns at once and
/// leaves the temp file behind, as a crash there would.
fn publish_with(
    path: &Path,
    text: &str,
    staged: &dyn Fn() -> Result<(), CutoverError>,
) -> Result<(), CutoverError> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| CutoverError::Io(format!("{} has no file name", path.display())))?;
    let tmp = path.with_file_name(format!(
        "{name}.{}-{}.tmp",
        std::process::id(),
        TEMPS.fetch_add(1, Ordering::Relaxed)
    ));
    let io = |e: std::io::Error| CutoverError::Io(format!("cannot write {}: {e}", path.display()));
    let written = std::fs::File::create(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()).and_then(|()| f.sync_all()));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(io(e));
    }
    staged()?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(io(e));
    }
    sync_folder(&folder_of(path)).map_err(io)
}

/// Write `text` to `path` with the durable publish: temp, fsync, rename,
/// fsync folder. Every write of `.fotella.ini` goes through here.
pub fn publish(path: &Path, text: &str) -> Result<(), String> {
    publish_with(path, text, &|| Ok(())).map_err(|e| e.to_string())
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
fn remove_stale_temps(dir: &Path) -> Result<(), CutoverError> {
    let prefix = format!("{FOTELLA_SIDECAR}.");
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            return Err(CutoverError::Io(format!(
                "cannot list {}: {e}",
                dir.display()
            )))
        }
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(&prefix) && name.ends_with(".tmp") {
            std::fs::remove_file(entry.path()).map_err(|e| {
                CutoverError::Io(format!(
                    "cannot remove stale {}: {e}",
                    entry.path().display()
                ))
            })?;
        }
    }
    Ok(())
}

/// Cutovers in this process run one at a time, so one never removes another's
/// temp file as stale.
static CUTOVER: Mutex<()> = Mutex::new(());

/// Cut the folder `dir` over from `.picasa.ini` to `.fotella.ini`, calling
/// `fault` at each [`Stage`]. See the module docs for the states, the marker
/// and the conflicts. `.picasa.ini` is only ever read. Running it again after
/// any interruption converges to the same `.fotella.ini`.
pub fn cutover_folder(
    dir: &Path,
    fault: &dyn Fn(Stage) -> Result<(), String>,
) -> Result<CutoverOutcome, CutoverError> {
    let _one = CUTOVER.lock().unwrap_or_else(|e| e.into_inner());
    let at = |stage: Stage| fault(stage).map_err(|reason| CutoverError::Fault { stage, reason });
    let picasa_path = dir.join(PICASA_SIDECAR);
    let fotella_path = dir.join(FOTELLA_SIDECAR);

    let fotella_bytes = read_optional(&fotella_path).map_err(CutoverError::Io)?;
    let fotella_text = match &fotella_bytes {
        Some(b) => Some(utf8(&fotella_path, b).map_err(CutoverError::Io)?),
        None => None,
    };
    let fotella = fotella_text.map(PicasaIni::parse);
    if fotella.as_ref().is_some_and(is_complete) {
        return Ok(CutoverOutcome::AlreadyComplete);
    }
    let picasa_bytes = read_optional(&picasa_path).map_err(CutoverError::Io)?;
    let picasa_text = match &picasa_bytes {
        Some(b) => utf8(&picasa_path, b).map_err(CutoverError::Io)?,
        None => "",
    };
    let picasa = PicasaIni::parse(picasa_text);
    let source = records(&picasa);

    let mut conflicts = Vec::new();
    for (photo, record) in &source {
        // [claude-code 2026-10-31] iterate KINDS directly (clippy::needless_range_loop)
        for (k, kind) in KINDS.iter().enumerate() {
            if let (Some(c), Some(l)) = (&record.current[k], &record.legacy[k]) {
                if c != l {
                    conflicts.push(Conflict::LegacyAndCurrent {
                        photo: photo.clone(),
                        kind,
                    });
                }
            }
        }
    }
    let existing = fotella.as_ref().map(records).unwrap_or_default();
    let none = Record::default();
    for (photo, record) in &existing {
        let theirs = source.get(photo).unwrap_or(&none);
        if record.resolved() != theirs.resolved() {
            conflicts.push(Conflict::FotellaDiffers {
                photo: photo.clone(),
            });
        }
    }
    if !conflicts.is_empty() {
        return Err(CutoverError::Conflict(conflicts));
    }

    remove_stale_temps(&folder_of(&fotella_path))?;
    let mut text = fotella_text.unwrap_or("").to_string();
    let nl = newline_of(if text.is_empty() { picasa_text } else { &text });
    if !text.is_empty() && !text.ends_with('\n') {
        text.push_str(nl);
    }
    let copied: Vec<String> = source
        .keys()
        .filter(|p| !existing.contains_key(*p))
        .cloned()
        .collect();
    append_sections(&picasa, &copied, nl, &mut text);

    publish_with(&fotella_path, &text, &|| at(Stage::Staged))?;
    at(Stage::Published)?;

    let intended = records(&PicasaIni::parse(&text));
    let reopened = read_optional(&fotella_path)
        .map_err(CutoverError::Io)?
        .ok_or_else(|| {
            CutoverError::Io(format!("{} vanished after publish", fotella_path.display()))
        })?;
    let reopened = PicasaIni::parse(utf8(&fotella_path, &reopened).map_err(CutoverError::Io)?);
    if resolved_all(&records(&reopened)) != resolved_all(&intended) {
        return Err(CutoverError::Io(format!(
            "{} does not hold the records just published; the cutover is not marked complete",
            fotella_path.display()
        )));
    }
    if read_optional(&picasa_path).map_err(CutoverError::Io)? != picasa_bytes {
        return Err(CutoverError::Io(format!(
            "{} changed during the cutover; the cutover is not marked complete",
            picasa_path.display()
        )));
    }
    at(Stage::Verified)?;

    let mut done = reopened;
    done.set(MARKER_SECTION, MARKER_KEY, MARKER_DONE);
    publish_with(&fotella_path, &done.to_string_lossless(), &|| Ok(()))?;
    let marked = read_optional(&fotella_path)
        .map_err(CutoverError::Io)?
        .unwrap_or_default();
    if !is_complete(&PicasaIni::parse(
        utf8(&fotella_path, &marked).map_err(CutoverError::Io)?,
    )) {
        return Err(CutoverError::Io(format!(
            "{} does not carry the completion marker just published",
            fotella_path.display()
        )));
    }
    at(Stage::Complete)?;
    Ok(CutoverOutcome::Completed { copied })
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

    /// A Picasa sidecar with Picasa keys, a current record, a legacy-only
    /// record and an album, in CRLF as Picasa writes.
    const PICASA: &str = "[Picasa]\r\nname=Trip\r\n[a.jpg]\r\nstar=yes\r\ncaption=hello\r\n\
[fotella.edit:a.jpg]\r\nexposure=1.5\r\nschema_version=2\r\nrender_version=2\r\n\
[fotella.undo:a.jpg]\r\n0=exposure:1.5:~\r\n[b.jpg]\r\nstar=yes\r\n\
[grainfold.edit:b.jpg]\r\ncontrast=0.25\r\n[.album:x]\r\nname=Trip\r\n";

    const STAGES: [Stage; 4] = [
        Stage::Staged,
        Stage::Published,
        Stage::Verified,
        Stage::Complete,
    ];

    #[test]
    fn a_clean_cutover_copies_records_only_and_leaves_picasa_identical() {
        let dir = tempdir("clean");
        std::fs::write(dir.join(PICASA_SIDECAR), PICASA).unwrap();
        let before = std::fs::read(dir.join(PICASA_SIDECAR)).unwrap();
        let outcome = cutover_folder(&dir, &no_fault).unwrap();
        assert_eq!(
            outcome,
            CutoverOutcome::Completed {
                copied: vec!["a.jpg".into(), "b.jpg".into()]
            }
        );
        assert_eq!(std::fs::read(dir.join(PICASA_SIDECAR)).unwrap(), before);
        let text = std::fs::read_to_string(dir.join(FOTELLA_SIDECAR)).unwrap();
        assert!(text.contains(
            "[fotella.edit:a.jpg]\r\nexposure=1.5\r\nschema_version=2\r\nrender_version=2\r\n"
        ));
        assert!(text.contains("[grainfold.edit:b.jpg]\r\ncontrast=0.25\r\n"));
        assert!(!text.contains("star=") && !text.contains("caption") && !text.contains(".album"));
        assert!(text.contains("[Fotella]\r\ncutover=complete"));
        assert_eq!(
            cutover_folder(&dir, &no_fault).unwrap(),
            CutoverOutcome::AlreadyComplete
        );
        assert_eq!(std::fs::read(dir.join(PICASA_SIDECAR)).unwrap(), before);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_cutover_stopped_at_every_stage_resumes_to_the_same_bytes() {
        let reference = tempdir("resume-ref");
        std::fs::write(reference.join(PICASA_SIDECAR), PICASA).unwrap();
        cutover_folder(&reference, &no_fault).unwrap();
        let want = std::fs::read(reference.join(FOTELLA_SIDECAR)).unwrap();
        for stage in STAGES {
            let dir = tempdir(&format!("resume-{stage:?}"));
            std::fs::write(dir.join(PICASA_SIDECAR), PICASA).unwrap();
            let before = std::fs::read(dir.join(PICASA_SIDECAR)).unwrap();
            let stop = |s: Stage| {
                if s == stage {
                    Err("injected".to_string())
                } else {
                    Ok(())
                }
            };
            let err = cutover_folder(&dir, &stop).unwrap_err();
            assert_eq!(
                err,
                CutoverError::Fault {
                    stage,
                    reason: "injected".into()
                }
            );
            if stage == Stage::Staged {
                assert!(
                    !dir.join(FOTELLA_SIDECAR).exists(),
                    "nothing published at Staged"
                );
                assert!(
                    std::fs::read_dir(&dir).unwrap().any(|e| e
                        .unwrap()
                        .file_name()
                        .to_string_lossy()
                        .ends_with(".tmp")),
                    "the crash leaves its temp file"
                );
            }
            assert_eq!(
                std::fs::read(dir.join(PICASA_SIDECAR)).unwrap(),
                before,
                "{stage:?}"
            );
            cutover_folder(&dir, &no_fault).unwrap();
            assert_eq!(
                std::fs::read(dir.join(FOTELLA_SIDECAR)).unwrap(),
                want,
                "{stage:?}"
            );
            assert_eq!(
                std::fs::read(dir.join(PICASA_SIDECAR)).unwrap(),
                before,
                "{stage:?}"
            );
            assert!(!std::fs::read_dir(&dir).unwrap().any(|e| e
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".tmp")));
            std::fs::remove_dir_all(&dir).unwrap();
        }
        std::fs::remove_dir_all(&reference).unwrap();
    }

    #[test]
    fn a_current_and_legacy_section_that_differ_refuse_and_write_nothing() {
        let dir = tempdir("legacy-conflict");
        let picasa = "[a.jpg]\r\nstar=yes\r\n[fotella.edit:a.jpg]\r\nexposure=1\r\n[grainfold.edit:a.jpg]\r\nexposure=2\r\n";
        std::fs::write(dir.join(PICASA_SIDECAR), picasa).unwrap();
        let err = cutover_folder(&dir, &no_fault).unwrap_err();
        assert_eq!(
            err,
            CutoverError::Conflict(vec![Conflict::LegacyAndCurrent {
                photo: "a.jpg".into(),
                kind: "edit"
            }])
        );
        assert!(err.to_string().contains("a.jpg"), "{err}");
        assert!(!dir.join(FOTELLA_SIDECAR).exists());
        assert_eq!(
            std::fs::read(dir.join(PICASA_SIDECAR)).unwrap(),
            picasa.as_bytes()
        );
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            1,
            "nothing else written"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_unmarked_fotella_record_that_differs_refuses_and_writes_nothing() {
        let dir = tempdir("fotella-conflict");
        let picasa = "[fotella.edit:a.jpg]\r\nexposure=1\r\n";
        let fotella = "[fotella.edit:a.jpg]\r\nexposure=3\r\n";
        std::fs::write(dir.join(PICASA_SIDECAR), picasa).unwrap();
        std::fs::write(dir.join(FOTELLA_SIDECAR), fotella).unwrap();
        let err = cutover_folder(&dir, &no_fault).unwrap_err();
        assert_eq!(
            err,
            CutoverError::Conflict(vec![Conflict::FotellaDiffers {
                photo: "a.jpg".into()
            }])
        );
        assert_eq!(
            std::fs::read(dir.join(PICASA_SIDECAR)).unwrap(),
            picasa.as_bytes()
        );
        assert_eq!(
            std::fs::read(dir.join(FOTELLA_SIDECAR)).unwrap(),
            fotella.as_bytes()
        );
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            2,
            "nothing else written"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_folder_without_records_cuts_over_to_a_marker_only() {
        let dir = tempdir("trivial");
        cutover_folder(&dir, &no_fault).unwrap();
        assert!(
            !dir.join(PICASA_SIDECAR).exists(),
            "no Picasa file is created"
        );
        let ini = PicasaIni::parse(&std::fs::read_to_string(dir.join(FOTELLA_SIDECAR)).unwrap());
        assert!(is_complete(&ini));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
