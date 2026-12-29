//! Checked RAW probe and decode reservations. Older keys were measured on the
//! 2026-10-23 corpus; `MEASURED_KEYS` is derived from `measurements/raw-reservations/results.tsv`.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Sampler latency may cross a reservation by this measured amount before the
/// parent observes it and kills the worker.
pub const SAMPLER_OVERSHOOT_BYTES: u64 = 2_097_152;
/// Largest measured three-channel DNG. Admission above this stays closed until
/// a larger corpus point exists.
pub const DNG_LINEAR_3CH_MAX_PIXELS: u64 = 34_822_636;
/// The rawler release [`MEASURED_KEYS`] was measured against. A test fails when
/// the linked version moves, until someone measures again.
pub const MEASURED_RAWLER_VERSION: &str = "0.8.0";
/// The release worker build that produced `measurements/raw-reservations/results.tsv`.
pub const MEASURED_WORKER_SHA256: &str =
    "d4061268fcc8764d5cdefb38bc959c72d8f6df4e5be12dcd3e464853738434b7";
/// Worker build used for the newly measured CRW rows in `results.tsv`.
pub const CRW_MEASURED_WORKER_SHA256: &str =
    "dbc38b5f51c207bde3e9786cf6a45149a587ebc9f1b2d1d67f23948f85946831";

/// `(identity, reservation_bytes, pixel_cap, source_byte_cap)` for the CFA, one
/// channel, U16 frames of each format. Every number is recomputed by a unit test
/// from the per-run rows in `measurements/raw-reservations/results.tsv`: the
/// reservation is the largest `ceil(1.20 * (max + (max - min)))` across a format's
/// files, and the caps are the largest measured pixel and source byte counts.
const MEASURED_KEYS: [(DecoderIdentity, u64, u64, u64); 7] = [
    (DecoderIdentity::Arw, 426_757_325, 64_749_568, 134_701_056),
    (DecoderIdentity::Cr3, 556_754_535, 47_912_000, 73_484_232),
    (DecoderIdentity::Crw, 107_701_863, 8_306_496, 8_591_234),
    (DecoderIdentity::Nef, 387_022_848, 45_749_760, 98_180_608),
    (DecoderIdentity::Orf, 401_217_946, 81_036_800, 65_458_688),
    (DecoderIdentity::Pef, 348_350_055, 52_047_872, 176_227_099),
    (DecoderIdentity::Rw2, 587_661_312, 96_160_064, 140_763_136),
];

/// The measured decode reservation in bytes for `identity`, straight from
/// `MEASURED_KEYS`, or `None` when the format has no measured key.
pub fn measured_decode_reservation(identity: DecoderIdentity) -> Option<u64> {
    MEASURED_KEYS
        .iter()
        .find(|(id, ..)| *id == identity)
        .map(|(_, reservation, ..)| *reservation)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecoderIdentity {
    Cr2,
    Crw,
    Cr3,
    Dng,
    Raf,
    Nef,
    Arw,
    Rw2,
    Orf,
    Pef,
    Unknown,
}

impl DecoderIdentity {
    pub const fn wire(self) -> &'static str {
        match self {
            Self::Cr2 => "CR2",
            Self::Crw => "CRW",
            Self::Cr3 => "CR3",
            Self::Nef => "NEF",
            Self::Arw => "ARW",
            Self::Rw2 => "RW2",
            Self::Orf => "ORF",
            Self::Pef => "PEF",
            Self::Dng => "DNG",
            Self::Raf => "RAF",
            Self::Unknown => "UNKNOWN",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "CR2" => Self::Cr2,
            "CRW" => Self::Crw,
            "CR3" => Self::Cr3,
            "NEF" => Self::Nef,
            "ARW" => Self::Arw,
            "RW2" => Self::Rw2,
            "ORF" => Self::Orf,
            "PEF" => Self::Pef,
            "DNG" => Self::Dng,
            "RAF" => Self::Raf,
            "UNKNOWN" => Self::Unknown,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawPhotometricLayout {
    Cfa,
    LinearRaw,
    BlackIsZero,
}

impl RawPhotometricLayout {
    const fn wire(self) -> &'static str {
        match self {
            Self::Cfa => "CFA",
            Self::LinearRaw => "LINEAR",
            Self::BlackIsZero => "MONO",
        }
    }

    fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "CFA" => Self::Cfa,
            "LINEAR" => Self::LinearRaw,
            "MONO" => Self::BlackIsZero,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawStorageKind {
    U16,
    F32,
}

impl RawStorageKind {
    pub const fn element_bytes(self) -> u64 {
        match self {
            Self::U16 => 2,
            Self::F32 => 4,
        }
    }

    const fn wire(self) -> &'static str {
        match self {
            Self::U16 => "U16",
            Self::F32 => "F32",
        }
    }

    fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "U16" => Self::U16,
            "F32" => Self::F32,
            _ => return None,
        })
    }
}

/// Pixel-free record sent before the parent permits allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawProbeRecord {
    pub decoder_identity: DecoderIdentity,
    pub width: u32,
    pub height: u32,
    pub channels: u32,
    pub layout: RawPhotometricLayout,
    pub declared_bits: u32,
    pub storage_kind: RawStorageKind,
    pub sample_count: u64,
    pub payload_bytes: u64,
    pub source_bytes: u64,
}

impl RawProbeRecord {
    #[allow(clippy::too_many_arguments)]
    pub fn checked(
        decoder_identity: DecoderIdentity,
        width: usize,
        height: usize,
        channels: usize,
        layout: RawPhotometricLayout,
        declared_bits: usize,
        storage_kind: RawStorageKind,
        source_bytes: u64,
    ) -> Result<Self, ReservationError> {
        let width = u32::try_from(width).map_err(|_| ReservationError::ArithmeticOverflow)?;
        let height = u32::try_from(height).map_err(|_| ReservationError::ArithmeticOverflow)?;
        let channels = u32::try_from(channels).map_err(|_| ReservationError::ArithmeticOverflow)?;
        let declared_bits =
            u32::try_from(declared_bits).map_err(|_| ReservationError::ArithmeticOverflow)?;
        if width == 0 || height == 0 || channels == 0 {
            return Err(ReservationError::ZeroDimension {
                width,
                height,
                channels,
            });
        }
        let sample_count = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|value| value.checked_mul(u64::from(channels)))
            .ok_or(ReservationError::ArithmeticOverflow)?;
        let payload_bytes = sample_count
            .checked_mul(storage_kind.element_bytes())
            .ok_or(ReservationError::ArithmeticOverflow)?;
        Ok(Self {
            decoder_identity,
            width,
            height,
            channels,
            layout,
            declared_bits,
            storage_kind,
            sample_count,
            payload_bytes,
            source_bytes,
        })
    }

    pub fn wire_line(self) -> String {
        format!(
            "FTRP1\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            self.decoder_identity.wire(),
            self.width,
            self.height,
            self.channels,
            self.layout.wire(),
            self.declared_bits,
            self.storage_kind.wire(),
            self.sample_count,
            self.payload_bytes,
            self.source_bytes
        )
    }

    pub fn parse_wire(line: &str) -> Result<Self, ReservationError> {
        let fields: Vec<&str> = line.trim_end().split('\t').collect();
        if fields.len() != 11 || fields[0] != "FTRP1" {
            return Err(ReservationError::BadProbeRecord);
        }
        let number = |index: usize| {
            fields[index]
                .parse::<u64>()
                .map_err(|_| ReservationError::BadProbeRecord)
        };
        let width = u32::try_from(number(2)?).map_err(|_| ReservationError::BadProbeRecord)?;
        let height = u32::try_from(number(3)?).map_err(|_| ReservationError::BadProbeRecord)?;
        let channels = u32::try_from(number(4)?).map_err(|_| ReservationError::BadProbeRecord)?;
        let declared_bits =
            u32::try_from(number(6)?).map_err(|_| ReservationError::BadProbeRecord)?;
        let record = Self::checked(
            DecoderIdentity::from_wire(fields[1]).ok_or(ReservationError::BadProbeRecord)?,
            width as usize,
            height as usize,
            channels as usize,
            RawPhotometricLayout::from_wire(fields[5]).ok_or(ReservationError::BadProbeRecord)?,
            declared_bits as usize,
            RawStorageKind::from_wire(fields[7]).ok_or(ReservationError::BadProbeRecord)?,
            number(10)?,
        )?;
        if record.sample_count != number(8)? || record.payload_bytes != number(9)? {
            return Err(ReservationError::BadProbeRecord);
        }
        Ok(record)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReservationEvidence {
    FreezeCandidate,
    Provisional,
    ProvisionalExtrapolation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeReservation {
    pub bytes: u64,
    pub evidence: ReservationEvidence,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReservationError {
    ArithmeticOverflow,
    ZeroDimension {
        width: u32,
        height: u32,
        channels: u32,
    },
    BadProbeRecord,
    SourceIdentityChanged {
        expected_bytes: u64,
        actual_bytes: u64,
    },
    UnsupportedKey {
        decoder: DecoderIdentity,
        layout: RawPhotometricLayout,
        channels: u32,
        storage: RawStorageKind,
    },
    MeasuredAdmissionCap {
        decoder: DecoderIdentity,
        pixels: u64,
        limit_pixels: u64,
        source_bytes: u64,
        limit_source_bytes: u64,
    },
    DngLinearAdmissionCap {
        pixels: u64,
        limit_pixels: u64,
    },
}

impl std::fmt::Display for ReservationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ArithmeticOverflow => write!(f, "RAW reservation arithmetic overflowed"),
            Self::ZeroDimension {
                width,
                height,
                channels,
            } => write!(
                f,
                "RAW probe returned zero dimensions: {width} x {height} x {channels}"
            ),
            Self::BadProbeRecord => write!(f, "RAW worker returned a malformed probe record"),
            Self::SourceIdentityChanged {
                expected_bytes,
                actual_bytes,
            } => write!(
                f,
                "RAW source size changed during probe: expected {expected_bytes} bytes, worker opened {actual_bytes} bytes"
            ),
            Self::UnsupportedKey {
                decoder,
                layout,
                channels,
                storage,
            } => write!(
                f,
                "no measured RAW reservation for {decoder:?}/{layout:?}/{channels}/{storage:?}"
            ),
            Self::MeasuredAdmissionCap {
                decoder,
                pixels,
                limit_pixels,
                source_bytes,
                limit_source_bytes,
            } => write!(
                f,
                "{decoder:?} exceeds measured RAW admission bounds: {pixels} pixels (limit {limit_pixels}), {source_bytes} source bytes (limit {limit_source_bytes})"
            ),
            Self::DngLinearAdmissionCap {
                pixels,
                limit_pixels,
            } => write!(
                f,
                "three-channel DNG has {pixels} pixels, above the measured {limit_pixels} pixel admission cap"
            ),
        }
    }
}

impl std::error::Error for ReservationError {}

/// Probe lease selected before rawler maps the source. CR2 and RAF use their
/// decoder-specific guarded fits, DNG uses its mixed-layout fit, and an
/// unrecognised header pays the corpus-wide fallback.
pub fn probe_reservation(
    identity: DecoderIdentity,
    source_bytes: u64,
) -> Result<u64, ReservationError> {
    let (fixed, per_million) = match identity {
        DecoderIdentity::Cr2 => (47_411_037, 1_212_797),
        DecoderIdentity::Dng => (189_430_330, 4_796_839),
        DecoderIdentity::Raf => (44_950_829, 2_392_980),
        DecoderIdentity::Unknown
        | DecoderIdentity::Cr3
        | DecoderIdentity::Crw
        | DecoderIdentity::Nef
        | DecoderIdentity::Arw
        | DecoderIdentity::Rw2
        | DecoderIdentity::Orf
        | DecoderIdentity::Pef => (264_139_860, 4_077_292),
    };
    guarded_line(fixed, per_million, source_bytes)
}

pub fn decode_reservation(record: RawProbeRecord) -> Result<DecodeReservation, ReservationError> {
    let pixels = u64::from(record.width)
        .checked_mul(u64::from(record.height))
        .ok_or(ReservationError::ArithmeticOverflow)?;
    // Fixed reserves use each format's own guarded five-run maxima. Other bodies
    // and compression modes remain provisional even below these bounds. See
    // docs/ledgers/2026-11-03-phase-3-increment-6-image-ledger.md.
    let measured = MEASURED_KEYS
        .iter()
        .find(|key| key.0 == record.decoder_identity);
    if let Some(&(decoder, bytes, limit_pixels, limit_source_bytes)) = measured {
        if record.layout != RawPhotometricLayout::Cfa
            || record.channels != 1
            || record.storage_kind != RawStorageKind::U16
        {
            return Err(ReservationError::UnsupportedKey {
                decoder,
                layout: record.layout,
                channels: record.channels,
                storage: record.storage_kind,
            });
        }
        let over_source = record.source_bytes > limit_source_bytes;
        // A CR3 file bigger than any measured file is ordinary: size follows
        // ISO and scene detail on the same body. At a fixed geometry the peak
        // rose by at most one byte per source byte, so each extra byte reserves
        // 1.20 and the grade records the extrapolation. Other formats have too
        // few files at one geometry to show that, so they stay refused.
        if pixels > limit_pixels || (over_source && decoder != DecoderIdentity::Cr3) {
            return Err(ReservationError::MeasuredAdmissionCap {
                decoder,
                pixels,
                limit_pixels,
                source_bytes: record.source_bytes,
                limit_source_bytes,
            });
        }
        if over_source {
            let extra = (record.source_bytes - limit_source_bytes)
                .checked_mul(6)
                .ok_or(ReservationError::ArithmeticOverflow)?
                .div_ceil(5);
            return Ok(DecodeReservation {
                bytes: bytes
                    .checked_add(extra)
                    .ok_or(ReservationError::ArithmeticOverflow)?,
                evidence: ReservationEvidence::ProvisionalExtrapolation,
            });
        }
        return Ok(DecodeReservation {
            bytes,
            evidence: ReservationEvidence::Provisional,
        });
    }
    let (fixed, per_million, evidence) = match (
        record.decoder_identity,
        record.layout,
        record.channels,
        record.storage_kind,
    ) {
        (DecoderIdentity::Cr2, RawPhotometricLayout::Cfa, 1, RawStorageKind::U16) => (
            6_854_084,
            4_345_412,
            if pixels > 20_646_144 {
                ReservationEvidence::ProvisionalExtrapolation
            } else {
                ReservationEvidence::Provisional
            },
        ),
        (DecoderIdentity::Dng, RawPhotometricLayout::Cfa, 1, RawStorageKind::U16) => {
            (54_210_477, 2_321_273, ReservationEvidence::FreezeCandidate)
        }
        (DecoderIdentity::Dng, RawPhotometricLayout::Cfa, 1, RawStorageKind::F32) => {
            (54_210_477, 2_321_273, ReservationEvidence::Provisional)
        }
        (DecoderIdentity::Dng, RawPhotometricLayout::LinearRaw, 3, _) => {
            if pixels > DNG_LINEAR_3CH_MAX_PIXELS {
                return Err(ReservationError::DngLinearAdmissionCap {
                    pixels,
                    limit_pixels: DNG_LINEAR_3CH_MAX_PIXELS,
                });
            }
            (0, 3_300_360, ReservationEvidence::Provisional)
        }
        (DecoderIdentity::Raf, RawPhotometricLayout::Cfa, 1, RawStorageKind::U16) => (
            44_625_964,
            2_462_658,
            if pixels > 103_367_232 {
                ReservationEvidence::ProvisionalExtrapolation
            } else {
                ReservationEvidence::Provisional
            },
        ),
        (decoder, layout, channels, storage) => {
            return Err(ReservationError::UnsupportedKey {
                decoder,
                layout,
                channels,
                storage,
            });
        }
    };
    Ok(DecodeReservation {
        bytes: guarded_line(fixed, per_million, record.payload_bytes)?,
        evidence,
    })
}

/// Minimum pixel-scaled reservation floor (48 MiB) so small-sensor RAW bodies
/// still reserve enough working headroom for container headers and demosaic scratch.
pub const PIXEL_SCALED_RESERVATION_FLOOR_BYTES: u64 = 48 * 1024 * 1024;

/// Compute a pixel-scaled RAW decode reservation: for formats in [`MEASURED_KEYS`],
/// scales the flagship reservation proportionally by `pixels / limit_pixels` (with a
/// 25% fixed base plus 75% pixel-proportional component, bounded below by
/// [`PIXEL_SCALED_RESERVATION_FLOOR_BYTES`] and above by the flagship `bytes` cap)
/// so lower-megapixel bodies reserve proportionally less RAM than 45-96 MP flagships.
pub fn decode_reservation_pixel_scaled(
    record: RawProbeRecord,
) -> Result<DecodeReservation, ReservationError> {
    let base = decode_reservation(record)?;
    let pixels = u64::from(record.width)
        .checked_mul(u64::from(record.height))
        .ok_or(ReservationError::ArithmeticOverflow)?;
    if let Some(&(_decoder, flagship_bytes, limit_pixels, _limit_source)) = MEASURED_KEYS
        .iter()
        .find(|key| key.0 == record.decoder_identity)
    {
        if pixels < limit_pixels && limit_pixels > 0 && base.bytes == flagship_bytes {
            let fixed_quarter = flagship_bytes / 4;
            let variable_three_quarters = flagship_bytes.saturating_sub(fixed_quarter);
            let scaled_var = ((u128::from(variable_three_quarters) * u128::from(pixels))
                .div_ceil(u128::from(limit_pixels))) as u64;
            let scaled = fixed_quarter.saturating_add(scaled_var).clamp(
                PIXEL_SCALED_RESERVATION_FLOOR_BYTES.min(flagship_bytes),
                flagship_bytes,
            );
            return Ok(DecodeReservation {
                bytes: scaled,
                evidence: base.evidence,
            });
        }
    }
    Ok(base)
}

fn guarded_line(fixed: u64, per_million: u64, value: u64) -> Result<u64, ReservationError> {
    let variable = per_million
        .checked_mul(value)
        .and_then(|product| product.checked_add(999_999))
        .ok_or(ReservationError::ArithmeticOverflow)?
        / 1_000_000;
    fixed
        .checked_add(variable)
        .ok_or(ReservationError::ArithmeticOverflow)
}

/// Read only the small identifying header needed to choose a probe line. A
/// false negative is safe because it selects the larger corpus-wide fallback.
pub fn decoder_hint(path: &Path) -> DecoderIdentity {
    decoder_hint_result(path).unwrap_or(DecoderIdentity::Unknown)
}

fn decoder_hint_result(path: &Path) -> std::io::Result<DecoderIdentity> {
    let mut file = File::open(path)?;
    let mut head = [0u8; 16];
    file.read_exact(&mut head)?;
    if &head[4..12] == b"ftypcrx " {
        return Ok(DecoderIdentity::Cr3);
    }
    if &head[..16] == b"FUJIFILMCCD-RAW " {
        return Ok(DecoderIdentity::Raf);
    }
    let little = match &head[..2] {
        b"II" => true,
        b"MM" => false,
        _ => return Ok(DecoderIdentity::Unknown),
    };
    let u16_at = |bytes: &[u8]| {
        if little {
            u16::from_le_bytes(bytes.try_into().unwrap())
        } else {
            u16::from_be_bytes(bytes.try_into().unwrap())
        }
    };
    let u32_at = |bytes: &[u8]| {
        if little {
            u32::from_le_bytes(bytes.try_into().unwrap())
        } else {
            u32::from_be_bytes(bytes.try_into().unwrap())
        }
    };
    if u16_at(&head[2..4]) != 42 {
        return Ok(DecoderIdentity::Unknown);
    }
    if &head[8..12] == b"CR\x02\0" {
        return Ok(DecoderIdentity::Cr2);
    }
    let ifd_offset = u64::from(u32_at(&head[4..8]));
    file.seek(SeekFrom::Start(ifd_offset))?;
    let mut count = [0u8; 2];
    file.read_exact(&mut count)?;
    let count = usize::from(u16_at(&count));
    if count > 4096 {
        return Ok(DecoderIdentity::Unknown);
    }
    let mut entry = [0u8; 12];
    for _ in 0..count {
        file.read_exact(&mut entry)?;
        if u16_at(&entry[..2]) == 50_706 {
            return Ok(DecoderIdentity::Dng);
        }
    }
    Ok(DecoderIdentity::Unknown)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(
        decoder_identity: DecoderIdentity,
        width: u32,
        height: u32,
        channels: u32,
        layout: RawPhotometricLayout,
        storage_kind: RawStorageKind,
    ) -> RawProbeRecord {
        RawProbeRecord::checked(
            decoder_identity,
            width as usize,
            height as usize,
            channels as usize,
            layout,
            16,
            storage_kind,
            100,
        )
        .unwrap()
    }

    #[test]
    fn settled_decode_reservations_match_report_numbers() {
        let cr2 = record(
            DecoderIdentity::Cr2,
            5568,
            3708,
            1,
            RawPhotometricLayout::Cfa,
            RawStorageKind::U16,
        );
        assert_eq!(decode_reservation(cr2).unwrap().bytes, 186_286_088);
        let dng_cfa = record(
            DecoderIdentity::Dng,
            8424,
            5632,
            1,
            RawPhotometricLayout::Cfa,
            RawStorageKind::U16,
        );
        assert_eq!(decode_reservation(dng_cfa).unwrap().bytes, 274_471_281);
        let raf = record(
            DecoderIdentity::Raf,
            11808,
            8754,
            1,
            RawPhotometricLayout::Cfa,
            RawStorageKind::U16,
        );
        assert_eq!(decode_reservation(raf).unwrap().bytes, 553_742_246);
        let dng = record(
            DecoderIdentity::Dng,
            9371,
            3716,
            3,
            RawPhotometricLayout::LinearRaw,
            RawStorageKind::U16,
        );
        assert_eq!(decode_reservation(dng).unwrap().bytes, 689_563_410);
    }

    #[test]
    fn decoder_specific_probe_lines_and_unknown_fallback_are_exact() {
        assert_eq!(
            probe_reservation(DecoderIdentity::Cr2, 29_119_830).unwrap(),
            82_727_480
        );
        assert_eq!(
            probe_reservation(DecoderIdentity::Dng, 103_828_566).unwrap(),
            687_479_245
        );
        assert_eq!(
            probe_reservation(DecoderIdentity::Raf, 105_414_880).unwrap(),
            297_206_529
        );
        assert_eq!(
            probe_reservation(DecoderIdentity::Unknown, 105_414_880).unwrap(),
            693_947_107
        );
    }

    #[test]
    fn three_channel_dng_is_capped_and_arithmetic_is_checked() {
        let too_large = record(
            DecoderIdentity::Dng,
            10_000,
            4_000,
            3,
            RawPhotometricLayout::LinearRaw,
            RawStorageKind::U16,
        );
        assert!(matches!(
            decode_reservation(too_large),
            Err(ReservationError::DngLinearAdmissionCap { .. })
        ));
        assert_eq!(
            probe_reservation(DecoderIdentity::Unknown, u64::MAX),
            Err(ReservationError::ArithmeticOverflow)
        );
    }

    #[test]
    fn reservation_key_includes_decoder_layout_channels_and_storage() {
        let same_shape = |decoder_identity| {
            record(
                decoder_identity,
                100,
                100,
                1,
                RawPhotometricLayout::Cfa,
                RawStorageKind::U16,
            )
        };
        let cr2 = decode_reservation(same_shape(DecoderIdentity::Cr2))
            .unwrap()
            .bytes;
        let dng = decode_reservation(same_shape(DecoderIdentity::Dng))
            .unwrap()
            .bytes;
        let raf = decode_reservation(same_shape(DecoderIdentity::Raf))
            .unwrap()
            .bytes;
        assert_ne!(cr2, dng);
        assert_ne!(dng, raf);
        assert!(matches!(
            decode_reservation(record(
                DecoderIdentity::Cr2,
                100,
                100,
                1,
                RawPhotometricLayout::LinearRaw,
                RawStorageKind::U16,
            )),
            Err(ReservationError::UnsupportedKey { .. })
        ));
    }

    // Recorded worker probe records from the digest-verified corpus. Each
    // identity has a separately reported default-suite admission check.
    macro_rules! recorded_probe_admission {
        ($name:ident, $wire:literal, $identity:ident, $bytes:literal) => {
            #[test]
            fn $name() {
                let probe = RawProbeRecord::parse_wire($wire).unwrap();
                assert_eq!(probe.decoder_identity, DecoderIdentity::$identity);
                assert_eq!(decode_reservation(probe).unwrap().bytes, $bytes);
            }
        };
    }
    recorded_probe_admission!(
        recorded_cr3_probe_is_admitted,
        "FTRP1\tCR3\t5376\t3574\t1\tCFA\t16\tU16\t19213824\t38427648\t7564960",
        Cr3,
        556_754_535
    );
    recorded_probe_admission!(
        recorded_nef_probe_is_admitted,
        "FTRP1\tNEF\t6216\t4136\t1\tCFA\t16\tU16\t25709376\t51418752\t23073359",
        Nef,
        387_022_848
    );
    recorded_probe_admission!(
        recorded_arw_probe_is_admitted,
        "FTRP1\tARW\t6048\t4024\t1\tCFA\t16\tU16\t24337152\t48674304\t25631488",
        Arw,
        426_757_325
    );
    recorded_probe_admission!(
        recorded_rw2_probe_is_admitted,
        "FTRP1\tRW2\t5264\t3904\t1\tCFA\t16\tU16\t20550656\t41101312\t24204288",
        Rw2,
        587_661_312
    );
    recorded_probe_admission!(
        recorded_orf_probe_is_admitted,
        "FTRP1\tORF\t5220\t3912\t1\tCFA\t16\tU16\t20420640\t40841280\t21820729",
        Orf,
        401_217_946
    );
    recorded_probe_admission!(
        recorded_pef_probe_is_admitted,
        "FTRP1\tPEF\t6080\t4064\t1\tCFA\t16\tU16\t24709120\t49418240\t28663115",
        Pef,
        348_350_055
    );

    const RESULTS: &str = include_str!("../../measurements/raw-reservations/results.tsv");
    const DRIVER: &str = include_str!("../../measurements/raw-reservations/measure.py");

    struct Sample {
        identity: DecoderIdentity,
        high_waters: Vec<u64>,
        pixels: u64,
        source_bytes: u64,
    }

    fn samples(results: &str) -> std::collections::BTreeMap<String, Sample> {
        let mut samples = std::collections::BTreeMap::<String, Sample>::new();
        for line in results.lines().filter(|line| !line.starts_with('#')) {
            let fields: Vec<&str> = line.split('\t').collect();
            assert_eq!(fields.len(), 7, "bad row: {line}");
            let number = |index: usize| fields[index].parse::<u64>().unwrap();
            let extension = fields[0].rsplit('.').next().unwrap().to_ascii_uppercase();
            let sample = samples.entry(fields[0].to_owned()).or_insert(Sample {
                identity: DecoderIdentity::from_wire(&extension).unwrap(),
                high_waters: Vec::new(),
                pixels: number(2) * number(3),
                source_bytes: number(4),
            });
            assert_eq!(sample.pixels, number(2) * number(3), "{line}");
            assert_eq!(sample.source_bytes, number(4), "{line}");
            sample.high_waters.push(number(5).max(number(6)));
        }
        samples
    }

    /// The method, applied to the rows: nothing here reads [`MEASURED_KEYS`].
    fn derive_keys(results: &str) -> Vec<(DecoderIdentity, u64, u64, u64)> {
        let mut keys: Vec<(DecoderIdentity, u64, u64, u64)> = Vec::new();
        for sample in samples(results).values() {
            let max = *sample.high_waters.iter().max().unwrap();
            let min = *sample.high_waters.iter().min().unwrap();
            let guarded = max + (max - min);
            let required = (guarded * 6).div_ceil(5);
            let position = keys.iter().position(|key| key.0 == sample.identity);
            let index = position.unwrap_or_else(|| {
                keys.push((sample.identity, 0, 0, 0));
                keys.len() - 1
            });
            let key = &mut keys[index];
            key.1 = key.1.max(required);
            key.2 = key.2.max(sample.pixels);
            key.3 = key.3.max(sample.source_bytes);
        }
        keys.sort_by_key(|key| key.0.wire());
        keys
    }

    #[test]
    fn measured_keys_recompute_from_the_committed_runs() {
        assert_eq!(derive_keys(RESULTS), MEASURED_KEYS.to_vec());
    }

    #[test]
    fn a_changed_run_changes_the_derived_reservation() {
        // Guards the test above against becoming a tautology: the largest CR3
        // peak sets the CR3 reservation, so moving it must move the result.
        let edited = RESULTS.replace("461815808", "471815808");
        assert_ne!(edited, RESULTS);
        let derived = derive_keys(&edited);
        let cr3 = |keys: &[(DecoderIdentity, u64, u64, u64)]| {
            keys.iter()
                .find(|key| key.0 == DecoderIdentity::Cr3)
                .unwrap()
                .1
        };
        assert!(cr3(&derived) > cr3(&MEASURED_KEYS));
    }

    #[test]
    fn evidence_names_its_build_corpus_and_every_sample() {
        let meta = |name: &str| {
            RESULTS
                .lines()
                .find_map(|line| line.strip_prefix(&format!("#meta\t{name}\t")))
                .unwrap_or_else(|| panic!("no {name} in results.tsv"))
        };
        assert_eq!(meta("rawler_version"), MEASURED_RAWLER_VERSION);
        assert_eq!(meta("worker_sha256"), MEASURED_WORKER_SHA256);
        assert_eq!(meta("legacy_worker_sha256"), MEASURED_WORKER_SHA256);
        assert_eq!(meta("crw_worker_sha256"), CRW_MEASURED_WORKER_SHA256);
        assert!(RESULTS.lines().any(|line| line.starts_with(
            "#source\tCanon-PowerShot-Pro1-ARGB.CRW\traw.pixls.us non-CC0 sample; measurement-only; not redistributed\t"
        )));
        assert!(meta("corpus")
            .ends_with("da6f912aa83281c8785e3fdc027e8ccac8827267acbaca1cad6245a8aa6dd76c"));
        assert!(DRIVER.contains(&format!(
            "PINNED_WORKER_SHA256 = \"{CRW_MEASURED_WORKER_SHA256}\""
        )));
        assert!(DRIVER.contains(&format!(
            "PINNED_RAWLER_VERSION = \"{MEASURED_RAWLER_VERSION}\""
        )));
        assert!(
            DRIVER.contains("f\"#sample\\t{path.name}\\t{sha256(path)}\\t{PINNED_WORKER_SHA256}\"")
        );
        for (name, sample) in samples(RESULTS) {
            assert_eq!(sample.high_waters.len(), 5, "{name}");
            let sample_line = RESULTS
                .lines()
                .find_map(|line| line.strip_prefix(&format!("#sample\t{name}\t")))
                .unwrap_or_else(|| panic!("no digest for {name}"));
            let fields: Vec<&str> = sample_line.split('\t').collect();
            let digest = fields[0];
            assert_eq!(digest.len(), 64, "{name}");
            assert!(
                digest.bytes().all(|byte| byte.is_ascii_hexdigit()),
                "{name}"
            );
            if sample.identity == DecoderIdentity::Crw {
                assert_eq!(fields.get(1), Some(&CRW_MEASURED_WORKER_SHA256), "{name}");
            } else {
                assert_eq!(
                    fields.len(),
                    1,
                    "legacy sample unexpectedly names a worker: {name}"
                );
            }
        }
    }

    #[test]
    fn linked_rawler_is_the_measured_version() {
        let lock = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock"),
        )
        .unwrap();
        let version = locked_version(&lock, "rawler").expect("rawler in Cargo.lock");
        assert_eq!(
            version, MEASURED_RAWLER_VERSION,
            "rawler moved: measure again with measurements/raw-reservations/measure.py"
        );
    }

    /// The version line under `name = "<package>"` in a Cargo.lock. Line based,
    /// so a checkout with CRLF endings (Git for Windows, core.autocrlf=true)
    /// reads the same as LF.
    fn locked_version<'a>(lock: &'a str, package: &str) -> Option<&'a str> {
        let name_line = format!("name = \"{package}\"");
        let mut lines = lock.lines();
        lines.find(|line| *line == name_line)?;
        lines
            .next()?
            .strip_prefix("version = \"")?
            .strip_suffix('"')
    }

    #[test]
    fn locked_version_reads_lf_and_crlf_lock_files() {
        let lf = "[[package]]\nname = \"rawler-x\"\nversion = \"9.9.9\"\n\n[[package]]\nname = \"rawler\"\nversion = \"0.7.1\"\nsource = \"x\"\n";
        let crlf = lf.replace('\n', "\r\n");
        assert_eq!(locked_version(lf, "rawler"), Some("0.7.1"));
        assert_eq!(locked_version(&crlf, "rawler"), Some("0.7.1"));
        assert_eq!(locked_version(&crlf, "rawler-x"), Some("9.9.9"));
        assert_eq!(locked_version(lf, "absent"), None);
    }

    fn cr3_probe(width: usize, height: usize, source_bytes: u64) -> RawProbeRecord {
        RawProbeRecord::checked(
            DecoderIdentity::Cr3,
            width,
            height,
            1,
            RawPhotometricLayout::Cfa,
            16,
            RawStorageKind::U16,
            source_bytes,
        )
        .unwrap()
    }

    #[test]
    fn full_frame_cr3_bodies_are_admitted() {
        // Geometries and sizes the worker reported in results.tsv, then the
        // 8192 x 5464 active area the published specifications quote.
        for (width, height, source_bytes) in [
            (8352, 5586, 73_484_232), // EOS R5, RAW with dual pixel
            (8352, 5586, 16_815_190), // EOS R5, CRAW
            (8480, 5650, 54_439_072), // EOS R5 Mark II, RAW
            (8480, 5650, 27_527_840), // EOS R5 Mark II, CRAW
            (7128, 4732, 31_581_690), // EOS M6 Mark II
            (6888, 4546, 16_351_073), // EOS R
            (5376, 3574, 7_564_960),  // the committed crop fixture
            (8192, 5464, 60_000_000), // active area, inside both caps
        ] {
            let admitted = decode_reservation(cr3_probe(width, height, source_bytes)).unwrap();
            assert_eq!(admitted.bytes, 556_754_535, "{width} x {height}");
            assert_eq!(admitted.evidence, ReservationEvidence::Provisional);
        }
    }

    macro_rules! full_resolution_admission {
        ($name:ident, $identity:ident, $width:literal, $height:literal, $source:literal, $pixels:literal, $reserve:literal) => {
            #[test]
            fn $name() {
                let probe = RawProbeRecord::checked(
                    DecoderIdentity::$identity,
                    $width,
                    $height,
                    1,
                    RawPhotometricLayout::Cfa,
                    16,
                    RawStorageKind::U16,
                    $source,
                )
                .unwrap();
                assert_eq!(probe.sample_count, $pixels);
                let admitted = decode_reservation(probe).unwrap();
                assert_eq!(admitted.bytes, $reserve);
                assert_eq!(admitted.evidence, ReservationEvidence::Provisional);
            }
        };
    }

    #[test]
    fn pixel_scaled_reservation_reduces_lower_megapixel_bodies_and_preserves_flagship() {
        // 24 MP APS-C / full-frame CR3 (6000x4000 = 24,000,000 pixels vs 47,912,000 flagship)
        let small_cr3 = cr3_probe(6000, 4000, 25_000_000);
        let unscaled = decode_reservation(small_cr3).unwrap();
        let scaled = decode_reservation_pixel_scaled(small_cr3).unwrap();
        assert!(
            scaled.bytes < unscaled.bytes,
            "expected pixel-scaled {} < flagship {}",
            scaled.bytes,
            unscaled.bytes
        );
        assert!(scaled.bytes >= PIXEL_SCALED_RESERVATION_FLOOR_BYTES);
        // Flagship 47.9 MP CR3 (8480x5650) gets the full flagship reservation
        let flagship_cr3 = cr3_probe(8480, 5650, 54_439_072);
        assert_eq!(
            decode_reservation_pixel_scaled(flagship_cr3).unwrap().bytes,
            decode_reservation(flagship_cr3).unwrap().bytes
        );
    }

    // Full-resolution worker probe facts from the new committed rows. These
    // cases use real body geometries and source sizes rather than feeding the
    // derived cap constants back into admission.
    full_resolution_admission!(
        full_resolution_sony_a7r_v_arw_is_admitted,
        Arw,
        9728,
        6656,
        85_950_464,
        64_749_568,
        426_757_325
    );
    full_resolution_admission!(
        full_resolution_nikon_d850_nef_is_admitted,
        Nef,
        8288,
        5520,
        98_180_608,
        45_749_760,
        387_022_848
    );
    full_resolution_admission!(
        high_resolution_panasonic_s5_ii_rw2_is_admitted,
        Rw2,
        12008,
        8008,
        140_763_136,
        96_160_064,
        587_661_312
    );
    full_resolution_admission!(
        full_resolution_pentax_645z_pef_is_admitted,
        Pef,
        8384,
        6208,
        70_320_551,
        52_047_872,
        348_350_055
    );
    full_resolution_admission!(
        high_resolution_om_1_orf_is_admitted,
        Orf,
        10400,
        7792,
        65_458_688,
        81_036_800,
        401_217_946
    );
    full_resolution_admission!(
        full_resolution_canon_eos_d60_crw_is_admitted,
        Crw,
        3152,
        2068,
        8_591_234,
        6_518_336,
        107_701_863
    );
    full_resolution_admission!(
        full_resolution_canon_powershot_pro1_crw_is_admitted,
        Crw,
        3344,
        2484,
        8_163_966,
        8_306_496,
        107_701_863
    );

    #[test]
    fn a_cr3_above_the_measured_source_size_extrapolates_with_its_grade() {
        let larger = decode_reservation(cr3_probe(8480, 5650, 73_484_232 + 10_000_000)).unwrap();
        assert_eq!(larger.bytes, 556_754_535 + 12_000_000);
        assert_eq!(
            larger.evidence,
            ReservationEvidence::ProvisionalExtrapolation
        );
        assert!(matches!(
            decode_reservation(cr3_probe(47_912_001, 1, 100)),
            Err(ReservationError::MeasuredAdmissionCap { .. })
        ));
    }

    #[test]
    fn source_extrapolation_rate_covers_every_measured_cr3_geometry() {
        // Lowest against highest source size at each geometry: 1.20 reserved per
        // extra source byte must cover the peak's measured rise.
        let all = samples(RESULTS);
        let cr3: Vec<&Sample> = all
            .values()
            .filter(|sample| sample.identity == DecoderIdentity::Cr3)
            .collect();
        let mut compared = 0;
        for sample in &cr3 {
            let peers = cr3.iter().filter(|peer| peer.pixels == sample.pixels);
            let low = peers.clone().min_by_key(|peer| peer.source_bytes).unwrap();
            let high = peers.max_by_key(|peer| peer.source_bytes).unwrap();
            if high.source_bytes == low.source_bytes {
                continue;
            }
            compared += 1;
            let peak_rise = high
                .high_waters
                .iter()
                .max()
                .unwrap()
                .saturating_sub(*low.high_waters.iter().max().unwrap());
            assert!(peak_rise * 5 <= (high.source_bytes - low.source_bytes) * 6);
        }
        assert!(compared >= 2, "too few same-geometry CR3 files to judge");
    }

    #[test]
    fn measured_keys_bound_admission_and_unknown_stays_refused() {
        for (identity, reserve, max_pixels, max_source) in derive_keys(RESULTS) {
            let probe = RawProbeRecord::checked(
                identity,
                max_pixels as usize,
                1,
                1,
                RawPhotometricLayout::Cfa,
                16,
                RawStorageKind::U16,
                max_source,
            )
            .unwrap();
            assert_eq!(decode_reservation(probe).unwrap().bytes, reserve);
            assert_eq!(
                RawProbeRecord::parse_wire(&probe.wire_line()).unwrap(),
                probe
            );
            let mut over = probe;
            over.source_bytes += 1;
            if identity == DecoderIdentity::Cr3 {
                assert_eq!(
                    decode_reservation(over).unwrap().evidence,
                    ReservationEvidence::ProvisionalExtrapolation
                );
            } else {
                assert!(matches!(
                    decode_reservation(over),
                    Err(ReservationError::MeasuredAdmissionCap { .. })
                ));
            }
            let larger = RawProbeRecord::checked(
                identity,
                max_pixels as usize + 1,
                1,
                1,
                RawPhotometricLayout::Cfa,
                16,
                RawStorageKind::U16,
                max_source,
            )
            .unwrap();
            assert!(matches!(
                decode_reservation(larger),
                Err(ReservationError::MeasuredAdmissionCap { .. })
            ));
        }
        let unknown = record(
            DecoderIdentity::Unknown,
            100,
            100,
            1,
            RawPhotometricLayout::Cfa,
            RawStorageKind::U16,
        );
        assert!(matches!(
            decode_reservation(unknown),
            Err(ReservationError::UnsupportedKey { .. })
        ));
    }

    #[test]
    fn probe_wire_recomputes_and_rejects_tampering() {
        let value = record(
            DecoderIdentity::Raf,
            100,
            50,
            1,
            RawPhotometricLayout::Cfa,
            RawStorageKind::U16,
        );
        assert_eq!(
            RawProbeRecord::parse_wire(&value.wire_line()).unwrap(),
            value
        );
        let bad = value.wire_line().replace("\t10000\t100", "\t9999\t100");
        assert!(RawProbeRecord::parse_wire(&bad).is_err());
    }

    #[test]
    fn header_hint_recognises_cr2_dng_and_raf_without_mapping_pixels() {
        use std::sync::atomic::{AtomicU64, Ordering};
        static ID: AtomicU64 = AtomicU64::new(0);
        let write = |name: &str, bytes: &[u8]| {
            let path = std::env::temp_dir().join(format!(
                "fotella-raw-hint-{}-{}-{name}",
                std::process::id(),
                ID.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::write(&path, bytes).unwrap();
            path
        };

        let cr2 = write("x.cr2", b"II*\0\x10\0\0\0CR\x02\0\0\0\0\0");
        assert_eq!(decoder_hint(&cr2), DecoderIdentity::Cr2);

        let cr3 = write("x.cr3", b"\0\0\0\x18ftypcrx \0\0\0\x01");
        assert_eq!(decoder_hint(&cr3), DecoderIdentity::Cr3);

        let raf = write("x.raf", b"FUJIFILMCCD-RAW ");
        assert_eq!(decoder_hint(&raf), DecoderIdentity::Raf);

        let mut dng = Vec::from(&b"II*\0\x08\0\0\0"[..]);
        dng.extend_from_slice(&1u16.to_le_bytes());
        dng.extend_from_slice(&50_706u16.to_le_bytes());
        dng.extend_from_slice(&1u16.to_le_bytes());
        dng.extend_from_slice(&4u32.to_le_bytes());
        dng.extend_from_slice(&[1, 4, 0, 0]);
        dng.extend_from_slice(&0u32.to_le_bytes());
        let dng = write("x.dng", &dng);
        assert_eq!(decoder_hint(&dng), DecoderIdentity::Dng);

        for path in [cr2, cr3, raf, dng] {
            std::fs::remove_file(path).unwrap();
        }
    }
}
