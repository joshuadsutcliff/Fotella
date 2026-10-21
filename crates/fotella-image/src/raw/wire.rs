//! Frame file codec shared by the worker (writer) and the parent (reader).
//!
//! Pixels travel through a parent-chosen temp file, never stdout, so the UI
//! process never receives one giant message (plan section 2) and a worker that
//! dies mid-write leaves a file the reader rejects instead of a half-read pipe.
//!
//! Layout, all little-endian: magic `FTRW`, u32 version (1), then the
//! [`RawFrame`] fields in declaration order. Strings and vectors are length
//! prefixed; f32 goes through `to_bits()` so NaN survives. The file is
//! untrusted, so the reader bounds every length before allocating and rejects
//! trailing bytes.

use std::io::{self, Read, Write};

use super::{CfaPattern, ColorMatrix, RawFrame, RawPixels, SampleLayout};

const MAGIC: &[u8; 4] = b"FTRW";
const VERSION: u32 = 1;
/// Cap for strings and small metadata vectors.
const META_CAP: u64 = 1 << 20;
/// Cap for the number of colour matrices.
const MATRIX_CAP: u64 = 64;

fn w32(w: &mut impl Write, v: u32) -> io::Result<()> {
    w.write_all(&v.to_le_bytes())
}

fn wstr(w: &mut impl Write, s: &str) -> io::Result<()> {
    w32(w, s.len() as u32)?;
    w.write_all(s.as_bytes())
}

fn wf32s(w: &mut impl Write, v: &[f32]) -> io::Result<()> {
    w32(w, v.len() as u32)?;
    for x in v {
        w32(w, x.to_bits())?;
    }
    Ok(())
}

/// Write `f` to `w` in the frame file format.
pub fn write_frame(w: &mut impl Write, f: &RawFrame) -> io::Result<()> {
    w.write_all(MAGIC)?;
    w32(w, VERSION)?;
    for v in [f.width, f.height, f.bits_per_sample, f.channels] {
        w32(w, v)?;
    }
    match &f.layout {
        SampleLayout::Cfa(p) => {
            w.write_all(&[0])?;
            wstr(w, &p.name)?;
            w32(w, p.width)?;
            w32(w, p.height)?;
            w32(w, p.colors.len() as u32)?;
            w.write_all(&p.colors)?;
        }
        SampleLayout::LinearRaw => w.write_all(&[1])?,
        SampleLayout::BlackIsZero => w.write_all(&[2])?,
    }
    wf32s(w, &f.black_levels)?;
    w32(w, f.white_levels.len() as u32)?;
    for v in &f.white_levels {
        w32(w, *v)?;
    }
    for c in f.wb_coeffs {
        w32(w, c.to_bits())?;
    }
    w32(w, f.color_matrices.len() as u32)?;
    for m in &f.color_matrices {
        w.write_all(&m.illuminant.to_le_bytes())?;
        wf32s(w, &m.xyz_to_cam)?;
    }
    w.write_all(&[f.orientation])?;
    wstr(w, &f.make)?;
    wstr(w, &f.model)?;
    // Samples are written in chunks so a 400M-sample frame needs no second copy.
    const CHUNK: usize = 1 << 16;
    match &f.pixels {
        RawPixels::U16(v) => {
            w.write_all(&[0])?;
            w.write_all(&(v.len() as u64).to_le_bytes())?;
            for c in v.chunks(CHUNK) {
                let bytes: Vec<u8> = c.iter().flat_map(|x| x.to_le_bytes()).collect();
                w.write_all(&bytes)?;
            }
        }
        RawPixels::F32(v) => {
            w.write_all(&[1])?;
            w.write_all(&(v.len() as u64).to_le_bytes())?;
            for c in v.chunks(CHUNK) {
                let bytes: Vec<u8> = c.iter().flat_map(|x| x.to_bits().to_le_bytes()).collect();
                w.write_all(&bytes)?;
            }
        }
    }
    Ok(())
}

struct Reader<'a, R: Read> {
    r: &'a mut R,
}

impl<R: Read> Reader<'_, R> {
    fn bytes<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let mut b = [0u8; N];
        self.r
            .read_exact(&mut b)
            .map_err(|e| format!("truncated frame: {e}"))?;
        Ok(b)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.bytes::<1>()?[0])
    }
    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_le_bytes(self.bytes()?))
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.bytes()?))
    }
    fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.bytes()?))
    }
    fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_bits(self.u32()?))
    }
    /// A length prefix, rejected above `cap` before anything is allocated.
    fn len(&mut self, cap: u64, what: &str) -> Result<usize, String> {
        let n = u64::from(self.u32()?);
        if n > cap {
            return Err(format!("{what} length {n} exceeds cap {cap}"));
        }
        Ok(n as usize)
    }
    fn raw(&mut self, n: usize) -> Result<Vec<u8>, String> {
        let mut v = vec![0u8; n];
        self.r
            .read_exact(&mut v)
            .map_err(|e| format!("truncated frame: {e}"))?;
        Ok(v)
    }
    fn string(&mut self, what: &str) -> Result<String, String> {
        let n = self.len(META_CAP, what)?;
        String::from_utf8(self.raw(n)?).map_err(|_| format!("{what} is not UTF-8"))
    }
    fn f32s(&mut self, what: &str) -> Result<Vec<f32>, String> {
        let n = self.len(META_CAP, what)?;
        (0..n).map(|_| self.f32()).collect()
    }
}

/// Read a frame written by [`write_frame`]. `max_samples` bounds the pixel
/// count (and every other length is bounded too) so a hostile file cannot make
/// the parent allocate unboundedly. Errors are plain messages; the caller wraps
/// them as a protocol error.
pub fn read_frame(r: &mut impl Read, max_samples: u64) -> Result<RawFrame, String> {
    let mut r = Reader { r };
    if &r.bytes::<4>()? != MAGIC {
        return Err("bad magic".into());
    }
    let version = r.u32()?;
    if version != VERSION {
        return Err(format!("unsupported frame version {version}"));
    }
    let (width, height, bits_per_sample, channels) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?);
    let layout = match r.u8()? {
        0 => {
            let name = r.string("cfa name")?;
            let (pw, ph) = (r.u32()?, r.u32()?);
            let n = r.len(META_CAP, "cfa colors")?;
            SampleLayout::Cfa(CfaPattern {
                name,
                width: pw,
                height: ph,
                colors: r.raw(n)?,
            })
        }
        1 => SampleLayout::LinearRaw,
        2 => SampleLayout::BlackIsZero,
        t => return Err(format!("unknown layout tag {t}")),
    };
    let black_levels = r.f32s("black levels")?;
    let n = r.len(META_CAP, "white levels")?;
    let white_levels = (0..n).map(|_| r.u32()).collect::<Result<Vec<_>, _>>()?;
    let wb_coeffs = [r.f32()?, r.f32()?, r.f32()?, r.f32()?];
    let n = r.len(MATRIX_CAP, "colour matrices")?;
    let mut color_matrices = Vec::with_capacity(n);
    for _ in 0..n {
        let illuminant = r.u16()?;
        color_matrices.push(ColorMatrix {
            illuminant,
            xyz_to_cam: r.f32s("matrix")?,
        });
    }
    let orientation = r.u8()?;
    let make = r.string("make")?;
    let model = r.string("model")?;
    let kind = r.u8()?;
    let count = r.u64()?;
    if count > max_samples {
        return Err(format!("sample count {count} exceeds limit {max_samples}"));
    }
    let count = usize::try_from(count).map_err(|_| "sample count overflows usize".to_string())?;
    let elem = if kind == 0 { 2usize } else { 4 };
    if kind > 1 {
        return Err(format!("unknown pixel kind {kind}"));
    }
    // Grow in chunks so a file that lies about its length fails on the first
    // short read instead of after one huge up-front allocation.
    const CHUNK: usize = 1 << 16;
    let mut u16s = Vec::new();
    let mut f32s = Vec::new();
    let mut left = count;
    while left > 0 {
        let take = left.min(CHUNK);
        let nbytes = take.checked_mul(elem).ok_or("pixel byte count overflows")?;
        let buf = r.raw(nbytes)?;
        if kind == 0 {
            u16s.extend(
                buf.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| u16::from_le_bytes(*b)),
            );
        } else {
            f32s.extend(
                buf.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| f32::from_bits(u32::from_le_bytes(*b))),
            );
        }
        left -= take;
    }
    let mut extra = [0u8; 1];
    if r.r.read(&mut extra).map_err(|e| e.to_string())? != 0 {
        return Err("trailing bytes after frame".into());
    }
    Ok(RawFrame {
        width,
        height,
        bits_per_sample,
        channels,
        layout,
        black_levels,
        white_levels,
        wb_coeffs,
        color_matrices,
        orientation,
        make,
        model,
        pixels: if kind == 0 {
            RawPixels::U16(u16s)
        } else {
            RawPixels::F32(f32s)
        },
    })
}
