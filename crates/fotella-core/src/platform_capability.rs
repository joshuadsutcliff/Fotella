//! Typed platform-capability probes: what this host can do for Fotella, and
//! why not when it cannot.
//!
//! Every probe returns a [`CapabilityReport`] naming the [`Capability`], the
//! OS it ran on and a [`CapabilityStatus`]. A probe never panics and never
//! silently defaults: every failure path is an [`Unavailable`] carrying a
//! typed [`UnavailableReason`] and a non-empty detail. Probes report
//! reachability; none of them performs the action it probes (nothing is
//! trashed, opened, revealed or printed).
//!
//! Shape decision: one `Unavailable` state carrying a typed reason, chosen
//! over separate top-level variants, because consumers that only branch
//! available/unavailable get a two-arm exhaustive match, CI classifies
//! mechanically via [`UnavailableReason::ci_class`], and adding a reason
//! never forces edits to the available-path code in the UI lane. No public
//! enum here is `#[non_exhaustive]`, so the UI lane matches exhaustively.
//! Payloads carry only owned data, never `io::Error` or OS handles, so a
//! report can be cloned, compared and sent across threads.
//!
//! Ownership by lane: fotella-core has no wgpu, so [`probe_gpu_adapter`]
//! reports `NotProbed` and the live adapter query belongs in fotella-gpu,
//! which feeds identity through [`gpu_report_from_identity`]. Display ICC
//! and bounds are probed in fotella-image; core only defines their payloads.
//! The per-process RSS reader lives in fotella-image's isolated RAW worker
//! (`raw/isolated.rs`), whose hard ceiling is the worker's
//! [`crate::MemoryGovernor`] decode lease plus a sampler overshoot; core
//! defines [`RssCeiling`] and [`rss_report`] only.
//! [claude-code 2026-10-31]

use std::io::ErrorKind;
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;

use crate::performance::BackendSelection;

/// One capability Fotella probes for on the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Capability {
    DisplayIcc,
    DisplayBounds,
    Trash,
    Open,
    Reveal,
    GpuAdapter,
    PrintSpool,
    WorkerRss,
    ThumbnailCache,
    FreeDisk,
}

impl Capability {
    /// Every capability, in declaration order.
    pub const ALL: [Capability; 10] = [
        Capability::DisplayIcc,
        Capability::DisplayBounds,
        Capability::Trash,
        Capability::Open,
        Capability::Reveal,
        Capability::GpuAdapter,
        Capability::PrintSpool,
        Capability::WorkerRss,
        Capability::ThumbnailCache,
        Capability::FreeDisk,
    ];

    /// The stable snake_case key CI lines and logs use.
    pub fn key(&self) -> &'static str {
        match self {
            Capability::DisplayIcc => "display_icc",
            Capability::DisplayBounds => "display_bounds",
            Capability::Trash => "trash",
            Capability::Open => "open",
            Capability::Reveal => "reveal",
            Capability::GpuAdapter => "gpu_adapter",
            Capability::PrintSpool => "print_spool",
            Capability::WorkerRss => "worker_rss",
            Capability::ThumbnailCache => "thumbnail_cache",
            Capability::FreeDisk => "free_disk",
        }
    }
}

/// Why a capability is not available.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnavailableReason {
    /// The host has no mechanism for it (missing tool, OS without a reader).
    Unsupported,
    /// A mechanism exists but the OS refused this process.
    Denied,
    /// A mechanism exists and was tried, and the attempt failed.
    Failed,
    /// This lane did not probe it; another lane owns the live query.
    NotProbed,
}

impl UnavailableReason {
    /// The class CI greps for.
    pub fn ci_class(&self) -> &'static str {
        match self {
            UnavailableReason::Unsupported => "unsupported",
            UnavailableReason::Denied => "denied",
            UnavailableReason::Failed => "failed",
            UnavailableReason::NotProbed => "not_probed",
        }
    }
}

/// A typed reason plus a human-readable, never-empty detail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unavailable {
    pub reason: UnavailableReason,
    pub detail: String,
}

impl Unavailable {
    /// Build an `Unavailable`; an empty detail is replaced so the
    /// never-empty contract holds even for a careless caller.
    pub fn new(reason: UnavailableReason, detail: impl Into<String>) -> Self {
        let detail = detail.into();
        let detail = if detail.trim().is_empty() {
            format!("{} with no detail given", reason.ci_class())
        } else {
            detail
        };
        Self { reason, detail }
    }

    /// An I/O failure: permission errors are `Denied`, everything else
    /// `Failed`. The error is rendered into the detail, not kept.
    pub fn from_io(context: &str, error: &std::io::Error) -> Self {
        let reason = match error.kind() {
            ErrorKind::PermissionDenied => UnavailableReason::Denied,
            _ => UnavailableReason::Failed,
        };
        Self::new(reason, format!("{context}: {error}"))
    }
}

/// Available with a payload, or unavailable with a typed reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CapabilityStatus<T> {
    Available(T),
    Unavailable(Unavailable),
}

/// Extra `key=value` fields a payload contributes to [`CapabilityReport::ci_line`].
pub trait CiFields {
    fn ci_fields(&self) -> Vec<(&'static str, String)>;
}

/// One probe's outcome on one OS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilityReport<T> {
    pub capability: Capability,
    pub os: &'static str,
    pub status: CapabilityStatus<T>,
}

impl<T> CapabilityReport<T> {
    /// A report for this host's OS.
    pub fn new(capability: Capability, status: CapabilityStatus<T>) -> Self {
        Self {
            capability,
            os: std::env::consts::OS,
            status,
        }
    }

    pub fn available(capability: Capability, payload: T) -> Self {
        Self::new(capability, CapabilityStatus::Available(payload))
    }

    pub fn unavailable(
        capability: Capability,
        reason: UnavailableReason,
        detail: impl Into<String>,
    ) -> Self {
        Self::new(
            capability,
            CapabilityStatus::Unavailable(Unavailable::new(reason, detail)),
        )
    }

    pub fn is_available(&self) -> bool {
        matches!(self.status, CapabilityStatus::Available(_))
    }
}

impl<T: CiFields> CapabilityReport<T> {
    /// One machine-parseable line of whitespace-separated `key=value`
    /// tokens, always starting `capability=.. os=.. status=..`. Values have
    /// whitespace and `=` replaced by `_`; the free-text detail is left out
    /// so the line stays tokenizable.
    pub fn ci_line(&self) -> String {
        let mut fields: Vec<(&'static str, String)> = vec![
            ("capability", self.capability.key().to_owned()),
            ("os", self.os.to_owned()),
        ];
        match &self.status {
            CapabilityStatus::Available(payload) => {
                fields.push(("status", "available".to_owned()));
                fields.extend(payload.ci_fields());
            }
            CapabilityStatus::Unavailable(u) => {
                fields.push(("status", "unavailable".to_owned()));
                fields.push(("reason", u.reason.ci_class().to_owned()));
            }
        }
        fields
            .into_iter()
            .map(|(k, v)| format!("{k}={}", ci_value(&v)))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

fn ci_value(value: &str) -> String {
    if value.is_empty() {
        return "-".to_owned();
    }
    value
        .chars()
        .map(|c| {
            if c.is_whitespace() || c == '=' {
                '_'
            } else {
                c
            }
        })
        .collect()
}

// ---------------------------------------------------------------- GPU

/// What kind of device an adapter is. An axis inside `Available`, never an
/// unavailable reason: a software rasterizer is a working adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AdapterClass {
    Hardware,
    Software,
    Paravirtual,
    Unknown,
}

impl AdapterClass {
    pub fn key(&self) -> &'static str {
        match self {
            AdapterClass::Hardware => "hardware",
            AdapterClass::Software => "software",
            AdapterClass::Paravirtual => "paravirtual",
            AdapterClass::Unknown => "unknown",
        }
    }
}

/// A GPU adapter's identity as the backend reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuAdapter {
    pub name: String,
    pub vendor: Option<u32>,
    pub device: Option<u32>,
    pub backend: String,
    pub class: AdapterClass,
}

impl CiFields for GpuAdapter {
    fn ci_fields(&self) -> Vec<(&'static str, String)> {
        vec![
            ("class", self.class.key().to_owned()),
            ("backend", self.backend.clone()),
            (
                "vendor",
                self.vendor
                    .map_or_else(|| "-".to_owned(), |v| format!("0x{v:04x}")),
            ),
            (
                "device",
                self.device
                    .map_or_else(|| "-".to_owned(), |d| format!("0x{d:04x}")),
            ),
            ("name", self.name.clone()),
        ]
    }
}

const SOFTWARE_NAMES: [&str; 5] = [
    "llvmpipe",
    "lavapipe",
    "swiftshader",
    "microsoft basic render driver",
    "softpipe",
];
/// `paravirtual` covers a macOS guest's "Apple Paravirtual device", which
/// Metal reports with no vendor id. [claude-code 2026-10-31]
const PARAVIRTUAL_NAMES: [&str; 10] = [
    "vmware",
    "svga",
    "virtualbox",
    "virtio",
    "virgl",
    "parallels",
    "qxl",
    "hyper-v",
    "red hat",
    "paravirtual",
];
/// VMware, VirtualBox, virtio, Parallels, Red Hat (QXL), Microsoft (Hyper-V).
const PARAVIRTUAL_VENDORS: [u32; 6] = [0x15AD, 0x80EE, 0x1AF4, 0x1AB8, 0x1B36, 0x1414];
/// NVIDIA, AMD, Intel, Apple, Qualcomm.
const HARDWARE_VENDORS: [u32; 5] = [0x10DE, 0x1002, 0x8086, 0x106B, 0x5143];

/// Classify an adapter from its identity alone. Software names win first
/// (Microsoft Basic Render Driver carries Microsoft's 0x1414, which would
/// otherwise read as Hyper-V), then paravirtual names or vendors, then a
/// known hardware vendor with a non-virtual name. A `device_type_hint` of
/// `cpu` reads as Software and `virtualgpu` / `virtual_gpu` as Paravirtual
/// (the wgpu `DeviceType` spellings, lowercased); a hint never promotes an
/// unknown vendor to Hardware. Anything else is Unknown.
/// [claude-code 2026-10-31]
pub fn classify_adapter(
    name: &str,
    vendor: Option<u32>,
    device_type_hint: Option<&str>,
) -> AdapterClass {
    let name = name.to_ascii_lowercase();
    let hint = device_type_hint.map(str::to_ascii_lowercase);
    if SOFTWARE_NAMES.iter().any(|s| name.contains(s)) || hint.as_deref() == Some("cpu") {
        return AdapterClass::Software;
    }
    let virtual_name = PARAVIRTUAL_NAMES.iter().any(|s| name.contains(s));
    if virtual_name
        || vendor.is_some_and(|v| PARAVIRTUAL_VENDORS.contains(&v))
        || matches!(hint.as_deref(), Some("virtualgpu" | "virtual_gpu"))
    {
        return AdapterClass::Paravirtual;
    }
    if vendor.is_some_and(|v| HARDWARE_VENDORS.contains(&v)) {
        return AdapterClass::Hardware;
    }
    AdapterClass::Unknown
}

/// Core cannot query an adapter: it has no wgpu and must not get one.
pub fn probe_gpu_adapter() -> CapabilityReport<GpuAdapter> {
    CapabilityReport::unavailable(
        Capability::GpuAdapter,
        UnavailableReason::NotProbed,
        "fotella-core has no GPU API; the live adapter query belongs in fotella-gpu, \
         which reports through gpu_report_from_identity",
    )
}

/// The report for an adapter fotella-gpu found, classified here so every
/// lane applies one table.
pub fn gpu_report_from_identity(
    name: &str,
    vendor: Option<u32>,
    device: Option<u32>,
    backend: &str,
    device_type_hint: Option<&str>,
) -> CapabilityReport<GpuAdapter> {
    CapabilityReport::available(
        Capability::GpuAdapter,
        GpuAdapter {
            name: name.to_owned(),
            vendor,
            device,
            backend: backend.to_owned(),
            class: classify_adapter(name, vendor, device_type_hint),
        },
    )
}

/// The thumbnail backend selection's GPU fallback in this contract's terms:
/// `Some(Unsupported)` with the existing reason when a GPU request fell back,
/// `None` when nothing was refused. Behaviour of the selection is unchanged.
pub fn backend_gpu_unavailable(selection: &BackendSelection) -> Option<Unavailable> {
    selection
        .fallback_reason
        .map(|reason| Unavailable::new(UnavailableReason::Unsupported, reason))
}

// ---------------------------------------------------------------- desktop actions

/// How a desktop action (trash, open, reveal) would be carried out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopAction {
    pub mechanism: String,
}

impl CiFields for DesktopAction {
    fn ci_fields(&self) -> Vec<(&'static str, String)> {
        vec![("mechanism", self.mechanism.clone())]
    }
}

/// Whether this process may create entries in `dir`, asked of the kernel
/// with `access(W_OK | X_OK)` so nothing is written.
#[cfg(all(unix, not(target_os = "macos")))]
fn dir_is_writable(dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `path` is a NUL-terminated string that outlives the call.
    unsafe { libc::access(path.as_ptr(), libc::W_OK | libc::X_OK) == 0 }
}

/// The first `PATH` entry holding an executable file named `program`.
#[cfg(all(unix, not(target_os = "macos")))]
fn on_path(program: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|d| d.join(program))
        .find(|p| p.is_file())
}

fn action(capability: Capability, mechanism: &str) -> CapabilityReport<DesktopAction> {
    CapabilityReport::available(
        capability,
        DesktopAction {
            mechanism: mechanism.to_owned(),
        },
    )
}

#[cfg(target_os = "macos")]
fn macos_tool(
    capability: Capability,
    tool: &str,
    mechanism: &str,
) -> CapabilityReport<DesktopAction> {
    match std::fs::metadata(tool) {
        Ok(m) if m.is_file() => action(capability, mechanism),
        Ok(_) => CapabilityReport::unavailable(
            capability,
            UnavailableReason::Failed,
            format!("{tool} is not a file"),
        ),
        Err(e) if e.kind() == ErrorKind::NotFound => CapabilityReport::unavailable(
            capability,
            UnavailableReason::Unsupported,
            format!("{tool} not found"),
        ),
        Err(e) => CapabilityReport::new(
            capability,
            CapabilityStatus::Unavailable(Unavailable::from_io(tool, &e)),
        ),
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn path_tool(
    capability: Capability,
    tools: &[&str],
    mechanism: &str,
) -> CapabilityReport<DesktopAction> {
    if tools.iter().any(|t| on_path(t).is_some()) {
        action(capability, mechanism)
    } else {
        CapabilityReport::unavailable(
            capability,
            UnavailableReason::Unsupported,
            format!("none of {} found on PATH", tools.join(", ")),
        )
    }
}

/// Opening a file in its default application.
pub fn probe_open() -> CapabilityReport<DesktopAction> {
    #[cfg(target_os = "macos")]
    {
        macos_tool(Capability::Open, "/usr/bin/open", "open")
    }
    #[cfg(windows)]
    {
        action(Capability::Open, "shell")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        path_tool(Capability::Open, &["xdg-open"], "xdg-open")
    }
    #[cfg(not(any(unix, windows)))]
    {
        CapabilityReport::unavailable(
            Capability::Open,
            UnavailableReason::Unsupported,
            "no open mechanism on this OS",
        )
    }
}

/// Revealing a file in the file manager.
pub fn probe_reveal() -> CapabilityReport<DesktopAction> {
    #[cfg(target_os = "macos")]
    {
        macos_tool(Capability::Reveal, "/usr/bin/open", "open -R")
    }
    #[cfg(windows)]
    {
        action(Capability::Reveal, "shell")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        path_tool(
            Capability::Reveal,
            &["gdbus", "dbus-send"],
            "dbus-filemanager1",
        )
    }
    #[cfg(not(any(unix, windows)))]
    {
        CapabilityReport::unavailable(
            Capability::Reveal,
            UnavailableReason::Unsupported,
            "no reveal mechanism on this OS",
        )
    }
}

/// Moving a file to the trash. On Linux `gio` is preferred because checking
/// it touches nothing; otherwise the FreeDesktop trash directory, or its
/// nearest existing ancestor, must be writable per `access(2)`. Nothing is
/// created or written under `$HOME`.
pub fn probe_trash() -> CapabilityReport<DesktopAction> {
    #[cfg(target_os = "macos")]
    {
        macos_tool(Capability::Trash, "/usr/bin/osascript", "finder")
    }
    #[cfg(windows)]
    {
        action(Capability::Trash, "shell")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if on_path("gio").is_some() {
            return action(Capability::Trash, "gio");
        }
        let data = std::env::var_os("XDG_DATA_HOME")
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
        let Some(data) = data else {
            return CapabilityReport::unavailable(
                Capability::Trash,
                UnavailableReason::Unsupported,
                "no gio on PATH and neither XDG_DATA_HOME nor HOME is set",
            );
        };
        // Non-mutating: find the trash dir or its nearest existing ancestor
        // and ask the kernel with access(W_OK|X_OK); nothing is created or
        // written. [claude-code 2026-10-31]
        let files = data.join("Trash").join("files");
        let Some(existing) = files.ancestors().find(|p| p.exists()) else {
            return CapabilityReport::unavailable(
                Capability::Trash,
                UnavailableReason::Unsupported,
                format!("no existing ancestor of {}", files.display()),
            );
        };
        if !existing.is_dir() {
            return CapabilityReport::unavailable(
                Capability::Trash,
                UnavailableReason::Unsupported,
                format!("{} is not a directory", existing.display()),
            );
        }
        if dir_is_writable(existing) {
            action(Capability::Trash, "freedesktop-trash")
        } else {
            CapabilityReport::unavailable(
                Capability::Trash,
                UnavailableReason::Denied,
                format!(
                    "{} is not writable (trash dir {})",
                    existing.display(),
                    files.display()
                ),
            )
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        CapabilityReport::unavailable(
            Capability::Trash,
            UnavailableReason::Unsupported,
            "no trash mechanism on this OS",
        )
    }
}

// ---------------------------------------------------------------- printing

// Discovery shape adapted after craft-libs f3b62ec crates/print/src/lib.rs:306-407
// (inventory row B26) with behaviour notes from craft-libs c5a1cbfb (row C20);
// MIT, see THIRD-PARTY-NOTICES.md. Unlike both sources, a failed `lpstat -e`
// or `EnumPrinters` call is never folded into an empty destination list.
// [claude-code 2026-11-01]

/// The typed result of print-spool discovery. Reachability is NOT
/// "at least one destination": `ReachableNoDestinations` only comes from a
/// discovery call that succeeded and listed nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrintOutcome {
    /// Discovery succeeded and listed these destinations.
    Reachable {
        destinations: Vec<String>,
        default: Option<String>,
    },
    /// Discovery succeeded and listed no destination.
    ReachableNoDestinations,
    /// This OS has no print mechanism Fotella knows.
    Unsupported { detail: String },
    /// No CUPS client (`lpstat`) was found. `endpoint` is the CUPS socket
    /// that answered a connect, or `None` when none did.
    MissingClient {
        endpoint: Option<String>,
        detail: String,
    },
    /// The spooler refused this process.
    Denied { operation: String, message: String },
    /// A discovery call failed, timed out or could not be started.
    Failed {
        operation: String,
        code: Option<i32>,
        message: String,
    },
    /// Not probed here (for example a network `CUPS_SERVER` with no client).
    NotProbed { detail: String },
}

impl PrintOutcome {
    /// The stable `outcome=` token.
    pub fn key(&self) -> &'static str {
        match self {
            PrintOutcome::Reachable { .. } => "reachable",
            PrintOutcome::ReachableNoDestinations => "reachable_no_destinations",
            PrintOutcome::Unsupported { .. } => "unsupported",
            PrintOutcome::MissingClient { .. } => "missing_client",
            PrintOutcome::Denied { .. } => "denied",
            PrintOutcome::Failed { .. } => "failed",
            PrintOutcome::NotProbed { .. } => "not_probed",
        }
    }
}

/// Where print jobs would be spooled, and what discovery found there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrintSpool {
    /// The `lpstat` path, the CUPS socket, or `spooler` on Windows.
    pub endpoint: String,
    /// Always `Reachable`, `ReachableNoDestinations` or
    /// `MissingClient { endpoint: Some(..) }` inside an Available report.
    pub outcome: PrintOutcome,
}

impl CiFields for PrintSpool {
    fn ci_fields(&self) -> Vec<(&'static str, String)> {
        let (destinations, default) = match &self.outcome {
            PrintOutcome::Reachable {
                destinations,
                default,
            } => (
                destinations.len().to_string(),
                default.clone().unwrap_or_else(|| "-".to_owned()),
            ),
            PrintOutcome::ReachableNoDestinations => ("0".to_owned(), "-".to_owned()),
            _ => ("-".to_owned(), "-".to_owned()),
        };
        vec![
            ("outcome", self.outcome.key().to_owned()),
            ("destinations", destinations),
            ("default", default),
            ("endpoint", self.endpoint.clone()),
        ]
    }
}

/// Map a typed outcome onto the shared status: `Reachable`,
/// `ReachableNoDestinations` and a `MissingClient` whose CUPS socket
/// answered are Available; a `MissingClient` with no answering socket and
/// `Unsupported` are Unsupported; `Denied`, `Failed` and `NotProbed` keep
/// their names. `endpoint` is used for the reachable variants.
pub fn print_spool_report(endpoint: &str, outcome: PrintOutcome) -> CapabilityReport<PrintSpool> {
    let (reason, detail) = match &outcome {
        PrintOutcome::Reachable { .. } | PrintOutcome::ReachableNoDestinations => {
            return CapabilityReport::available(
                Capability::PrintSpool,
                PrintSpool {
                    endpoint: endpoint.to_owned(),
                    outcome,
                },
            )
        }
        PrintOutcome::MissingClient {
            endpoint: Some(socket),
            ..
        } => {
            let socket = socket.clone();
            return CapabilityReport::available(
                Capability::PrintSpool,
                PrintSpool {
                    endpoint: socket,
                    outcome,
                },
            );
        }
        PrintOutcome::MissingClient {
            endpoint: None,
            detail,
        } => (
            UnavailableReason::Unsupported,
            format!("no CUPS client and no CUPS socket answered: {detail}"),
        ),
        PrintOutcome::Unsupported { detail } => (UnavailableReason::Unsupported, detail.clone()),
        PrintOutcome::Denied { operation, message } => {
            (UnavailableReason::Denied, format!("{operation}: {message}"))
        }
        PrintOutcome::Failed {
            operation,
            code,
            message,
        } => (
            UnavailableReason::Failed,
            match code {
                Some(c) => format!("{operation} failed (code {c}): {message}"),
                None => format!("{operation} failed: {message}"),
            },
        ),
        PrintOutcome::NotProbed { detail } => (UnavailableReason::NotProbed, detail.clone()),
    };
    CapabilityReport::unavailable(Capability::PrintSpool, reason, detail)
}

/// One finished `lpstat` run, as plain values so classifiers are testable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LpstatRun {
    pub success: bool,
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// `None` when the run succeeded; otherwise the outcome its failure means.
///
/// Assumption from the CUPS lpstat(1) man page, UNVERIFIED on this host
/// (lpstat could not be run here): with zero destinations CUPS may exit
/// non-zero with `lpstat: No destinations added.` on stderr, which is a
/// reachable spooler with nothing in it. Refusal wording (`Forbidden`,
/// `not authorized`, `permission denied`) is `Denied`; anything else
/// non-zero is `Failed`, never an empty list.
pub fn classify_lpstat_exit(operation: &str, run: &LpstatRun) -> Option<PrintOutcome> {
    if run.success {
        return None;
    }
    let stderr = run.stderr.trim();
    if stderr.contains("No destinations added") {
        return Some(PrintOutcome::ReachableNoDestinations);
    }
    let message = if stderr.is_empty() {
        match run.code {
            Some(c) => format!("exited with status {c} and no message"),
            None => "terminated by a signal with no message".to_owned(),
        }
    } else {
        stderr.to_owned()
    };
    let lower = stderr.to_ascii_lowercase();
    if [
        "forbidden",
        "not authorized",
        "unauthorized",
        "permission denied",
    ]
    .iter()
    .any(|w| lower.contains(w))
    {
        return Some(PrintOutcome::Denied {
            operation: operation.to_owned(),
            message,
        });
    }
    Some(PrintOutcome::Failed {
        operation: operation.to_owned(),
        code: run.code,
        message,
    })
}

/// Destination names from `lpstat -e` (one name per line) or `lpstat -p`
/// (`printer NAME is idle.  enabled since ...`, `printer NAME disabled
/// since ...`). Indented lines (the `-l` detail) are skipped. Formats are
/// per the CUPS lpstat(1) man page, unverified on this host.
pub fn parse_lpstat_destinations(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .filter(|l| !l.starts_with(char::is_whitespace))
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            match words.next()? {
                "printer" => words.next(),
                first => Some(first),
            }
        })
        .map(str::to_owned)
        .collect()
}

/// The default from `lpstat -d`: `system default destination: NAME`, or
/// `None` for `no system default destination`. Man-page format, unverified
/// on this host.
pub fn parse_lpstat_default(stdout: &str) -> Option<String> {
    stdout.lines().find_map(|l| {
        l.trim()
            .strip_prefix("system default destination:")
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
    })
}

/// The outcome of two successful runs: `lpstat -e` and `lpstat -d`.
pub fn outcome_from_lpstat(destinations_stdout: &str, default_stdout: &str) -> PrintOutcome {
    let mut destinations = parse_lpstat_destinations(destinations_stdout);
    let default = parse_lpstat_default(default_stdout);
    if let Some(d) = &default {
        if !destinations.contains(d) {
            destinations.push(d.clone());
        }
    }
    if destinations.is_empty() {
        PrintOutcome::ReachableNoDestinations
    } else {
        PrintOutcome::Reachable {
            destinations,
            default,
        }
    }
}

/// The zero-byte `EnumPrintersW` size query as plain values: `Ok(0)` when
/// it succeeded (no printers), `Ok(needed)` on ERROR_INSUFFICIENT_BUFFER,
/// otherwise the typed failure. Pure, so it is tested on every host.
pub fn classify_enum_printers_query(
    ok: bool,
    last_error: i32,
    needed: u32,
) -> Result<u32, PrintOutcome> {
    const ERROR_INSUFFICIENT_BUFFER: i32 = 122;
    if ok {
        Ok(0)
    } else if last_error == ERROR_INSUFFICIENT_BUFFER {
        Ok(needed)
    } else {
        Err(classify_enum_printers_error(last_error))
    }
}

/// A Win32 error from `EnumPrintersW`: ERROR_ACCESS_DENIED (5) is
/// `Denied`, anything else `Failed` with the code.
pub fn classify_enum_printers_error(code: i32) -> PrintOutcome {
    const ERROR_ACCESS_DENIED: i32 = 5;
    let message = std::io::Error::from_raw_os_error(code).to_string();
    if code == ERROR_ACCESS_DENIED {
        PrintOutcome::Denied {
            operation: "EnumPrintersW".to_owned(),
            message,
        }
    } else {
        PrintOutcome::Failed {
            operation: "EnumPrintersW".to_owned(),
            code: Some(code),
            message,
        }
    }
}

/// Where Unix print discovery looks. Built by [`PrintProbeConfig::from_env`]
/// for the real probe; tests build it by hand so nothing mutates the
/// process environment.
#[cfg(unix)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrintProbeConfig {
    /// The `lpstat` binary; `None` means none was found.
    pub lpstat: Option<PathBuf>,
    /// The deadline for each `lpstat` run; the child is killed on expiry.
    pub deadline: std::time::Duration,
    /// CUPS sockets tried when there is no client.
    pub cups_sockets: Vec<PathBuf>,
    /// A host-name `CUPS_SERVER`, which is not probed without a client.
    pub network_server: Option<String>,
}

#[cfg(unix)]
impl PrintProbeConfig {
    /// `lpstat` from `PATH` (read, never written), the socket from an
    /// absolute `$CUPS_SERVER` or the standard locations, and a 5 s deadline.
    pub fn from_env() -> Self {
        let lpstat = std::env::var_os("PATH").and_then(|paths| {
            std::env::split_paths(&paths)
                .map(|d| d.join("lpstat"))
                .find(|p| p.is_file())
        });
        let (cups_sockets, network_server) =
            match std::env::var_os("CUPS_SERVER").filter(|s| !s.is_empty()) {
                Some(s) if Path::new(&s).is_absolute() => (vec![PathBuf::from(s)], None),
                Some(s) => (Vec::new(), Some(s.to_string_lossy().into_owned())),
                None => (
                    [
                        "/var/run/cups/cups.sock",
                        "/run/cups/cups.sock",
                        "/var/run/cupsd",
                        "/private/var/run/cupsd",
                    ]
                    .iter()
                    .map(PathBuf::from)
                    .collect(),
                    None,
                ),
            };
        Self {
            lpstat,
            deadline: std::time::Duration::from_secs(5),
            cups_sockets,
            network_server,
        }
    }
}

#[cfg(unix)]
enum RunError {
    Spawn(std::io::Error),
    Timeout,
    Io(String),
}

/// Run `program args` with stdin closed, collecting stdout and stderr on
/// reader threads, and kill the child if it outlives `deadline` (std has no
/// wait_timeout, so this polls `try_wait`).
#[cfg(unix)]
fn run_with_deadline(
    program: &Path,
    args: &[&str],
    deadline: std::time::Duration,
) -> Result<LpstatRun, RunError> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let mut attempts = 0;
    let mut child = loop {
        match Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(c) => break c,
            // A just-written script can be briefly busy while another
            // thread forks; retry a few times rather than fail.
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && attempts < 5 => {
                attempts += 1;
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(RunError::Spawn(e)),
        }
    };
    fn reader<R: Read + Send + 'static>(
        pipe: Option<R>,
    ) -> Option<std::thread::JoinHandle<std::io::Result<Vec<u8>>>> {
        pipe.map(|mut p| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                p.read_to_end(&mut buf).map(|_| buf)
            })
        })
    }
    let out = reader(child.stdout.take());
    let err = reader(child.stderr.take());
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(RunError::Timeout);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(RunError::Io(format!("wait: {e}")));
            }
        }
    };
    let collect = |h: Option<std::thread::JoinHandle<std::io::Result<Vec<u8>>>>, name: &str| match h
    {
        None => Ok(String::new()),
        Some(h) => match h.join() {
            Ok(Ok(bytes)) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
            Ok(Err(e)) => Err(RunError::Io(format!("reading {name}: {e}"))),
            Err(_) => Err(RunError::Io(format!("{name} reader panicked"))),
        },
    };
    let stdout = collect(out, "stdout")?;
    let stderr = collect(err, "stderr")?;
    Ok(LpstatRun {
        success: status.success(),
        code: status.code(),
        stdout,
        stderr,
    })
}

/// The no-client path: the original CUPS socket connect, reported as
/// `MissingClient` with the socket that answered, if any.
#[cfg(unix)]
fn missing_client(config: &PrintProbeConfig, why: String) -> PrintOutcome {
    if config.cups_sockets.is_empty() {
        if let Some(server) = &config.network_server {
            return PrintOutcome::NotProbed {
                detail: format!(
                    "{why}; CUPS_SERVER names a network server ({server}), which is not probed"
                ),
            };
        }
    }
    let mut problems = Vec::new();
    for socket in &config.cups_sockets {
        match std::os::unix::net::UnixStream::connect(socket) {
            Ok(_stream) => {
                return PrintOutcome::MissingClient {
                    endpoint: Some(socket.display().to_string()),
                    detail: format!("{why}; install the CUPS client tools (lpstat)"),
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => problems.push(format!("{}: {e}", socket.display())),
        }
    }
    let tried = config
        .cups_sockets
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let sockets = if problems.is_empty() {
        format!("no CUPS socket at [{tried}]")
    } else {
        problems.join("; ")
    };
    PrintOutcome::MissingClient {
        endpoint: None,
        detail: format!("{why}; {sockets}; install the CUPS client tools (lpstat)"),
    }
}

#[cfg(unix)]
fn run_error_outcome(
    config: &PrintProbeConfig,
    lpstat: &Path,
    operation: &str,
    error: RunError,
) -> PrintOutcome {
    match error {
        RunError::Spawn(e) if e.kind() == ErrorKind::NotFound => {
            missing_client(config, format!("{} not found", lpstat.display()))
        }
        RunError::Spawn(e) if e.kind() == ErrorKind::PermissionDenied => PrintOutcome::Denied {
            operation: format!("spawn {operation}"),
            message: e.to_string(),
        },
        RunError::Spawn(e) => PrintOutcome::Failed {
            operation: format!("spawn {operation}"),
            code: e.raw_os_error(),
            message: e.to_string(),
        },
        RunError::Timeout => PrintOutcome::Failed {
            operation: operation.to_owned(),
            code: None,
            message: format!(
                "timed out after {} ms; the child was killed",
                config.deadline.as_millis()
            ),
        },
        RunError::Io(message) => PrintOutcome::Failed {
            operation: operation.to_owned(),
            code: None,
            message,
        },
    }
}

/// Unix print discovery: `lpstat -e` for destinations, then `lpstat -d`
/// for the default, each under `config.deadline`. No job is submitted.
#[cfg(unix)]
pub fn probe_print_outcome(config: &PrintProbeConfig) -> PrintOutcome {
    let Some(lpstat) = &config.lpstat else {
        return missing_client(config, "lpstat not found on PATH".to_owned());
    };
    let mut stdouts = Vec::with_capacity(2);
    for (operation, arg) in [("lpstat -e", "-e"), ("lpstat -d", "-d")] {
        let run = match run_with_deadline(lpstat, &[arg], config.deadline) {
            Ok(run) => run,
            Err(e) => return run_error_outcome(config, lpstat, operation, e),
        };
        if let Some(outcome) = classify_lpstat_exit(operation, &run) {
            return outcome;
        }
        stdouts.push(run.stdout);
    }
    outcome_from_lpstat(&stdouts[0], &stdouts[1])
}

/// [`probe_print_outcome`] as a shared-status report.
#[cfg(unix)]
pub fn probe_print_spool_with(config: &PrintProbeConfig) -> CapabilityReport<PrintSpool> {
    let endpoint = config
        .lpstat
        .as_ref()
        .map_or_else(|| "lpstat".to_owned(), |p| p.display().to_string());
    print_spool_report(&endpoint, probe_print_outcome(config))
}

#[cfg(windows)]
fn wide_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    // SAFETY: `ptr` is a NUL-terminated wide string owned by a live buffer.
    unsafe {
        while *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    }
}

/// The default printer's name, or `None` when there is none
/// (ERROR_FILE_NOT_FOUND) or the query fails; a missing default never
/// changes reachability.
#[cfg(windows)]
fn windows_default_printer() -> Option<String> {
    use windows_sys::Win32::Graphics::Printing::GetDefaultPrinterW;
    let mut len: u32 = 0;
    // SAFETY: a size query with a null buffer; only `len` is written.
    unsafe { GetDefaultPrinterW(std::ptr::null_mut(), &mut len) };
    if len == 0 {
        return None;
    }
    let mut buf = vec![0u16; len as usize];
    // SAFETY: `buf` holds `len` u16s and `len` says so.
    let ok = unsafe { GetDefaultPrinterW(buf.as_mut_ptr(), &mut len) };
    if ok == 0 {
        return None;
    }
    let name = wide_to_string(buf.as_ptr());
    (!name.is_empty()).then_some(name)
}

/// Windows discovery: the zero-byte `EnumPrintersW` size query, then a
/// level-4 enumeration for names and `GetDefaultPrinterW` for the default.
#[cfg(windows)]
fn windows_print_outcome() -> PrintOutcome {
    use windows_sys::Win32::Graphics::Printing::{
        EnumPrintersW, PRINTER_ENUM_CONNECTIONS, PRINTER_ENUM_LOCAL, PRINTER_INFO_4W,
    };
    let flags = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;
    let mut needed: u32 = 0;
    let mut returned: u32 = 0;
    // SAFETY: a size query: a null buffer of zero bytes, with `needed`
    // and `returned` writable u32s. The call writes only those two.
    let ok = unsafe {
        EnumPrintersW(
            flags,
            std::ptr::null(),
            4,
            std::ptr::null_mut(),
            0,
            &mut needed,
            &mut returned,
        )
    } != 0;
    let last = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
    let bytes = match classify_enum_printers_query(ok, last, needed) {
        Ok(0) => return PrintOutcome::ReachableNoDestinations,
        Ok(n) => n,
        Err(outcome) => return outcome,
    };
    // u64 storage keeps the buffer aligned for PRINTER_INFO_4W.
    let mut buf = vec![0u64; (bytes as usize).div_ceil(8)];
    // SAFETY: `buf` is at least `bytes` bytes long and suitably aligned.
    let ok = unsafe {
        EnumPrintersW(
            flags,
            std::ptr::null(),
            4,
            buf.as_mut_ptr().cast::<u8>(),
            bytes,
            &mut needed,
            &mut returned,
        )
    } != 0;
    if !ok {
        let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
        return classify_enum_printers_error(code);
    }
    // SAFETY: on success the buffer starts with `returned` PRINTER_INFO_4W
    // records whose strings point into the same live buffer.
    let infos = unsafe {
        std::slice::from_raw_parts(buf.as_ptr().cast::<PRINTER_INFO_4W>(), returned as usize)
    };
    let destinations: Vec<String> = infos
        .iter()
        .map(|i| wide_to_string(i.pPrinterName))
        .filter(|n| !n.is_empty())
        .collect();
    if destinations.is_empty() {
        return PrintOutcome::ReachableNoDestinations;
    }
    PrintOutcome::Reachable {
        destinations,
        default: windows_default_printer(),
    }
}

/// The print spooler's reachability; nothing is printed. On Unix this runs
/// `lpstat -e` and `lpstat -d` under a deadline, falling back to the CUPS
/// socket connect when no `lpstat` exists. On Windows it enumerates
/// printers. See [`PrintOutcome`] and [`print_spool_report`].
pub fn probe_print_spool() -> CapabilityReport<PrintSpool> {
    #[cfg(unix)]
    {
        probe_print_spool_with(&PrintProbeConfig::from_env())
    }
    #[cfg(windows)]
    {
        print_spool_report("spooler", windows_print_outcome())
    }
    #[cfg(not(any(unix, windows)))]
    {
        print_spool_report(
            "-",
            PrintOutcome::Unsupported {
                detail: "no print-spool mechanism on this OS".to_owned(),
            },
        )
    }
}

// ---------------------------------------------------------------- worker RSS

/// A worker's resident-set ceiling and what was measured against it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RssCeiling {
    pub ceiling_bytes: u64,
    pub measured_bytes: Option<u64>,
    /// Which reader produced the measurement, such as `proc_pidinfo`.
    pub source: &'static str,
}

impl CiFields for RssCeiling {
    fn ci_fields(&self) -> Vec<(&'static str, String)> {
        vec![
            ("ceiling_bytes", self.ceiling_bytes.to_string()),
            (
                "measured_bytes",
                self.measured_bytes
                    .map_or_else(|| "-".to_owned(), |m| m.to_string()),
            ),
            ("source", self.source.to_owned()),
        ]
    }
}

/// Turn an RSS reader into a typed status. `reader` is `None` on an OS with
/// no reader (`Unsupported`); a reader that returns `None` on a supported OS
/// is `Failed`, never a silent zero.
pub fn rss_report(
    ceiling_bytes: u64,
    source: &'static str,
    reader: Option<&dyn Fn() -> Option<u64>>,
) -> CapabilityReport<RssCeiling> {
    let Some(read) = reader else {
        return CapabilityReport::unavailable(
            Capability::WorkerRss,
            UnavailableReason::Unsupported,
            format!("no per-process RSS reader on {}", std::env::consts::OS),
        );
    };
    match read() {
        Some(measured) => CapabilityReport::available(
            Capability::WorkerRss,
            RssCeiling {
                ceiling_bytes,
                measured_bytes: Some(measured),
                source,
            },
        ),
        None => CapabilityReport::unavailable(
            Capability::WorkerRss,
            UnavailableReason::Failed,
            format!("RSS reader {source} returned no value"),
        ),
    }
}

// ---------------------------------------------------------------- disk and cache

/// Free bytes on the filesystem holding `path`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreeDisk {
    pub path: String,
    pub free_bytes: u64,
}

impl CiFields for FreeDisk {
    fn ci_fields(&self) -> Vec<(&'static str, String)> {
        vec![("free_bytes", self.free_bytes.to_string())]
    }
}

/// [`crate::free_disk_bytes`] as a typed report: a missing directory is
/// `Failed`, an unreadable one `Denied`, and a query that returns nothing
/// `Failed`; none of them reads as zero free bytes.
pub fn probe_free_disk(dir: &Path) -> CapabilityReport<FreeDisk> {
    let shown = dir.display().to_string();
    match std::fs::metadata(dir) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => {
            return CapabilityReport::unavailable(
                Capability::FreeDisk,
                UnavailableReason::Failed,
                format!("{shown} is not a directory"),
            )
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return CapabilityReport::unavailable(
                Capability::FreeDisk,
                UnavailableReason::Failed,
                format!("directory does not exist: {shown}"),
            )
        }
        Err(e) => {
            return CapabilityReport::new(
                Capability::FreeDisk,
                CapabilityStatus::Unavailable(Unavailable::from_io(&shown, &e)),
            )
        }
    }
    match crate::free_disk_bytes(dir) {
        Some(free_bytes) => CapabilityReport::available(
            Capability::FreeDisk,
            FreeDisk {
                path: shown,
                free_bytes,
            },
        ),
        None => CapabilityReport::unavailable(
            Capability::FreeDisk,
            UnavailableReason::Failed,
            format!("free-space query for {shown} returned no value"),
        ),
    }
}

/// A cache directory that accepted a probe write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheDir {
    pub path: String,
    pub free_bytes: Option<u64>,
}

impl CiFields for CacheDir {
    fn ci_fields(&self) -> Vec<(&'static str, String)> {
        vec![(
            "free_bytes",
            self.free_bytes
                .map_or_else(|| "-".to_owned(), |f| f.to_string()),
        )]
    }
}

/// Create `dir` if needed, then write and remove one probe file in it.
fn probe_writable_dir(dir: &Path) -> Result<(), Unavailable> {
    let shown = dir.display().to_string();
    std::fs::create_dir_all(dir)
        .map_err(|e| Unavailable::from_io(&format!("cannot create {shown}"), &e))?;
    let probe = dir.join(format!(".fotella-capability-probe-{}", std::process::id()));
    std::fs::write(&probe, b"probe")
        .map_err(|e| Unavailable::from_io(&format!("cannot write in {shown}"), &e))?;
    std::fs::remove_file(&probe)
        .map_err(|e| Unavailable::from_io(&format!("cannot remove probe file in {shown}"), &e))
}

/// Whether the caller's thumbnail cache directory can be created and
/// written. Core knows nothing of the cache's layout; the probe file is
/// removed before returning.
pub fn probe_cache_dir(dir: &Path) -> CapabilityReport<CacheDir> {
    match probe_writable_dir(dir) {
        Ok(()) => CapabilityReport::available(
            Capability::ThumbnailCache,
            CacheDir {
                path: dir.display().to_string(),
                free_bytes: crate::free_disk_bytes(dir),
            },
        ),
        Err(u) => {
            CapabilityReport::new(Capability::ThumbnailCache, CapabilityStatus::Unavailable(u))
        }
    }
}

// ---------------------------------------------------------------- displays

/// A display's colour profile, as fotella-image's probe reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayIcc {
    pub display: u32,
    pub profile_name: String,
    pub profile_bytes: usize,
}

impl CiFields for DisplayIcc {
    fn ci_fields(&self) -> Vec<(&'static str, String)> {
        vec![
            ("display", self.display.to_string()),
            ("profile_bytes", self.profile_bytes.to_string()),
            ("profile_name", self.profile_name.clone()),
        ]
    }
}

/// A display's bounds in its OS's desktop coordinates; `scale_milli` is the
/// backing scale times 1000.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayBounds {
    pub display: u32,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale_milli: u32,
}

impl CiFields for DisplayBounds {
    fn ci_fields(&self) -> Vec<(&'static str, String)> {
        vec![
            ("display", self.display.to_string()),
            ("x", self.x.to_string()),
            ("y", self.y.to_string()),
            ("width", self.width.to_string()),
            ("height", self.height.to_string()),
            ("scale_milli", self.scale_milli.to_string()),
        ]
    }
}

// ---------------------------------------------------------------- all at once

/// Every report core can produce on its own; the lanes that own the rest
/// (displays, GPU, worker RSS) are `NotProbed` here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreProbeSet {
    pub display_icc: CapabilityReport<DisplayIcc>,
    pub display_bounds: CapabilityReport<DisplayBounds>,
    pub trash: CapabilityReport<DesktopAction>,
    pub open: CapabilityReport<DesktopAction>,
    pub reveal: CapabilityReport<DesktopAction>,
    pub gpu_adapter: CapabilityReport<GpuAdapter>,
    pub print_spool: CapabilityReport<PrintSpool>,
    pub worker_rss: CapabilityReport<RssCeiling>,
    pub thumbnail_cache: CapabilityReport<CacheDir>,
    pub free_disk: CapabilityReport<FreeDisk>,
}

impl CoreProbeSet {
    /// One [`CapabilityReport::ci_line`] per capability, in [`Capability::ALL`] order.
    pub fn ci_lines(&self) -> Vec<String> {
        vec![
            self.display_icc.ci_line(),
            self.display_bounds.ci_line(),
            self.trash.ci_line(),
            self.open.ci_line(),
            self.reveal.ci_line(),
            self.gpu_adapter.ci_line(),
            self.print_spool.ci_line(),
            self.worker_rss.ci_line(),
            self.thumbnail_cache.ci_line(),
            self.free_disk.ci_line(),
        ]
    }
}

/// Run every core-owned probe. `cache_dir` is the caller's thumbnail cache
/// directory and `disk_dir` the directory whose free space matters (the
/// temporary-spill directory, usually).
pub fn probe_all_core(cache_dir: &Path, disk_dir: &Path) -> CoreProbeSet {
    CoreProbeSet {
        display_icc: CapabilityReport::unavailable(
            Capability::DisplayIcc,
            UnavailableReason::NotProbed,
            "display ICC is probed in fotella-image",
        ),
        display_bounds: CapabilityReport::unavailable(
            Capability::DisplayBounds,
            UnavailableReason::NotProbed,
            "display bounds are probed in fotella-image",
        ),
        trash: probe_trash(),
        open: probe_open(),
        reveal: probe_reveal(),
        gpu_adapter: probe_gpu_adapter(),
        print_spool: probe_print_spool(),
        worker_rss: CapabilityReport::unavailable(
            Capability::WorkerRss,
            UnavailableReason::NotProbed,
            "the per-process RSS reader lives in fotella-image (raw/isolated.rs)",
        ),
        thumbnail_cache: probe_cache_dir(cache_dir),
        free_disk: probe_free_disk(disk_dir),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_unique_snake_case() {
        let keys: Vec<&str> = Capability::ALL.iter().map(Capability::key).collect();
        for k in &keys {
            assert!(k.chars().all(|c| c.is_ascii_lowercase() || c == '_'), "{k}");
        }
        let mut sorted = keys.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), keys.len());
    }

    #[test]
    fn empty_detail_is_replaced() {
        let u = Unavailable::new(UnavailableReason::Failed, "  ");
        assert!(!u.detail.trim().is_empty());
    }

    #[test]
    fn classify_table() {
        assert_eq!(
            classify_adapter("llvmpipe (LLVM 17.0.6, 256 bits)", None, None),
            AdapterClass::Software
        );
        assert_eq!(
            classify_adapter("Microsoft Basic Render Driver", Some(0x1414), None),
            AdapterClass::Software
        );
        assert_eq!(
            classify_adapter("SVGA3D; build: RELEASE", Some(0x15AD), None),
            AdapterClass::Paravirtual
        );
        assert_eq!(
            classify_adapter("", Some(0x15AD), None),
            AdapterClass::Paravirtual
        );
        assert_eq!(
            classify_adapter("virgl", Some(0x1AF4), None),
            AdapterClass::Paravirtual
        );
        // [claude-code 2026-10-31] a macOS guest's Metal adapter.
        assert_eq!(
            classify_adapter("Apple Paravirtual device", Some(0x106B), None),
            AdapterClass::Paravirtual
        );
        assert_eq!(
            classify_adapter("Apple M2", Some(0x106B), None),
            AdapterClass::Hardware
        );
        assert_eq!(
            classify_adapter("NVIDIA GeForce RTX 4090", Some(0x10DE), None),
            AdapterClass::Hardware
        );
        assert_eq!(classify_adapter("", None, None), AdapterClass::Unknown);
        assert_eq!(
            classify_adapter("Mystery", None, Some("Cpu")),
            AdapterClass::Software
        );
        assert_eq!(
            classify_adapter("Mystery", None, Some("DiscreteGpu")),
            AdapterClass::Unknown
        );
    }

    #[test]
    fn gpu_fallback_maps_to_unsupported() {
        let gpu = crate::resolve_backend(crate::ComputeBackend::Gpu);
        let u = backend_gpu_unavailable(&gpu).expect("gpu request falls back");
        assert_eq!(u.reason, UnavailableReason::Unsupported);
        assert_eq!(u.detail, crate::GPU_UNAVAILABLE_REASON);
        assert_eq!(
            backend_gpu_unavailable(&crate::resolve_backend(crate::ComputeBackend::Cpu)),
            None
        );
    }

    #[test]
    fn rss_report_types_each_path() {
        let r = rss_report(10, "test", None);
        assert!(
            matches!(&r.status, CapabilityStatus::Unavailable(u) if u.reason == UnavailableReason::Unsupported)
        );
        let none = || None;
        let r = rss_report(10, "test", Some(&none));
        assert!(
            matches!(&r.status, CapabilityStatus::Unavailable(u) if u.reason == UnavailableReason::Failed)
        );
        let some = || Some(7);
        let r = rss_report(10, "test", Some(&some));
        assert_eq!(
            r.status,
            CapabilityStatus::Available(RssCeiling {
                ceiling_bytes: 10,
                measured_bytes: Some(7),
                source: "test"
            })
        );
    }

    #[test]
    fn ci_line_shape() {
        let r = gpu_report_from_identity("Apple M2", Some(0x106B), None, "metal", None);
        assert_eq!(
            r.ci_line(),
            format!(
                "capability=gpu_adapter os={} status=available class=hardware backend=metal vendor=0x106b device=- name=Apple_M2",
                std::env::consts::OS
            )
        );
        let r = probe_gpu_adapter();
        assert!(
            r.ci_line()
                .ends_with("status=unavailable reason=not_probed"),
            "{}",
            r.ci_line()
        );
    }
}
