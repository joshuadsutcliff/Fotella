//! Fixtures for the composer tests: PNG files written at test time into a
//! temp directory, and the sources that describe them. No image crate is
//! needed: the writer emits stored (uncompressed) deflate blocks, and the
//! files carry no profile chunk, so the decoder assumes sRGB.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

use fotella_core::durable::{file_key, stat_source, UncachedRead, VerifyRead};
use fotella_image::SourceColour;
use fotella_print::{OutputSource, OutputSources};

pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(name: &str) -> TempDir {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("fotella-print-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    for (n, slot) in table.iter_mut().enumerate() {
        let mut c = n as u32;
        for _ in 0..8 {
            c = if c & 1 == 1 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *slot = c;
    }
    table
}

fn crc32(table: &[u32; 256], parts: &[&[u8]]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for part in parts {
        for b in *part {
            c = table[((c ^ u32::from(*b)) & 0xFF) as usize] ^ (c >> 8);
        }
    }
    c ^ 0xFFFF_FFFF
}

fn chunk(out: &mut Vec<u8>, table: &[u32; 256], kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc32(table, &[kind, data]).to_be_bytes());
}

/// A PNG of `width` by `height` RGB8 whose pixel at `(x, y)` is `pixel(x, y)`.
pub fn png_bytes(width: u32, height: u32, pixel: &dyn Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
    png_bytes_noted(width, height, pixel, None)
}

/// [`png_bytes`] with an optional `tEXt` chunk (`note` is keyword, NUL, text)
/// ahead of the pixels. The decoder ignores it, so a test can change the file
/// without changing its size or its picture.
pub fn png_bytes_noted(
    width: u32,
    height: u32,
    pixel: &dyn Fn(u32, u32) -> [u8; 3],
    note: Option<&[u8]>,
) -> Vec<u8> {
    let table = crc_table();
    let mut raw = Vec::with_capacity((width as usize * 3 + 1) * height as usize);
    for y in 0..height {
        raw.push(0);
        for x in 0..width {
            raw.extend_from_slice(&pixel(x, y));
        }
    }
    let mut zlib = vec![0x78, 0x01];
    let mut blocks = raw.chunks(65535).peekable();
    while let Some(block) = blocks.next() {
        zlib.push(u8::from(blocks.peek().is_none()));
        zlib.extend_from_slice(&(block.len() as u16).to_le_bytes());
        zlib.extend_from_slice(&(!(block.len() as u16)).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for byte in &raw {
        a = (a + u32::from(*byte)) % 65521;
        b = (b + a) % 65521;
    }
    zlib.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(&mut out, &table, b"IHDR", &ihdr);
    if let Some(note) = note {
        chunk(&mut out, &table, b"tEXt", note);
    }
    chunk(&mut out, &table, b"IDAT", &zlib);
    chunk(&mut out, &table, b"IEND", &[]);
    out
}

/// The fixture picture. A horizontal red ramp and a vertical green ramp make
/// the gradient; three flat patches with hard edges sit on it at fixed
/// fractions of the frame; `seed` moves the blue channel so each file is
/// distinct. The golden test evaluates this same function.
pub fn fixture_pixel(width: u32, height: u32, seed: u32, x: u32, y: u32) -> [u8; 3] {
    let (w, h) = (u64::from(width), u64::from(height));
    let (xu, yu) = (u64::from(x), u64::from(y));
    let in_patch = |fx0: u64, fy0: u64, fx1: u64, fy1: u64| {
        xu >= w * fx0 / 10 && xu < w * fx1 / 10 && yu >= h * fy0 / 10 && yu < h * fy1 / 10
    };
    if in_patch(1, 1, 3, 3) {
        return [230, 40, 40];
    }
    if in_patch(5, 2, 8, 4) {
        return [40, 200, 60];
    }
    if in_patch(2, 6, 6, 9) {
        return [40, 60, 230];
    }
    let r = 20 + (xu * 180 / w.max(1)) as u8;
    let g = 20 + (yu * 180 / h.max(1)) as u8;
    let b = 30 + ((seed * 7) % 160) as u8;
    [r, g, b]
}

pub fn write_fixture(path: &Path, width: u32, height: u32, seed: u32) {
    let bytes = png_bytes(width, height, &|x, y| {
        fixture_pixel(width, height, seed, x, y)
    });
    std::fs::write(path, bytes).unwrap();
}

/// A fixture with a note, for the same-size in-place edit tests.
pub fn write_fixture_noted(path: &Path, width: u32, height: u32, seed: u32, note: &[u8]) {
    let bytes = png_bytes_noted(
        width,
        height,
        &|x, y| fixture_pixel(width, height, seed, x, y),
        Some(note),
    );
    std::fs::write(path, bytes).unwrap();
}

/// Overwrite `path` in place with `bytes` of the same length and put its
/// modification time back, so the stat is unchanged and only the content
/// hash can tell.
pub fn rewrite_in_place_keeping_mtime(path: &Path, bytes: &[u8]) {
    let before = std::fs::metadata(path).unwrap();
    assert_eq!(before.len(), bytes.len() as u64, "same size");
    let mtime = before.modified().unwrap();
    std::fs::write(path, bytes).unwrap();
    let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(mtime).unwrap();
}

/// A small document: Letter at `dpi`, margins 36 pt, spacing 12 pt.
pub fn small_doc(
    dpi: u32,
    template: fotella_print::layout::PrintTemplate,
    n: usize,
) -> fotella_print::layout::LayoutDocument {
    use fotella_print::layout::*;
    layout_template(&TemplateSpec {
        paper: PaperSize::Letter,
        orientation: Orientation::Portrait,
        margins: MarginPt {
            top: 36.0,
            right: 36.0,
            bottom: 36.0,
            left: 36.0,
        },
        dpi,
        spacing_pt: 12.0,
        background_rgba8: [255, 255, 255, 255],
        profile: OutputProfile::Srgb,
        template,
        fit: FitMode::Contain,
        input_count: n,
    })
    .unwrap()
}

/// `n` fixture files of `w` by `h` in `dir`.
pub fn fixture_files(dir: &TempDir, n: u32, w: u32, h: u32) -> Vec<PathBuf> {
    (0..n)
        .map(|i| {
            let p = dir.path(&format!("photo-{i:02}.png"));
            write_fixture(&p, w, h, i);
            p
        })
        .collect()
}

/// Describe the file at `path` the way the app does at enqueue.
pub fn describe(path: &Path) -> OutputSource {
    let (_, content_hash) = UncachedRead.len_and_blake3(path).unwrap();
    OutputSource {
        path: path.to_path_buf(),
        content_hash,
        stat: stat_source(path).unwrap(),
        file_key: file_key(path).unwrap(),
        edit_record: Vec::new(),
        metadata: Vec::new(),
        colour: SourceColour::AssumedSrgb,
    }
}

pub fn sources_of(paths: &[PathBuf]) -> OutputSources {
    OutputSources(paths.iter().map(|p| describe(p)).collect())
}
