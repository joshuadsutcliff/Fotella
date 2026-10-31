//! One resident-pixel memory budget shared by decode, render, caches and queues.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock, RwLockReadGuard, RwLockWriteGuard, Weak};

/// Number of bytes in the mebibytes used by the settings surface.
pub const MIB: u64 = 1024 * 1024;
/// Resident thumbnails may occupy one eighth of the shared pixel budget.
pub const THUMBNAIL_SHARE_DIVISOR: u64 = 8;

/// The kind of resident allocation covered by a lease.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryKind {
    Decode,
    CpuPixels,
    CpuScratch,
    Gpu,
    ResidentThumbnail,
    SharedOrMapped,
    Queue,
}

impl MemoryKind {
    const COUNT: usize = 7;

    const fn index(self) -> usize {
        match self {
            Self::Decode => 0,
            Self::CpuPixels => 1,
            Self::CpuScratch => 2,
            Self::Gpu => 3,
            Self::ResidentThumbnail => 4,
            Self::SharedOrMapped => 5,
            Self::Queue => 6,
        }
    }
}

/// A rejected lease or checked byte calculation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryError {
    ArithmeticOverflow {
        context: &'static str,
    },
    BudgetExceeded {
        requested_bytes: u64,
        active_bytes: u64,
        budget_bytes: u64,
    },
    ShareExceeded {
        kind: MemoryKind,
        requested_bytes: u64,
        active_kind_bytes: u64,
        share_bytes: u64,
    },
    InsufficientTemporaryDisk {
        required_bytes: u64,
        available_bytes: u64,
    },
    /// The job must spill, and the free space on the temporary-file
    /// filesystem could not be read on this platform or path.
    TemporaryDiskUnmeasured {
        required_bytes: u64,
    },
}

impl std::fmt::Display for MemoryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ArithmeticOverflow { context } => {
                write!(f, "memory byte calculation overflowed: {context}")
            }
            Self::BudgetExceeded {
                requested_bytes,
                active_bytes,
                budget_bytes,
            } => write!(
                f,
                "memory request of {requested_bytes} bytes with {active_bytes} bytes active exceeds the {budget_bytes} byte budget"
            ),
            Self::ShareExceeded {
                kind,
                requested_bytes,
                active_kind_bytes,
                share_bytes,
            } => write!(
                f,
                "{kind:?} request of {requested_bytes} bytes with {active_kind_bytes} bytes active exceeds its {share_bytes} byte share"
            ),
            Self::InsufficientTemporaryDisk {
                required_bytes,
                available_bytes,
            } => write!(
                f,
                "full-resolution tiled work needs {required_bytes} temporary bytes, but {available_bytes} bytes are available"
            ),
            Self::TemporaryDiskUnmeasured { required_bytes } => write!(
                f,
                "full-resolution tiled work needs {required_bytes} temporary bytes, and the free space on the temporary disk cannot be measured on this system"
            ),
        }
    }
}

impl std::error::Error for MemoryError {}

#[derive(Debug, Default)]
struct Accounting {
    active_bytes: u64,
    peak_bytes: u64,
    granted_bytes: u64,
    returned_bytes: u64,
    grant_events: u64,
    return_events: u64,
    leases_opened: u64,
    leases_closed: u64,
    active_leases: u64,
    active_by_kind: [u64; MemoryKind::COUNT],
}

/// Something that holds evictable resident pixels: a resident thumbnail cache
/// or a decoded-preview cache. The governor calls every registered hook when
/// a plan's first pressure step runs.
pub trait PressureRelief: Send + Sync {
    /// Drop every evictable resident buffer and its lease, and return the
    /// bytes released.
    fn relieve(&self) -> u64;
}

struct Inner {
    budget_bytes: AtomicU64,
    accounting: Mutex<Accounting>,
    /// Decode and render jobs hold this shared. A plan that serializes decode
    /// and render holds it exclusively, so no other such job overlaps it.
    jobs: RwLock<()>,
    relief: Mutex<Vec<Weak<dyn PressureRelief>>>,
}

impl std::fmt::Debug for Inner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Inner")
            .field("budget_bytes", &self.budget_bytes)
            .field("accounting", &self.accounting)
            .finish_non_exhaustive()
    }
}

/// A snapshot that proves the governor's current and lifetime accounting.
///
/// Two kinds of counter are kept apart. `grant_events` and `return_events`
/// count byte adjustments: a lease's creation and every [`MemoryLease::upgrade_to`]
/// is a grant event, and every [`MemoryLease::shrink_to`] and the final return
/// is a return event, so the two need not be equal for a leak-free run.
/// `leases_opened`, `leases_closed` and `active_leases` count lease lifetimes
/// only: creation opens a lease, its final return or drop closes it, and
/// nothing else changes them. A run leaks nothing when `active_bytes` is zero,
/// `granted_bytes` equals `returned_bytes`, and `active_leases` is zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemorySnapshot {
    pub budget_bytes: u64,
    pub active_bytes: u64,
    pub peak_bytes: u64,
    pub granted_bytes: u64,
    pub returned_bytes: u64,
    pub grant_events: u64,
    pub return_events: u64,
    pub leases_opened: u64,
    pub leases_closed: u64,
    pub active_leases: u64,
}

impl MemorySnapshot {
    /// True when no byte and no lease is outstanding and every granted byte
    /// came back: the leak invariant.
    pub fn is_settled(&self) -> bool {
        self.active_bytes == 0
            && self.granted_bytes == self.returned_bytes
            && self.active_leases == 0
            && self.leases_opened == self.leases_closed
    }
}

/// A non-governed estimate reported beside exact resident leases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryEstimateKind {
    DecoderInternal,
    ColourTransformTables,
    GpuDriverPadding,
    ThreadStacksAndUi,
    SqliteAndOsCaches,
}

/// One labelled estimate. Estimated bytes never enter admission arithmetic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryEstimate {
    pub kind: MemoryEstimateKind,
    pub bytes: u64,
}

/// Diagnostics keep exact leases and estimates in separate fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryReport {
    pub exact: MemorySnapshot,
    pub estimated: Vec<MemoryEstimate>,
}

/// The one admission authority for resident pixel work.
#[derive(Clone, Debug)]
pub struct MemoryGovernor {
    inner: Arc<Inner>,
}

impl MemoryGovernor {
    pub fn new(budget_bytes: u64) -> Result<Self, MemoryError> {
        if budget_bytes == 0 {
            return Err(MemoryError::BudgetExceeded {
                requested_bytes: 1,
                active_bytes: 0,
                budget_bytes: 0,
            });
        }
        Ok(Self {
            inner: Arc::new(Inner {
                budget_bytes: AtomicU64::new(budget_bytes),
                accounting: Mutex::new(Accounting::default()),
                jobs: RwLock::new(()),
                relief: Mutex::new(Vec::new()),
            }),
        })
    }

    pub fn budget_bytes(&self) -> u64 {
        self.inner.budget_bytes.load(Ordering::Acquire)
    }

    pub fn thumbnail_share_bytes(&self) -> u64 {
        self.budget_bytes() / THUMBNAIL_SHARE_DIVISOR
    }

    /// Change the one ceiling. A reduction below live leases is refused, so
    /// callers can evict caches first and retry without breaking accounting.
    pub fn set_budget_bytes(&self, budget_bytes: u64) -> Result<(), MemoryError> {
        let state = self
            .inner
            .accounting
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if budget_bytes == 0 || state.active_bytes > budget_bytes {
            return Err(MemoryError::BudgetExceeded {
                requested_bytes: 0,
                active_bytes: state.active_bytes,
                budget_bytes,
            });
        }
        self.inner
            .budget_bytes
            .store(budget_bytes, Ordering::Release);
        Ok(())
    }

    pub fn try_acquire(&self, kind: MemoryKind, bytes: u64) -> Result<MemoryLease, MemoryError> {
        self.try_acquire_with_share(kind, bytes, None)
    }

    pub fn try_acquire_thumbnail(&self, bytes: u64) -> Result<MemoryLease, MemoryError> {
        self.try_acquire_with_share(
            MemoryKind::ResidentThumbnail,
            bytes,
            Some(self.thumbnail_share_bytes()),
        )
    }

    fn try_acquire_with_share(
        &self,
        kind: MemoryKind,
        bytes: u64,
        share_bytes: Option<u64>,
    ) -> Result<MemoryLease, MemoryError> {
        let mut state = self
            .inner
            .accounting
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        admit(&mut state, self.budget_bytes(), kind, bytes, share_bytes)?;
        state.leases_opened = state.leases_opened.saturating_add(1);
        state.active_leases = state.active_leases.saturating_add(1);
        Ok(MemoryLease {
            governor: self.clone(),
            kind,
            bytes,
            share_bytes,
            active: true,
        })
    }

    pub fn snapshot(&self) -> MemorySnapshot {
        let state = self
            .inner
            .accounting
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        MemorySnapshot {
            budget_bytes: self.budget_bytes(),
            active_bytes: state.active_bytes,
            peak_bytes: state.peak_bytes,
            granted_bytes: state.granted_bytes,
            returned_bytes: state.returned_bytes,
            grant_events: state.grant_events,
            return_events: state.return_events,
            leases_opened: state.leases_opened,
            leases_closed: state.leases_closed,
            active_leases: state.active_leases,
        }
    }

    /// Budget bytes not held by any live lease.
    pub fn available_bytes(&self) -> u64 {
        let active = self
            .inner
            .accounting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active_bytes;
        self.budget_bytes().saturating_sub(active)
    }

    /// Register a cache whose resident buffers [`Self::relieve_pressure`]
    /// may evict. The governor keeps a weak reference, so dropping the cache
    /// unregisters it.
    pub fn register_relief(&self, relief: &Arc<dyn PressureRelief>) {
        self.inner
            .relief
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Arc::downgrade(relief));
    }

    /// Run every registered relief hook and return the bytes they released.
    pub fn relieve_pressure(&self) -> u64 {
        let hooks: Vec<Arc<dyn PressureRelief>> = {
            let mut relief = self.inner.relief.lock().unwrap_or_else(|e| e.into_inner());
            relief.retain(|hook| hook.strong_count() > 0);
            relief.iter().filter_map(Weak::upgrade).collect()
        };
        hooks.iter().map(|hook| hook.relieve()).sum()
    }

    /// Hold while running an ordinary decode or render job.
    pub fn shared_job(&self) -> RwLockReadGuard<'_, ()> {
        self.inner.jobs.read().unwrap_or_else(|e| e.into_inner())
    }

    /// [`Self::shared_job`] without waiting.
    pub fn try_shared_job(&self) -> Option<RwLockReadGuard<'_, ()>> {
        match self.inner.jobs.try_read() {
            Ok(guard) => Some(guard),
            Err(std::sync::TryLockError::Poisoned(e)) => Some(e.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        }
    }

    /// Hold while running a job whose plan serializes decode and render:
    /// waits for running jobs to finish and keeps new ones out.
    pub fn exclusive_job(&self) -> RwLockWriteGuard<'_, ()> {
        self.inner.jobs.write().unwrap_or_else(|e| e.into_inner())
    }

    /// [`Self::exclusive_job`] without waiting.
    pub fn try_exclusive_job(&self) -> Option<RwLockWriteGuard<'_, ()>> {
        match self.inner.jobs.try_write() {
            Ok(guard) => Some(guard),
            Err(std::sync::TryLockError::Poisoned(e)) => Some(e.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        }
    }

    pub fn active_bytes_for(&self, kind: MemoryKind) -> u64 {
        self.inner
            .accounting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active_by_kind[kind.index()]
    }

    pub fn report(&self, estimated: impl IntoIterator<Item = MemoryEstimate>) -> MemoryReport {
        MemoryReport {
            exact: self.snapshot(),
            estimated: estimated.into_iter().collect(),
        }
    }
}

fn admit(
    state: &mut Accounting,
    budget_bytes: u64,
    kind: MemoryKind,
    bytes: u64,
    share_bytes: Option<u64>,
) -> Result<(), MemoryError> {
    let next_kind = state.active_by_kind[kind.index()]
        .checked_add(bytes)
        .ok_or(MemoryError::ArithmeticOverflow {
            context: "active bytes for allocation kind",
        })?;
    if let Some(share) = share_bytes.filter(|share| next_kind > *share) {
        return Err(MemoryError::ShareExceeded {
            kind,
            requested_bytes: bytes,
            active_kind_bytes: state.active_by_kind[kind.index()],
            share_bytes: share,
        });
    }
    let next = state
        .active_bytes
        .checked_add(bytes)
        .ok_or(MemoryError::ArithmeticOverflow {
            context: "active resident bytes",
        })?;
    if next > budget_bytes {
        return Err(MemoryError::BudgetExceeded {
            requested_bytes: bytes,
            active_bytes: state.active_bytes,
            budget_bytes,
        });
    }
    let granted_bytes =
        state
            .granted_bytes
            .checked_add(bytes)
            .ok_or(MemoryError::ArithmeticOverflow {
                context: "lifetime granted bytes",
            })?;
    state.active_bytes = next;
    state.active_by_kind[kind.index()] = next_kind;
    state.peak_bytes = state.peak_bytes.max(next);
    state.granted_bytes = granted_bytes;
    state.grant_events = state.grant_events.saturating_add(1);
    Ok(())
}

fn give_back(inner: &Inner, kind: MemoryKind, bytes: u64) {
    let mut state = inner.accounting.lock().unwrap_or_else(|e| e.into_inner());
    state.active_bytes = state
        .active_bytes
        .checked_sub(bytes)
        .expect("lease return cannot exceed active bytes");
    state.active_by_kind[kind.index()] = state.active_by_kind[kind.index()]
        .checked_sub(bytes)
        .expect("lease return cannot exceed active kind bytes");
    state.returned_bytes = state
        .returned_bytes
        .checked_add(bytes)
        .expect("lifetime returned-byte counter overflowed");
    state.return_events = state.return_events.saturating_add(1);
}

fn close_lease(inner: &Inner) {
    let mut state = inner.accounting.lock().unwrap_or_else(|e| e.into_inner());
    state.active_leases = state
        .active_leases
        .checked_sub(1)
        .expect("lease close cannot exceed open leases");
    state.leases_closed = state.leases_closed.saturating_add(1);
}

/// A byte-exact resident allocation grant. Drop returns its remaining bytes.
pub struct MemoryLease {
    governor: MemoryGovernor,
    kind: MemoryKind,
    bytes: u64,
    share_bytes: Option<u64>,
    active: bool,
}

impl std::fmt::Debug for MemoryLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryLease")
            .field("kind", &self.kind)
            .field("bytes", &self.bytes)
            .field("active", &self.active)
            .finish()
    }
}

impl MemoryLease {
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn kind(&self) -> MemoryKind {
        self.kind
    }

    /// Grow this lease in place. Only the difference is admitted, so a probe
    /// lease upgraded for decode holds `max(probe, decode)`, never their sum.
    pub fn upgrade_to(&mut self, bytes: u64) -> Result<(), MemoryError> {
        if bytes <= self.bytes {
            return Ok(());
        }
        let additional = bytes - self.bytes;
        let mut state = self
            .governor
            .inner
            .accounting
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        admit(
            &mut state,
            self.governor.budget_bytes(),
            self.kind,
            additional,
            self.share_bytes,
        )?;
        self.bytes = bytes;
        Ok(())
    }

    /// Return part of a lease when a large phase ends but the allocation job
    /// still owns a smaller buffer.
    pub fn shrink_to(&mut self, bytes: u64) {
        assert!(bytes <= self.bytes, "shrink target exceeds lease");
        let returned = self.bytes - bytes;
        if returned > 0 {
            give_back(&self.governor.inner, self.kind, returned);
            self.bytes = bytes;
        }
    }

    /// Return the complete lease before lexical scope exit.
    pub fn release(mut self) {
        self.return_remaining();
    }

    fn return_remaining(&mut self) {
        if self.active {
            give_back(&self.governor.inner, self.kind, self.bytes);
            close_lease(&self.governor.inner);
            self.bytes = 0;
            self.active = false;
        }
    }
}

impl Drop for MemoryLease {
    fn drop(&mut self) {
        self.return_remaining();
    }
}

/// Ordered actions chosen when a contiguous image does not fit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PressureStep {
    EvictDecodedPreviewsAndResidentThumbnails,
    SerializeDecodeAndRender,
    LowerInteractiveProxy { width: u32, height: u32 },
    UseTiles { edge: u32, halo: u32 },
    SpillIntermediates { temporary_bytes: u64 },
    StreamFullResolutionExport,
}

/// The pixel-storage path selected by the pressure planner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelPath {
    Contiguous,
    Proxy { width: u32, height: u32 },
    Tiled { edge: u32, halo: u32 },
}

/// A complete and user-reportable pressure decision.
///
/// `peak_bytes` is the peak-live lease schedule of the selected path, derived
/// from the operation schedule, and it was admitted against the budget less
/// `retained_bytes` before the decision was returned. Executing the decision
/// takes the leases the schedule describes and no others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PressureDecision {
    pub path: PixelPath,
    pub peak_bytes: u64,
    pub retained_bytes: u64,
    pub width: u32,
    pub height: u32,
    pub interactive: bool,
    pub full_export: bool,
    pub steps: Vec<PressureStep>,
}

impl PressureDecision {
    pub fn preview_label(&self) -> Option<String> {
        match self.path {
            PixelPath::Proxy { width, height } => {
                Some(format!("Preview {width} x {height} (memory proxy)"))
            }
            _ => None,
        }
    }

    /// Whether the plan includes `step`'s kind of action.
    pub fn has_step(&self, wanted: fn(&PressureStep) -> bool) -> bool {
        self.steps.iter().any(wanted)
    }
}

/// The peak-live bytes, halo and temporary disk of a job on spilled tiles of
/// one edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TiledCost {
    pub halo: u32,
    pub peak_bytes: u64,
    pub temporary_bytes: u64,
}

/// What a job costs on each pixel path. Implementations derive every figure
/// from the leases the job's passes take, not from a per-pixel coefficient.
pub trait WorkCost {
    /// Peak leased bytes of the whole job on contiguous storage.
    fn contiguous_peak(&self) -> Result<u64, MemoryError>;
    /// Peak leased bytes of an interactive proxy of `width` by `height`.
    fn proxy_peak(&self, width: u32, height: u32) -> Result<u64, MemoryError>;
    /// The job on spilled tiles of `edge`, or `None` when that edge cannot
    /// carry the job's largest halo.
    fn tiled(&self, edge: u32) -> Result<Option<TiledCost>, MemoryError>;
}

/// The shape of a job, independent of what its passes cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkRequest<'a> {
    pub width: u32,
    pub height: u32,
    pub interactive: bool,
    pub full_export: bool,
    /// Bytes the job's source already holds under a lease for the whole run,
    /// such as a decoded RAW frame. They are part of the budget the plan must
    /// leave room for.
    pub retained_bytes: u64,
    pub available_temporary_bytes: u64,
    /// Tile edges to try, largest first.
    pub tile_edges: &'a [u32],
}

/// Free bytes available to this user on the filesystem holding `dir`, for
/// the planner's spill check, read with `statvfs` on Unix and
/// `GetDiskFreeSpaceExW` on Windows. `None` when the query fails or on a
/// target with neither; pass planning errors through [`disk_refusal`] so that
/// case is its own typed refusal.
pub fn free_disk_bytes(dir: &std::path::Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
        // SAFETY: `path` is a NUL-terminated string that outlives the call,
        // and `stat` is a properly aligned, writable `statvfs` the call fills.
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::statvfs(path.as_ptr(), &mut stat) };
        if rc != 0 {
            return None;
        }
        #[allow(clippy::unnecessary_cast)]
        (stat.f_bavail as u64).checked_mul(stat.f_frsize as u64)
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let path: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut available: u64 = 0;
        // SAFETY: `path` is a NUL-terminated wide string that outlives the
        // call, `available` is a writable u64, and the two totals the call
        // may skip are passed as null.
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                path.as_ptr(),
                &mut available,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(available)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = dir;
        None
    }
}

/// A planning refusal, named for what the caller knew about the temporary
/// disk. A caller whose [`free_disk_bytes`] returned `None` plans with zero
/// free bytes, so a job that must spill is refused; this turns that zero-disk
/// [`MemoryError::InsufficientTemporaryDisk`] into
/// [`MemoryError::TemporaryDiskUnmeasured`], which says the disk is unknown
/// rather than full. Every other error, and every error after a measured
/// disk, is returned unchanged. A job that does not spill is never refused
/// for the disk.
pub fn disk_refusal(measured: Option<u64>, error: MemoryError) -> MemoryError {
    match (measured, error) {
        (None, MemoryError::InsufficientTemporaryDisk { required_bytes, .. }) => {
            MemoryError::TemporaryDiskUnmeasured { required_bytes }
        }
        (_, error) => error,
    }
}

/// Apply the plan's fixed pressure order to `cost` without allocating pixels.
///
/// 1. The whole job fits contiguous: no steps.
/// 2. Otherwise evict decoded previews and resident thumbnails, then
///    serialize decode and render.
/// 3. Interactive work that is not a full export halves the proxy until its
///    schedule fits.
/// 4. Otherwise try each tile edge, largest first, and take the first whose
///    peak fits and whose spill fits the temporary disk. When an edge fits
///    memory but none fits the disk, the typed disk error is returned; when no
///    edge fits memory, the typed budget error is returned. Both come from
///    planning, before any pixel is allocated.
pub fn plan_image_work(
    budget_bytes: u64,
    request: WorkRequest<'_>,
    cost: &dyn WorkCost,
) -> Result<PressureDecision, MemoryError> {
    let refuse = |requested_bytes| MemoryError::BudgetExceeded {
        requested_bytes,
        active_bytes: request.retained_bytes,
        budget_bytes,
    };
    let budget = budget_bytes
        .checked_sub(request.retained_bytes)
        .ok_or_else(|| refuse(0))?;
    let decision = |path, peak_bytes, steps| PressureDecision {
        path,
        peak_bytes,
        retained_bytes: request.retained_bytes,
        width: request.width,
        height: request.height,
        interactive: request.interactive,
        full_export: request.full_export,
        steps,
    };

    let contiguous = cost.contiguous_peak()?;
    if contiguous <= budget {
        return Ok(decision(PixelPath::Contiguous, contiguous, Vec::new()));
    }

    let mut steps = vec![
        PressureStep::EvictDecodedPreviewsAndResidentThumbnails,
        PressureStep::SerializeDecodeAndRender,
    ];

    if request.interactive && !request.full_export {
        let (mut width, mut height) = (request.width, request.height);
        while width > 1 || height > 1 {
            width = (width / 2).max(1);
            height = (height / 2).max(1);
            let bytes = cost.proxy_peak(width, height)?;
            if bytes <= budget {
                steps.push(PressureStep::LowerInteractiveProxy { width, height });
                return Ok(decision(PixelPath::Proxy { width, height }, bytes, steps));
            }
        }
    }

    let mut smallest_peak: Option<u64> = None;
    let mut disk_short: Option<u64> = None;
    for &edge in request.tile_edges {
        let Some(tiled) = cost.tiled(edge)? else {
            continue;
        };
        smallest_peak = Some(smallest_peak.map_or(tiled.peak_bytes, |p| p.min(tiled.peak_bytes)));
        if tiled.peak_bytes > budget {
            continue;
        }
        if tiled.temporary_bytes > request.available_temporary_bytes {
            disk_short.get_or_insert(tiled.temporary_bytes);
            continue;
        }
        steps.push(PressureStep::UseTiles {
            edge,
            halo: tiled.halo,
        });
        if tiled.temporary_bytes > 0 {
            steps.push(PressureStep::SpillIntermediates {
                temporary_bytes: tiled.temporary_bytes,
            });
        }
        if request.full_export {
            steps.push(PressureStep::StreamFullResolutionExport);
        }
        return Ok(decision(
            PixelPath::Tiled {
                edge,
                halo: tiled.halo,
            },
            tiled.peak_bytes,
            steps,
        ));
    }
    if let Some(required_bytes) = disk_short {
        return Err(MemoryError::InsufficientTemporaryDisk {
            required_bytes,
            available_bytes: request.available_temporary_bytes,
        });
    }
    Err(refuse(smallest_peak.unwrap_or(contiguous)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leases_return_exactly_on_success_and_error_paths() {
        // The scratch lease is acquired inside a helper so it drops when the
        // helper returns on the error path, before the outer assert reads the
        // snapshot. That drop-at-return is the behaviour under test.
        fn fail_with_scratch(governor: &MemoryGovernor) -> Result<(), &'static str> {
            let _scratch = governor.try_acquire(MemoryKind::CpuScratch, 300).unwrap();
            Err("synthetic failure")
        }

        let governor = MemoryGovernor::new(1_000).unwrap();
        {
            let _pixels = governor.try_acquire(MemoryKind::CpuPixels, 400).unwrap();
            let result = fail_with_scratch(&governor);
            assert_eq!(result, Err("synthetic failure"));
            assert_eq!(governor.snapshot().active_bytes, 400);
        }
        let snapshot = governor.snapshot();
        assert_eq!(snapshot.active_bytes, 0);
        assert_eq!(snapshot.granted_bytes, snapshot.returned_bytes);
        assert_eq!(snapshot.active_leases, 0);
        assert_eq!((snapshot.leases_opened, snapshot.leases_closed), (2, 2));
    }

    /// An unmeasured disk turns the zero-disk refusal into its own error and
    /// changes nothing else; a measured disk keeps the ordinary refusal.
    #[test]
    fn an_unmeasured_disk_is_its_own_refusal() {
        let short = MemoryError::InsufficientTemporaryDisk {
            required_bytes: 4096,
            available_bytes: 0,
        };
        assert_eq!(
            disk_refusal(None, short.clone()),
            MemoryError::TemporaryDiskUnmeasured {
                required_bytes: 4096
            }
        );
        assert_eq!(disk_refusal(Some(0), short.clone()), short);
        let over = MemoryError::BudgetExceeded {
            requested_bytes: 2,
            active_bytes: 0,
            budget_bytes: 1,
        };
        assert_eq!(disk_refusal(None, over.clone()), over);
        // The query answers wherever it is implemented, for a directory that
        // exists.
        if cfg!(any(unix, windows)) {
            assert!(free_disk_bytes(&std::env::temp_dir()).is_some());
        }
    }

    /// Byte-adjustment events are not lease lifetimes. A shrunk lease records
    /// two return events and an upgraded one two grant events, so equal event
    /// counts would be an accident; the lease counters are the leak check.
    #[test]
    fn lease_lifetimes_are_counted_apart_from_byte_adjustments() {
        let governor = MemoryGovernor::new(1_000).unwrap();
        let mut lease = governor.try_acquire(MemoryKind::CpuPixels, 800).unwrap();
        assert_eq!(governor.snapshot().active_leases, 1);
        lease.shrink_to(300);
        drop(lease);
        let s = governor.snapshot();
        assert_eq!((s.grant_events, s.return_events), (1, 2));
        assert_eq!(
            (s.leases_opened, s.leases_closed, s.active_leases),
            (1, 1, 0)
        );
        assert!(s.is_settled());

        let mut lease = governor.try_acquire(MemoryKind::Decode, 200).unwrap();
        lease.upgrade_to(900).unwrap();
        let held = governor.snapshot();
        assert_eq!((held.active_bytes, held.active_leases), (900, 1));
        assert!(!held.is_settled());
        lease.release();
        let s = governor.snapshot();
        assert_eq!((s.grant_events, s.return_events), (3, 3));
        assert_eq!(
            (s.leases_opened, s.leases_closed, s.active_leases),
            (2, 2, 0)
        );
        assert_eq!(s.active_bytes, 0);
        assert_eq!(s.granted_bytes, s.returned_bytes);
        assert!(s.is_settled());

        // An upgrade followed by a drop: grant events 2, return events 1, yet
        // nothing is outstanding.
        let governor = MemoryGovernor::new(1_000).unwrap();
        let mut lease = governor.try_acquire(MemoryKind::Decode, 100).unwrap();
        lease.upgrade_to(400).unwrap();
        drop(lease);
        let s = governor.snapshot();
        assert_eq!((s.grant_events, s.return_events), (2, 1));
        assert_eq!(s.active_leases, 0);
        assert!(s.is_settled());
    }

    #[test]
    fn decode_upgrade_holds_the_maximum_instead_of_the_sum() {
        let governor = MemoryGovernor::new(1_000).unwrap();
        let mut lease = governor.try_acquire(MemoryKind::Decode, 650).unwrap();
        lease.upgrade_to(520).unwrap();
        assert_eq!(governor.snapshot().active_bytes, 650);
        lease.upgrade_to(800).unwrap();
        assert_eq!(governor.snapshot().active_bytes, 800);
        assert_eq!(governor.snapshot().peak_bytes, 800);
        drop(lease);
        assert_eq!(governor.snapshot().active_bytes, 0);
    }

    #[test]
    fn thumbnail_share_is_part_of_the_one_budget() {
        let governor = MemoryGovernor::new(800).unwrap();
        let _pixels = governor.try_acquire(MemoryKind::CpuPixels, 650).unwrap();
        let _thumb = governor.try_acquire_thumbnail(100).unwrap();
        assert!(matches!(
            governor.try_acquire_thumbnail(1),
            Err(MemoryError::ShareExceeded { .. })
        ));
        assert!(matches!(
            governor.try_acquire(MemoryKind::CpuScratch, 51),
            Err(MemoryError::BudgetExceeded { .. })
        ));
    }

    /// A cost model with fixed figures, so the order itself is under test.
    struct Fixed {
        contiguous: u64,
        proxy_per_pixel: u64,
        tile: fn(u32) -> Option<TiledCost>,
    }

    impl WorkCost for Fixed {
        fn contiguous_peak(&self) -> Result<u64, MemoryError> {
            Ok(self.contiguous)
        }
        fn proxy_peak(&self, width: u32, height: u32) -> Result<u64, MemoryError> {
            Ok(u64::from(width) * u64::from(height) * self.proxy_per_pixel)
        }
        fn tiled(&self, edge: u32) -> Result<Option<TiledCost>, MemoryError> {
            Ok((self.tile)(edge))
        }
    }

    fn by_edge(edge: u32) -> Option<TiledCost> {
        (edge > 8).then_some(TiledCost {
            halo: 8,
            peak_bytes: u64::from(edge) * 1_000,
            temporary_bytes: 900 + u64::from(edge),
        })
    }

    #[test]
    fn pressure_order_reports_proxy_then_tiles_and_typed_failures() {
        let cost = Fixed {
            contiguous: 2_400_000_000,
            proxy_per_pixel: 24,
            tile: by_edge,
        };
        let edges = [4096, 2048, 1024, 8];
        let interactive = WorkRequest {
            width: 10_000,
            height: 10_000,
            interactive: true,
            full_export: false,
            retained_bytes: 0,
            available_temporary_bytes: 0,
            tile_edges: &edges,
        };
        let proxy = plan_image_work(256 << 20, interactive, &cost).unwrap();
        assert_eq!(
            proxy.path,
            PixelPath::Proxy {
                width: 2500,
                height: 2500
            }
        );
        assert_eq!(
            proxy.steps[..2],
            [
                PressureStep::EvictDecodedPreviewsAndResidentThumbnails,
                PressureStep::SerializeDecodeAndRender
            ]
        );
        assert!(proxy.preview_label().unwrap().contains("memory proxy"));

        // The largest edge whose peak fits the budget is chosen.
        let export = WorkRequest {
            interactive: false,
            full_export: true,
            available_temporary_bytes: 1 << 40,
            ..interactive
        };
        let tiled = plan_image_work(3_000_000, export, &cost).unwrap();
        assert_eq!(
            tiled.path,
            PixelPath::Tiled {
                edge: 2048,
                halo: 8
            }
        );
        assert_eq!(tiled.peak_bytes, 2_048_000);
        assert_eq!(
            tiled.steps.last(),
            Some(&PressureStep::StreamFullResolutionExport)
        );

        // Bytes the source retains shrink the room the plan may use.
        let retained = WorkRequest {
            retained_bytes: 1_500_000,
            ..export
        };
        let smaller = plan_image_work(3_000_000, retained, &cost).unwrap();
        assert_eq!(
            smaller.path,
            PixelPath::Tiled {
                edge: 1024,
                halo: 8
            }
        );

        // A smaller edge spills less, so short disk moves to a smaller edge
        // first; when no edge that fits memory fits the disk, the typed disk
        // error reports the largest such edge's requirement.
        let short_disk = WorkRequest {
            available_temporary_bytes: 2_000,
            ..export
        };
        let moved = plan_image_work(3_000_000, short_disk, &cost).unwrap();
        assert_eq!(
            moved.path,
            PixelPath::Tiled {
                edge: 1024,
                halo: 8
            }
        );
        let no_disk = WorkRequest {
            available_temporary_bytes: 1_500,
            ..export
        };
        assert_eq!(
            plan_image_work(3_000_000, no_disk, &cost),
            Err(MemoryError::InsufficientTemporaryDisk {
                required_bytes: 2_948,
                available_bytes: 1_500
            })
        );

        // No edge fits: the typed budget error comes from planning.
        assert_eq!(
            plan_image_work(500_000, export, &cost),
            Err(MemoryError::BudgetExceeded {
                requested_bytes: 1_024_000,
                active_bytes: 0,
                budget_bytes: 500_000
            })
        );
    }

    #[test]
    fn exclusive_job_excludes_shared_jobs_and_relief_runs_registered_hooks() {
        struct Cache(Mutex<Option<MemoryLease>>);
        impl PressureRelief for Cache {
            fn relieve(&self) -> u64 {
                self.0.lock().unwrap().take().map_or(0, |lease| {
                    let bytes = lease.bytes();
                    drop(lease);
                    bytes
                })
            }
        }
        let governor = MemoryGovernor::new(1_000).unwrap();
        let cache: Arc<dyn PressureRelief> = Arc::new(Cache(Mutex::new(Some(
            governor.try_acquire_thumbnail(100).unwrap(),
        ))));
        governor.register_relief(&cache);
        assert_eq!(governor.available_bytes(), 900);
        assert_eq!(governor.relieve_pressure(), 100);
        assert_eq!(governor.available_bytes(), 1_000);
        drop(cache);
        assert_eq!(governor.relieve_pressure(), 0);

        let shared = governor.shared_job();
        assert!(governor.try_exclusive_job().is_none());
        drop(shared);
        let exclusive = governor.exclusive_job();
        assert!(governor.try_shared_job().is_none());
        drop(exclusive);
        assert!(governor.try_shared_job().is_some());
    }
}
