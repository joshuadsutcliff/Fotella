//! Checked RAW probe and decode reservations measured on the 2026-10-23 corpus.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Sampler latency may cross a reservation by this measured amount before the
/// parent observes it and kills the worker.
pub const SAMPLER_OVERSHOOT_BYTES: u64 = 2_097_152;
/// Largest measured three-channel DNG. Admission above this stays closed until
/// a larger corpus point exists.
pub const DNG_LINEAR_3CH_MAX_PIXELS: u64 = 34_822_636;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecoderIdentity {
    Cr2,
    Dng,
    Raf,
    Unknown,
}

impl DecoderIdentity {
    pub const fn wire(self) -> &'static str {
        match self {
            Self::Cr2 => "CR2",
            Self::Dng => "DNG",
            Self::Raf => "RAF",
            Self::Unknown => "UNKNOWN",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "CR2" => Self::Cr2,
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
            } => write!(f, "RAW probe returned zero dimensions: {width} x {height} x {channels}"),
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
        DecoderIdentity::Unknown => (264_139_860, 4_077_292),
    };
    guarded_line(fixed, per_million, source_bytes)
}

pub fn decode_reservation(record: RawProbeRecord) -> Result<DecodeReservation, ReservationError> {
    let pixels = u64::from(record.width)
        .checked_mul(u64::from(record.height))
        .ok_or(ReservationError::ArithmeticOverflow)?;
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
            })
        }
    };
    Ok(DecodeReservation {
        bytes: guarded_line(fixed, per_million, record.payload_bytes)?,
        evidence,
    })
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

        for path in [cr2, raf, dng] {
            std::fs::remove_file(path).unwrap();
        }
    }
}
