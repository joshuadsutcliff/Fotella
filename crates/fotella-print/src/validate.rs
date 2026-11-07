//! PDF structure validator: header, xref, trailer, /Count, /MediaBox, /ICCBased.
//!
//! This reads the grammar [`crate::pdf::write_pdf`] writes and rejects any
//! other. It is not a general PDF parser. It reads only through an
//! [`UncachedReader`] (the device copy), in one sequential pass: the reader
//! can rewind but not seek to the tail, so offsets are recorded as objects
//! pass and the xref table, which comes last, is checked against them. It
//! never holds a page: image streams are counted past in bounded chunks. Its
//! working memory is leased before it exists and is at most
//! [`VALIDATE_SCRATCH_BYTES`].

use std::io::{Cursor, Read, Write};
use std::path::Path;

use fotella_core::cancel::AdmissionPermit;
use fotella_core::durable::{UncachedReader, PUBLISH_SCRATCH_BYTES};
use fotella_core::{CancelToken, MemoryKind};
use fotella_image::Profile;

use crate::compose::leased_vec;
use crate::layout::{check_document, page_px, LayoutDocument, MAX_COLLAGE_INPUTS};
use crate::pdf::{page_object, xref_size, HEADER, VALIDATE_SCRATCH_BYTES};
use crate::OutputError;

/// A MediaBox may differ from the layout by this many points.
pub const MEDIABOX_TOLERANCE_PT: f64 = 0.01;

const READ_BUFFER: usize = 64 << 10;
const LINE_BYTES: usize = 4096;

fn bad(message: impl Into<String>) -> OutputError {
    OutputError::ValidationFailed(message.into())
}

fn fmt_into<'a>(buf: &'a mut [u8], args: std::fmt::Arguments<'_>) -> Result<&'a [u8], OutputError> {
    let mut cur = Cursor::new(&mut buf[..]);
    cur.write_fmt(args)
        .map_err(|_| bad("an expected line outgrew its buffer"))?;
    let n = cur.position() as usize;
    Ok(&buf[..n])
}

/// ASCII decimal digits only (leading zeros allowed), with checked
/// arithmetic. No sign, no point, no exponent.
fn digits(bytes: &[u8]) -> Option<u64> {
    if bytes.is_empty() {
        return None;
    }
    let mut value = 0u64;
    for b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        value = value.checked_mul(10)?.checked_add(u64::from(b - b'0'))?;
    }
    Some(value)
}

/// A canonical unsigned integer: digits only, no leading zero unless the
/// value is zero. The grammar's `/Length` fields are these.
fn uint(bytes: &[u8]) -> Option<u64> {
    if bytes.len() > 1 && bytes[0] == b'0' {
        return None;
    }
    digits(bytes)
}

/// `digits` or `digits.digits`: the numbers a MediaBox holds. No sign and no
/// exponent.
fn decimal(bytes: &[u8]) -> Option<f64> {
    let text = std::str::from_utf8(bytes).ok()?;
    let (whole, fraction) = match text.split_once('.') {
        Some((w, f)) => (w, Some(f)),
        None => (text, None),
    };
    digits(whole.as_bytes())?;
    if let Some(f) = fraction {
        if f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }
    text.parse().ok()
}

/// One xref entry: exactly 19 bytes before its newline (20 with it), ten
/// digits, ` 00000 n `. This does not depend on how the writer formats the
/// offset, so an entry that grew to 21 bytes is refused.
pub(crate) fn check_xref_entry(line: &[u8], offset: u64) -> Result<(), OutputError> {
    if line.len() != 19 || line[10] != b' ' || &line[11..] != b"00000 n " {
        return Err(bad("an xref entry is not exactly 20 bytes"));
    }
    if digits(&line[..10]) != Some(offset) {
        return Err(bad("an xref offset does not match its object"));
    }
    Ok(())
}

fn near(found: f64, expected: f32) -> bool {
    (found - f64::from(expected)).abs() < MEDIABOX_TOLERANCE_PT + 1e-6
}

struct Scan<'r> {
    reader: &'r mut UncachedReader,
    buf: Vec<u8>,
    start: usize,
    end: usize,
    /// Absolute offset of the next unconsumed byte.
    pos: u64,
    line: Vec<u8>,
    cancel: &'r CancelToken,
}

impl Scan<'_> {
    /// Make sure unconsumed bytes are buffered; `false` at end of file.
    fn fill(&mut self) -> Result<bool, OutputError> {
        if self.start < self.end {
            return Ok(true);
        }
        if self.cancel.is_cancelled() {
            return Err(OutputError::Cancelled);
        }
        let n = self
            .reader
            .read(&mut self.buf[..])
            .map_err(|e| bad(format!("reading the file failed: {e}")))?;
        self.start = 0;
        self.end = n;
        Ok(n > 0)
    }

    fn consume(&mut self, n: usize) {
        self.start += n;
        self.pos += n as u64;
    }

    /// Read one line into `self.line`, without its newline.
    fn read_line(&mut self) -> Result<(), OutputError> {
        self.line.clear();
        loop {
            if !self.fill()? {
                return Err(bad("the file ends inside a line"));
            }
            let avail = &self.buf[self.start..self.end];
            let (take, done) = match avail.iter().position(|b| *b == b'\n') {
                Some(i) => (i, true),
                None => (avail.len(), false),
            };
            if self.line.len() + take > LINE_BYTES {
                return Err(bad("a line is longer than the grammar allows"));
            }
            self.line
                .extend_from_slice(&self.buf[self.start..self.start + take]);
            self.consume(take + usize::from(done));
            if done {
                return Ok(());
            }
        }
    }

    fn expect_line(&mut self, text: &[u8]) -> Result<(), OutputError> {
        self.read_line()?;
        if self.line != text {
            return Err(bad(format!(
                "expected {:?}, found {:?}",
                String::from_utf8_lossy(text),
                String::from_utf8_lossy(&self.line[..self.line.len().min(80)])
            )));
        }
        Ok(())
    }

    /// Pass over `n` bytes.
    fn skip(&mut self, mut n: u64) -> Result<(), OutputError> {
        while n > 0 {
            if !self.fill()? {
                return Err(bad("the file ends inside a stream"));
            }
            let step = ((self.end - self.start) as u64).min(n) as usize;
            self.consume(step);
            n -= step as u64;
        }
        Ok(())
    }

    /// The next bytes must equal `expected`.
    fn compare(&mut self, expected: &[u8]) -> Result<(), OutputError> {
        let mut at = 0;
        while at < expected.len() {
            if !self.fill()? {
                return Err(bad("the file ends inside a stream"));
            }
            let step = (self.end - self.start).min(expected.len() - at);
            if self.buf[self.start..self.start + step] != expected[at..at + step] {
                return Err(bad("stream bytes differ from the expected bytes"));
            }
            self.consume(step);
            at += step;
        }
        Ok(())
    }

    /// Read `out.len()` bytes into `out`.
    fn read_into(&mut self, out: &mut [u8]) -> Result<(), OutputError> {
        let mut at = 0;
        while at < out.len() {
            if !self.fill()? {
                return Err(bad("the file ends inside a stream"));
            }
            let step = (self.end - self.start).min(out.len() - at);
            out[at..at + step].copy_from_slice(&self.buf[self.start..self.start + step]);
            self.consume(step);
            at += step;
        }
        Ok(())
    }

    /// `N 0 obj`: record where object `n` starts.
    fn object(&mut self, n: usize, offsets: &mut Vec<u64>) -> Result<(), OutputError> {
        let at = self.pos;
        let mut tmp = [0u8; 32];
        let want = fmt_into(&mut tmp, format_args!("{n} 0 obj"))?;
        self.expect_line(want)?;
        if offsets.len() != n {
            return Err(bad("objects are out of order"));
        }
        offsets.push(at);
        Ok(())
    }

    /// The end of a stream whose bytes have been passed.
    fn end_stream(&mut self) -> Result<(), OutputError> {
        self.expect_line(b"")?;
        self.expect_line(b"endstream")?;
        self.expect_line(b"endobj")
    }
}

/// Validate the PDF `reader` serves against `doc`. The reader is the device
/// copy through [`UncachedReader`]; the validator checks `cancel` between
/// reads and leases its memory from `permit` first.
pub fn validate_pdf(
    reader: &mut UncachedReader,
    doc: &LayoutDocument,
    permit: &AdmissionPermit,
    cancel: &CancelToken,
) -> Result<(), OutputError> {
    // The document is a caller's claim, so it is checked before anything is
    // sized from it.
    check_document(doc, MAX_COLLAGE_INPUTS)?;
    let pages = doc.pages.len();
    let size = xref_size(pages);
    let _lease = permit.lease(MemoryKind::CpuScratch, VALIDATE_SCRATCH_BYTES)?;
    if (READ_BUFFER + LINE_BYTES + 8 * size) as u64 > VALIDATE_SCRATCH_BYTES {
        return Err(bad("the validator's working set outgrew its lease"));
    }
    let buf = vec![0u8; READ_BUFFER];
    let mut scan = Scan {
        reader,
        buf,
        start: 0,
        end: 0,
        pos: 0,
        line: Vec::with_capacity(LINE_BYTES),
        cancel,
    };
    let mut offsets: Vec<u64> = Vec::with_capacity(size);
    offsets.push(0);
    let icc = Profile::builtin(doc.profile.builtin_profile()).icc_bytes();

    // Header: the version line, then the binary comment.
    let mut head = [0u8; HEADER.len()];
    scan.read_into(&mut head)?;
    if head[..] != *HEADER {
        return Err(bad("the header is not %PDF-1.7 and the binary comment"));
    }

    // 1: catalog.
    scan.object(1, &mut offsets)?;
    scan.expect_line(b"<< /Type /Catalog /Pages 2 0 R >>")?;
    scan.expect_line(b"endobj")?;

    // 2: pages, with the kids in order and the right count.
    scan.object(2, &mut offsets)?;
    scan.read_line()?;
    {
        let mut tmp = [0u8; LINE_BYTES];
        let mut kids = Cursor::new(&mut tmp[..]);
        let fits = |r: std::io::Result<()>| r.map_err(|_| bad("the page tree outgrew its buffer"));
        fits(write!(kids, "<< /Type /Pages /Kids ["))?;
        for i in 0..pages {
            let sep = if i == 0 { "" } else { " " };
            fits(write!(kids, "{sep}{} 0 R", page_object(i)))?;
        }
        fits(write!(kids, "] /Count {pages} >>"))?;
        let n = kids.position() as usize;
        if scan.line != tmp[..n] {
            return Err(bad("the page tree or /Count does not match the layout"));
        }
    }
    scan.expect_line(b"endobj")?;

    // 3: the one shared ICC profile.
    scan.object(3, &mut offsets)?;
    {
        let mut tmp = [0u8; 128];
        let want = fmt_into(
            &mut tmp,
            format_args!("<< /N 3 /Alternate /DeviceRGB /Length {} >>", icc.len()),
        )?;
        scan.expect_line(want)?;
    }
    scan.expect_line(b"stream")?;
    scan.compare(icc).map_err(|e| match e {
        OutputError::ValidationFailed(_) => bad("the ICC stream is not the expected profile"),
        other => other,
    })?;
    scan.end_stream()?;

    for (i, page) in doc.pages.iter().enumerate() {
        let n = page_object(i);
        let (w, h) = page_px(page.width_pt, page.height_pt, doc.dpi);

        // The page: MediaBox within tolerance of the layout.
        scan.object(n, &mut offsets)?;
        scan.read_line()?;
        {
            let prefix = b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 ";
            let rest = scan
                .line
                .strip_prefix(prefix)
                .ok_or_else(|| bad(format!("page {i}: the page dictionary is not recognised")))?;
            let close = rest
                .iter()
                .position(|b| *b == b']')
                .ok_or_else(|| bad(format!("page {i}: the MediaBox is not closed")))?;
            let mut parts = rest[..close].splitn(2, |b| *b == b' ');
            let (wt, ht) = (parts.next().unwrap_or(&[]), parts.next().unwrap_or(&[]));
            let (mw, mh) = (decimal(wt), decimal(ht));
            match (mw, mh) {
                (Some(mw), Some(mh)) if near(mw, page.width_pt) && near(mh, page.height_pt) => {}
                _ => {
                    return Err(bad(format!(
                    "page {i}: the MediaBox is not within {MEDIABOX_TOLERANCE_PT} pt of the layout"
                )))
                }
            }
            let mut tmp = [0u8; 256];
            let want = fmt_into(
                &mut tmp,
                format_args!(
                    "] /Resources << /XObject << /Im0 {} 0 R >> >> /Contents {} 0 R >>",
                    n + 2,
                    n + 1
                ),
            )?;
            if &rest[close..] != want {
                return Err(bad(format!("page {i}: resources or contents are wrong")));
            }
        }
        scan.expect_line(b"endobj")?;

        // The content stream places the image over the page.
        scan.object(n + 1, &mut offsets)?;
        scan.read_line()?;
        let len = {
            let rest = scan
                .line
                .strip_prefix(b"<< /Length ")
                .and_then(|r| r.strip_suffix(b" >>"))
                .and_then(uint)
                .ok_or_else(|| bad(format!("page {i}: the content dictionary is wrong")))?;
            usize::try_from(rest).unwrap_or(usize::MAX)
        };
        if len == 0 || len > 256 {
            return Err(bad(format!("page {i}: the content stream length is wrong")));
        }
        scan.expect_line(b"stream")?;
        let mut text = [0u8; 256];
        scan.read_into(&mut text[..len])?;
        {
            let body = std::str::from_utf8(&text[..len])
                .map_err(|_| bad(format!("page {i}: the content stream is not text")))?;
            let mut t = [""; 11];
            let mut count = 0;
            for word in body.split_ascii_whitespace() {
                if count == t.len() {
                    count += 1;
                    break;
                }
                t[count] = word;
                count += 1;
            }
            let ok = count == 11
                && t[0] == "q"
                && t[2] == "0"
                && t[3] == "0"
                && t[5] == "0"
                && t[6] == "0"
                && t[7] == "cm"
                && t[8] == "/Im0"
                && t[9] == "Do"
                && t[10] == "Q"
                && decimal(t[1].as_bytes()).is_some_and(|v| near(v, page.width_pt))
                && decimal(t[4].as_bytes()).is_some_and(|v| near(v, page.height_pt));
            if !ok {
                return Err(bad(format!(
                    "page {i}: the content stream does not place the image"
                )));
            }
        }
        scan.end_stream()?;

        // The image: dimensions from the layout, length from the extent.
        scan.object(n + 2, &mut offsets)?;
        scan.read_line()?;
        let image_len = u64::from(w) * u64::from(h) * 3;
        {
            let mut tmp = [0u8; 256];
            let want = fmt_into(
                &mut tmp,
                format_args!(
                    "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace [/ICCBased 3 0 R] /BitsPerComponent 8 /Length "
                ),
            )?;
            let rest = scan
                .line
                .strip_prefix(want)
                .ok_or_else(|| bad(format!("page {i}: the image dictionary is wrong")))?;
            let length = rest
                .strip_suffix(b" >>")
                .and_then(uint)
                .ok_or_else(|| bad(format!("page {i}: the image /Length is unreadable")))?;
            if length != image_len {
                return Err(bad(format!(
                    "page {i}: /Length {length} is not {image_len}, the image's extent"
                )));
            }
        }
        scan.expect_line(b"stream")?;
        scan.skip(image_len)?;
        scan.end_stream()?;
    }

    // The xref table: every offset points at its object.
    let xref_at = scan.pos;
    scan.expect_line(b"xref")?;
    {
        let mut tmp = [0u8; 32];
        let want = fmt_into(&mut tmp, format_args!("0 {size}"))?;
        scan.expect_line(want)?;
    }
    scan.expect_line(b"0000000000 65535 f ")?;
    for (n, offset) in offsets.iter().enumerate().skip(1) {
        scan.read_line()?;
        check_xref_entry(&scan.line, *offset).map_err(|e| bad(format!("object {n}: {e}")))?;
    }
    {
        let mut tmp = [0u8; 96];
        let want = fmt_into(
            &mut tmp,
            format_args!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref_at}\n%%EOF"),
        )?;
        for part in want.split(|b| *b == b'\n') {
            scan.expect_line(part)?;
        }
    }
    if scan.fill()? {
        return Err(bad("bytes follow %%EOF"));
    }
    Ok(())
}

/// [`validate_pdf`] over the file at `path`, read through a fresh
/// [`UncachedReader`] whose scratch is leased from `permit`.
pub fn validate_pdf_file(
    path: &Path,
    doc: &LayoutDocument,
    permit: &AdmissionPermit,
    cancel: &CancelToken,
) -> Result<(), OutputError> {
    let (_lease, mut scratch) = leased_vec(
        permit,
        MemoryKind::CpuScratch,
        PUBLISH_SCRATCH_BYTES as usize,
    )?;
    scratch.resize(PUBLISH_SCRATCH_BYTES as usize, 0);
    let mut reader = UncachedReader::open(path, scratch)
        .map_err(|e| OutputError::Io(format!("{}: {e}", path.display())))?;
    validate_pdf(&mut reader, doc, permit, cancel)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Finding 1: an offset of ten or more digits makes a 21-byte entry, and
    /// a validator that builds the same string would accept it.
    #[test]
    fn xref_entries_are_exactly_twenty_bytes() {
        check_xref_entry(b"0000000015 00000 n ", 15).unwrap();
        check_xref_entry(b"9999999999 00000 n ", 9_999_999_999).unwrap();
        // 12,345,678,901 formats to eleven digits: 20 bytes before the newline.
        let long = format!("{:010} 00000 n ", 12_345_678_901u64);
        assert_eq!(long.len(), 20);
        assert!(check_xref_entry(long.as_bytes(), 12_345_678_901).is_err());
        assert!(check_xref_entry(b"0000000015 00000 n", 15).is_err());
        assert!(check_xref_entry(b"0000000016 00000 n ", 15).is_err());
        assert!(check_xref_entry(b"+000000015 00000 n ", 15).is_err());
    }

    /// Finding 9: integer fields are digits only.
    #[test]
    fn integer_fields_are_unsigned_decimal_digits() {
        assert_eq!(uint(b"2805000"), Some(2_805_000));
        assert_eq!(uint(b"0"), Some(0));
        for bad in [
            &b"+110"[..],
            b"1.1e2",
            b"110.9",
            b"",
            b"0110",
            b"-1",
            b" 1",
            b"99999999999999999999",
        ] {
            assert_eq!(uint(bad), None, "{}", String::from_utf8_lossy(bad));
        }
        assert_eq!(decimal(b"612"), Some(612.0));
        assert_eq!(decimal(b"595.2756"), Some(595.2756));
        for bad in [&b"+612"[..], b"6.1e2", b".5", b"5.", b"inf", b"nan", b""] {
            assert_eq!(decimal(bad), None, "{}", String::from_utf8_lossy(bad));
        }
    }
}
