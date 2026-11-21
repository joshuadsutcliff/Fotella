//! The device interface: mounted-volume DCIM discovery and the explicit
//! unsupported result for a direct camera connection (Phase 3 contract section
//! 18).
//!
//! The supported 1.0 camera path is a mounted volume. A direct PTP or MTP device
//! is not an error: [`DeviceInterface::discover`] returns
//! [`Discovery::Unsupported`] through code with no platform condition, so the
//! result is the same on every target. Everything the operating system answers
//! sits behind [`VolumeSource`], the same shape as `fotella_core`'s `VerifyRead`,
//! so a test needs no real mount.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

use notify::{RecommendedWatcher, RecursiveMode, Watcher};

/// The camera folder at the top of a mounted volume, matched case-insensitively
/// (contract section 18).
pub const DCIM_DIR_NAME: &str = "DCIM";

/// The longest a mount or unmount waits to be noticed (contract section 18). A
/// floor under the OS wake-up, and the only source where there is no wake-up.
pub const MOUNT_POLL_INTERVAL: Duration = Duration::from_secs(2);

/// A direct camera protocol. Neither is supported in 1.0 (contract section 18).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DirectProtocol {
    /// Picture Transfer Protocol.
    Ptp,
    /// Media Transfer Protocol.
    Mtp,
}

/// A camera or phone reached over a direct protocol.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DirectDevice {
    /// The protocol it speaks.
    pub protocol: DirectProtocol,
    /// The name it reports, for display.
    pub name: String,
}

/// One thing a camera can be attached as (contract section 18).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Device {
    /// A mounted volume, the supported path.
    MountedVolume {
        /// Where it is mounted.
        path: PathBuf,
    },
    /// A direct connection, which has no filesystem to read.
    Direct(DirectDevice),
}

/// What [`DeviceInterface::discover`] found (contract section 18).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Discovery {
    /// A mounted volume with a camera folder.
    Dcim {
        /// The volume.
        volume: PathBuf,
        /// The `DCIM` directory, as the volume spells it.
        dcim: PathBuf,
        /// Its immediate non-hidden subdirectories, sorted. DCF names are not
        /// parsed, so a phone's `Camera` folder is found as `100CANON` is.
        folders: Vec<PathBuf>,
    },
    /// A mounted volume with no camera folder.
    NoDcim {
        /// The volume.
        volume: PathBuf,
    },
    /// A direct device. An answer, not a failure: 1.0 cannot read it.
    Unsupported {
        /// The device.
        device: DirectDevice,
    },
}

/// A real failure to read a device. A direct device is never one of these.
#[derive(Debug, thiserror::Error)]
pub enum DeviceError {
    /// The operating system's list of devices could not be read.
    #[error("cannot list devices: {source}")]
    List {
        /// The underlying error.
        source: io::Error,
    },
    /// The volume is not there, or is not a directory.
    #[error("volume unavailable: {}", path.display())]
    VolumeUnavailable {
        /// The volume.
        path: PathBuf,
    },
    /// A directory on the volume could not be read.
    #[error("cannot read {}: {source}", path.display())]
    Read {
        /// The directory.
        path: PathBuf,
        /// The underlying error.
        source: io::Error,
    },
}

/// A device appearing or going away (contract section 18).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceEvent {
    /// It appeared. Everything present when the monitor starts arrives as this.
    Attached(Device),
    /// It went away.
    Detached(Device),
}

/// The seam over what the operating system reports (contract section 18).
pub trait VolumeSource: Send + Sync {
    /// The removable-volume mount points present now.
    fn mounted_volumes(&self) -> io::Result<Vec<PathBuf>>;

    /// The direct cameras present now.
    fn direct_devices(&self) -> io::Result<Vec<DirectDevice>>;

    /// Optional local or GVFS/PTP/MTP staging mount path for a direct USB
    /// camera or phone (`DirectDevice`). Returns `None` when the direct device
    /// has no active staging mount.
    fn direct_staging_root(&self, _device: &DirectDevice) -> Option<PathBuf> {
        None
    }

    /// Directories whose entries change when a volume is mounted. A change wakes
    /// the monitor early; the list above stays the truth.
    fn mount_parents(&self) -> Vec<PathBuf> {
        Vec::new()
    }
}

/// The real [`VolumeSource`]: `/Volumes` on macOS, `/proc/self/mountinfo` under
/// `/media`, `/run/media` and `/mnt` on Linux, drive letters `D:` to `Z:` on
/// Windows, plus attached USB PTP/MTP cameras and phones.
#[derive(Debug, Clone, Copy, Default)]
pub struct OsVolumes;

impl VolumeSource for OsVolumes {
    fn mounted_volumes(&self) -> io::Result<Vec<PathBuf>> {
        os_mounted_volumes()
    }

    fn direct_devices(&self) -> io::Result<Vec<DirectDevice>> {
        os_direct_devices()
    }

    fn direct_staging_root(&self, device: &DirectDevice) -> Option<PathBuf> {
        os_direct_staging_root(device)
    }

    fn mount_parents(&self) -> Vec<PathBuf> {
        os_mount_parents()
    }
}

#[cfg(target_os = "macos")]
fn os_mounted_volumes() -> io::Result<Vec<PathBuf>> {
    let mut volumes = Vec::new();
    for entry in fs::read_dir("/Volumes")? {
        let entry = entry?;
        // The boot volume is a symlink to `/` here.
        if entry.file_type()?.is_dir() {
            volumes.push(entry.path());
        }
    }
    volumes.sort();
    Ok(volumes)
}

#[cfg(target_os = "macos")]
fn os_mount_parents() -> Vec<PathBuf> {
    vec![PathBuf::from("/Volumes")]
}

#[cfg(target_os = "linux")]
fn os_mounted_volumes() -> io::Result<Vec<PathBuf>> {
    let table = fs::read_to_string("/proc/self/mountinfo")?;
    let mut volumes: Vec<PathBuf> = table
        .lines()
        .filter_map(|line| line.split(' ').nth(4))
        .map(unescape_mountinfo)
        .filter(|path| {
            ["/media", "/run/media", "/mnt"]
                .iter()
                .any(|top| path.starts_with(top) && path != Path::new(top))
        })
        .collect();
    volumes.sort();
    volumes.dedup();
    Ok(volumes)
}

/// Undo the octal escapes mountinfo uses for space, tab, newline and backslash.
#[cfg(target_os = "linux")]
fn unescape_mountinfo(field: &str) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let octal = (bytes[i] == b'\\')
            .then(|| bytes.get(i + 1..i + 4))
            .flatten()
            .and_then(|d| std::str::from_utf8(d).ok())
            .and_then(|d| u8::from_str_radix(d, 8).ok());
        if let Some(byte) = octal {
            out.push(byte);
            i += 4;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    PathBuf::from(std::ffi::OsString::from_vec(out))
}

#[cfg(target_os = "linux")]
fn os_mount_parents() -> Vec<PathBuf> {
    let mut parents = vec![PathBuf::from("/mnt"), PathBuf::from("/media")];
    if let Some(user) = std::env::var_os("USER") {
        parents.push(Path::new("/media").join(&user));
        parents.push(Path::new("/run/media").join(&user));
    }
    parents
}

#[cfg(windows)]
fn os_mounted_volumes() -> io::Result<Vec<PathBuf>> {
    Ok((b'D'..=b'Z')
        .map(|letter| PathBuf::from(format!("{}:\\", letter as char)))
        .filter(|drive| fs::metadata(drive).is_ok())
        .collect())
}

#[cfg(windows)]
fn os_mount_parents() -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn os_mounted_volumes() -> io::Result<Vec<PathBuf>> {
    Ok(Vec::new())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn os_mount_parents() -> Vec<PathBuf> {
    Vec::new()
}

/// Enumerate attached USB PTP/MTP cameras and phones from OS-exposed GVFS / PTP / MTP
/// runtime directories (or `FOTELLA_PTP_MTP_ROOT` when configured).
fn os_direct_devices() -> io::Result<Vec<DirectDevice>> {
    let mut out = Vec::new();
    for (device, _) in discover_os_ptp_mtp_mounts() {
        out.push(device);
    }
    Ok(out)
}

fn os_direct_staging_root(target: &DirectDevice) -> Option<PathBuf> {
    discover_os_ptp_mtp_mounts()
        .into_iter()
        .find(|(dev, _)| dev == target)
        .map(|(_, path)| path)
}

fn discover_os_ptp_mtp_mounts() -> Vec<(DirectDevice, PathBuf)> {
    let mut found = Vec::new();
    if let Some(env_root) = std::env::var_os("FOTELLA_PTP_MTP_ROOT").map(PathBuf::from) {
        collect_ptp_mtp_dirs(&env_root, &mut found);
    }
    #[cfg(target_os = "linux")]
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) {
        collect_ptp_mtp_dirs(&runtime.join("gvfs"), &mut found);
    }
    found
}

fn collect_ptp_mtp_dirs(parent: &Path, out: &mut Vec<(DirectDevice, PathBuf)>) {
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    for dir in dirs {
        let Some(raw_name) = dir.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = raw_name.to_ascii_lowercase();
        let protocol = if lower.starts_with("mtp") || lower.contains("android") {
            DirectProtocol::Mtp
        } else if lower.starts_with("gphoto2")
            || lower.starts_with("ptp")
            || lower.contains("iphone")
            || lower.contains("camera")
        {
            DirectProtocol::Ptp
        } else {
            continue;
        };
        let label = raw_name
            .strip_prefix("mtp:host=")
            .or_else(|| raw_name.strip_prefix("gphoto2:host="))
            .or_else(|| raw_name.strip_prefix("ptp:"))
            .unwrap_or(raw_name)
            .to_owned();
        out.push((
            DirectDevice {
                protocol,
                name: label,
            },
            dir,
        ));
    }
}

/// The one device interface (contract section 18).
#[derive(Clone)]
pub struct DeviceInterface {
    source: Arc<dyn VolumeSource>,
}

impl std::fmt::Debug for DeviceInterface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DeviceInterface")
    }
}

impl Default for DeviceInterface {
    fn default() -> Self {
        DeviceInterface::new()
    }
}

impl DeviceInterface {
    /// The interface over the operating system.
    pub fn new() -> Self {
        DeviceInterface::with_source(Arc::new(OsVolumes))
    }

    /// The interface over another source.
    pub fn with_source(source: Arc<dyn VolumeSource>) -> Self {
        DeviceInterface { source }
    }

    /// Everything attached now, mounted volumes first.
    pub fn devices(&self) -> Result<Vec<Device>, DeviceError> {
        list_devices(self.source.as_ref())
    }

    /// What this device offers. A direct device is discovered through its
    /// PTP/MTP staging root when available, falling back cleanly to
    /// `Ok(Discovery::Unsupported)` when no staging mount is active.
    pub fn discover(&self, device: &Device) -> Result<Discovery, DeviceError> {
        match device {
            Device::Direct(device) => {
                if let Some(root) = self.source.direct_staging_root(device) {
                    if let Ok(d @ Discovery::Dcim { .. }) = discover_dcim(&root) {
                        return Ok(d);
                    }
                }
                Ok(Discovery::Unsupported {
                    device: device.clone(),
                })
            }
            Device::MountedVolume { path } => discover_dcim(path),
        }
    }

    /// Start watching for devices coming and going, on its own thread.
    pub fn monitor(&self) -> DeviceMonitor {
        self.monitor_every(MOUNT_POLL_INTERVAL)
    }

    /// [`DeviceInterface::monitor`] at another interval. Test seam only.
    #[doc(hidden)]
    pub fn monitor_every(&self, interval: Duration) -> DeviceMonitor {
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (wake_tx, wake_rx) = mpsc::channel();
        {
            let source = Arc::clone(&self.source);
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || run_wake(source, wake_tx, interval, &stop));
        }
        let source = Arc::clone(&self.source);
        let flag = Arc::clone(&stop);
        std::thread::spawn(move || run_monitor(source.as_ref(), &wake_rx, interval, &flag, &tx));
        DeviceMonitor { events: rx, stop }
    }
}

/// A running device monitor. Dropping it stops it, without waiting for it.
#[derive(Debug)]
pub struct DeviceMonitor {
    events: Receiver<DeviceEvent>,
    stop: Arc<AtomicBool>,
}

impl DeviceMonitor {
    /// The next undelivered event. Never blocks.
    pub fn try_event(&self) -> Option<DeviceEvent> {
        self.events.try_recv().ok()
    }

    /// The next event, waiting up to `timeout`.
    pub fn recv_timeout(&self, timeout: Duration) -> Option<DeviceEvent> {
        self.events.recv_timeout(timeout).ok()
    }
}

impl Drop for DeviceMonitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn list_devices(source: &dyn VolumeSource) -> Result<Vec<Device>, DeviceError> {
    let mut devices: Vec<Device> = source
        .mounted_volumes()
        .map_err(|source| DeviceError::List { source })?
        .into_iter()
        .map(|path| Device::MountedVolume { path })
        .collect();
    devices.extend(
        source
            .direct_devices()
            .map_err(|source| DeviceError::List { source })?
            .into_iter()
            .map(Device::Direct),
    );
    Ok(devices)
}

fn discover_dcim(volume: &Path) -> Result<Discovery, DeviceError> {
    if !volume.is_dir() {
        return Err(DeviceError::VolumeUnavailable {
            path: volume.to_path_buf(),
        });
    }
    let Some(dcim) = subdirectories(volume)?.into_iter().find(|dir| {
        dir.file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(DCIM_DIR_NAME))
    }) else {
        return Ok(Discovery::NoDcim {
            volume: volume.to_path_buf(),
        });
    };
    let folders = subdirectories(&dcim)?
        .into_iter()
        .filter(|dir| {
            !dir.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with('.'))
        })
        .collect();
    Ok(Discovery::Dcim {
        volume: volume.to_path_buf(),
        dcim,
        folders,
    })
}

/// The real directories directly under `dir`, sorted. A symlink is not followed,
/// as a scan does not follow one.
fn subdirectories(dir: &Path) -> Result<Vec<PathBuf>, DeviceError> {
    let read_error = |source| DeviceError::Read {
        path: dir.to_path_buf(),
        source,
    };
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).map_err(read_error)? {
        let entry = entry.map_err(read_error)?;
        if entry.file_type().map_err(read_error)?.is_dir() {
            found.push(entry.path());
        }
    }
    found.sort();
    Ok(found)
}

/// Hold the OS wake-up for as long as the monitor runs. On its own thread because
/// starting a watcher can take many seconds (contract section 9.1), and the first
/// listing must not wait for it. A watcher that cannot start leaves the interval.
fn run_wake(
    source: Arc<dyn VolumeSource>,
    wake: mpsc::Sender<()>,
    interval: Duration,
    stop: &AtomicBool,
) {
    let parents = source.mount_parents();
    if parents.is_empty() {
        return;
    }
    let notify_wake = wake.clone();
    let _watcher = RecommendedWatcher::new(
        move |_| {
            let _ = notify_wake.send(());
        },
        notify::Config::default(),
    )
    .ok()
    .map(|mut watcher| {
        for parent in parents {
            let _ = watcher.watch(&parent, RecursiveMode::NonRecursive);
        }
        watcher
    });
    while !stop.load(Ordering::SeqCst) {
        std::thread::sleep(interval);
    }
}

fn run_monitor(
    source: &dyn VolumeSource,
    wake: &Receiver<()>,
    interval: Duration,
    stop: &AtomicBool,
    events: &mpsc::Sender<DeviceEvent>,
) {
    let mut known = BTreeSet::new();
    while !stop.load(Ordering::SeqCst) {
        // A failed read reports nothing, rather than every device detached.
        if let Ok(devices) = list_devices(source) {
            let now: BTreeSet<Device> = devices.into_iter().collect();
            let gone = known.difference(&now).cloned().map(DeviceEvent::Detached);
            let new = now.difference(&known).cloned().map(DeviceEvent::Attached);
            for event in gone.chain(new) {
                if events.send(event).is_err() {
                    return;
                }
            }
            known = now;
        }
        match wake.recv_timeout(interval) {
            Ok(()) => while wake.try_recv().is_ok() {},
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => std::thread::sleep(interval),
        }
    }
}
