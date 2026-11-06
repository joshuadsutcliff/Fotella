//! Platform durability calls for the Phase 3 import
//! (`docs/2026-11-03-phase-3-import-journal-and-importstate-contract.md`,
//! sections 7, 13 and 14 R1/R2): file and directory sync, the platform file
//! key, mtime granularity detection, the source stat and the uncached
//! verification read behind the [`VerifyRead`] seam.
//!
//! This crate does not depend on `fotella-catalog`, so mtime granularity is
//! reported as a bool ([`is_two_second_volume`]) that the catalog maps onto
//! its `MtimeGranularity`.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Seek, SeekFrom, Write};
    use std::sync::atomic::{AtomicU64, Ordering};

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
