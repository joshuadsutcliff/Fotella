//! Fast JPEG thumbnail decode paths (embedded EXIF/MPF preview and DC-only 1/8 decode).
//!
//! Both paths are restricted strictly to JPEG files (`\xFF\xD8\xFF`) at thumbnail edges
//! (`max_edge <= edge.max(512)`). Any unsupported variant, size mismatch, or decode failure
//! returns `None` so the caller falls back cleanly to [`super::decode_governed`].

use std::fs::File;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::Path;

use fotella_core::{MemoryError, MemoryGovernor, MemoryKind, MemoryLease};
use fotella_ui::loader::Decoded;
use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbImage};

/// How much of a JPEG file's beginning is read to locate EXIF/MPF directories and SOF.
const HEAD_BYTES: usize = 256 * 1024;
/// Embedded previews smaller than this on their long side are skipped (often black-barred).
const PREVIEW_MIN_SIDE: u32 = 320;
/// Embedded previews larger than this in bytes are left to full/DC decode.
const PREVIEW_MAX_BYTES: usize = 24 << 20;

/// Try the fast JPEG thumbnail paths (embedded EXIF/MPF preview first, then 1/8 DC-only).
/// Returns `None` for non-JPEGs, too-small JPEGs, unsupported variants, or any failure.
pub(super) fn try_decode(path: &Path, max_edge: u32, governor: &MemoryGovernor) -> Option<Decoded> {
    let max_edge = max_edge.max(1);
    let mut file = File::open(path).ok()?;
    let total = file.metadata().ok()?.len();
    if total < 4 {
        return None;
    }
    let head_len = HEAD_BYTES.min(total as usize);
    let mut head = vec![0u8; head_len];
    file.read_exact(&mut head).ok()?;
    if !head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return None;
    }

    if let Some(decoded) = try_embedded_preview(&mut file, total, &head, max_edge, governor) {
        return Some(decoded);
    }

    try_dc_jpeg(path, &head, total, max_edge, governor)
}

fn try_embedded_preview(
    file: &mut File,
    total: u64,
    head: &[u8],
    max_edge: u32,
    governor: &MemoryGovernor,
) -> Option<Decoded> {
    let found = previews(head)?;
    let main = found.main?;
    let min_side = max_edge.max(PREVIEW_MIN_SIDE);

    let mut best: Option<(u32, u64, usize, u32, u32)> = None;
    for (at, len) in found.jpegs {
        if !(1024..=PREVIEW_MAX_BYTES).contains(&len)
            || at.checked_add(len as u64).is_none_or(|end| end > total)
        {
            continue;
        }
        let mut start = vec![0u8; len.min(64 * 1024)];
        if file.seek(SeekFrom::Start(at)).is_err() || file.read_exact(&mut start).is_err() {
            continue;
        }
        let Ok((pw, ph)) =
            ImageReader::with_format(Cursor::new(&start), ImageFormat::Jpeg).into_dimensions()
        else {
            continue;
        };
        if !same_shape(main, (pw, ph)) {
            continue;
        }
        let side = pw.max(ph);
        if side >= min_side && best.is_none_or(|(b, _, _, _, _)| side < b) {
            best = Some((side, at, len, pw, ph));
        }
    }

    let (_, at, len, pw, ph) = best?;
    let preview_rgba = u64::from(pw).checked_mul(u64::from(ph))?.checked_mul(4)?;
    let bound = (len as u64).checked_add(preview_rgba)?;

    let (mut lease, _job) = {
        let attempt = || {
            let job = governor.shared_job();
            governor
                .try_acquire(MemoryKind::Decode, bound)
                .map(|lease| (lease, job))
        };
        match attempt() {
            Err(MemoryError::BudgetExceeded { .. } | MemoryError::ShareExceeded { .. }) => {
                drop(governor.exclusive_job());
                attempt().ok()?
            }
            Ok(pair) => pair,
            Err(_) => return None,
        }
    };

    let mut jpeg = vec![0u8; len];
    file.seek(SeekFrom::Start(at)).ok()?;
    file.read_exact(&mut jpeg).ok()?;

    let mut decoder = ImageReader::with_format(Cursor::new(&jpeg), ImageFormat::Jpeg)
        .into_decoder()
        .ok()?;
    let preview_orient = decoder.orientation().ok()?;
    let orient = if preview_orient == Orientation::NoTransforms {
        Orientation::from_exif(found.orientation).unwrap_or(Orientation::NoTransforms)
    } else {
        preview_orient
    };
    let mut img = DynamicImage::from_decoder(decoder).ok()?;
    drop(jpeg);
    img.apply_orientation(orient);

    let (w, h) = (img.width(), img.height());
    if w <= max_edge && h <= max_edge {
        let rgba = img.into_rgba8();
        return Some(Decoded {
            width: rgba.width(),
            height: rgba.height(),
            rgba: rgba.into_raw(),
            source: None,
        });
    }

    let rgba_bytes = u64::from(w).checked_mul(u64::from(h))?.checked_mul(4)?;
    lease.shrink_to(rgba_bytes.min(bound));
    let small_bytes = u64::from(w.min(max_edge))
        .checked_mul(u64::from(h.min(max_edge)))?
        .checked_mul(4)?;
    lease
        .upgrade_to(lease.bytes().checked_add(small_bytes)?)
        .ok()?;
    let small = img.thumbnail(max_edge, max_edge).into_rgba8();
    Some(Decoded {
        width: small.width(),
        height: small.height(),
        rgba: small.into_raw(),
        source: None,
    })
}

fn try_dc_jpeg(
    path: &Path,
    head: &[u8],
    total: u64,
    max_edge: u32,
    governor: &MemoryGovernor,
) -> Option<Decoded> {
    let sof = sof_dimensions(head);
    if total > head.len() as u64 {
        if let Some((w, h)) = sof {
            // Maximum possible MCU-padded block extent is ceil(dim/8) + 3.
            if (w.div_ceil(8).max(h.div_ceil(8)) + 3) < max_edge {
                return None;
            }
        }
    }

    let out_rgba_bytes = u64::from(max_edge)
        .checked_mul(u64::from(max_edge))?
        .checked_mul(4)?;
    let dc_est = sof
        .and_then(|(w, h)| {
            let blocks = u64::from(w.div_ceil(8)).checked_mul(u64::from(h.div_ceil(8)))?;
            // 3 bytes/block RGB + up to 2 bytes/block DC coefficient storage.
            blocks.checked_mul(5)
        })
        .unwrap_or(0);
    let initial_bound = total.checked_add(dc_est)?.checked_add(out_rgba_bytes)?;

    let (mut lease, _job) = {
        let attempt = || {
            let job = governor.shared_job();
            governor
                .try_acquire(MemoryKind::Decode, initial_bound)
                .map(|lease| (lease, job))
        };
        match attempt() {
            Err(MemoryError::BudgetExceeded { .. } | MemoryError::ShareExceeded { .. }) => {
                drop(governor.exclusive_job());
                attempt().ok()?
            }
            Ok(pair) => pair,
            Err(_) => return None,
        }
    };

    let owned;
    let bytes = if total <= head.len() as u64 {
        head
    } else {
        owned = std::fs::read(path).ok()?;
        &owned
    };

    dc_decode(bytes, max_edge, &mut lease)
}

struct Previews {
    jpegs: Vec<(u64, usize)>,
    orientation: u8,
    main: Option<(u32, u32)>,
}

fn same_shape(main: (u32, u32), preview: (u32, u32)) -> bool {
    if main.0 == 0 || main.1 == 0 || preview.0 == 0 || preview.1 == 0 {
        return false;
    }
    let (a, b) = (
        main.0 as f64 / main.1 as f64,
        preview.0 as f64 / preview.1 as f64,
    );
    ((a - b).abs() / a) < 0.02
}

fn sof_dimensions(head: &[u8]) -> Option<(u32, u32)> {
    if !head.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut i = 2;
    while i + 4 <= head.len() && head[i] == 0xFF {
        let marker = head[i + 1];
        if marker == 0xFF {
            i += 1;
            continue;
        }
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        let len = u16::from_be_bytes([head[i + 2], head[i + 3]]) as usize;
        if len < 2 {
            break;
        }
        if (0xC0..=0xCF).contains(&marker)
            && ![0xC4, 0xC8, 0xCC].contains(&marker)
            && i + 9 <= head.len()
        {
            let h = u16::from_be_bytes([head[i + 5], head[i + 6]]) as u32;
            let w = u16::from_be_bytes([head[i + 7], head[i + 8]]) as u32;
            return Some((w, h));
        }
        i += 2 + len;
    }
    None
}

fn previews(head: &[u8]) -> Option<Previews> {
    if !head.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut jpegs = Vec::new();
    let mut orientation = 1;
    let mut main = None;
    let mut i = 2;
    while i + 4 <= head.len() && head[i] == 0xFF {
        let marker = head[i + 1];
        if marker == 0xFF {
            i += 1;
            continue;
        }
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        let len = u16::from_be_bytes([head[i + 2], head[i + 3]]) as usize;
        if len < 2 {
            break;
        }
        let end = (i + 2 + len).min(head.len());
        if (0xC0..=0xCF).contains(&marker)
            && ![0xC4, 0xC8, 0xCC].contains(&marker)
            && i + 9 <= head.len()
        {
            let h = u16::from_be_bytes([head[i + 5], head[i + 6]]) as u32;
            let w = u16::from_be_bytes([head[i + 7], head[i + 8]]) as u32;
            main = Some((w, h));
        }
        if marker == 0xE1 && head.get(i + 4..i + 10) == Some(b"Exif\0\0") {
            let base = i + 10;
            if let Some(t) = head.get(base..end) {
                orientation = tiff_orientation(t).unwrap_or(1);
                jpegs.extend(
                    tiff_jpegs(t)
                        .into_iter()
                        .map(|(o, l)| ((base + o) as u64, l)),
                );
            }
        }
        if marker == 0xE2 && head.get(i + 4..i + 8) == Some(b"MPF\0") {
            let base = i + 8;
            if let Some(t) = head.get(base..end) {
                jpegs.extend(
                    mp_entries(t)
                        .into_iter()
                        .map(|(o, l)| ((base + o) as u64, l)),
                );
            }
        }
        i += 2 + len;
    }
    (!jpegs.is_empty() && main.is_some()).then_some(Previews {
        jpegs,
        orientation,
        main,
    })
}

struct Tiff<'a> {
    bytes: &'a [u8],
    little: bool,
}

impl<'a> Tiff<'a> {
    fn new(bytes: &'a [u8]) -> Option<Self> {
        match bytes.get(0..2)? {
            b"II" => Some(Self {
                bytes,
                little: true,
            }),
            b"MM" => Some(Self {
                bytes,
                little: false,
            }),
            _ => None,
        }
    }

    fn u16(&self, at: usize) -> Option<u16> {
        let b = self.bytes.get(at..at.checked_add(2)?)?;
        Some(if self.little {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        })
    }

    fn u32(&self, at: usize) -> Option<u32> {
        let b = self.bytes.get(at..at.checked_add(4)?)?;
        Some(if self.little {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        })
    }

    fn entries(&self, ifd: usize) -> Vec<(u16, usize)> {
        let Some(n) = self.u16(ifd) else {
            return Vec::new();
        };
        (0..n as usize)
            .filter_map(|e| Some((self.u16(ifd + 2 + e * 12)?, ifd + 2 + e * 12)))
            .collect()
    }

    fn next(&self, ifd: usize) -> usize {
        self.u16(ifd)
            .and_then(|n| self.u32(ifd + 2 + n as usize * 12))
            .unwrap_or(0) as usize
    }
}

pub(crate) fn tiff_orientation(t: &[u8]) -> Option<u8> {
    let tiff = Tiff::new(t)?;
    let ifd = tiff.u32(4)? as usize;
    let (_, at) = tiff
        .entries(ifd)
        .into_iter()
        .find(|(tag, _)| *tag == 0x0112)?;
    tiff.u16(at + 8)
        .map(|v| v as u8)
        .filter(|v| (1..=8).contains(v))
}

fn tiff_jpegs(t: &[u8]) -> Vec<(usize, usize)> {
    let Some(tiff) = Tiff::new(t) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut todo = vec![tiff.u32(4).unwrap_or(0) as usize];
    let mut seen = 0;
    while let Some(ifd) = todo.pop() {
        if ifd == 0 || seen >= 16 {
            continue;
        }
        seen += 1;
        let (mut off, mut len) = (None, None);
        for (tag, at) in tiff.entries(ifd) {
            match tag {
                0x201 => off = tiff.u32(at + 8),
                0x202 => len = tiff.u32(at + 8),
                0x14A => {
                    let count = tiff.u32(at + 4).unwrap_or(0) as usize;
                    if count == 1 {
                        todo.extend(tiff.u32(at + 8).map(|v| v as usize));
                    } else if let Some(list) = tiff.u32(at + 8) {
                        todo.extend(
                            (0..count.min(8))
                                .filter_map(|k| tiff.u32(list as usize + k * 4))
                                .map(|v| v as usize),
                        );
                    }
                }
                _ => {}
            }
        }
        if let (Some(o), Some(l)) = (off, len) {
            out.push((o as usize, l as usize));
        }
        todo.push(tiff.next(ifd));
    }
    out
}

fn mp_entries(t: &[u8]) -> Vec<(usize, usize)> {
    let Some(tiff) = Tiff::new(t) else {
        return Vec::new();
    };
    let ifd = tiff.u32(4).unwrap_or(0) as usize;
    let mut out = Vec::new();
    for (tag, at) in tiff.entries(ifd) {
        if tag != 0xB002 {
            continue;
        }
        let (count, list) = (
            tiff.u32(at + 4).unwrap_or(0) as usize,
            tiff.u32(at + 8).unwrap_or(0) as usize,
        );
        for k in 0..(count / 16).min(16) {
            let kind = tiff.u32(list + k * 16).unwrap_or(0) & 0x00FF_FFFF;
            let (size, offset) = (
                tiff.u32(list + k * 16 + 4).unwrap_or(0) as usize,
                tiff.u32(list + k * 16 + 8).unwrap_or(0) as usize,
            );
            if matches!(kind, 0x01_0001 | 0x01_0002) && offset != 0 && size != 0 {
                out.push((offset, size));
            }
        }
    }
    out
}

// --- Pure-Rust single-threaded DC-only 1/8 JPEG decoder ---

struct Huff {
    lut: Vec<u16>,
    aclut: Vec<u32>,
    maxcode: [i32; 18],
    valptr: [i32; 17],
    mincode: [i32; 17],
    vals: Vec<u8>,
}

const LUT_BITS: u32 = 9;
const AC_BITS: u32 = 11;

fn ac_entry(consume: u32, adv: u32, extra: u32) -> u32 {
    (1 << 31) | consume | (adv << 5) | (extra << 12)
}

fn build_huff(counts: &[u8], vals: &[u8]) -> Option<Huff> {
    let mut h = Huff {
        lut: vec![0; 1 << LUT_BITS],
        aclut: vec![0; 1 << AC_BITS],
        maxcode: [-1; 18],
        valptr: [0; 17],
        mincode: [0; 17],
        vals: vals.to_vec(),
    };
    let mut code: i32 = 0;
    let mut k: i32 = 0;
    for len in 1..=16usize {
        let n = counts[len - 1] as i32;
        if code + n > (1 << len) {
            return None;
        }
        if n > 0 {
            h.valptr[len] = k;
            h.mincode[len] = code;
            for i in 0..n {
                let c = code + i;
                if len as u32 <= AC_BITS {
                    let rs = vals[(k + i) as usize] as u32;
                    let (r, sz, l) = (rs >> 4, rs & 15, len as u32);
                    let e = if sz == 0 {
                        if r == 15 {
                            ac_entry(l, 16, 0)
                        } else {
                            ac_entry(l, 64, 0)
                        }
                    } else if l + sz <= AC_BITS {
                        ac_entry(l + sz, r + 1, 0)
                    } else {
                        ac_entry(l, r + 1, sz)
                    };
                    let shift = AC_BITS - l;
                    let base = (c as usize) << shift;
                    for j in 0..(1usize << shift) {
                        h.aclut[base + j] = e;
                    }
                }
                if len as u32 <= LUT_BITS {
                    let shift = LUT_BITS - len as u32;
                    let base = (c as usize) << shift;
                    for j in 0..(1usize << shift) {
                        h.lut[base + j] = ((len as u16) << 8) | vals[(k + i) as usize] as u16;
                    }
                }
            }
            code += n;
            k += n;
            h.maxcode[len] = code - 1;
        }
        code <<= 1;
    }
    h.maxcode[17] = i32::MAX;
    Some(h)
}

struct Bits<'a> {
    d: &'a [u8],
    pos: usize,
    buf: u64,
    n: u32,
}

impl<'a> Bits<'a> {
    #[inline(always)]
    fn fill(&mut self) {
        if self.pos + 8 <= self.d.len() {
            let w = u64::from_be_bytes(self.d[self.pos..self.pos + 8].try_into().unwrap());
            let x = !w;
            let has_ff = (x.wrapping_sub(0x0101_0101_0101_0101) & !x & 0x8080_8080_8080_8080) != 0;
            if !has_ff {
                let take = ((64 - self.n) / 8).min(7);
                self.buf |= (w >> (64 - take * 8)) << (64 - take * 8 - self.n);
                self.pos += take as usize;
                self.n += take * 8;
                return;
            }
        }
        while self.n <= 56 {
            let mut b = 0u8;
            if self.pos < self.d.len() {
                b = self.d[self.pos];
                if b == 0xFF {
                    if self.d.get(self.pos + 1) == Some(&0) {
                        self.pos += 2;
                    } else {
                        b = 0;
                    }
                } else {
                    self.pos += 1;
                }
            }
            self.buf |= (b as u64) << (56 - self.n);
            self.n += 8;
        }
    }

    #[inline(always)]
    fn consume(&mut self, k: u32) {
        self.buf <<= k;
        self.n -= k;
    }

    #[inline(always)]
    fn decode(&mut self, h: &Huff) -> u8 {
        if self.n < 16 {
            self.fill();
        }
        let e = h.lut[(self.buf >> (64 - LUT_BITS)) as usize];
        if e != 0 {
            self.consume((e >> 8) as u32);
            return e as u8;
        }
        for len in (LUT_BITS as usize + 1)..=16 {
            let code = (self.buf >> (64 - len)) as i32;
            if code <= h.maxcode[len] {
                self.consume(len as u32);
                return h
                    .vals
                    .get((h.valptr[len] + code - h.mincode[len]) as usize)
                    .copied()
                    .unwrap_or(0);
            }
        }
        self.consume(16);
        0
    }

    #[inline(always)]
    fn receive_extend(&mut self, s: u32) -> i32 {
        if s == 0 {
            return 0;
        }
        if self.n < s {
            self.fill();
        }
        let v = (self.buf >> (64 - s)) as i32;
        self.consume(s);
        if v < (1 << (s - 1)) {
            v - (1 << s) + 1
        } else {
            v
        }
    }
}

struct Comp {
    h: usize,
    v: usize,
    q: i32,
    dc: usize,
    ac: usize,
}

fn dc_decode(bytes: &[u8], max_edge: u32, lease: &mut MemoryLease) -> Option<Decoded> {
    if !bytes.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut qt = [[0i32; 1]; 4];
    let mut dc_tables: Vec<Option<Huff>> = (0..4).map(|_| None).collect();
    let mut ac_tables: Vec<Option<Huff>> = (0..4).map(|_| None).collect();
    let mut comps: Vec<(u8, Comp)> = Vec::new();
    let (mut w, mut h) = (0usize, 0usize);
    let mut dri = 0usize;
    let mut orientation = 1u8;
    let mut progressive = false;
    let scan;
    let mut i = 2;
    let data_start;
    loop {
        if i + 4 > bytes.len() || bytes[i] != 0xFF {
            return None;
        }
        let m = bytes[i + 1];
        if m == 0xFF {
            i += 1;
            continue;
        }
        let len = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
        if len < 2 {
            return None;
        }
        let seg = bytes.get(i + 4..i + 2 + len)?;
        match m {
            0xDB => {
                let mut j = 0;
                while j < seg.len() {
                    let (pq, tq) = (seg[j] >> 4, (seg[j] & 15) as usize);
                    if pq > 1 || tq > 3 {
                        return None;
                    }
                    let t = seg.get(j + 1..j + 1 + if pq == 0 { 64 } else { 128 })?;
                    qt[tq][0] = if pq == 0 {
                        t[0] as i32
                    } else {
                        u16::from_be_bytes([t[0], t[1]]) as i32
                    };
                    j += 1 + t.len();
                }
            }
            0xC4 => {
                let mut j = 0;
                while j < seg.len() {
                    let (tc, th) = (seg[j] >> 4, (seg[j] & 15) as usize);
                    if tc > 1 || th > 3 {
                        return None;
                    }
                    let counts = seg.get(j + 1..j + 17)?;
                    let total: usize = counts.iter().map(|&c| c as usize).sum();
                    let vals = seg.get(j + 17..j + 17 + total)?;
                    let t = build_huff(counts, vals)?;
                    if tc == 0 {
                        dc_tables[th] = Some(t);
                    } else {
                        ac_tables[th] = Some(t);
                    }
                    j += 17 + total;
                }
            }
            0xE1 => {
                if seg.starts_with(b"Exif\0\0") && orientation == 1 {
                    if let Some(o) = tiff_orientation(&seg[6..]) {
                        orientation = o;
                    }
                }
            }
            0xEE => {
                if seg.starts_with(b"Adobe") && seg.len() >= 12 && seg[11] == 0 {
                    return None;
                }
            }
            0xC0..=0xC2 => {
                if seg.len() < 6 || seg[0] != 8 || !comps.is_empty() {
                    return None;
                }
                progressive = m == 0xC2;
                h = u16::from_be_bytes([seg[1], seg[2]]) as usize;
                w = u16::from_be_bytes([seg[3], seg[4]]) as usize;
                let n = seg[5] as usize;
                if n > 4 {
                    return None;
                }
                for c in 0..n {
                    let b = seg.get(6 + c * 3..9 + c * 3)?;
                    comps.push((
                        b[0],
                        Comp {
                            h: (b[1] >> 4) as usize,
                            v: (b[1] & 15) as usize,
                            q: b[2] as i32,
                            dc: 0,
                            ac: 0,
                        },
                    ));
                }
            }
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => return None,
            0xDD => dri = u16::from_be_bytes([*seg.first()?, *seg.get(1)?]) as usize,
            0xDA => {
                let n = *seg.first()? as usize;
                if n != comps.len() {
                    return None;
                }
                for c in 0..n {
                    let (id, t) = (*seg.get(1 + c * 2)?, *seg.get(2 + c * 2)?);
                    let comp = comps.iter_mut().find(|(cid, _)| *cid == id)?;
                    comp.1.dc = (t >> 4) as usize & 3;
                    comp.1.ac = (t & 15) as usize & 3;
                }
                let tail = seg.get(1 + n * 2..1 + n * 2 + 3)?;
                scan = [tail[0], tail[1], tail[2] >> 4, tail[2] & 15];
                data_start = i + 2 + len;
                break;
            }
            _ => {}
        }
        i += 2 + len;
    }

    if w == 0 || h == 0 || !(comps.len() == 1 || comps.len() == 3) {
        return None;
    }
    if comps.len() == 3 && comps[0].0 == b'R' && comps[1].0 == b'G' && comps[2].0 == b'B' {
        return None;
    }
    if comps
        .iter()
        .any(|(_, c)| c.h == 0 || c.v == 0 || c.h > 4 || c.v > 4)
    {
        return None;
    }
    let mut comps: Vec<Comp> = comps.into_iter().map(|(_, c)| c).collect();
    if comps.len() == 1 {
        comps[0].h = 1;
        comps[0].v = 1;
    }
    for c in comps.iter_mut() {
        c.q = qt[(c.q as usize) & 3][0];
    }
    let hmax = comps.iter().map(|c| c.h).max()?;
    let vmax = comps.iter().map(|c| c.v).max()?;
    let (mcux, mcuy) = (w.div_ceil(8 * hmax), h.div_ceil(8 * vmax));
    if comps.iter().any(|c| hmax % c.h != 0 || vmax % c.v != 0) {
        return None;
    }
    let total = mcux.checked_mul(mcuy)?;
    let per_mcu: usize = comps.iter().map(|c| c.h * c.v).sum();
    if total.checked_mul(per_mcu)? > 8 << 20 {
        return None;
    }
    if (mcux * hmax).max(mcuy * vmax) < max_edge as usize {
        return None;
    }
    for c in &comps {
        dc_tables[c.dc].as_ref()?;
        if !progressive {
            ac_tables[c.ac].as_ref()?;
        }
    }

    // Ensure the lease covers input + DC buffers + final RGBA output.
    let (bw, bh) = (mcux * hmax, mcuy * vmax);
    let needed = (bytes.len() as u64)
        .checked_add((total * per_mcu * 2) as u64)?
        .checked_add((bw * bh * 3) as u64)?
        .checked_add(
            u64::from(max_edge)
                .checked_mul(u64::from(max_edge))?
                .checked_mul(4)?,
        )?;
    if needed > lease.bytes() {
        lease.upgrade_to(needed).ok()?;
    }

    let out = if progressive {
        if scan[0] != 0 || scan[1] != 0 || scan[2] != 0 || scan[3] > 4 {
            return None;
        }
        prog_dc_scan(
            &bytes[data_start..],
            &comps,
            &dc_tables,
            mcux,
            mcuy,
            per_mcu,
            dri,
            scan[3],
        )?
    } else {
        let data = &bytes[data_start..];
        let mut starts = vec![0usize];
        if dri > 0 {
            let mut j = 0;
            while let Some(k) = memchr::memchr(0xFF, &data[j..]) {
                let at = j + k;
                match data.get(at + 1) {
                    Some(&(0xD0..=0xD7)) => {
                        starts.push(at + 2);
                        j = at + 2;
                    }
                    Some(&0) | Some(&0xFF) => j = at + 1,
                    _ => break,
                }
            }
        }
        let seg_mcus = if dri > 0 { dri } else { total };
        let nseg = if dri > 0 { total.div_ceil(dri) } else { 1 };
        if starts.len() < nseg {
            return None;
        }
        let dcs: Vec<&Huff> = comps
            .iter()
            .map(|c| dc_tables[c.dc].as_ref().unwrap())
            .collect();
        let acs: Vec<&Huff> = comps
            .iter()
            .map(|c| ac_tables[c.ac].as_ref().unwrap())
            .collect();
        let mut out = vec![0i16; total * per_mcu];
        for (s, dst) in out.chunks_mut(seg_mcus * per_mcu).enumerate() {
            let end = if s + 1 < starts.len() {
                starts[s + 1]
            } else {
                data.len()
            };
            let mut b = Bits {
                d: data.get(starts[s]..end)?,
                pos: 0,
                buf: 0,
                n: 0,
            };
            let mut pred = [0i32; 4];
            let mcus = dst.len() / per_mcu;
            let mut o = 0;
            for _ in 0..mcus {
                for (ci, c) in comps.iter().enumerate() {
                    for _ in 0..c.h * c.v {
                        let sz = b.decode(dcs[ci]) as u32 & 15;
                        pred[ci] = pred[ci].wrapping_add(b.receive_extend(sz));
                        dst[o] = pred[ci] as i16;
                        o += 1;
                        let mut k = 1;
                        let ac = acs[ci];
                        while k < 64 {
                            if b.n < 16 {
                                b.fill();
                            }
                            let e = ac.aclut[(b.buf >> (64 - AC_BITS)) as usize];
                            if e != 0 {
                                b.consume(e & 31);
                                let adv = (e >> 5) & 127;
                                if adv == 64 {
                                    break;
                                }
                                let extra = (e >> 12) & 31;
                                if extra != 0 {
                                    if b.n < extra {
                                        b.fill();
                                    }
                                    b.consume(extra);
                                }
                                k += adv as usize;
                                continue;
                            }
                            let rs = b.decode(ac);
                            let (r, sz) = ((rs >> 4) as usize, (rs & 15) as u32);
                            if sz == 0 {
                                if r == 15 {
                                    k += 16;
                                    continue;
                                }
                                break;
                            }
                            k += r;
                            if b.n < sz {
                                b.fill();
                            }
                            b.consume(sz);
                            k += 1;
                        }
                    }
                }
            }
        }
        out
    };

    let (rgb, bw, bh) = planes_to_rgb(&comps, &out, mcux, mcuy, hmax, vmax);
    let exact_w = w.div_ceil(8).min(bw);
    let exact_h = h.div_ceil(8).min(bh);
    let cropped = if exact_w == bw && exact_h == bh {
        rgb
    } else {
        let mut c = Vec::with_capacity(exact_w * exact_h * 3);
        for row in 0..exact_h {
            let start = row * bw * 3;
            c.extend_from_slice(&rgb[start..start + exact_w * 3]);
        }
        c
    };

    let rgb_img = RgbImage::from_raw(exact_w as u32, exact_h as u32, cropped)?;
    let mut img = DynamicImage::ImageRgb8(rgb_img);
    if let Some(o) = Orientation::from_exif(orientation) {
        img.apply_orientation(o);
    }
    if img.width() > max_edge || img.height() > max_edge {
        img = img.resize(max_edge, max_edge, FilterType::Triangle);
    }
    let rgba = img.into_rgba8();
    Some(Decoded {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
        source: None,
    })
}

fn planes_to_rgb(
    comps: &[Comp],
    out: &[i16],
    mcux: usize,
    mcuy: usize,
    hmax: usize,
    vmax: usize,
) -> (Vec<u8>, usize, usize) {
    let (bw, bh) = (mcux * hmax, mcuy * vmax);
    let per_mcu: usize = comps.iter().map(|c| c.h * c.v).sum();
    let mut rgb = vec![0u8; bw * bh * 3];
    let avg = |v: i32, q: i32| (v * q) as f32 / 8.0 + 128.0;
    for my in 0..mcuy {
        for mx in 0..mcux {
            let m = my * mcux + mx;
            let base = m * per_mcu;
            let mut off = 0;
            let mut planes: [&[i16]; 3] = [&[], &[], &[]];
            for (ci, c) in comps.iter().enumerate() {
                planes[ci] = &out[base + off..base + off + c.h * c.v];
                off += c.h * c.v;
            }
            for by in 0..vmax {
                for bx in 0..hmax {
                    let px = (my * vmax + by) * bw + mx * hmax + bx;
                    let pick = |ci: usize| {
                        let c = &comps[ci];
                        let (cx, cy) = (bx * c.h / hmax, by * c.v / vmax);
                        avg(planes[ci][cy * c.h + cx] as i32, c.q)
                    };
                    let (r, g, b) = if comps.len() == 1 {
                        let y = pick(0);
                        (y, y, y)
                    } else {
                        let (y, cb, cr) = (pick(0), pick(1) - 128.0, pick(2) - 128.0);
                        (
                            y + 1.402 * cr,
                            y - 0.344136 * cb - 0.714136 * cr,
                            y + 1.772 * cb,
                        )
                    };
                    rgb[px * 3] = r.clamp(0.0, 255.0) as u8;
                    rgb[px * 3 + 1] = g.clamp(0.0, 255.0) as u8;
                    rgb[px * 3 + 2] = b.clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
    (rgb, bw, bh)
}

#[allow(clippy::too_many_arguments)]
fn prog_dc_scan(
    data: &[u8],
    comps: &[Comp],
    dc: &[Option<Huff>],
    mcux: usize,
    mcuy: usize,
    per_mcu: usize,
    dri: usize,
    al: u8,
) -> Option<Vec<i16>> {
    let total = mcux * mcuy;
    let mut out = vec![0i16; total * per_mcu];
    let mut offs = [0usize; 4];
    for (ci, c) in comps.iter().enumerate() {
        offs[ci + 1] = offs[ci] + c.h * c.v;
    }
    let mut starts = vec![0usize];
    if dri > 0 {
        let mut j = 0;
        while let Some(k) = memchr::memchr(0xFF, &data[j..]) {
            let at = j + k;
            match data.get(at + 1) {
                Some(&(0xD0..=0xD7)) => {
                    starts.push(at + 2);
                    j = at + 2;
                }
                Some(&0) | Some(&0xFF) => j = at + 1,
                _ => break,
            }
        }
    }
    let tables: Vec<&Huff> = comps
        .iter()
        .map(|c| dc[c.dc].as_ref())
        .collect::<Option<_>>()?;
    let mut m = 0usize;
    for (s, &from) in starts.iter().enumerate() {
        let end = starts.get(s + 1).copied().unwrap_or(data.len());
        let mut b = Bits {
            d: data.get(from..end)?,
            pos: 0,
            buf: 0,
            n: 0,
        };
        let mut pred = [0i32; 4];
        let here = if dri > 0 { dri.min(total - m) } else { total };
        for _ in 0..here {
            let base = m * per_mcu;
            for (ci, c) in comps.iter().enumerate() {
                for k in 0..c.h * c.v {
                    let sz = b.decode(tables[ci]) as u32 & 15;
                    pred[ci] = pred[ci].wrapping_add(b.receive_extend(sz));
                    out[base + offs[ci] + k] = (pred[ci] << al) as i16;
                }
            }
            m += 1;
        }
    }
    (m == total).then_some(out)
}
