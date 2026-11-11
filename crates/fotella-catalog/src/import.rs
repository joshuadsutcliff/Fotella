//! Import journal typed form (Phase 3 contract,
//! `docs/2026-11-03-phase-3-import-journal-and-importstate-contract.md`).
//!
//! This module encodes, decodes and decides. It opens no file for write: the
//! journal store, `recover`, platform filesystem detection and `VerifyRead`
//! are P3-I1 (contract section 15).

use std::path::{Path, PathBuf};

use crate::library::RootId;

// ---------------------------------------------------------------------------
// Section 1 and 2: ImportState
// ---------------------------------------------------------------------------

/// The state of one import entry (contract section 1). The code is the byte
/// written to the journal; codes are never reused or renumbered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ImportState {
    /// Code 1. The source identity and destination path are recorded.
    Intent,
    /// Code 2. The staging file holds the full flushed copy.
    Staged,
    /// Code 3. The staging file was renamed onto the destination.
    Published,
    /// Code 4. An uncached read of the destination matched.
    Verified,
    /// Code 5. Sidecar, index row, hash and membership are committed.
    Cataloged,
    /// Code 6. The source file was unlinked.
    Erased,
    /// Code 7. The bytes were already in the library; no destination written.
    Duplicate,
    /// Code 8. The entry stopped with a reason; the file at the source path is
    /// untouched. From `cataloged` the photo remains in the library.
    Failed,
    /// Code 9. The user cancelled; the source is untouched.
    Cancelled,
}

impl ImportState {
    /// Every state in code order (contract section 1).
    pub const ALL: [ImportState; 9] = [
        ImportState::Intent,
        ImportState::Staged,
        ImportState::Published,
        ImportState::Verified,
        ImportState::Cataloged,
        ImportState::Erased,
        ImportState::Duplicate,
        ImportState::Failed,
        ImportState::Cancelled,
    ];

    /// The journal code byte, 1 to 9 (contract section 1).
    pub fn code(self) -> u8 {
        match self {
            ImportState::Intent => 1,
            ImportState::Staged => 2,
            ImportState::Published => 3,
            ImportState::Verified => 4,
            ImportState::Cataloged => 5,
            ImportState::Erased => 6,
            ImportState::Duplicate => 7,
            ImportState::Failed => 8,
            ImportState::Cancelled => 9,
        }
    }

    /// The stable text token (contract section 1).
    pub fn token(self) -> &'static str {
        match self {
            ImportState::Intent => "intent",
            ImportState::Staged => "staged",
            ImportState::Published => "published",
            ImportState::Verified => "verified",
            ImportState::Cataloged => "cataloged",
            ImportState::Erased => "erased",
            ImportState::Duplicate => "duplicate",
            ImportState::Failed => "failed",
            ImportState::Cancelled => "cancelled",
        }
    }

    /// The state for a code byte, or `None` outside 1 to 9 (contract section 1).
    pub fn from_code(code: u8) -> Option<ImportState> {
        ImportState::ALL.into_iter().find(|s| s.code() == code)
    }

    /// True for `erased`, `duplicate`, `failed` and `cancelled` (contract
    /// section 1). `cataloged` is not terminal because `erased` may follow it.
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            ImportState::Erased
                | ImportState::Duplicate
                | ImportState::Failed
                | ImportState::Cancelled
        )
    }

    /// True for `cataloged`, `erased` and `duplicate` (contract sections 1
    /// and 12).
    pub fn is_erase_eligible(self) -> bool {
        matches!(
            self,
            ImportState::Cataloged | ImportState::Erased | ImportState::Duplicate
        )
    }

    /// True when the transition table of contract section 2 allows moving from
    /// `self` to `next`. Repeating a state is absorbed by the journal API before
    /// this is consulted, so `can_advance_to(s, s)` is `false` for every `s`.
    pub fn can_advance_to(self, next: ImportState) -> bool {
        use ImportState::*;
        match self {
            Intent => matches!(next, Staged | Duplicate | Failed | Cancelled),
            Staged => matches!(next, Duplicate | Published | Failed | Cancelled),
            Published => matches!(next, Verified | Failed | Cancelled),
            Verified => matches!(next, Cataloged | Failed | Cancelled),
            Cataloged => matches!(next, Erased | Failed),
            Erased | Duplicate | Failed | Cancelled => false,
        }
    }
}

impl std::fmt::Display for ImportState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.token())
    }
}

// ---------------------------------------------------------------------------
// Section 6: failure reasons
// ---------------------------------------------------------------------------

/// Why an entry reached `failed` (contract section 6, reason code table).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FailReason {
    /// Code 1. The source no longer matches its identity or staged hash.
    SourceChanged,
    /// Code 2. The uncached read differs from the staged length or BLAKE3.
    VerifyMismatch,
    /// Code 3. The destination exists and is not provably this entry's.
    DestinationCollision,
    /// Code 4. A write returned no space.
    DiskFull,
    /// Code 5. Any other I/O failure, with the error in the reason text.
    Io,
    /// Code 6. The source is gone before `verified`.
    SourceMissing,
    /// Code 7. The source no longer matches its recorded identity immediately
    /// before an erase unlink; it is not unlinked.
    EraseSourceChanged,
    /// Code 8. No verified imported copy exists at the catalog or intent path.
    EraseDestinationMissing,
    /// Code 9. The imported copy no longer matches the staged bytes.
    EraseDestinationChanged,
}

impl FailReason {
    /// Every reason in code order (contract section 6).
    pub const ALL: [FailReason; 9] = [
        FailReason::SourceChanged,
        FailReason::VerifyMismatch,
        FailReason::DestinationCollision,
        FailReason::DiskFull,
        FailReason::Io,
        FailReason::SourceMissing,
        FailReason::EraseSourceChanged,
        FailReason::EraseDestinationMissing,
        FailReason::EraseDestinationChanged,
    ];

    /// The u16 reason code, 1 to 9 (contract section 6).
    pub fn code(self) -> u16 {
        match self {
            FailReason::SourceChanged => 1,
            FailReason::VerifyMismatch => 2,
            FailReason::DestinationCollision => 3,
            FailReason::DiskFull => 4,
            FailReason::Io => 5,
            FailReason::SourceMissing => 6,
            FailReason::EraseSourceChanged => 7,
            FailReason::EraseDestinationMissing => 8,
            FailReason::EraseDestinationChanged => 9,
        }
    }

    /// The stable text token (contract section 6).
    pub fn token(self) -> &'static str {
        match self {
            FailReason::SourceChanged => "source_changed",
            FailReason::VerifyMismatch => "verify_mismatch",
            FailReason::DestinationCollision => "destination_collision",
            FailReason::DiskFull => "disk_full",
            FailReason::Io => "io",
            FailReason::SourceMissing => "source_missing",
            FailReason::EraseSourceChanged => "erase_source_changed",
            FailReason::EraseDestinationMissing => "erase_destination_missing",
            FailReason::EraseDestinationChanged => "erase_destination_changed",
        }
    }

    /// The reason for a code, or `None` outside 1 to 9 (contract section 6).
    pub fn from_code(code: u16) -> Option<FailReason> {
        FailReason::ALL.into_iter().find(|r| r.code() == code)
    }
}

// ---------------------------------------------------------------------------
// Section 7: source identity
// ---------------------------------------------------------------------------

/// The mtime resolution of a source volume's filesystem (contract section 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MtimeGranularity {
    /// Code 1. Equal seconds and nanoseconds. The default for any filesystem
    /// not listed as two-second, and for one that was not identified.
    Fine,
    /// Code 2. FAT12, FAT16, FAT32 and exFAT: seconds differ by at most 2,
    /// nanoseconds ignored.
    TwoSecond,
}

impl MtimeGranularity {
    /// The journal code byte (contract section 7).
    pub fn code(self) -> u8 {
        match self {
            MtimeGranularity::Fine => 1,
            MtimeGranularity::TwoSecond => 2,
        }
    }

    /// The granularity for a code, or `None` for any other byte (contract
    /// section 7).
    pub fn from_code(code: u8) -> Option<MtimeGranularity> {
        match code {
            1 => Some(MtimeGranularity::Fine),
            2 => Some(MtimeGranularity::TwoSecond),
            _ => None,
        }
    }
}

/// The result of comparing a recorded source identity with a fresh one
/// (contract section 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SourceMatch {
    /// The same source.
    Same,
    /// A different or changed source.
    Changed,
    /// A whole-hour mtime shift within 2 seconds on a two-second volume: the
    /// source is the same only if its BLAKE3 equals the staged hash.
    NeedsContentCheck,
}

/// The identity of one source file on a mounted volume (contract section 7).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SourceIdentity {
    /// The source path as discovered, absolute, not resolved through symlinks.
    pub path: PathBuf,
    /// Byte length from the stat.
    pub len: u64,
    /// Mtime whole seconds since the Unix epoch.
    pub mtime_secs: i64,
    /// Mtime nanoseconds, below 1 000 000 000.
    pub mtime_nanos: u32,
    /// The mtime resolution of the source volume's filesystem.
    pub granularity: MtimeGranularity,
    /// The volume or device id (`st_dev`, or the Windows volume serial number).
    pub device: u64,
}

impl SourceIdentity {
    /// Compare this recorded identity with `other` (contract section 7). Path,
    /// length and device must be equal. The mtimes are compared under the
    /// granularity recorded in `self`. On `TwoSecond`, seconds within 2 are
    /// `Same`, and a difference within 2 seconds of a whole non-zero number of
    /// hours is `NeedsContentCheck`. Any other difference is `Changed`.
    pub fn compare(&self, other: &SourceIdentity) -> SourceMatch {
        if self.path != other.path || self.len != other.len || self.device != other.device {
            return SourceMatch::Changed;
        }
        match self.granularity {
            MtimeGranularity::Fine => {
                if self.mtime_secs == other.mtime_secs && self.mtime_nanos == other.mtime_nanos {
                    SourceMatch::Same
                } else {
                    SourceMatch::Changed
                }
            }
            MtimeGranularity::TwoSecond => {
                let d = self.mtime_secs.abs_diff(other.mtime_secs);
                if d <= 2 {
                    return SourceMatch::Same;
                }
                let r = d % 3600;
                if r <= 2 || r >= 3598 {
                    SourceMatch::NeedsContentCheck
                } else {
                    SourceMatch::Changed
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Section 11: shoot id and staging name
// ---------------------------------------------------------------------------

/// The 8-byte id of one shoot (contract section 6, tag 1), rendered as 16
/// lowercase hex. The P3-I1 store generates it; this type only converts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ShootId([u8; 8]);

impl ShootId {
    /// Wrap 8 raw bytes (contract section 6, tag 1).
    pub fn from_bytes(bytes: [u8; 8]) -> ShootId {
        ShootId(bytes)
    }

    /// The raw bytes (contract section 6, tag 1).
    pub fn as_bytes(&self) -> &[u8; 8] {
        &self.0
    }

    /// The 16 lowercase hex characters (contract sections 6 and 11).
    pub fn to_hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Parse exactly 16 lowercase hex characters (contract sections 6 and 11).
    pub fn parse_hex(text: &str) -> Option<ShootId> {
        let bytes = text.as_bytes();
        if bytes.len() != 16 {
            return None;
        }
        let mut out = [0u8; 8];
        for (slot, [hi, lo]) in out.iter_mut().zip(bytes.as_chunks::<2>().0) {
            *slot = (lower_hex_digit(*hi)? << 4) | lower_hex_digit(*lo)?;
        }
        Some(ShootId(out))
    }
}

impl std::fmt::Display for ShootId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.to_hex())
    }
}

fn lower_hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

/// Prefix of every staging file name (contract section 11).
pub const STAGING_PREFIX: &str = ".fotella-import-";

/// Suffix of every staging file name (contract section 11).
pub const STAGING_SUFFIX: &str = ".part";

/// The staging file name for one entry (contract section 11):
/// `.fotella-import-<shoot id>-<entry>.part`, the shoot id as 16 lowercase hex
/// and the entry zero-padded to 8 decimal digits. An entry of 100 000 000 or
/// more renders with its natural 9 or 10 digits.
pub fn staging_name(shoot: ShootId, entry: u32) -> String {
    format!(
        "{STAGING_PREFIX}{}-{entry:08}{STAGING_SUFFIX}",
        shoot.to_hex()
    )
}

/// Parse a staging file name strictly back to its shoot and entry (contract
/// section 11). The name must be exactly what [`staging_name`] renders: 16
/// lowercase hex, then the entry as 8 zero-padded decimal digits (or the
/// natural rendering of an entry too large for 8).
pub fn parse_staging_name(name: &str) -> Option<(ShootId, u32)> {
    let rest = name.strip_prefix(STAGING_PREFIX)?;
    let rest = rest.strip_suffix(STAGING_SUFFIX)?;
    let (hex, digits) = rest.split_once('-')?;
    let shoot = ShootId::parse_hex(hex)?;
    if digits.len() < 8 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let entry: u32 = digits.parse().ok()?;
    if format!("{entry:08}") != digits {
        return None;
    }
    Some((shoot, entry))
}

/// True when `name` is a staging file name (contract section 11).
pub fn is_staging_name(name: &str) -> bool {
    parse_staging_name(name).is_some()
}

// ---------------------------------------------------------------------------
// Section 6: records
// ---------------------------------------------------------------------------

/// The latest state of an entry together with the detail tags that state
/// carries (contract section 6). One variant per [`ImportState`], so a state
/// and its detail can never disagree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateDetail {
    /// `intent`, no detail.
    Intent,
    /// `staged`, with the streamed length (tag 14) and BLAKE3 (tag 15).
    Staged {
        /// Byte length of the staged copy.
        len: u64,
        /// BLAKE3 of the staged copy.
        blake3: [u8; 32],
    },
    /// `published`, with the destination's file key (tag 16).
    Published {
        /// The destination's platform file key.
        file_key: [u8; 16],
    },
    /// `verified`, no detail.
    Verified,
    /// `cataloged`, with the catalog photo id (tag 17).
    Cataloged {
        /// The catalog photo id.
        photo_id: i64,
    },
    /// `erased`, no detail.
    Erased,
    /// `duplicate`, with the already cataloged photo's id (tag 17).
    Duplicate {
        /// The catalog id of the photo whose bytes matched.
        photo_id: i64,
    },
    /// `failed`, with a reason code (tag 18) and optional text (tag 19).
    Failed {
        /// Why the entry stopped.
        reason: FailReason,
        /// Optional detail, for example the I/O error.
        text: Option<String>,
    },
    /// `cancelled`, no detail.
    Cancelled,
}

impl StateDetail {
    /// The state this detail belongs to (contract section 6).
    pub fn state(&self) -> ImportState {
        match self {
            StateDetail::Intent => ImportState::Intent,
            StateDetail::Staged { .. } => ImportState::Staged,
            StateDetail::Published { .. } => ImportState::Published,
            StateDetail::Verified => ImportState::Verified,
            StateDetail::Cataloged { .. } => ImportState::Cataloged,
            StateDetail::Erased => ImportState::Erased,
            StateDetail::Duplicate { .. } => ImportState::Duplicate,
            StateDetail::Failed { .. } => ImportState::Failed,
            StateDetail::Cancelled => ImportState::Cancelled,
        }
    }
}

/// One journal record (contract section 6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Record {
    /// Kind 1: the shoot header.
    ShootOpened {
        /// Tag 1.
        shoot: ShootId,
        /// Tag 4, the destination library root.
        root: RootId,
        /// Tag 5, Unix seconds.
        created: i64,
        /// Tag 6.
        erase_requested: bool,
    },
    /// Kind 2: one entry's promised import.
    Intent {
        /// Tag 1.
        shoot: ShootId,
        /// Tag 2, 0-based index within the shoot.
        entry: u32,
        /// Tags 7 to 12.
        source: SourceIdentity,
        /// Tag 13.
        destination: PathBuf,
    },
    /// Kind 3: a state change of one entry.
    State {
        /// Tag 1.
        shoot: ShootId,
        /// Tag 2.
        entry: u32,
        /// Tag 3 and the detail tags of that state.
        detail: StateDetail,
    },
    /// Kind 4: the manifest is complete.
    Sealed {
        /// Tag 1.
        shoot: ShootId,
        /// Tag 20.
        file_count: u32,
    },
}

impl Record {
    /// The shoot this record belongs to (contract section 6, tag 1).
    pub fn shoot(&self) -> ShootId {
        match self {
            Record::ShootOpened { shoot, .. }
            | Record::Intent { shoot, .. }
            | Record::State { shoot, .. }
            | Record::Sealed { shoot, .. } => *shoot,
        }
    }
}

/// Record kind codes (contract section 6).
pub mod kind {
    /// `ShootOpened`.
    pub const SHOOT_OPENED: u8 = 1;
    /// `Intent`.
    pub const INTENT: u8 = 2;
    /// `State`.
    pub const STATE: u8 = 3;
    /// `Sealed`.
    pub const SEALED: u8 = 4;
}

/// Field tags (contract section 6). A tag is written as one byte.
pub mod tag {
    /// Shoot id, 8 bytes.
    pub const SHOOT: u8 = 1;
    /// Entry, u32 LE.
    pub const ENTRY: u8 = 2;
    /// State code, u8.
    pub const STATE: u8 = 3;
    /// Root token, UTF-8.
    pub const ROOT: u8 = 4;
    /// Created, i64 LE.
    pub const CREATED: u8 = 5;
    /// Erase requested, u8 0 or 1.
    pub const ERASE_REQUESTED: u8 = 6;
    /// Source path, path encoding.
    pub const SOURCE_PATH: u8 = 7;
    /// Source length, u64 LE.
    pub const SOURCE_LEN: u8 = 8;
    /// Source mtime seconds, i64 LE.
    pub const SOURCE_MTIME_SECS: u8 = 9;
    /// Source mtime nanoseconds, u32 LE.
    pub const SOURCE_MTIME_NANOS: u8 = 10;
    /// Mtime granularity, u8.
    pub const GRANULARITY: u8 = 11;
    /// Source device, u64 LE.
    pub const SOURCE_DEVICE: u8 = 12;
    /// Destination path, path encoding.
    pub const DESTINATION: u8 = 13;
    /// Staged length, u64 LE.
    pub const LENGTH: u8 = 14;
    /// Staged BLAKE3, 32 bytes.
    pub const BLAKE3: u8 = 15;
    /// Published file key, 16 bytes.
    pub const FILE_KEY: u8 = 16;
    /// Photo id, i64 LE.
    pub const PHOTO_ID: u8 = 17;
    /// Reason code, u16 LE.
    pub const REASON_CODE: u8 = 18;
    /// Reason text, UTF-8.
    pub const REASON_TEXT: u8 = 19;
    /// File count, u32 LE.
    pub const FILE_COUNT: u8 = 20;
}

/// Path encoding form 1: Unix raw `OsStr` bytes (contract section 6).
pub const PATH_FORM_UNIX: u8 = 1;

/// Path encoding form 2: Windows UTF-16LE code units (contract section 6).
pub const PATH_FORM_WINDOWS: u8 = 2;

/// Encode a path in this platform's form (contract section 6).
#[cfg(unix)]
pub fn encode_path(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    let mut out = vec![PATH_FORM_UNIX];
    out.extend_from_slice(path.as_os_str().as_bytes());
    out
}

/// Encode a path in this platform's form (contract section 6).
#[cfg(windows)]
pub fn encode_path(path: &Path) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;
    let mut out = vec![PATH_FORM_WINDOWS];
    for unit in path.as_os_str().encode_wide() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

/// Decode a path, refusing the other platform family's form and any unknown
/// form (contract section 6). The error is the reason text for `Corrupt`.
#[cfg(unix)]
pub fn decode_path(bytes: &[u8]) -> Result<PathBuf, String> {
    use std::os::unix::ffi::OsStrExt;
    match bytes.split_first() {
        Some((&PATH_FORM_UNIX, rest)) => Ok(PathBuf::from(std::ffi::OsStr::from_bytes(rest))),
        Some((&PATH_FORM_WINDOWS, _)) => Err("windows path form on a unix reader".into()),
        Some((form, _)) => Err(format!("unknown path form {form}")),
        None => Err("empty path field".into()),
    }
}

/// Decode a path, refusing the other platform family's form and any unknown
/// form (contract section 6). The error is the reason text for `Corrupt`.
#[cfg(windows)]
pub fn decode_path(bytes: &[u8]) -> Result<PathBuf, String> {
    use std::os::windows::ffi::OsStringExt;
    match bytes.split_first() {
        Some((&PATH_FORM_WINDOWS, rest)) => {
            if !rest.len().is_multiple_of(2) {
                return Err("odd UTF-16LE path length".into());
            }
            let units: Vec<u16> = rest
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect();
            Ok(PathBuf::from(std::ffi::OsString::from_wide(&units)))
        }
        Some((&PATH_FORM_UNIX, _)) => Err("unix path form on a windows reader".into()),
        Some((form, _)) => Err(format!("unknown path form {form}")),
        None => Err("empty path field".into()),
    }
}

fn push_field(out: &mut Vec<u8>, tag: u8, value: &[u8]) {
    out.push(tag);
    out.extend_from_slice(&(value.len() as u32).to_le_bytes());
    out.extend_from_slice(value);
}

/// Encode one record as a payload: the kind byte, then each field as a one
/// byte tag, a u32 LE length and the bytes, tags ascending (contract
/// section 6).
pub fn encode_payload(record: &Record) -> Vec<u8> {
    let mut out = Vec::new();
    match record {
        Record::ShootOpened {
            shoot,
            root,
            created,
            erase_requested,
        } => {
            out.push(kind::SHOOT_OPENED);
            push_field(&mut out, tag::SHOOT, shoot.as_bytes());
            push_field(&mut out, tag::ROOT, root.as_str().as_bytes());
            push_field(&mut out, tag::CREATED, &created.to_le_bytes());
            push_field(
                &mut out,
                tag::ERASE_REQUESTED,
                &[u8::from(*erase_requested)],
            );
        }
        Record::Intent {
            shoot,
            entry,
            source,
            destination,
        } => {
            out.push(kind::INTENT);
            push_field(&mut out, tag::SHOOT, shoot.as_bytes());
            push_field(&mut out, tag::ENTRY, &entry.to_le_bytes());
            push_field(&mut out, tag::SOURCE_PATH, &encode_path(&source.path));
            push_field(&mut out, tag::SOURCE_LEN, &source.len.to_le_bytes());
            push_field(
                &mut out,
                tag::SOURCE_MTIME_SECS,
                &source.mtime_secs.to_le_bytes(),
            );
            push_field(
                &mut out,
                tag::SOURCE_MTIME_NANOS,
                &source.mtime_nanos.to_le_bytes(),
            );
            push_field(&mut out, tag::GRANULARITY, &[source.granularity.code()]);
            push_field(&mut out, tag::SOURCE_DEVICE, &source.device.to_le_bytes());
            push_field(&mut out, tag::DESTINATION, &encode_path(destination));
        }
        Record::State {
            shoot,
            entry,
            detail,
        } => {
            out.push(kind::STATE);
            push_field(&mut out, tag::SHOOT, shoot.as_bytes());
            push_field(&mut out, tag::ENTRY, &entry.to_le_bytes());
            push_field(&mut out, tag::STATE, &[detail.state().code()]);
            match detail {
                StateDetail::Staged { len, blake3 } => {
                    push_field(&mut out, tag::LENGTH, &len.to_le_bytes());
                    push_field(&mut out, tag::BLAKE3, blake3);
                }
                StateDetail::Published { file_key } => {
                    push_field(&mut out, tag::FILE_KEY, file_key);
                }
                StateDetail::Cataloged { photo_id } | StateDetail::Duplicate { photo_id } => {
                    push_field(&mut out, tag::PHOTO_ID, &photo_id.to_le_bytes());
                }
                StateDetail::Failed { reason, text } => {
                    push_field(&mut out, tag::REASON_CODE, &reason.code().to_le_bytes());
                    if let Some(text) = text {
                        push_field(&mut out, tag::REASON_TEXT, text.as_bytes());
                    }
                }
                StateDetail::Intent
                | StateDetail::Verified
                | StateDetail::Erased
                | StateDetail::Cancelled => {}
            }
        }
        Record::Sealed { shoot, file_count } => {
            out.push(kind::SEALED);
            push_field(&mut out, tag::SHOOT, shoot.as_bytes());
            push_field(&mut out, tag::FILE_COUNT, &file_count.to_le_bytes());
        }
    }
    out
}

/// The parsed fields of one payload, tags strictly ascending.
struct Fields<'a>(Vec<(u8, &'a [u8])>);

impl<'a> Fields<'a> {
    fn parse(bytes: &'a [u8]) -> Result<Fields<'a>, String> {
        let mut fields = Vec::new();
        let mut pos = 0usize;
        while pos < bytes.len() {
            if bytes.len() - pos < 5 {
                return Err(format!("truncated field header at payload byte {pos}"));
            }
            let t = bytes[pos];
            let len = u32::from_le_bytes([
                bytes[pos + 1],
                bytes[pos + 2],
                bytes[pos + 3],
                bytes[pos + 4],
            ]) as usize;
            pos += 5;
            if bytes.len() - pos < len {
                return Err(format!("field tag {t} overruns the payload"));
            }
            if let Some(&(prev, _)) = fields.last() {
                if t <= prev {
                    return Err(format!("tag {t} after tag {prev}: not strictly ascending"));
                }
            }
            fields.push((t, &bytes[pos..pos + len]));
            pos += len;
        }
        Ok(Fields(fields))
    }

    /// Check the tag set is exactly `required` plus any subset of `optional`.
    fn expect(&self, required: &[u8], optional: &[u8]) -> Result<(), String> {
        for &(t, _) in &self.0 {
            if !required.contains(&t) && !optional.contains(&t) {
                return Err(format!("unknown or unexpected tag {t}"));
            }
        }
        for &t in required {
            if self.get(t).is_none() {
                return Err(format!("missing required tag {t}"));
            }
        }
        Ok(())
    }

    fn get(&self, t: u8) -> Option<&'a [u8]> {
        self.0.iter().find(|(ft, _)| *ft == t).map(|(_, v)| *v)
    }

    fn fixed<const N: usize>(&self, t: u8) -> Result<[u8; N], String> {
        let v = self
            .get(t)
            .ok_or_else(|| format!("missing required tag {t}"))?;
        v.try_into()
            .map_err(|_| format!("tag {t} has length {}, expected {N}", v.len()))
    }

    fn u8(&self, t: u8) -> Result<u8, String> {
        Ok(self.fixed::<1>(t)?[0])
    }

    fn u16(&self, t: u8) -> Result<u16, String> {
        Ok(u16::from_le_bytes(self.fixed(t)?))
    }

    fn u32(&self, t: u8) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.fixed(t)?))
    }

    fn u64(&self, t: u8) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.fixed(t)?))
    }

    fn i64(&self, t: u8) -> Result<i64, String> {
        Ok(i64::from_le_bytes(self.fixed(t)?))
    }

    fn utf8(&self, t: u8) -> Result<&'a str, String> {
        let v = self
            .get(t)
            .ok_or_else(|| format!("missing required tag {t}"))?;
        std::str::from_utf8(v).map_err(|_| format!("tag {t} is not UTF-8"))
    }

    fn path(&self, t: u8) -> Result<PathBuf, String> {
        let v = self
            .get(t)
            .ok_or_else(|| format!("missing required tag {t}"))?;
        decode_path(v).map_err(|e| format!("tag {t}: {e}"))
    }

    fn shoot(&self) -> Result<ShootId, String> {
        Ok(ShootId::from_bytes(self.fixed(tag::SHOOT)?))
    }
}

/// Decode one payload into a record (contract section 6). An unknown kind or
/// tag, a missing required tag, a known tag that does not belong to the kind,
/// a wrong length or an out-of-range value is an error whose text becomes the
/// `Corrupt` reason.
pub fn decode_payload(payload: &[u8]) -> Result<Record, String> {
    let (&k, rest) = payload.split_first().ok_or("empty payload")?;
    let f = Fields::parse(rest)?;
    match k {
        kind::SHOOT_OPENED => {
            f.expect(
                &[tag::SHOOT, tag::ROOT, tag::CREATED, tag::ERASE_REQUESTED],
                &[],
            )?;
            let root_text = f.utf8(tag::ROOT)?;
            let root = RootId::parse(root_text)
                .ok_or_else(|| format!("invalid root token {root_text:?}"))?;
            let erase_requested = match f.u8(tag::ERASE_REQUESTED)? {
                0 => false,
                1 => true,
                b => return Err(format!("erase requested byte {b} is not 0 or 1")),
            };
            Ok(Record::ShootOpened {
                shoot: f.shoot()?,
                root,
                created: f.i64(tag::CREATED)?,
                erase_requested,
            })
        }
        kind::INTENT => {
            f.expect(
                &[
                    tag::SHOOT,
                    tag::ENTRY,
                    tag::SOURCE_PATH,
                    tag::SOURCE_LEN,
                    tag::SOURCE_MTIME_SECS,
                    tag::SOURCE_MTIME_NANOS,
                    tag::GRANULARITY,
                    tag::SOURCE_DEVICE,
                    tag::DESTINATION,
                ],
                &[],
            )?;
            let mtime_nanos = f.u32(tag::SOURCE_MTIME_NANOS)?;
            if mtime_nanos >= 1_000_000_000 {
                return Err(format!("mtime nanoseconds {mtime_nanos} out of range"));
            }
            let g = f.u8(tag::GRANULARITY)?;
            let granularity = MtimeGranularity::from_code(g)
                .ok_or_else(|| format!("unknown granularity code {g}"))?;
            Ok(Record::Intent {
                shoot: f.shoot()?,
                entry: f.u32(tag::ENTRY)?,
                source: SourceIdentity {
                    path: f.path(tag::SOURCE_PATH)?,
                    len: f.u64(tag::SOURCE_LEN)?,
                    mtime_secs: f.i64(tag::SOURCE_MTIME_SECS)?,
                    mtime_nanos,
                    granularity,
                    device: f.u64(tag::SOURCE_DEVICE)?,
                },
                destination: f.path(tag::DESTINATION)?,
            })
        }
        kind::STATE => {
            let code = f.u8(tag::STATE)?;
            let state =
                ImportState::from_code(code).ok_or_else(|| format!("unknown state code {code}"))?;
            let base = [tag::SHOOT, tag::ENTRY, tag::STATE];
            let detail = match state {
                ImportState::Intent => {
                    f.expect(&base, &[])?;
                    StateDetail::Intent
                }
                ImportState::Staged => {
                    f.expect(
                        &[tag::SHOOT, tag::ENTRY, tag::STATE, tag::LENGTH, tag::BLAKE3],
                        &[],
                    )?;
                    StateDetail::Staged {
                        len: f.u64(tag::LENGTH)?,
                        blake3: f.fixed(tag::BLAKE3)?,
                    }
                }
                ImportState::Published => {
                    f.expect(&[tag::SHOOT, tag::ENTRY, tag::STATE, tag::FILE_KEY], &[])?;
                    StateDetail::Published {
                        file_key: f.fixed(tag::FILE_KEY)?,
                    }
                }
                ImportState::Verified => {
                    f.expect(&base, &[])?;
                    StateDetail::Verified
                }
                ImportState::Cataloged | ImportState::Duplicate => {
                    f.expect(&[tag::SHOOT, tag::ENTRY, tag::STATE, tag::PHOTO_ID], &[])?;
                    let photo_id = f.i64(tag::PHOTO_ID)?;
                    if state == ImportState::Cataloged {
                        StateDetail::Cataloged { photo_id }
                    } else {
                        StateDetail::Duplicate { photo_id }
                    }
                }
                ImportState::Erased => {
                    f.expect(&base, &[])?;
                    StateDetail::Erased
                }
                ImportState::Failed => {
                    f.expect(
                        &[tag::SHOOT, tag::ENTRY, tag::STATE, tag::REASON_CODE],
                        &[tag::REASON_TEXT],
                    )?;
                    let rc = f.u16(tag::REASON_CODE)?;
                    let reason = FailReason::from_code(rc)
                        .ok_or_else(|| format!("unknown reason code {rc}"))?;
                    let text = match f.get(tag::REASON_TEXT) {
                        Some(_) => Some(f.utf8(tag::REASON_TEXT)?.to_string()),
                        None => None,
                    };
                    StateDetail::Failed { reason, text }
                }
                ImportState::Cancelled => {
                    f.expect(&base, &[])?;
                    StateDetail::Cancelled
                }
            };
            Ok(Record::State {
                shoot: f.shoot()?,
                entry: f.u32(tag::ENTRY)?,
                detail,
            })
        }
        kind::SEALED => {
            f.expect(&[tag::SHOOT, tag::FILE_COUNT], &[])?;
            Ok(Record::Sealed {
                shoot: f.shoot()?,
                file_count: f.u32(tag::FILE_COUNT)?,
            })
        }
        other => Err(format!("unknown record kind {other}")),
    }
}

// ---------------------------------------------------------------------------
// Section 5: framing
// ---------------------------------------------------------------------------

/// The 8 magic bytes, ASCII `FOTJRNL` then NUL (contract section 5).
pub const JOURNAL_MAGIC: [u8; 8] = *b"FOTJRNL\0";

/// The journal format version this build reads and writes (contract section 5).
pub const JOURNAL_VERSION: u16 = 1;

/// The largest payload a frame may declare, inclusive (contract section 5).
pub const MAX_PAYLOAD: u32 = 1_048_576;

/// Size of the file header in bytes (contract section 5).
pub const HEADER_LEN: usize = 16;

/// Size of a frame's check in bytes (contract section 5).
pub const CHECK_LEN: usize = 16;

/// The 16-byte version 1 header: magic, version 1, flags 0, reserved 0
/// (contract section 5).
pub fn encode_header() -> [u8; 16] {
    let mut h = [0u8; 16];
    h[..8].copy_from_slice(&JOURNAL_MAGIC);
    h[8..10].copy_from_slice(&JOURNAL_VERSION.to_le_bytes());
    h
}

fn frame_check(len_bytes: &[u8; 4], payload: &[u8]) -> [u8; CHECK_LEN] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(len_bytes);
    hasher.update(payload);
    let full = hasher.finalize();
    let mut out = [0u8; CHECK_LEN];
    out.copy_from_slice(&full.as_bytes()[..CHECK_LEN]);
    out
}

/// Frame an already encoded payload: u32 LE length, the payload, then the
/// first 16 bytes of BLAKE3 over the length bytes followed by the payload
/// (contract section 5). The reader refuses a payload longer than
/// [`MAX_PAYLOAD`]; the writer must not append one.
pub fn frame_payload(payload: &[u8]) -> Vec<u8> {
    let len_bytes = (payload.len() as u32).to_le_bytes();
    let mut out = Vec::with_capacity(4 + payload.len() + CHECK_LEN);
    out.extend_from_slice(&len_bytes);
    out.extend_from_slice(payload);
    out.extend_from_slice(&frame_check(&len_bytes, payload));
    out
}

/// Encode and frame one record (contract sections 5 and 6).
pub fn encode_frame(record: &Record) -> Vec<u8> {
    frame_payload(&encode_payload(record))
}

/// A torn final record found by the reader (contract section 5). A torn
/// record never happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TornTail {
    /// Byte offset where the torn bytes start.
    pub offset: u64,
    /// Number of torn bytes, from `offset` to the end of the file.
    pub bytes: u64,
}

/// The result of reading one journal file (contract section 5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decoded {
    /// Every complete record, in file order.
    pub records: Vec<Record>,
    /// Length of the valid prefix: the file length when clean, the torn offset
    /// when torn, 0 for a torn or empty header.
    pub valid_len: u64,
    /// The torn tail, if any.
    pub torn: Option<TornTail>,
}

/// Errors reading a journal (contract sections 4 and 5). None of them is ever
/// accompanied by a mutation of the file.
#[derive(Debug, thiserror::Error)]
pub enum JournalError {
    /// The bytes are not a journal: wrong magic, or a short file that is not a
    /// prefix of a valid header.
    #[error("not an import journal")]
    NotAJournal,
    /// The file was written by a newer format version.
    #[error("journal version {found} is newer than supported version {supported}; the file was left untouched")]
    VersionTooNew {
        /// Version found in the header.
        found: u16,
        /// The newest version this build reads.
        supported: u16,
    },
    /// The file is damaged in a way that is not a torn tail.
    #[error("journal corrupt at offset {offset}: {reason}")]
    Corrupt {
        /// Byte offset of the damaged header field or frame. For an error from
        /// [`ShootView::from_records`] it is the record index instead.
        offset: u64,
        /// What was wrong.
        reason: String,
    },
    /// An I/O error reading the file.
    #[error("io error at {path}: {source}")]
    Io {
        /// The file being read.
        path: PathBuf,
        /// Underlying error.
        source: std::io::Error,
    },
}

fn corrupt(offset: u64, reason: impl Into<String>) -> JournalError {
    JournalError::Corrupt {
        offset,
        reason: reason.into(),
    }
}

/// Decode a whole journal file image, implementing every row of the reading
/// table in contract section 5. It never mutates anything; truncating a torn
/// tail is the writer's job (contract section 4).
///
/// A torn header returns zero records and `valid_len` 0, with `torn` set to
/// the whole short file when it is not empty and `None` when it is empty.
pub fn decode_journal(bytes: &[u8]) -> Result<Decoded, JournalError> {
    let total = bytes.len() as u64;
    if bytes.len() < HEADER_LEN {
        let header = encode_header();
        if bytes == &header[..bytes.len()] {
            return Ok(Decoded {
                records: Vec::new(),
                valid_len: 0,
                torn: (total > 0).then_some(TornTail {
                    offset: 0,
                    bytes: total,
                }),
            });
        }
        return Err(JournalError::NotAJournal);
    }
    if bytes[..8] != JOURNAL_MAGIC {
        return Err(JournalError::NotAJournal);
    }
    let version = u16::from_le_bytes([bytes[8], bytes[9]]);
    if version > JOURNAL_VERSION {
        return Err(JournalError::VersionTooNew {
            found: version,
            supported: JOURNAL_VERSION,
        });
    }
    if version == 0 {
        return Err(corrupt(8, "version 0"));
    }
    if u16::from_le_bytes([bytes[10], bytes[11]]) != 0 {
        return Err(corrupt(10, "flags are not 0"));
    }
    if u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) != 0 {
        return Err(corrupt(12, "reserved is not 0"));
    }

    let mut records = Vec::new();
    let mut pos = HEADER_LEN;
    while pos < bytes.len() {
        let off = pos as u64;
        let remain = bytes.len() - pos;
        let torn = |records: Vec<Record>| Decoded {
            records,
            valid_len: off,
            torn: Some(TornTail {
                offset: off,
                bytes: remain as u64,
            }),
        };
        if remain < 4 {
            return Ok(torn(records));
        }
        let len_bytes = [bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]];
        let len = u32::from_le_bytes(len_bytes);
        if len == 0 || len > MAX_PAYLOAD {
            if remain > 4 {
                return Err(corrupt(off, format!("frame length {len} out of range")));
            }
            return Ok(torn(records));
        }
        let need = 4 + len as usize + CHECK_LEN;
        if remain < need {
            return Ok(torn(records));
        }
        let payload = &bytes[pos + 4..pos + 4 + len as usize];
        let check = &bytes[pos + 4 + len as usize..pos + need];
        if frame_check(&len_bytes, payload) != check {
            if remain == need {
                return Ok(torn(records));
            }
            return Err(corrupt(off, "frame check mismatch with bytes following"));
        }
        let record = decode_payload(payload).map_err(|reason| corrupt(off, reason))?;
        records.push(record);
        pos += need;
    }
    Ok(Decoded {
        records,
        valid_len: total,
        torn: None,
    })
}

/// Read and decode the journal at `path` (contract sections 4 and 5). The file
/// is only opened for read, so a refusal leaves it byte for byte unchanged.
pub fn read_journal(path: impl AsRef<Path>) -> Result<Decoded, JournalError> {
    let path = path.as_ref();
    let bytes = std::fs::read(path).map_err(|source| JournalError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    decode_journal(&bytes)
}

// ---------------------------------------------------------------------------
// Section 12: shoot view and erase eligibility
// ---------------------------------------------------------------------------

/// A read-only fold of one shoot's records (contract sections 4 and 12).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShootView {
    /// The shoot id.
    pub shoot: ShootId,
    /// The destination library root.
    pub root: RootId,
    /// Whether erase was requested when the shoot opened.
    pub erase_requested: bool,
    /// The sealed file count, or `None` while the shoot is open.
    pub sealed: Option<u32>,
    /// The latest state of each entry; the index is the entry number.
    pub entries: Vec<ImportState>,
}

impl ShootView {
    /// Fold a shoot's records into a view (contract sections 4 and 12).
    ///
    /// The first record must be the only `ShootOpened`, and every record must
    /// carry its shoot id. An `Intent` adds its entry as `intent`; a repeat
    /// `Intent` for an entry still at `intent` is a no-op. An `Intent` after
    /// `Sealed`, for an entry already advanced, or leaving a gap in the entry
    /// numbers is refused. A `State` record sets the entry's latest state and
    /// is refused for an unknown entry. A second `Sealed` is refused.
    /// Transitions are not re-checked here; the writer owns that. Errors are
    /// `Corrupt` with `offset` set to the record index.
    pub fn from_records(records: &[Record]) -> Result<ShootView, JournalError> {
        let (shoot, root, erase_requested) = match records.first() {
            Some(Record::ShootOpened {
                shoot,
                root,
                erase_requested,
                ..
            }) => (*shoot, root.clone(), *erase_requested),
            Some(_) => return Err(corrupt(0, "first record is not ShootOpened")),
            None => return Err(corrupt(0, "no records")),
        };
        let mut view = ShootView {
            shoot,
            root,
            erase_requested,
            sealed: None,
            entries: Vec::new(),
        };
        for (i, record) in records.iter().enumerate().skip(1) {
            let at = i as u64;
            if record.shoot() != shoot {
                return Err(corrupt(at, "record belongs to another shoot"));
            }
            match record {
                Record::ShootOpened { .. } => {
                    return Err(corrupt(at, "second ShootOpened"));
                }
                Record::Intent { entry, .. } => {
                    if view.sealed.is_some() {
                        return Err(corrupt(at, "Intent after Sealed"));
                    }
                    let e = *entry as usize;
                    if e == view.entries.len() {
                        view.entries.push(ImportState::Intent);
                    } else if e > view.entries.len() {
                        return Err(corrupt(at, format!("Intent for entry {e} leaves a gap")));
                    } else if view.entries[e] != ImportState::Intent {
                        return Err(corrupt(at, format!("Intent for advanced entry {e}")));
                    }
                }
                Record::State { entry, detail, .. } => {
                    let e = *entry as usize;
                    match view.entries.get_mut(e) {
                        Some(slot) => *slot = detail.state(),
                        None => {
                            return Err(corrupt(at, format!("State for unknown entry {e}")));
                        }
                    }
                }
                Record::Sealed { file_count, .. } => {
                    if view.sealed.is_some() {
                        return Err(corrupt(at, "second Sealed"));
                    }
                    view.sealed = Some(*file_count);
                }
            }
        }
        Ok(view)
    }
}

/// Whether a shoot is erase-eligible (contract section 12): sealed, at least
/// one entry, the entry count equal to the sealed file count, and every
/// entry's latest state `cataloged`, `erased` or `duplicate`. Eligibility is
/// not the decision to erase; that also needs `erase_requested`.
pub fn shoot_erase_eligible(view: &ShootView) -> bool {
    match view.sealed {
        Some(count) => {
            count > 0
                && view.entries.len() == count as usize
                && view.entries.iter().all(|s| s.is_erase_eligible())
        }
        None => false,
    }
}
