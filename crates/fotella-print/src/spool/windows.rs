//! Bounded GDI raster submission. The worker owns the source until all calls return.
use super::{SpoolAttempt, SpoolLookup};
use crate::SpoolJobReceipt;
use std::sync::{mpsc, Arc};
use std::time::Duration;

pub struct RasterJob {
    pub queue: String,
    pub nonce: String,
    pub output: Option<String>,
    pub band_rows: u32,
    pub source: Box<dyn BandSource>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RasterPage {
    pub width: u32,
    pub height: u32,
}
/// RGB8, top to bottom. `finish` must recheck captured source hashes.
pub trait BandSource: Send + 'static {
    fn next_page(&mut self) -> Result<Option<RasterPage>, String>;
    fn next_band(&mut self, rows: u32) -> Result<Vec<u8>, String>;
    fn finish(&mut self) -> Result<(), String>;
}
/// The handle and every operation on it stay on the worker thread.
pub trait Gdi: Send + Sync + 'static {
    type Dc;
    fn create(&self, queue: &str) -> Result<Self::Dc, String>;
    fn start_doc(
        &self,
        dc: &mut Self::Dc,
        nonce: &str,
        output: Option<&str>,
    ) -> Result<u32, String>;
    fn start_page(&self, dc: &mut Self::Dc) -> Result<(), String>;
    fn band(
        &self,
        dc: &mut Self::Dc,
        width: u32,
        height: u32,
        y: u32,
        rows: u32,
        dib: &[u8],
    ) -> Result<(), String>;
    fn end_page(&self, dc: &mut Self::Dc) -> Result<(), String>;
    fn end_doc(&self, dc: &mut Self::Dc) -> Result<(), String>;
    fn abort(&self, dc: &mut Self::Dc);
    fn delete(&self, dc: Self::Dc);
    fn lookup(&self, queue: &str, nonce: &str) -> SpoolLookup;
}
struct Guard<'a, G: Gdi> {
    api: &'a G,
    dc: Option<G::Dc>,
    started: bool,
}
impl<G: Gdi> Drop for Guard<'_, G> {
    fn drop(&mut self) {
        if let Some(mut dc) = self.dc.take() {
            if self.started {
                self.api.abort(&mut dc);
            }
            self.api.delete(dc);
        }
    }
}
fn run<G: Gdi>(api: &G, mut job: RasterJob) -> SpoolAttempt {
    let result = (|| -> Result<u32, String> {
        if job.band_rows == 0 || job.band_rows > crate::layout::BAND_ROWS || job.nonce.is_empty() {
            return Err("invalid band rows or nonce".into());
        }
        let dc = api.create(&job.queue)?;
        let mut guard = Guard {
            api,
            dc: Some(dc),
            started: false,
        };
        let id = api.start_doc(
            guard.dc.as_mut().unwrap(),
            &job.nonce,
            job.output.as_deref(),
        )?;
        if id == 0 {
            return Err("StartDoc returned zero".into());
        }
        guard.started = true;
        let mut page_count = 0;
        while let Some(page) = job.source.next_page()? {
            page_count += 1;
            if page_count > crate::layout::MAX_PAGES_PER_JOB
                || page.width == 0
                || page.height == 0
                || page.width > i32::MAX as u32
                || page.height > i32::MAX as u32
                || u64::from(page.width) * u64::from(page.height) > crate::layout::MAX_PAGE_PIXELS
            {
                return Err("invalid raster page".into());
            }
            api.start_page(guard.dc.as_mut().unwrap())?;
            let stride = (page.width as usize * 3 + 3) & !3;
            let mut y = 0;
            while y < page.height {
                let rows = job.band_rows.min(page.height - y);
                let rgb = job.source.next_band(rows)?;
                let row_bytes = page.width as usize * 3;
                if rgb.len() != row_bytes * rows as usize {
                    return Err("invalid RGB band length".into());
                }
                let mut dib = vec![0; stride * rows as usize];
                for (src, dst) in rgb
                    .chunks_exact(row_bytes)
                    .zip(dib.chunks_exact_mut(stride))
                {
                    let (pixels, _) = src.as_chunks::<3>();
                    let (output, _) = dst[..row_bytes].as_chunks_mut::<3>();
                    for (rgb, bgr) in pixels.iter().zip(output.iter_mut()) {
                        *bgr = [rgb[2], rgb[1], rgb[0]];
                    }
                }
                api.band(
                    guard.dc.as_mut().unwrap(),
                    page.width,
                    page.height,
                    y,
                    rows,
                    &dib,
                )?;
                y += rows;
            }
            api.end_page(guard.dc.as_mut().unwrap())?;
        }
        if page_count == 0 {
            return Err("no raster pages".into());
        }
        job.source.finish()?;
        api.end_doc(guard.dc.as_mut().unwrap())?;
        guard.started = false;
        Ok(id)
    })();
    match result {
        Ok(id) => SpoolAttempt::Acknowledged(SpoolJobReceipt {
            queue_name: job.queue,
            job_id: id.to_string(),
            nonce: job.nonce,
        }),
        Err(reason) => SpoolAttempt::Refused { reason },
    }
}
pub fn submit<G: Gdi>(api: Arc<G>, job: RasterJob, deadline: Duration) -> SpoolAttempt {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let _ = tx.send(run(&*api, job));
    });
    rx.recv_timeout(deadline)
        .unwrap_or_else(|e| SpoolAttempt::Unknown {
            reason: format!("worker response unavailable: {e}"),
        })
}
pub fn lookup<G: Gdi>(
    api: Arc<G>,
    queue: String,
    nonce: String,
    deadline: Duration,
) -> SpoolLookup {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let _ = tx.send(api.lookup(&queue, &nonce));
    });
    rx.recv_timeout(deadline)
        .unwrap_or_else(|e| SpoolLookup::LookupFailed(format!("worker response unavailable: {e}")))
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::{mem::size_of, ptr};
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_INSUFFICIENT_BUFFER};
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::Graphics::Printing::*;
    use windows_sys::Win32::Storage::Xps::*;
    pub struct SystemGdi;
    fn wide(s: &str) -> Result<Vec<u16>, String> {
        if s.contains('\0') {
            return Err("embedded NUL".into());
        }
        Ok(s.encode_utf16().chain(Some(0)).collect())
    }
    fn ok(value: i32, name: &str) -> Result<(), String> {
        if value > 0 {
            Ok(())
        } else {
            Err(format!("{name} failed: {value}"))
        }
    }
    impl Gdi for SystemGdi {
        type Dc = HDC;
        fn create(&self, queue: &str) -> Result<HDC, String> {
            let q = wide(queue)?;
            let driver = wide("WINSPOOL")?;
            let dc = unsafe { CreateDCW(driver.as_ptr(), q.as_ptr(), ptr::null(), ptr::null()) };
            if dc.is_null() {
                Err("CreateDCW failed".into())
            } else {
                Ok(dc)
            }
        }
        fn start_doc(
            &self,
            dc: &mut HDC,
            nonce: &str,
            output: Option<&str>,
        ) -> Result<u32, String> {
            let n = wide(nonce)?;
            let out = output.map(wide).transpose()?;
            let info = DOCINFOW {
                cbSize: size_of::<DOCINFOW>() as i32,
                lpszDocName: n.as_ptr(),
                lpszOutput: out.as_ref().map_or(ptr::null(), |v| v.as_ptr()),
                lpszDatatype: ptr::null(),
                fwType: 0,
            };
            let rc = unsafe { StartDocW(*dc, &info) };
            if rc > 0 {
                Ok(rc as u32)
            } else {
                Err(format!("StartDocW failed: {rc}"))
            }
        }
        fn start_page(&self, dc: &mut HDC) -> Result<(), String> {
            ok(unsafe { StartPage(*dc) }, "StartPage")
        }
        fn band(
            &self,
            dc: &mut HDC,
            width: u32,
            height: u32,
            y: u32,
            rows: u32,
            dib: &[u8],
        ) -> Result<(), String> {
            let (dw, dh) = unsafe {
                (
                    GetDeviceCaps(*dc, HORZRES as i32),
                    GetDeviceCaps(*dc, VERTRES as i32),
                )
            };
            if dw <= 0 || dh <= 0 {
                return Err("GetDeviceCaps failed".into());
            }
            let top = i64::from(y) * i64::from(dh) / i64::from(height);
            let bottom = i64::from(y + rows) * i64::from(dh) / i64::from(height);
            if bottom <= top {
                return Err("band maps to zero device rows".into());
            }
            let mut info = BITMAPINFO::default();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = width as i32;
            info.bmiHeader.biHeight = -(rows as i32);
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 24;
            info.bmiHeader.biCompression = BI_RGB;
            let rc = unsafe {
                StretchDIBits(
                    *dc,
                    0,
                    top as i32,
                    dw,
                    (bottom - top) as i32,
                    0,
                    0,
                    width as i32,
                    rows as i32,
                    dib.as_ptr().cast(),
                    &info,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                )
            };
            ok(rc, "StretchDIBits")
        }
        fn end_page(&self, dc: &mut HDC) -> Result<(), String> {
            ok(unsafe { EndPage(*dc) }, "EndPage")
        }
        fn end_doc(&self, dc: &mut HDC) -> Result<(), String> {
            ok(unsafe { EndDoc(*dc) }, "EndDoc")
        }
        fn abort(&self, dc: &mut HDC) {
            unsafe {
                AbortDoc(*dc);
            }
        }
        // `HDC` is an opaque GDI handle passed to `DeleteDC`, never dereferenced here.
        #[allow(clippy::not_unsafe_ptr_arg_deref)]
        fn delete(&self, dc: HDC) {
            unsafe {
                DeleteDC(dc);
            }
        }
        fn lookup(&self, queue: &str, nonce: &str) -> SpoolLookup {
            match lookup_inner(queue, nonce) {
                Ok(v) => v,
                Err(e) => SpoolLookup::LookupFailed(e),
            }
        }
    }
    fn lookup_inner(queue: &str, nonce: &str) -> Result<SpoolLookup, String> {
        if nonce.is_empty() {
            return Err("empty nonce".into());
        }
        let q = wide(queue)?;
        let mut handle = PRINTER_HANDLE::default();
        if unsafe { OpenPrinterW(q.as_ptr(), &mut handle, ptr::null()) } == 0 {
            return Err("OpenPrinterW failed".into());
        }
        struct Printer(PRINTER_HANDLE);
        impl Drop for Printer {
            fn drop(&mut self) {
                unsafe {
                    ClosePrinter(self.0);
                }
            }
        }
        let printer = Printer(handle);
        let (mut needed, mut returned) = (0, 0);
        let rc = unsafe {
            EnumJobsW(
                printer.0,
                0,
                u32::MAX,
                1,
                ptr::null_mut(),
                0,
                &mut needed,
                &mut returned,
            )
        };
        if rc != 0 && needed == 0 {
            return Ok(SpoolLookup::NotFound);
        }
        if rc == 0 && unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER {
            return Err("EnumJobsW sizing failed".into());
        }
        if needed == 0 || needed > 64 * 1024 * 1024 {
            return Err("invalid EnumJobsW buffer size".into());
        }
        let mut buf = vec![0usize; (needed as usize).div_ceil(size_of::<usize>())];
        if unsafe {
            EnumJobsW(
                printer.0,
                0,
                u32::MAX,
                1,
                buf.as_mut_ptr().cast(),
                needed,
                &mut needed,
                &mut returned,
            )
        } == 0
        {
            return Err("EnumJobsW failed".into());
        }
        let jobs = unsafe {
            std::slice::from_raw_parts(buf.as_ptr().cast::<JOB_INFO_1W>(), returned as usize)
        };
        let mut found = None;
        for job in jobs {
            if job.pDocument.is_null() {
                continue;
            }
            let mut len = 0;
            unsafe {
                while *job.pDocument.add(len) != 0 {
                    len += 1;
                }
            }
            let name =
                String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(job.pDocument, len) });
            if name == nonce && job.JobId > 0 {
                if found.is_some() {
                    return Err("ambiguous nonce".into());
                }
                found = Some(SpoolLookup::Found {
                    job_id: job.JobId.to_string(),
                    state: format!("status:0x{:x}", job.Status),
                });
            }
        }
        Ok(found.unwrap_or(SpoolLookup::NotFound))
    }
}
#[cfg(windows)]
pub use native::SystemGdi;
