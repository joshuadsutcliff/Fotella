//! PDF writer: governed raster bands wrapped as ICC-tagged image streams.
//!
//! The writer is hand-written and streams. A page is one image XObject whose
//! bytes are the page's bands in order, uncompressed, so no deflate stage
//! sits inside the publisher's lock and no page is ever held. The file is a
//! fixed grammar that [`crate::validate`] reads back and rejects anything
//! else. Output is a pure function of the document and the sources: there
//! are no dates and no ids.
//!
//! Layout of the file, with `P` pages:
//!
//! ```text
//! %PDF-1.7 / binary comment
//! 1 catalog, 2 pages, 3 ICC stream
//! per page i: 4+3i page, 5+3i content stream, 6+3i image
//! xref, trailer, startxref, %%EOF
//! ```
//!
//! Limit: nothing is compressed, so a Letter page at 300 DPI is about
//! 25 MiB (2550 x 3300 x 3 bytes) and a 64-page job is about 1.6 GiB.

use std::cell::{Cell, RefCell};
use std::io::{Cursor, Read, Write};
use std::path::Path;

use fotella_core::durable::{
    publish_new_verified, publish_new_verified_with, PublishCheckpoint, PublishError, PublishFault,
    PublishHooks, StagedWriter, UncachedReader, PUBLISH_SCRATCH_BYTES,
};
use fotella_core::output::{OutputJobId, OutputProgress};
use fotella_core::{CancelToken, MemoryGovernor, MemoryKind};
use fotella_image::Profile;

use crate::compose::{admit_plan, BandComposer};
use crate::layout::{check_document, page_px, LayoutDocument, MAX_COLLAGE_INPUTS};
use crate::validate::validate_pdf;
use crate::{OutputError, OutputReport, OutputSources};

/// A point in an output job's walk through contract section 6, as a writer
/// sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputStage {
    Reserving,
    Rendering(OutputProgress),
    Flushing,
    Validating,
    Publishing,
}

/// Watches one writer call. The calls arrive on the writer's own thread, so
/// an observer that blocks holds the job at that stage.
pub trait OutputObserver {
    fn stage(&self, stage: OutputStage);

    /// Test seam: fail validation once this many thousandths of the staged
    /// file have been read from the device, in place of the real validator.
    #[doc(hidden)]
    fn validation_fault_permille(&self) -> Option<u32> {
        None
    }

    /// Test seam: the fault a publish checkpoint fires. A fault at
    /// `PublishCheckpoint::Renamed` is how `Durability::Unconfirmed` is forced.
    #[doc(hidden)]
    fn publish_fault(&self, _checkpoint: PublishCheckpoint) -> Option<PublishFault> {
        None
    }
}

/// The observer of the unobserved routes.
pub(crate) struct NoObserver;

impl OutputObserver for NoObserver {
    fn stage(&self, _stage: OutputStage) {}
}

/// The writer's line buffer. The buffer is a stack array of this size, and
/// the same figure is leased so the plan counts it.
pub const WRITER_SCRATCH_BYTES: u64 = 4096;

/// The validator's whole working set: its read buffer, line buffer, expected
/// line buffer and offset table. The validator leases this before it
/// allocates any of them.
pub const VALIDATE_SCRATCH_BYTES: u64 = 96 << 10;

/// The binary comment line a PDF carries so tools treat it as binary.
pub(crate) const HEADER: &[u8] = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n";

/// Object number of page `i` (0-based); its content stream is the next
/// number and its image the one after.
pub(crate) fn page_object(i: usize) -> usize {
    4 + 3 * i
}

/// Entries in the xref table, the free entry included.
pub(crate) fn xref_size(pages: usize) -> usize {
    4 + 3 * pages
}

/// The content stream that places the image over the whole page.
pub(crate) fn content_stream(buf: &mut [u8], w: f32, h: f32) -> usize {
    let mut cur = Cursor::new(buf);
    write!(cur, "q {w} 0 0 {h} 0 0 cm\n/Im0 Do\nQ\n").expect("the content line fits");
    cur.position() as usize
}

/// Bytes the PDF route needs beyond the band composer's plan.
pub fn pdf_extra_bytes(pages: usize) -> u64 {
    // Publisher scratch held for the whole job, the second scratch the source
    // hash recheck takes while it is still held, the writer, the offset
    // table and the validator.
    2 * PUBLISH_SCRATCH_BYTES
        + WRITER_SCRATCH_BYTES
        + 8 * xref_size(pages) as u64
        + VALIDATE_SCRATCH_BYTES
}

/// The largest byte offset a classic xref entry holds: ten digits.
pub const PDF_MAX_OFFSET: u64 = 9_999_999_999;

/// An upper bound on the file's size, from the layout alone. Every offset in
/// the file, the xref's own included, is below it. Per page: the image bytes
/// and 2 KiB of dictionaries and stream framing; plus the fixed objects, the
/// ICC stream and the xref table.
pub fn pdf_file_size_bound(doc: &LayoutDocument) -> u64 {
    let icc = Profile::builtin(doc.profile.builtin_profile())
        .icc_bytes()
        .len() as u64;
    let images: u64 = doc
        .pages
        .iter()
        .map(|p| {
            let (w, h) = page_px(p.width_pt, p.height_pt, doc.dpi);
            u64::from(w) * u64::from(h) * 3 + 2048
        })
        .fold(0u64, u64::saturating_add);
    images
        .saturating_add(icc)
        .saturating_add(4096)
        .saturating_add(20 * xref_size(doc.pages.len()) as u64)
}

struct Out<'a, 'w> {
    w: &'a mut StagedWriter<'w>,
    pos: u64,
}

impl Out<'_, '_> {
    fn put(&mut self, bytes: &[u8]) -> Result<(), OutputError> {
        self.w
            .write_all(bytes)
            .map_err(|e| OutputError::Io(format!("writing the pdf: {e}")))?;
        self.pos += bytes.len() as u64;
        Ok(())
    }

    /// Format a line (under 2 KiB) into a stack buffer and write it.
    fn line(&mut self, args: std::fmt::Arguments<'_>) -> Result<(), OutputError> {
        let mut buf = [0u8; 2048];
        let mut cur = Cursor::new(&mut buf[..]);
        cur.write_fmt(args)
            .map_err(|_| OutputError::Io("a pdf line outgrew its buffer".into()))?;
        let n = cur.position() as usize;
        self.put(&buf[..n])
    }
}

#[allow(clippy::too_many_arguments)]
fn write_body(
    doc: &LayoutDocument,
    permit: &fotella_core::cancel::AdmissionPermit,
    composer: &mut BandComposer<'_>,
    icc: &[u8],
    staged: &mut StagedWriter<'_>,
    cancel: &CancelToken,
    observer: &dyn OutputObserver,
    total_bands: u64,
) -> Result<u64, OutputError> {
    let pages = doc.pages.len();
    let size = xref_size(pages);
    let _writer_lease = permit.lease(MemoryKind::CpuScratch, WRITER_SCRATCH_BYTES)?;
    let _table_lease = permit.lease(MemoryKind::CpuScratch, 8 * size as u64)?;
    let mut offsets: Vec<u64> = Vec::with_capacity(size);
    offsets.push(0);
    let mut out = Out { w: staged, pos: 0 };
    let mut bands_done = 0u64;
    observer.stage(OutputStage::Rendering(OutputProgress {
        completed_units: 0,
        total_units: total_bands,
    }));
    out.put(HEADER)?;

    offsets.push(out.pos);
    out.line(format_args!(
        "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n"
    ))?;

    offsets.push(out.pos);
    out.line(format_args!("2 0 obj\n<< /Type /Pages /Kids ["))?;
    for i in 0..pages {
        let sep = if i == 0 { "" } else { " " };
        out.line(format_args!("{sep}{} 0 R", page_object(i)))?;
    }
    out.line(format_args!("] /Count {pages} >>\nendobj\n"))?;

    offsets.push(out.pos);
    out.line(format_args!(
        "3 0 obj\n<< /N 3 /Alternate /DeviceRGB /Length {} >>\nstream\n",
        icc.len()
    ))?;
    out.put(icc)?;
    out.put(b"\nendstream\nendobj\n")?;

    for (i, page) in doc.pages.iter().enumerate() {
        let (w, h) = page_px(page.width_pt, page.height_pt, doc.dpi);
        let n = page_object(i);
        offsets.push(out.pos);
        out.line(format_args!(
            "{n} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources << /XObject << /Im0 {} 0 R >> >> /Contents {} 0 R >>\nendobj\n",
            page.width_pt,
            page.height_pt,
            n + 2,
            n + 1
        ))?;

        let mut text = [0u8; 256];
        let len = content_stream(&mut text, page.width_pt, page.height_pt);
        offsets.push(out.pos);
        out.line(format_args!(
            "{} 0 obj\n<< /Length {len} >>\nstream\n",
            n + 1
        ))?;
        out.put(&text[..len])?;
        out.put(b"\nendstream\nendobj\n")?;

        let image_len = u64::from(w) * u64::from(h) * 3;
        offsets.push(out.pos);
        out.line(format_args!(
            "{} 0 obj\n<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace [/ICCBased 3 0 R] /BitsPerComponent 8 /Length {image_len} >>\nstream\n",
            n + 2
        ))?;
        let mut written = 0u64;
        while written < image_len {
            let band = composer
                .next_band(cancel)?
                .ok_or_else(|| OutputError::Io("the composer ended before the page".into()))?;
            if band.page_index != i {
                return Err(OutputError::Io("the composer skipped a page".into()));
            }
            out.put(band.rgb())?;
            written += band.rgb().len() as u64;
            bands_done += 1;
            observer.stage(OutputStage::Rendering(OutputProgress {
                completed_units: bands_done,
                total_units: total_bands,
            }));
        }
        if written != image_len {
            return Err(OutputError::Io("a page's bands overran its image".into()));
        }
        out.put(b"\nendstream\nendobj\n")?;
    }

    let xref_at = out.pos;
    out.line(format_args!("xref\n0 {size}\n0000000000 65535 f \n"))?;
    for offset in &offsets[1..] {
        out.line(format_args!("{offset:010} 00000 n \n"))?;
    }
    out.line(format_args!(
        "trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref_at}\n%%EOF\n"
    ))?;
    Ok(out.pos)
}

/// The observer's validation fault: read `permille` thousandths of the staged
/// file from the device, then refuse it. A cancel between reads wins.
fn fail_after_share(
    reader: &mut UncachedReader,
    file_len: u64,
    permille: u32,
    permit: &fotella_core::cancel::AdmissionPermit,
    cancel: &CancelToken,
) -> OutputError {
    let _lease = match permit.lease(MemoryKind::CpuScratch, VALIDATE_SCRATCH_BYTES) {
        Ok(lease) => lease,
        Err(e) => return e.into(),
    };
    let share = u128::from(file_len) * u128::from(permille.min(1000)) / 1000;
    let mut buf = vec![0u8; (VALIDATE_SCRATCH_BYTES / 2) as usize];
    let mut read = 0u128;
    while read < share {
        if cancel.is_cancelled() {
            return OutputError::Cancelled;
        }
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => read += n as u128,
            Err(e) => {
                return OutputError::ValidationFailed(format!("reading the file failed: {e}"))
            }
        }
    }
    OutputError::ValidationFailed(format!(
        "injected fault after {read} of {file_len} bytes ({permille} permille)"
    ))
}

fn publish_error(e: PublishError<OutputError>, stashed: Option<OutputError>) -> OutputError {
    match e {
        PublishError::DestinationExists(p) => OutputError::DestinationExists(p),
        PublishError::Write(e) => e,
        PublishError::Validate(why) => stashed.unwrap_or(OutputError::ValidationFailed(why)),
        PublishError::Cancelled => OutputError::Cancelled,
        PublishError::Memory(m) => OutputError::Memory(m),
        PublishError::BytesMismatch => OutputError::ValidationFailed(
            "the bytes on the device differ from the bytes written".into(),
        ),
        // A cancel the observed route takes at a checkpoint arrives as the
        // fault it fired there. The stash says what it was.
        other @ (PublishError::Flush(_) | PublishError::Verify(_) | PublishError::Publish(_)) => {
            stashed.unwrap_or_else(|| OutputError::Io(other.to_string()))
        }
        other => OutputError::Io(other.to_string()),
    }
}

/// Write `doc` as a PDF at `dest`.
///
/// The document is planned for `governor`, one permit admits the plan plus
/// [`crate::compose::DocumentPlan::pdf_extra_bytes`], and the core publisher
/// stages the file, flushes it, reads it back from the device, validates it
/// with [`validate_pdf`], and only then rechecks the source content hashes
/// (inside the validator step, so the order is stage, bands, flush, validate,
/// hash recheck, last cancel check, rename). On any failure no destination
/// and no stage remain. An existing destination is
/// [`OutputError::DestinationExists`].
pub fn write_pdf(
    doc: &LayoutDocument,
    sources: &OutputSources,
    governor: &MemoryGovernor,
    dest: &Path,
    job_id: OutputJobId,
    cancel: &CancelToken,
) -> Result<OutputReport, OutputError> {
    write_pdf_inner(
        doc,
        sources,
        governor,
        dest,
        job_id,
        cancel,
        None,
        &crate::compose::RasterSourceLoader,
    )
}

/// [`write_pdf`] that reports each stage to `observer` and adds the two cancel
/// points contract section 6 lists and the publisher does not check itself:
/// before the flush call, and before the verify read. The verify read and the
/// structure check both run under [`OutputStage::Validating`].
///
/// This route uses `publish_new_verified_with`, which does not read the
/// thread-local of `with_publish_faults`. Its test faults come from
/// [`OutputObserver::publish_fault`].
pub fn write_pdf_observed(
    doc: &LayoutDocument,
    sources: &OutputSources,
    governor: &MemoryGovernor,
    dest: &Path,
    job_id: OutputJobId,
    cancel: &CancelToken,
    observer: &dyn OutputObserver,
) -> Result<OutputReport, OutputError> {
    write_pdf_observed_with_loader(
        doc,
        sources,
        governor,
        dest,
        job_id,
        cancel,
        observer,
        &crate::compose::RasterSourceLoader,
    )
}

/// [`write_pdf_observed`] through a caller-supplied path loader.
#[allow(clippy::too_many_arguments)]
pub fn write_pdf_observed_with_loader(
    doc: &LayoutDocument,
    sources: &OutputSources,
    governor: &MemoryGovernor,
    dest: &Path,
    job_id: OutputJobId,
    cancel: &CancelToken,
    observer: &dyn OutputObserver,
    loader: &dyn crate::compose::SourceLoader,
) -> Result<OutputReport, OutputError> {
    write_pdf_inner(
        doc,
        sources,
        governor,
        dest,
        job_id,
        cancel,
        Some(observer),
        loader,
    )
}

#[allow(clippy::too_many_arguments)]
fn write_pdf_inner(
    doc: &LayoutDocument,
    sources: &OutputSources,
    governor: &MemoryGovernor,
    dest: &Path,
    job_id: OutputJobId,
    cancel: &CancelToken,
    observed: Option<&dyn OutputObserver>,
    loader: &dyn crate::compose::SourceLoader,
) -> Result<OutputReport, OutputError> {
    let observer: &dyn OutputObserver = observed.unwrap_or(&NoObserver);
    if cancel.is_cancelled() {
        return Err(OutputError::Cancelled);
    }
    observer.stage(OutputStage::Reserving);
    check_document(doc, MAX_COLLAGE_INPUTS)?;
    // A classic xref entry holds ten digits. Refuse before staging anything
    // when an offset could need more.
    let bound = pdf_file_size_bound(doc);
    if bound > PDF_MAX_OFFSET {
        return Err(OutputError::LayoutBounds(format!(
            "the file could reach {bound} bytes, past the 10-digit offsets of a classic xref ({PDF_MAX_OFFSET})"
        )));
    }
    let extra = crate::pdf::pdf_extra_bytes(doc.pages.len());
    let plan = crate::compose::plan_document_with_loader(
        doc,
        sources,
        governor.budget_bytes().saturating_sub(extra),
        loader,
    )?;
    let permit = admit_plan(governor, plan.pdf_request(), cancel)?;
    let composer = BandComposer::with_plan_and_loader(doc, sources, &permit, &plan, loader)?;
    let icc = Profile::builtin(doc.profile.builtin_profile()).icc_bytes();
    let composer = RefCell::new(Some(composer));
    let stash: RefCell<Option<OutputError>> = RefCell::new(None);

    let file_len = Cell::new(0u64);
    let total_bands = plan.bands;

    let writer = |staged: &mut StagedWriter<'_>| {
        let mut slot = composer.borrow_mut();
        let composer = slot
            .as_mut()
            .ok_or_else(|| OutputError::Io("the composer is gone".into()))?;
        let len = write_body(
            doc,
            &permit,
            composer,
            icc,
            staged,
            cancel,
            observer,
            total_bands,
        )?;
        file_len.set(len);
        Ok::<(), OutputError>(())
    };
    let validator = |reader: &mut UncachedReader| {
        let checked = match observer.validation_fault_permille() {
            Some(permille) => Err(fail_after_share(
                reader,
                file_len.get(),
                permille,
                &permit,
                cancel,
            )),
            None => validate_pdf(reader, doc, &permit, cancel),
        }
        .and_then(|()| {
            // The format is sound. Now the sources: a changed source
            // must not become a visible file (contract section 5).
            let c = composer.borrow_mut().take();
            match c {
                Some(c) => c.finish(cancel).map(|_| ()),
                None => Err(OutputError::Io("the composer is gone".into())),
            }
        });
        checked.map_err(|e| {
            let why = e.to_string();
            *stash.borrow_mut() = Some(e);
            why
        })
    };
    let published = if observed.is_some() {
        let at = |checkpoint: PublishCheckpoint, _stage: &Path| {
            let stage = match checkpoint {
                PublishCheckpoint::Written => Some(OutputStage::Flushing),
                PublishCheckpoint::Flushed => Some(OutputStage::Validating),
                PublishCheckpoint::Validated => Some(OutputStage::Publishing),
                _ => None,
            };
            if let Some(stage) = stage {
                observer.stage(stage);
            }
            if let Some(fault) = observer.publish_fault(checkpoint) {
                return Some(fault);
            }
            if stage.is_some() && cancel.is_cancelled() {
                *stash.borrow_mut() = Some(OutputError::Cancelled);
                return Some(PublishFault::Io(std::io::ErrorKind::Interrupted));
            }
            None
        };
        publish_new_verified_with(
            dest,
            job_id.0,
            permit.governor(),
            cancel,
            writer,
            validator,
            PublishHooks {
                at: Box::new(at),
                ..PublishHooks::none()
            },
        )
    } else {
        publish_new_verified(dest, job_id.0, permit.governor(), cancel, writer, validator)
    };
    match published {
        Ok(p) => Ok(OutputReport {
            job_id,
            pages_written: doc.pages.len(),
            bytes_written: p.len,
            path: Some(p.path),
            durability: Some(p.durability),
            spool_receipt: None,
            peak_leased_bytes: permit.governor().snapshot().peak_bytes,
        }),
        Err(e) => Err(publish_error(e, stash.into_inner())),
    }
}
