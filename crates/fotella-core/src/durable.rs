//! Platform durability calls for the Phase 3 import
//! (`docs/2026-11-03-phase-3-import-journal-and-importstate-contract.md`,
//! sections 7, 13 and 14 R1/R2): file and directory sync, the platform file
//! key, mtime granularity detection, the source stat and the uncached
//! verification read behind the [`VerifyRead`] seam.
//!
//! This crate does not depend on `fotella-catalog`, so mtime granularity is
//! reported as a bool ([`is_two_second_volume`]) that the catalog maps onto
//! its `MtimeGranularity`.

use std::cell::RefCell;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use crate::{rename_no_replace_with, CancelToken, MemoryError, MemoryGovernor, MemoryKind};

/// Flush a file's data and metadata to the device: `sync_all`, then on macOS
/// also `fcntl(F_FULLFSYNC)`, because macOS `fsync` only reaches the drive's
/// cache. A filesystem that refuses `F_FULLFSYNC` (`ENOTSUP`, `EINVAL`) falls
/// back to the `sync_all` result.
pub fn flush_file(file: &File) -> io::Result<()> {
    file.sync_all()?;
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::io::AsRawFd;
        let rc = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_FULLFSYNC) };
        if rc == -1 {
            let err = io::Error::last_os_error();
            match err.raw_os_error() {
                Some(libc::ENOTSUP) | Some(libc::EINVAL) => {}
                _ => return Err(err),
            }
        }
    }
    Ok(())
}

/// Sync a directory so a create, rename or unlink inside it is durable.
///
/// Unix: open the directory read-only and `fsync` it (macOS: `F_FULLFSYNC`,
/// falling back to `fsync` when refused). Windows and other targets: the
/// platform has no directory sync, so this is a no-op that succeeds.
pub fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        let handle = File::open(dir)?;
        #[cfg(target_os = "macos")]
        {
            let rc = unsafe { libc::fcntl(handle.as_raw_fd(), libc::F_FULLFSYNC) };
            if rc != -1 {
                return Ok(());
            }
        }
        let rc = unsafe { libc::fsync(handle.as_raw_fd()) };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
    #[cfg(not(unix))]
    {
        // The platform has no directory sync; NTFS journals metadata itself.
        let _ = dir;
        Ok(())
    }
}

/// Sync the parent directory of `path`. An error if `path` has no parent.
pub fn sync_parent(path: &Path) -> io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} has no parent directory", path.display()),
        )
    })?;
    if parent.as_os_str().is_empty() {
        sync_dir(Path::new("."))
    } else {
        sync_dir(parent)
    }
}

/// The platform file key of `path` (contract section 13): 16 bytes that
/// identify the file itself, not its name. Unix: `st_dev` then `st_ino`, each
/// u64 little-endian, from the metadata of the file (symlinks followed).
/// Windows: the volume serial number (u64 LE) then the 64-bit file index
/// (u64 LE) from `GetFileInformationByHandle`. Other targets: `Unsupported`.
pub fn file_key(path: &Path) -> io::Result<[u8; 16]> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(path)?;
        let mut key = [0u8; 16];
        key[..8].copy_from_slice(&meta.dev().to_le_bytes());
        key[8..].copy_from_slice(&meta.ino().to_le_bytes());
        Ok(key)
    }
    #[cfg(windows)]
    {
        let (serial, index) = windows::volume_serial_and_index(path)?;
        let mut key = [0u8; 16];
        key[..8].copy_from_slice(&serial.to_le_bytes());
        key[8..].copy_from_slice(&index.to_le_bytes());
        Ok(key)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "file key is unsupported on this target",
        ))
    }
}

/// Whether the volume holding `path` keeps mtimes at two-second resolution
/// (contract section 7): FAT12, FAT16, FAT32 or exFAT. macOS: `statfs`
/// `f_fstypename` `msdos` or `exfat`. Linux: `statfs` `f_type`
/// `MSDOS_SUPER_MAGIC` (0x4d44) or `EXFAT_SUPER_MAGIC` (0x2011BAB0). Windows:
/// `GetVolumeInformationW` file system name `FAT`, `FAT32` or `exFAT`. A
/// filesystem that cannot be identified is fine-grained, so this returns false.
pub fn is_two_second_volume(path: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::{CStr, CString};
        use std::os::unix::ffi::OsStrExt;
        let Ok(c) = CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        let mut st: libc::statfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statfs(c.as_ptr(), &mut st) } != 0 {
            return false;
        }
        let name = unsafe { CStr::from_ptr(st.f_fstypename.as_ptr()) };
        matches!(name.to_bytes(), b"msdos" | b"exfat")
    }
    #[cfg(target_os = "linux")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let Ok(c) = CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        let mut st: libc::statfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statfs(c.as_ptr(), &mut st) } != 0 {
            return false;
        }
        #[allow(clippy::unnecessary_cast)]
        let magic = st.f_type as u64;
        magic == 0x4d44 || magic == 0x2011_BAB0
    }
    #[cfg(windows)]
    {
        match windows::fs_name(path) {
            Some(name) => matches!(name.as_str(), "FAT" | "FAT32" | "exFAT"),
            None => false,
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = path;
        false
    }
}

/// The stat of an import source (contract section 7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceStat {
    /// The path made absolute with `std::path::absolute`, not canonicalized,
    /// so symlinks are not resolved.
    pub path: PathBuf,
    /// Byte length.
    pub len: u64,
    /// Mtime, Unix seconds (negative before the epoch).
    pub mtime_secs: i64,
    /// Mtime nanosecond remainder, below 1 000 000 000.
    pub mtime_nanos: u32,
    /// Whether the source volume has two-second mtime granularity.
    pub two_second: bool,
    /// The volume or device id (`st_dev`, or the Windows volume serial).
    pub device: u64,
}

/// Stat an import source (contract section 7).
pub fn stat_source(path: &Path) -> io::Result<SourceStat> {
    let abs = std::path::absolute(path)?;
    let meta = std::fs::metadata(&abs)?;
    let modified = meta.modified()?;
    let (mtime_secs, mtime_nanos) = match modified.duration_since(UNIX_EPOCH) {
        Ok(d) => (d.as_secs() as i64, d.subsec_nanos()),
        Err(e) => {
            let d = e.duration();
            let secs = d.as_secs() as i64;
            let nanos = d.subsec_nanos();
            if nanos == 0 {
                (-secs, 0)
            } else {
                (-secs - 1, 1_000_000_000 - nanos)
            }
        }
    };
    #[cfg(unix)]
    let device = {
        use std::os::unix::fs::MetadataExt;
        meta.dev()
    };
    #[cfg(windows)]
    let device = windows::volume_serial_and_index(&abs)?.0;
    #[cfg(not(any(unix, windows)))]
    let device = 0u64;
    Ok(SourceStat {
        two_second: is_two_second_volume(&abs),
        path: abs,
        len: meta.len(),
        mtime_secs,
        mtime_nanos,
        device,
    })
}

/// The verification read seam (contract section 14, R2): the byte length and
/// BLAKE3 of a file as the device holds it.
pub trait VerifyRead: Send + Sync {
    /// Read the whole file at `path`, returning its length and BLAKE3.
    fn len_and_blake3(&self, path: &Path) -> io::Result<(u64, [u8; 32])>;
}

/// The uncached verification read (contract section 14, R2).
///
/// A read straight after a flush is answered from the page cache: the pages
/// the writer just produced are still resident and clean, so an ordinary read
/// returns them without touching the device and cannot see a device that lost
/// or altered the bytes. Each call therefore opens a fresh handle and bypasses
/// or evicts the cache before streaming the file through BLAKE3:
///
/// - macOS: `fcntl(F_NOCACHE, 1)` on the fresh descriptor (an error if
///   refused), then 1 MiB reads. The writer side pairs this with
///   `F_FULLFSYNC` in [`flush_file`].
/// - Linux: `posix_fadvise(POSIX_FADV_DONTNEED)` over the whole file on the
///   fresh descriptor before reading. The writer has already `sync_all`ed, so
///   the pages are clean and DONTNEED drops them; a non-zero result is an
///   error.
/// - Windows: open with `FILE_FLAG_NO_BUFFERING`, read into a 4096-aligned
///   buffer whose size is a multiple of 4096, and truncate the final read to
///   the file length from the metadata.
/// - Other targets: `Unsupported`.
pub struct UncachedRead;

const CHUNK: usize = 1 << 20;

impl VerifyRead for UncachedRead {
    fn len_and_blake3(&self, path: &Path) -> io::Result<(u64, [u8; 32])> {
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::io::AsRawFd;
            let file = File::open(path)?;
            let rc = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_NOCACHE, 1) };
            if rc == -1 {
                return Err(io::Error::last_os_error());
            }
            stream(file)
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::io::AsRawFd;
            let file = File::open(path)?;
            let rc =
                unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
            if rc != 0 {
                return Err(io::Error::from_raw_os_error(rc));
            }
            stream(file)
        }
        #[cfg(windows)]
        {
            windows::uncached_len_and_blake3(path)
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        {
            let _ = path;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "uncached read is unsupported on this target",
            ))
        }
    }
}

#[allow(dead_code)]
fn stream(mut file: File) -> io::Result<(u64, [u8; 32])> {
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; CHUNK];
    let mut total = 0u64;
    loop {
        let n = match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((total, *hasher.finalize().as_bytes()))
}

// The Windows branches below cannot be compiled on the development host; they
// were written against the windows-sys 0.61 Win32_Storage_FileSystem API.
#[cfg(windows)]
mod windows {
    use std::fs::File;
    use std::io::{self, Read};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;

    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, GetVolumeInformationW, GetVolumePathNameW,
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_NO_BUFFERING,
    };

    const SECTOR: usize = 4096;

    pub(super) fn volume_serial_and_index(path: &Path) -> io::Result<(u64, u64)> {
        // BACKUP_SEMANTICS lets a directory be opened too.
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let index = ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64;
        Ok((info.dwVolumeSerialNumber as u64, index))
    }

    pub(super) fn fs_name(path: &Path) -> Option<String> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut root = vec![0u16; 1024];
        if unsafe { GetVolumePathNameW(wide.as_ptr(), root.as_mut_ptr(), root.len() as u32) } == 0 {
            return None;
        }
        let mut name = vec![0u16; 64];
        let ok = unsafe {
            GetVolumeInformationW(
                root.as_ptr(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                name.as_mut_ptr(),
                name.len() as u32,
            )
        };
        if ok == 0 {
            return None;
        }
        let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        String::from_utf16(&name[..end]).ok()
    }

    pub(super) fn uncached_len_and_blake3(path: &Path) -> io::Result<(u64, [u8; 32])> {
        let mut file: File = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_NO_BUFFERING)
            .open(path)?;
        let true_len = file.metadata()?.len();
        // Over-allocate and offset so the slice starts on a 4096 boundary.
        let size = super::CHUNK; // a multiple of 4096
        let mut backing = vec![0u8; size + SECTOR];
        let offset = backing.as_ptr().align_offset(SECTOR);
        let buf = &mut backing[offset..offset + size];
        let mut hasher = blake3::Hasher::new();
        let mut total = 0u64;
        while total < true_len {
            let n = match file.read(buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            // The final unbuffered read may run past the end to a sector
            // boundary; keep only the bytes inside the true length.
            let keep = (n as u64).min(true_len - total) as usize;
            hasher.update(&buf[..keep]);
            total += keep as u64;
        }
        Ok((total, *hasher.finalize().as_bytes()))
    }
}

/// Whether `name` is an export output stage: `.fotella-output-` then 16
/// lower-case hex digits, `-`, 8 ASCII digits, and `.part`, with nothing else.
pub fn is_output_staging_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix(".fotella-output-") else {
        return false;
    };
    let Some(rest) = rest.strip_suffix(".part") else {
        return false;
    };
    let Some((job, seq)) = rest.split_once('-') else {
        return false;
    };
    job.len() == 16
        && job.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        && seq.len() == 8
        && seq.bytes().all(|b| b.is_ascii_digit())
}

// ---------------------------------------------------------------------------
// The governed file publisher (Phase 6 plan sections 3.4, 3.6 and 3.9).
//
// A publish writes a stage next to the destination, flushes it, reads it back
// from the device, hands that read to a validator, and only then moves it into
// place with a rename that cannot replace. A stage is removed on every error
// path, and a stage that a killed process leaves behind is swept by the next
// publish into the same folder.
// ---------------------------------------------------------------------------

/// Heap the publisher leases for its verification and validation scratch: one
/// read chunk plus the slack that lets the window start on a 4096 boundary.
pub const PUBLISH_SCRATCH_BYTES: u64 = CHUNK as u64 + 4096;

/// How many times a rename that hit a sharing violation is retried.
pub const RENAME_SHARING_RETRIES: u32 = 5;
const RENAME_SHARING_PAUSE: Duration = Duration::from_millis(50);
/// How many stage names a publish tries before it gives up.
const STAGE_CREATE_TRIES: u32 = 16;
const SECTOR_BYTES: usize = 4096;

/// Windows `ERROR_SHARING_VIOLATION` and `ERROR_LOCK_VIOLATION` are the only
/// codes that mean another handle briefly holds the file. Every other target
/// has no such code, so nothing is retried there.
fn is_sharing_violation(e: &io::Error) -> bool {
    #[cfg(windows)]
    {
        matches!(e.raw_os_error(), Some(32) | Some(33))
    }
    #[cfg(not(windows))]
    {
        let _ = e;
        false
    }
}

/// A rename error that says the filesystem has no exclusive rename. There is
/// no direct-write fallback, because a write at the destination is not atomic.
fn is_unsupported_rename(e: &io::Error) -> bool {
    #[cfg(unix)]
    {
        matches!(
            e.raw_os_error(),
            Some(c) if [libc::ENOTSUP, libc::EOPNOTSUPP, libc::EINVAL, libc::ENOSYS].contains(&c)
        )
    }
    #[cfg(not(unix))]
    {
        let _ = e;
        false
    }
}

/// Run `attempt` and retry it while `is_sharing` calls its error a sharing
/// violation: the first try plus at most [`RENAME_SHARING_RETRIES`] more, 50 ms
/// apart. Any other error, or the last violation, is returned as it came.
#[doc(hidden)]
pub fn retry_sharing_violation(
    mut attempt: impl FnMut() -> io::Result<()>,
    is_sharing: impl Fn(&io::Error) -> bool,
) -> io::Result<()> {
    let mut retries = 0;
    loop {
        match attempt() {
            Ok(()) => return Ok(()),
            Err(e) if retries < RENAME_SHARING_RETRIES && is_sharing(&e) => {
                retries += 1;
                std::thread::sleep(RENAME_SHARING_PAUSE);
            }
            Err(e) => return Err(e),
        }
    }
}

/// The write handle on a stage. It hashes and counts exactly the bytes the
/// file accepted, so a short write is counted short and `write_all` carries
/// the rest. The publisher compares those totals with the device read-back.
pub struct StagedWriter<'a> {
    file: File,
    hasher: blake3::Hasher,
    written: u64,
    faults: &'a dyn Faults,
}

impl StagedWriter<'_> {
    /// Bytes the file has accepted so far.
    pub fn written(&self) -> u64 {
        self.written
    }

    /// BLAKE3 of the bytes the file has accepted so far.
    pub fn blake3(&self) -> [u8; 32] {
        *self.hasher.finalize().as_bytes()
    }
}

impl Write for StagedWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let limit = match self.faults.write(buf.len()) {
            WriteFault::Pass => buf.len(),
            WriteFault::Short(n) => n.min(buf.len()),
            WriteFault::Fail(kind) => return Err(io::Error::new(kind, "injected write fault")),
        };
        let n = self.file.write(&buf[..limit])?;
        self.hasher.update(&buf[..n]);
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// A read of a stage as the device holds it (see [`UncachedRead`] for the
/// per-OS cache bypass). It reads through one scratch `Vec` that the caller
/// leased once, so the hash pass and the validator pass share one buffer.
///
/// `Seek` supports only `SeekFrom::Start(0)`, which rewinds and drops the
/// buffered bytes. On Windows that is also the only seek that keeps the
/// unbuffered read sector-aligned.
pub struct UncachedReader {
    file: File,
    scratch: Vec<u8>,
    /// Start of the 4096-aligned window inside `scratch`.
    off: usize,
    pos: usize,
    filled: usize,
    eof: bool,
    /// Unbuffered reads run to a sector boundary, so the true length trims the
    /// last one.
    #[cfg(windows)]
    true_len: u64,
    #[cfg(windows)]
    read_total: u64,
    /// An injected error returned by the first read.
    fail: Option<io::Error>,
}

impl UncachedReader {
    /// Open a fresh handle on `path` with the cache bypassed, reading into
    /// `scratch`, which must be at least [`PUBLISH_SCRATCH_BYTES`] long.
    pub fn open(path: &Path, scratch: Vec<u8>) -> io::Result<Self> {
        if scratch.len() < CHUNK + SECTOR_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "scratch is smaller than PUBLISH_SCRATCH_BYTES",
            ));
        }
        let off = scratch.as_ptr().align_offset(SECTOR_BYTES);
        if off > SECTOR_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "scratch cannot be sector aligned",
            ));
        }
        #[cfg(target_os = "macos")]
        let file = {
            use std::os::unix::io::AsRawFd;
            let file = File::open(path)?;
            if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_NOCACHE, 1) } == -1 {
                return Err(io::Error::last_os_error());
            }
            file
        };
        #[cfg(target_os = "linux")]
        let file = {
            let file = File::open(path)?;
            drop_cached_pages(&file)?;
            file
        };
        #[cfg(windows)]
        let file = {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_NO_BUFFERING)
                .open(path)?
        };
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        let file: File = {
            let _ = path;
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "uncached read is unsupported on this target",
            ));
        };
        #[cfg(windows)]
        let true_len = file.metadata()?.len();
        Ok(UncachedReader {
            file,
            scratch,
            off,
            pos: 0,
            filled: 0,
            eof: false,
            #[cfg(windows)]
            true_len,
            #[cfg(windows)]
            read_total: 0,
            fail: None,
        })
    }

    /// Give the scratch back so the next reader can reuse it.
    pub fn into_scratch(self) -> Vec<u8> {
        self.scratch
    }

    /// Refill the window from the file. `filled == 0` afterwards means end.
    fn fill(&mut self) -> io::Result<()> {
        self.pos = 0;
        self.filled = 0;
        if self.eof {
            return Ok(());
        }
        loop {
            let window = &mut self.scratch[self.off..self.off + CHUNK];
            match self.file.read(window) {
                Ok(0) => {
                    self.eof = true;
                    return Ok(());
                }
                #[allow(unused_mut)]
                Ok(mut n) => {
                    #[cfg(windows)]
                    {
                        n = (n as u64).min(self.true_len - self.read_total) as usize;
                        self.read_total += n as u64;
                        if self.read_total >= self.true_len {
                            self.eof = true;
                        }
                    }
                    self.filled = n;
                    return Ok(());
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    }

    /// Read from the current position to the end, returning the byte count and
    /// BLAKE3. It hashes straight out of the scratch, so it needs no second
    /// buffer.
    pub fn len_and_blake3(&mut self) -> io::Result<(u64, [u8; 32])> {
        if let Some(e) = self.fail.take() {
            return Err(e);
        }
        let mut hasher = blake3::Hasher::new();
        let mut total = 0u64;
        loop {
            if self.pos == self.filled {
                self.fill()?;
                if self.filled == 0 {
                    break;
                }
            }
            let bytes = &self.scratch[self.off + self.pos..self.off + self.filled];
            hasher.update(bytes);
            total += bytes.len() as u64;
            self.pos = self.filled;
        }
        Ok((total, *hasher.finalize().as_bytes()))
    }
}

#[cfg(target_os = "linux")]
fn drop_cached_pages(file: &File) -> io::Result<()> {
    use std::os::unix::io::AsRawFd;
    let rc = unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
    if rc != 0 {
        return Err(io::Error::from_raw_os_error(rc));
    }
    Ok(())
}

impl Read for UncachedReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if let Some(e) = self.fail.take() {
            return Err(e);
        }
        if out.is_empty() {
            return Ok(0);
        }
        if self.pos == self.filled {
            self.fill()?;
            if self.filled == 0 {
                return Ok(0);
            }
        }
        let n = out.len().min(self.filled - self.pos);
        let from = self.off + self.pos;
        out[..n].copy_from_slice(&self.scratch[from..from + n]);
        self.pos += n;
        Ok(n)
    }
}

impl Seek for UncachedReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        if to != SeekFrom::Start(0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "an uncached reader can only rewind to the start",
            ));
        }
        self.file.seek(SeekFrom::Start(0))?;
        #[cfg(target_os = "linux")]
        drop_cached_pages(&self.file)?;
        self.pos = 0;
        self.filled = 0;
        self.eof = false;
        #[cfg(windows)]
        {
            self.read_total = 0;
        }
        Ok(0)
    }
}

/// Whether the parent directory sync after the rename was confirmed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Durability {
    Confirmed,
    Unconfirmed(String),
}

/// What a stage sweep did. `left` holds the stages that matched the grammar
/// but were not removed, with the reason, and a directory that could not be
/// read, against the directory itself.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SweepReport {
    pub removed: Vec<PathBuf>,
    pub left: Vec<(PathBuf, String)>,
}

/// A published file. `sweep` reports the orphan stages the publish removed.
#[derive(Debug)]
pub struct Published<T> {
    pub path: PathBuf,
    pub len: u64,
    pub blake3: [u8; 32],
    pub durability: Durability,
    pub value: T,
    pub sweep: SweepReport,
}

#[derive(Debug)]
pub enum PublishError<E> {
    DestinationExists(PathBuf),
    Write(E),
    Flush(io::Error),
    /// A verification read failed, which is not the same as a mismatch.
    Verify(io::Error),
    BytesMismatch,
    Validate(String),
    Cancelled,
    Memory(MemoryError),
    NoExclusiveRename {
        path: PathBuf,
        source: io::Error,
    },
    Publish(io::Error),
    /// The stage could not be created.
    Stage(io::Error),
}

impl<E: std::fmt::Display> std::fmt::Display for PublishError<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DestinationExists(p) => write!(f, "{} already exists", p.display()),
            Self::Write(e) => write!(f, "writing the output failed: {e}"),
            Self::Flush(e) => write!(f, "flushing the output failed: {e}"),
            Self::Verify(e) => write!(f, "reading the output back failed: {e}"),
            Self::BytesMismatch => {
                write!(f, "the bytes on the device differ from the bytes written")
            }
            Self::Validate(why) => write!(f, "the output failed validation: {why}"),
            Self::Cancelled => write!(f, "the publish was cancelled"),
            Self::Memory(e) => write!(f, "no memory for the publish: {e}"),
            Self::NoExclusiveRename { path, source } => write!(
                f,
                "the filesystem holding {} has no exclusive rename: {source}",
                path.display()
            ),
            Self::Publish(e) => write!(f, "moving the output into place failed: {e}"),
            Self::Stage(e) => write!(f, "creating the stage failed: {e}"),
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for PublishError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Write(e) => Some(e),
            Self::Flush(e) | Self::Verify(e) | Self::Publish(e) | Self::Stage(e) => Some(e),
            Self::Memory(e) => Some(e),
            Self::NoExclusiveRename { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// The points at which a publish can be made to fail or die in a test. A
/// checkpoint fires after the stage it names and before the next step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PublishCheckpoint {
    Created,
    Written,
    Flushed,
    Verified,
    Validated,
    BeforeRename,
    Renamed,
}

#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PublishFault {
    Io(io::ErrorKind),
    RawOs(i32),
    /// `std::process::abort()`, a real kill.
    Crash,
}

#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteFault {
    Pass,
    Short(usize),
    Fail(io::ErrorKind),
}

/// Test hooks. They carry boxed closures, so they are neither `Clone` nor
/// `Debug`; the publisher only ever borrows them.
#[doc(hidden)]
#[allow(clippy::type_complexity)]
pub struct PublishHooks<'a> {
    pub at: Box<dyn FnMut(PublishCheckpoint, &Path) -> Option<PublishFault> + 'a>,
    pub write: Box<dyn FnMut(usize) -> WriteFault + 'a>,
    pub sharing_violation: Box<dyn Fn(&io::Error) -> bool + 'a>,
}

impl PublishHooks<'_> {
    /// Hooks that do nothing, with the real sharing-violation classifier.
    pub fn none() -> Self {
        PublishHooks {
            at: Box::new(|_, _| None),
            write: Box::new(|_| WriteFault::Pass),
            sharing_violation: Box::new(is_sharing_violation),
        }
    }
}

impl Default for PublishHooks<'_> {
    fn default() -> Self {
        Self::none()
    }
}

/// What the publisher asks of its hooks. The test hooks sit behind `RefCell`s
/// or a thread-local, and no borrow is held while the caller's writer closure
/// runs, so a nested publish inside that closure cannot trip a double borrow.
trait Faults {
    fn at(&self, cp: PublishCheckpoint, stage: &Path) -> Option<PublishFault>;
    fn write(&self, len: usize) -> WriteFault;
    fn sharing(&self, e: &io::Error) -> bool;
}

struct OwnFaults<'a>(RefCell<PublishHooks<'a>>);

impl Faults for OwnFaults<'_> {
    fn at(&self, cp: PublishCheckpoint, stage: &Path) -> Option<PublishFault> {
        let mut h = self.0.try_borrow_mut().ok()?;
        (h.at)(cp, stage)
    }
    fn write(&self, len: usize) -> WriteFault {
        match self.0.try_borrow_mut() {
            Ok(mut h) => (h.write)(len),
            Err(_) => WriteFault::Pass,
        }
    }
    fn sharing(&self, e: &io::Error) -> bool {
        match self.0.try_borrow() {
            Ok(h) => (h.sharing_violation)(e),
            Err(_) => is_sharing_violation(e),
        }
    }
}

thread_local! {
    static FAULTS: RefCell<Option<PublishHooks<'static>>> = const { RefCell::new(None) };
}

/// The thread-local hooks, read through a short borrow per call.
struct TlsFaults;

impl Faults for TlsFaults {
    fn at(&self, cp: PublishCheckpoint, stage: &Path) -> Option<PublishFault> {
        FAULTS.with(|c| {
            let mut g = c.try_borrow_mut().ok()?;
            let h = g.as_mut()?;
            (h.at)(cp, stage)
        })
    }
    fn write(&self, len: usize) -> WriteFault {
        FAULTS.with(|c| match c.try_borrow_mut() {
            Ok(mut g) => g.as_mut().map_or(WriteFault::Pass, |h| (h.write)(len)),
            Err(_) => WriteFault::Pass,
        })
    }
    fn sharing(&self, e: &io::Error) -> bool {
        FAULTS.with(|c| match c.try_borrow() {
            Ok(g) => match g.as_ref() {
                Some(h) => (h.sharing_violation)(e),
                None => is_sharing_violation(e),
            },
            Err(_) => is_sharing_violation(e),
        })
    }
}

/// Install `hooks` for the length of `f` on this thread. Every
/// [`publish_new_verified`] inside `f` consults them; [`publish_new_verified_with`]
/// ignores them. The previous hooks come back when `f` returns or unwinds.
#[doc(hidden)]
pub fn with_publish_faults<R>(hooks: PublishHooks<'_>, f: impl FnOnce() -> R) -> R {
    // SAFETY: the thread-local needs 'static, but the hooks live only until
    // this function returns. `Restore` takes them out of the thread-local
    // before then, on return and on unwind alike, and nothing else can copy
    // them out, so no borrow outlives the data it points at.
    let hooks: PublishHooks<'static> = unsafe { std::mem::transmute(hooks) };
    struct Restore(Option<PublishHooks<'static>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let previous = self.0.take();
            let ours = FAULTS.with(|c| c.replace(previous));
            drop(ours);
        }
    }
    let previous = FAULTS.with(|c| c.replace(Some(hooks)));
    let _restore = Restore(previous);
    f()
}

/// Fire a checkpoint. A fault comes back as the error the next step returns
/// in its place; `Crash` never returns.
fn fire(faults: &dyn Faults, cp: PublishCheckpoint, stage: &Path) -> Option<io::Error> {
    match faults.at(cp, stage)? {
        PublishFault::Crash => std::process::abort(),
        PublishFault::Io(kind) => {
            Some(io::Error::new(kind, format!("injected fault after {cp:?}")))
        }
        PublishFault::RawOs(code) => Some(io::Error::from_raw_os_error(code)),
    }
}

/// Removes the stage on drop unless the rename has moved it.
struct StageGuard {
    path: PathBuf,
    armed: bool,
}

impl Drop for StageGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

static STAGE_SEQ: AtomicU64 = AtomicU64::new(0);

fn next_seq() -> u64 {
    STAGE_SEQ.fetch_add(1, Ordering::Relaxed) % 100_000_000
}

/// The same 16 bytes [`file_key`] makes, read from an open handle.
#[cfg(unix)]
fn handle_key(file: &File) -> io::Result<[u8; 16]> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata()?;
    let mut key = [0u8; 16];
    key[..8].copy_from_slice(&meta.dev().to_le_bytes());
    key[8..].copy_from_slice(&meta.ino().to_le_bytes());
    Ok(key)
}

/// A filesystem that cannot lock at all (some network mounts).
#[cfg(unix)]
fn lock_unsupported(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::Unsupported
        || matches!(
            e.raw_os_error(),
            Some(c) if [libc::ENOTSUP, libc::EOPNOTSUPP, libc::ENOLCK, libc::ENOSYS, libc::EINVAL]
                .contains(&c)
        )
}

/// Create the stage and take its liveness. Unix: an exclusive `flock` held
/// until the handle closes, then a check that the name still points at this
/// handle, because a sweep that locked the file in the gap after the create
/// may have unlinked it. Windows: the share mode leaves out delete, so a sweep
/// cannot remove the file while this handle is open. Either way a lost race
/// moves on to the next sequence number.
fn create_stage(parent: &Path, job: u64) -> io::Result<(File, PathBuf)> {
    for _ in 0..STAGE_CREATE_TRIES {
        let path = parent.join(format!(".fotella-output-{job:016x}-{:08}.part", next_seq()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
            options.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
        }
        let file = match options.open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        #[cfg(unix)]
        {
            use std::fs::TryLockError;
            match file.try_lock() {
                Ok(()) => match (handle_key(&file), file_key(&path)) {
                    (Ok(ours), Ok(named)) if ours == named => {}
                    _ => continue,
                },
                Err(TryLockError::WouldBlock) => continue,
                Err(TryLockError::Error(e)) if lock_unsupported(&e) => {}
                Err(TryLockError::Error(e)) => {
                    drop(file);
                    let _ = std::fs::remove_file(&path);
                    return Err(e);
                }
            }
        }
        return Ok((file, path));
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free stage name after repeated tries",
    ))
}

/// Remove the stages in `dir` that match the output-stage grammar and are not
/// live. A name that does not match is never opened. A stage held by a running
/// publish is skipped without a word. Anything else that cannot be removed, a
/// directory that matches the grammar included, is reported in `left`.
pub fn sweep_output_stages(dir: &Path) -> SweepReport {
    let mut report = SweepReport::default();
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) => {
            report.left.push((dir.to_path_buf(), e.to_string()));
            return report;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                report.left.push((dir.to_path_buf(), e.to_string()));
                continue;
            }
        };
        let name = entry.file_name();
        if !name.to_str().is_some_and(is_output_staging_name) {
            continue;
        }
        let path = entry.path();
        match entry.file_type() {
            Ok(t) if t.is_file() => {}
            Ok(_) => {
                report.left.push((path, "not a regular file".to_string()));
                continue;
            }
            Err(e) => {
                report.left.push((path, e.to_string()));
                continue;
            }
        }
        #[cfg(unix)]
        {
            use std::fs::TryLockError;
            let file = match File::open(&path) {
                Ok(f) => f,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => {
                    report.left.push((path, e.to_string()));
                    continue;
                }
            };
            match file.try_lock() {
                Ok(()) => {}
                Err(TryLockError::WouldBlock) => continue,
                Err(TryLockError::Error(e)) => {
                    report.left.push((path, e.to_string()));
                    continue;
                }
            }
            match std::fs::remove_file(&path) {
                Ok(()) => report.removed.push(path),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => report.left.push((path, e.to_string())),
            }
        }
        #[cfg(not(unix))]
        {
            match std::fs::remove_file(&path) {
                Ok(()) => report.removed.push(path),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                // A live publish holds its stage open without delete sharing.
                Err(e) if is_sharing_violation(&e) => {}
                Err(e) => report.left.push((path, e.to_string())),
            }
        }
    }
    report.removed.sort();
    report.left.sort();
    report
}

fn classify_rename_error<E>(e: io::Error, dest: &Path) -> PublishError<E> {
    if e.kind() == io::ErrorKind::AlreadyExists {
        PublishError::DestinationExists(dest.to_path_buf())
    } else if is_unsupported_rename(&e) {
        PublishError::NoExclusiveRename {
            path: dest.to_path_buf(),
            source: e,
        }
    } else {
        PublishError::Publish(e)
    }
}

/// Publish a new file at `dest`, or leave nothing.
///
/// The writer fills a stage next to `dest`; the bytes are flushed, read back
/// from the device and compared with what was written; `validator` reads the
/// device copy; and the stage is renamed to `dest` without replacing anything.
/// `job` names the stage so a folder shared by two jobs keeps them apart. The
/// scratch for the two reads is leased from `governor`.
pub fn publish_new_verified<T, E>(
    dest: &Path,
    job: u64,
    governor: &MemoryGovernor,
    cancel: &CancelToken,
    writer: impl FnOnce(&mut StagedWriter) -> Result<T, E>,
    validator: impl FnOnce(&mut UncachedReader) -> Result<(), String>,
) -> Result<Published<T>, PublishError<E>> {
    publish_inner(dest, job, governor, cancel, writer, validator, &TlsFaults)
}

/// [`publish_new_verified`] with explicit hooks. It does not read the
/// thread-local installed by [`with_publish_faults`].
#[doc(hidden)]
pub fn publish_new_verified_with<T, E>(
    dest: &Path,
    job: u64,
    governor: &MemoryGovernor,
    cancel: &CancelToken,
    writer: impl FnOnce(&mut StagedWriter) -> Result<T, E>,
    validator: impl FnOnce(&mut UncachedReader) -> Result<(), String>,
    hooks: PublishHooks<'_>,
) -> Result<Published<T>, PublishError<E>> {
    let faults = OwnFaults(RefCell::new(hooks));
    publish_inner(dest, job, governor, cancel, writer, validator, &faults)
}

fn publish_inner<T, E>(
    dest: &Path,
    job: u64,
    governor: &MemoryGovernor,
    cancel: &CancelToken,
    writer: impl FnOnce(&mut StagedWriter) -> Result<T, E>,
    validator: impl FnOnce(&mut UncachedReader) -> Result<(), String>,
    faults: &dyn Faults,
) -> Result<Published<T>, PublishError<E>> {
    use PublishCheckpoint as Cp;

    // Reserve.
    match std::fs::symlink_metadata(dest) {
        Ok(_) => return Err(PublishError::DestinationExists(dest.to_path_buf())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(PublishError::Publish(e)),
    }
    if cancel.is_cancelled() {
        return Err(PublishError::Cancelled);
    }
    let _lease = governor
        .try_acquire(MemoryKind::CpuScratch, PUBLISH_SCRATCH_BYTES)
        .map_err(PublishError::Memory)?;
    let parent = match dest.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let sweep = sweep_output_stages(&parent);
    let (file, stage) = create_stage(&parent, job).map_err(PublishError::Stage)?;
    // Declared before the writer so the handle closes before the removal
    // (Windows cannot delete an open file).
    let mut guard = StageGuard {
        path: stage.clone(),
        armed: true,
    };
    let mut sw = StagedWriter {
        file,
        hasher: blake3::Hasher::new(),
        written: 0,
        faults,
    };
    if let Some(e) = fire(faults, Cp::Created, &stage) {
        return Err(PublishError::Stage(e));
    }

    // Write.
    let value = writer(&mut sw).map_err(PublishError::Write)?;
    if let Some(e) = fire(faults, Cp::Written, &stage) {
        return Err(PublishError::Flush(e));
    }
    sw.flush().map_err(PublishError::Flush)?;
    flush_file(&sw.file).map_err(PublishError::Flush)?;
    if let Some(e) = fire(faults, Cp::Flushed, &stage) {
        return Err(PublishError::Verify(e));
    }

    // Verify from the device.
    let scratch = vec![0u8; PUBLISH_SCRATCH_BYTES as usize];
    let mut reader = UncachedReader::open(&stage, scratch).map_err(PublishError::Verify)?;
    let (len, hash) = reader.len_and_blake3().map_err(PublishError::Verify)?;
    if len != sw.written() || hash != sw.blake3() {
        return Err(PublishError::BytesMismatch);
    }
    let scratch = reader.into_scratch();

    // Validate on a fresh read of the device copy.
    let injected = fire(faults, Cp::Verified, &stage);
    let mut reader = UncachedReader::open(&stage, scratch).map_err(PublishError::Verify)?;
    reader.fail = injected;
    validator(&mut reader).map_err(PublishError::Validate)?;
    drop(reader);
    if let Some(e) = fire(faults, Cp::Validated, &stage) {
        return Err(PublishError::Publish(e));
    }
    if cancel.is_cancelled() {
        return Err(PublishError::Cancelled);
    }

    // Windows must close the handle before the move; Unix keeps its lock
    // through the rename.
    #[cfg(windows)]
    drop(sw);
    let moved = retry_sharing_violation(
        || {
            rename_no_replace_with(&stage, dest, || {
                match fire(faults, Cp::BeforeRename, &stage) {
                    Some(e) => Err(e),
                    None => Ok(()),
                }
            })
        },
        |e| faults.sharing(e),
    );
    if let Err(e) = moved {
        return Err(classify_rename_error(e, dest));
    }
    guard.armed = false;

    let durability = match fire(faults, Cp::Renamed, &stage) {
        Some(e) => Durability::Unconfirmed(e.to_string()),
        None => match sync_parent(dest) {
            Ok(()) => Durability::Confirmed,
            Err(e) => Durability::Unconfirmed(e.to_string()),
        },
    };
    Ok(Published {
        path: dest.to_path_buf(),
        len,
        blake3: hash,
        durability,
        value,
        sweep,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_staging_name_grammar() {
        let ok = [
            ".fotella-output-0123456789abcdef-00000001.part",
            ".fotella-output-ffffffffffffffff-99999999.part",
        ];
        let bad = [
            ".fotella-output-0123456789ABCDEF-00000001.part",
            ".fotella-output-0123456789abcde-00000001.part",
            ".fotella-output-0123456789abcdef0-00000001.part",
            ".fotella-output-0123456789abcdef-0000001.part",
            ".fotella-output-0123456789abcdef-000000001.part",
            ".fotella-output-0123456789abcdef-00000001.tmp",
            "fotella-output-0123456789abcdef-00000001.part",
            ".fotella-output-0123456789abcdef-00000001.part.bak",
            ".fotella-output-0123456789abcdef-0000000a.part",
            ".fotella-output-garbage.part",
            "",
        ];
        for n in ok {
            assert!(is_output_staging_name(n), "{n}");
        }
        for n in bad {
            assert!(!is_output_staging_name(n), "{n}");
        }
    }

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn scratch(name: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("fotella-durable-{}-{name}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn durable_flush_and_sync_dir_succeed() {
        let dir = scratch("flush");
        let path = dir.join("a.bin");
        let mut f = File::create(&path).unwrap();
        f.write_all(b"hello").unwrap();
        flush_file(&f).unwrap();
        sync_dir(&dir).unwrap();
        sync_parent(&path).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn durable_file_key_stable_and_distinct() {
        let dir = scratch("key");
        let a = dir.join("a");
        let b = dir.join("b");
        std::fs::write(&a, b"aaaa").unwrap();
        std::fs::write(&b, b"bbbb").unwrap();
        let ka = file_key(&a).unwrap();
        assert_eq!(ka, file_key(&a).unwrap());
        assert_ne!(ka, file_key(&b).unwrap());
        let mut f = std::fs::OpenOptions::new().write(true).open(&a).unwrap();
        f.seek(SeekFrom::Start(1)).unwrap();
        f.write_all(b"X").unwrap();
        drop(f);
        assert_eq!(ka, file_key(&a).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn durable_uncached_read_matches_and_sees_mutation() {
        let dir = scratch("uncached");
        let path = dir.join("c.bin");
        let bytes: Vec<u8> = (0..(3 * CHUNK + 123)).map(|i| (i % 251) as u8).collect();
        let f = {
            let mut f = File::create(&path).unwrap();
            f.write_all(&bytes).unwrap();
            f
        };
        flush_file(&f).unwrap();
        drop(f);
        let (len, hash) = UncachedRead.len_and_blake3(&path).unwrap();
        assert_eq!(len, bytes.len() as u64);
        assert_eq!(hash, *blake3::hash(&bytes).as_bytes());

        let mut f = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        f.seek(SeekFrom::Start(42)).unwrap();
        f.write_all(&[bytes[42] ^ 0xff]).unwrap();
        flush_file(&f).unwrap();
        drop(f);
        let mut mutated = bytes.clone();
        mutated[42] ^= 0xff;
        let (len2, hash2) = UncachedRead.len_and_blake3(&path).unwrap();
        assert_eq!(len2, bytes.len() as u64);
        assert_ne!(hash2, hash);
        assert_eq!(hash2, *blake3::hash(&mutated).as_bytes());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn durable_stat_source_reports_absolute_path() {
        let dir = scratch("stat");
        let path = dir.join("s.jpg");
        std::fs::write(&path, b"12345").unwrap();
        let st = stat_source(&path).unwrap();
        assert!(st.path.is_absolute());
        assert_eq!(st.len, 5);
        assert!(st.mtime_nanos < 1_000_000_000);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
