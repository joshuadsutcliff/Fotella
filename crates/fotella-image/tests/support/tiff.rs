//! Hand-built baseline TIFF fixtures.
//!
//! The bytes are written here from the TIFF 6.0 baseline tags, not by the
//! `image` crate's encoder, so a fixture is an independent oracle for the
//! decoder under test: the sample values, the ICC profile (tag 34675) and the
//! orientation (tag 274) are exactly what this file wrote. Little-endian, one
//! uncompressed strip, chunky planar configuration.

#![allow(dead_code)]

/// Samples at one of the two integer depths the fixtures cover.
pub enum Samples {
    /// 8 bits per sample.
    U8(Vec<u8>),
    /// 16 bits per sample, written little-endian.
    U16(Vec<u16>),
}

/// One fixture's description.
pub struct Tiff {
    pub width: u32,
    pub height: u32,
    /// 1 (grey), 2 (grey and alpha), 3 (RGB) or 4 (RGBA).
    pub channels: u16,
    pub samples: Samples,
    /// An ICC profile to embed as tag 34675.
    pub icc: Option<Vec<u8>>,
    /// An orientation to write as tag 274.
    pub orientation: Option<u16>,
}

const SHORT: u16 = 3;
const LONG: u16 = 4;
const UNDEFINED: u16 = 7;

impl Tiff {
    /// An RGB fixture at 16 bits with no profile and no orientation tag.
    pub fn rgb16(width: u32, height: u32, samples: Vec<u16>) -> Self {
        Self {
            width,
            height,
            channels: 3,
            samples: Samples::U16(samples),
            icc: None,
            orientation: None,
        }
    }

    /// The encoded file.
    pub fn encode(&self) -> Vec<u8> {
        let (bits, data): (u16, Vec<u8>) = match &self.samples {
            Samples::U8(v) => (8, v.clone()),
            Samples::U16(v) => (16, v.iter().flat_map(|s| s.to_le_bytes()).collect()),
        };
        let expected = self.width as usize * self.height as usize * self.channels as usize;
        let count = match &self.samples {
            Samples::U8(v) => v.len(),
            Samples::U16(v) => v.len(),
        };
        assert_eq!(count, expected, "fixture sample count");

        let mut out = vec![0x49, 0x49, 42, 0, 0, 0, 0, 0];
        let data_offset = out.len() as u32;
        out.extend_from_slice(&data);
        if out.len() % 2 == 1 {
            out.push(0);
        }
        let bps_offset = out.len() as u32;
        for _ in 0..self.channels {
            out.extend_from_slice(&bits.to_le_bytes());
        }
        let icc_offset = out.len() as u32;
        if let Some(icc) = &self.icc {
            out.extend_from_slice(icc);
            if out.len() % 2 == 1 {
                out.push(0);
            }
        }

        let photometric: u32 = if self.channels >= 3 { 2 } else { 1 };
        let mut entries: Vec<(u16, u16, u32, u32)> = vec![
            (256, LONG, 1, self.width),
            (257, LONG, 1, self.height),
        ];
        if self.channels == 1 {
            entries.push((258, SHORT, 1, u32::from(bits)));
        } else if self.channels == 2 {
            entries.push((258, SHORT, 2, u32::from(bits) | (u32::from(bits) << 16)));
        } else {
            entries.push((258, SHORT, u32::from(self.channels), bps_offset));
        }
        entries.extend([
            (259, SHORT, 1, 1),
            (262, SHORT, 1, photometric),
            (273, LONG, 1, data_offset),
        ]);
        if let Some(o) = self.orientation {
            entries.push((274, SHORT, 1, u32::from(o)));
        }
        entries.extend([
            (277, SHORT, 1, u32::from(self.channels)),
            (278, LONG, 1, self.height),
            (279, LONG, 1, data.len() as u32),
            (284, SHORT, 1, 1),
        ]);
        if self.channels == 2 || self.channels == 4 {
            // Unassociated (straight) alpha.
            entries.push((338, SHORT, 1, 2));
        }
        if let Some(icc) = &self.icc {
            entries.push((34675, UNDEFINED, icc.len() as u32, icc_offset));
        }

        let ifd_offset = out.len() as u32;
        out[4..8].copy_from_slice(&ifd_offset.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for (tag, kind, count, value) in entries {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            if kind == SHORT && count == 1 {
                out.extend_from_slice(&(value as u16).to_le_bytes());
                out.extend_from_slice(&[0, 0]);
            } else {
                out.extend_from_slice(&value.to_le_bytes());
            }
        }
        out.extend_from_slice(&0u32.to_le_bytes());
        out
    }
}
