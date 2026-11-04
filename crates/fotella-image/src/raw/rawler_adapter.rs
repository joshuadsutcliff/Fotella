//! The rawler engine adapter. Compiled only with the `rawler` feature, which
//! only the `fotella-raw-worker` executable enables for itself.
//!
//! Licence consequence: rawler is LGPL-2.1 while the workspace is MIT OR
//! Apache-2.0. The build therefore ships rawler attribution plus source and
//! relinking material with the worker binary, and no other binary links it. The
//! release licence audit is a gate for this.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;

use rawler::decoders::FormatHint;
use rawler::rawimage::{RawImage, RawImageData, RawPhotometricInterpretation};
use rawler::rawsource::RawSource;
use rawler::Orientation;

use super::{
    CfaPattern, ColorMatrix, DecoderIdentity, RawDecodeError, RawDecoder, RawFrame,
    RawPhotometricLayout, RawPixels, RawProbeRecord, RawStorageKind, SampleLayout,
};

/// Decodes RAW files in-process with rawler 0.8.0. Call it only inside the
/// worker; everything else should go through `IsolatedRawDecoder`.
#[derive(Clone, Copy, Debug, Default)]
pub struct RawlerDecoder;

impl RawDecoder for RawlerDecoder {
    fn name(&self) -> &'static str {
        "rawler-0.8.0"
    }

    fn decode(&self, path: &Path) -> Result<RawFrame, RawDecodeError> {
        let decode_err = |message: String| RawDecodeError::Decode {
            path: path.to_path_buf(),
            message,
        };
        // Defence in depth: rawler may panic on malformed input. The process
        // boundary is the real containment; this just turns the common case
        // into a clean error instead of a crash exit.
        let image = catch_unwind(AssertUnwindSafe(|| rawler::decode_file(path)))
            .map_err(|_| decode_err("rawler panicked".into()))?
            .map_err(|e| decode_err(e.to_string()))?;
        let frame = to_frame(image)?;
        frame.validate()?;
        Ok(frame)
    }
}

fn decoder_identity(hint: FormatHint) -> DecoderIdentity {
    match hint {
        FormatHint::CR2 => DecoderIdentity::Cr2,
        FormatHint::CRW => DecoderIdentity::Crw,
        FormatHint::CR3 => DecoderIdentity::Cr3,
        FormatHint::DNG => DecoderIdentity::Dng,
        FormatHint::RAF => DecoderIdentity::Raf,
        FormatHint::NEF => DecoderIdentity::Nef,
        FormatHint::ARW => DecoderIdentity::Arw,
        FormatHint::RW2 => DecoderIdentity::Rw2,
        FormatHint::ORF => DecoderIdentity::Orf,
        FormatHint::PEF => DecoderIdentity::Pef,
        _ => DecoderIdentity::Unknown,
    }
}

/// Run rawler's pixel-free path against an already-open source.
pub fn probe_source(source: &RawSource, path: &Path) -> Result<RawProbeRecord, RawDecodeError> {
    let decode_err = |message: String| RawDecodeError::Decode {
        path: path.to_path_buf(),
        message,
    };
    let decoder = rawler::get_decoder(source).map_err(|error| decode_err(error.to_string()))?;
    let decoder_identity = decoder_identity(decoder.format_hint());
    let image = rawler::decode_dummy(source).map_err(|error| decode_err(error.to_string()))?;
    let layout = match image.photometric {
        RawPhotometricInterpretation::Cfa(_) => RawPhotometricLayout::Cfa,
        RawPhotometricInterpretation::LinearRaw => RawPhotometricLayout::LinearRaw,
        RawPhotometricInterpretation::BlackIsZero => RawPhotometricLayout::BlackIsZero,
    };
    let storage = match image.data {
        RawImageData::Integer(_) => RawStorageKind::U16,
        RawImageData::Float(_) => RawStorageKind::F32,
    };
    RawProbeRecord::checked(
        decoder_identity,
        image.width,
        image.height,
        image.cpp,
        layout,
        image.bps,
        storage,
        source.len() as u64,
    )
    .map_err(|error| RawDecodeError::Contract(error.to_string()))
}

/// Decode pixels from the same source used by [`probe_source`].
pub fn decode_source(source: &RawSource, path: &Path) -> Result<RawFrame, RawDecodeError> {
    let decode_err = |message: String| RawDecodeError::Decode {
        path: path.to_path_buf(),
        message,
    };
    let image = catch_unwind(AssertUnwindSafe(|| {
        rawler::decode(source, &rawler::decoders::RawDecodeParams::default())
    }))
    .map_err(|_| decode_err("rawler panicked".into()))?
    .map_err(|error| decode_err(error.to_string()))?;
    let frame = to_frame(image)?;
    frame.validate()?;
    Ok(frame)
}

fn to_frame(image: RawImage) -> Result<RawFrame, RawDecodeError> {
    let dim = |v: usize, what: &str| {
        u32::try_from(v).map_err(|_| RawDecodeError::Contract(format!("{what} {v} overflows u32")))
    };
    let layout = match &image.photometric {
        RawPhotometricInterpretation::Cfa(c) => {
            let (w, h) = (c.cfa.width, c.cfa.height);
            let mut colors = Vec::with_capacity(w * h);
            for row in 0..h {
                for col in 0..w {
                    colors.push(c.cfa.color_at(row, col) as u8);
                }
            }
            SampleLayout::Cfa(CfaPattern {
                name: c.cfa.name.clone(),
                width: dim(w, "cfa width")?,
                height: dim(h, "cfa height")?,
                colors,
            })
        }
        RawPhotometricInterpretation::LinearRaw => SampleLayout::LinearRaw,
        RawPhotometricInterpretation::BlackIsZero => SampleLayout::BlackIsZero,
    };
    // Read `color_matrix`, not `xyz_to_cam`: the latter is deprecated and was
    // all zeros on the spike's DNGs.
    let mut color_matrices: Vec<ColorMatrix> = image
        .color_matrix
        .iter()
        .map(|(ill, m)| ColorMatrix {
            illuminant: *ill as u16,
            xyz_to_cam: m.clone(),
        })
        .collect();
    color_matrices.sort_by_key(|m| m.illuminant);
    let orientation = match image.orientation {
        Orientation::Normal => 1,
        Orientation::HorizontalFlip => 2,
        Orientation::Rotate180 => 3,
        Orientation::VerticalFlip => 4,
        Orientation::Transpose => 5,
        Orientation::Rotate90 => 6,
        Orientation::Transverse => 7,
        Orientation::Rotate270 => 8,
        Orientation::Unknown => 0,
    };
    Ok(RawFrame {
        width: dim(image.width, "width")?,
        height: dim(image.height, "height")?,
        bits_per_sample: dim(image.bps, "bps")?,
        channels: dim(image.cpp, "cpp")?,
        layout,
        black_levels: image.blacklevel.as_vec(),
        white_levels: image.whitelevel.0.clone(),
        wb_coeffs: normalize_absent_white_balance(image.wb_coeffs),
        color_matrices,
        orientation,
        make: image.make.clone(),
        model: image.model.clone(),
        pixels: match image.data {
            RawImageData::Integer(v) => RawPixels::U16(v),
            RawImageData::Float(v) => RawPixels::F32(v),
        },
    })
}

// Rawler 0.8.0's `decoders/crw.rs::normalize_wb` derives RGB WB from the green
// channels. The Pro1 sample's zero green value yields [+inf, +0, +inf, NaN].
// Legacy CRW files can also supply three positive zeros for absent WB. Represent
// only these exact absent-WB sentinels as all NaNs; preserve other malformed
// values so RawFrame validation can reject them.
fn normalize_absent_white_balance(coeffs: [f32; 4]) -> [f32; 4] {
    let positive_zero = 0.0f32.to_bits();
    let absent = coeffs[..3]
        .iter()
        .all(|value| value.to_bits() == positive_zero);
    let pro1_zero_green = coeffs[0].to_bits() == f32::INFINITY.to_bits()
        && coeffs[1].to_bits() == positive_zero
        && coeffs[2].to_bits() == f32::INFINITY.to_bits();
    if absent || pro1_zero_green {
        [f32::NAN; 4]
    } else {
        coeffs
    }
}

#[cfg(test)]
mod identity_tests {
    use super::*;

    #[test]
    fn crw_has_its_own_decoder_identity() {
        assert_eq!(decoder_identity(FormatHint::CRW), DecoderIdentity::Crw);
    }

    #[test]
    fn zero_white_balance_means_absent() {
        assert!(normalize_absent_white_balance([0.0, 0.0, 0.0, f32::NAN])
            .iter()
            .all(|value| value.is_nan()));
    }

    #[test]
    fn pro1_zero_green_sentinel_means_absent() {
        assert!(
            normalize_absent_white_balance([f32::INFINITY, 0.0, f32::INFINITY, f32::NAN])
                .iter()
                .all(|value| value.is_nan())
        );
    }

    #[test]
    fn nonzero_or_partial_white_balance_is_preserved() {
        let values = [1.0, 0.0, 1.5, 0.0];
        assert_eq!(normalize_absent_white_balance(values), values);
        let negative_zero = [-0.0, 0.0, 0.0, 0.0];
        assert_eq!(
            normalize_absent_white_balance(negative_zero).map(f32::to_bits),
            negative_zero.map(f32::to_bits)
        );
        let near_miss = [f32::INFINITY, -0.0, f32::INFINITY, f32::NAN];
        assert_eq!(
            normalize_absent_white_balance(near_miss).map(f32::to_bits),
            near_miss.map(f32::to_bits)
        );
    }
}
