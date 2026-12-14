//! One resident-pixel memory budget shared by decode, render, caches and queues.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use crate::cancel::CancelToken;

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
    /// The one lease an admission permit holds on its parent governor for
    /// the whole peak of a job. The job's own leases are drawn from it, never
    /// counted a second time.
    Reserved,
}

impl MemoryKind {
    const COUNT: usize = 8;

    const fn index(self) -> usize {
        match self {
            Self::Decode => 0,
            Self::CpuPixels => 1,
            Self::CpuScratch => 2,
            Self::Gpu => 3,
            Self::ResidentThumbnail => 4,
            Self::SharedOrMapped => 5,
            Self::Queue => 6,
            Self::Reserved => 7,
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
    /// Reserved bytes still owned by a live admission permit. Reserved bytes
    /// beyond this figure belong to finished jobs whose output is still
    /// resident, so they are retained bytes, not a wait that will end.
    live_permit_bytes: u64,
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
    /// Decode and render jobs hold this shared, one unit of work at a time. A
    /// plan that serializes decode and render holds it exclusively, so no
    /// other such job overlaps it.
    gate: Gate,
    relief: Mutex<Vec<Weak<dyn PressureRelief>>>,
    /// Set on a permit's child governor: the lease on the parent that backs
    /// this governor's whole budget. It lives as long as any lease drawn from
    /// the child, so resident output stays accounted on the parent.
    reservation: Mutex<Option<MemoryLease>>,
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
                gate: Gate::default(),
                relief: Mutex::new(Vec::new()),
                reservation: Mutex::new(None),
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
    ///
    /// A thread that already holds a shared job on this governor is covered:
    /// a nested call returns at once and never queues behind a waiting
    /// exclusive job. A thread that holds the exclusive job and asks for the
    /// shared one panics, because it would wait for itself. A thread other
    /// than the holder is not covered; hand it
    /// [`SharedJob::coverage`] and [`Self::shared_job_under`], or give it the
    /// governor of an [`AdmissionPermit`].
    pub fn shared_job(&self) -> SharedJob<'_> {
        SharedJob {
            hold: self
                .inner
                .acquire_shared(None, None)
                .expect("an unbounded wait has no deadline and no token"),
            _governor: PhantomData,
        }
    }

    /// [`Self::shared_job`] without waiting. A queued exclusive job keeps
    /// new shared jobs out, so this is `None` while one waits.
    pub fn try_shared_job(&self) -> Option<SharedJob<'_>> {
        self.inner.try_shared().map(|hold| SharedJob {
            hold,
            _governor: PhantomData,
        })
    }

    /// A shared job for a thread that runs inside the scope of `coverage`'s
    /// shared job. It returns at once, takes no gate state and cannot queue
    /// behind an exclusive waiter.
    ///
    /// # Panics
    ///
    /// When `coverage` belongs to another governor.
    pub fn shared_job_under<'a>(&'a self, coverage: &JobCoverage<'_>) -> SharedJob<'a> {
        assert!(
            Arc::ptr_eq(coverage.inner, &self.inner),
            "a job coverage belongs to one governor"
        );
        SharedJob {
            hold: SharedHold::new(self.inner.clone(), false),
            _governor: PhantomData,
        }
    }

    /// Hold while running a job whose plan serializes decode and render:
    /// waits for running jobs to finish and keeps new ones out. Waiters are
    /// served in arrival order.
    ///
    /// # Panics
    ///
    /// When the calling thread already holds a shared or exclusive job on
    /// this governor, since the wait could never end.
    pub fn exclusive_job(&self) -> ExclusiveJob<'_> {
        ExclusiveJob {
            hold: self
                .inner
                .acquire_exclusive(None, None)
                .expect("an unbounded wait has no deadline and no token"),
            _governor: PhantomData,
        }
    }

    /// [`Self::exclusive_job`] without waiting, and without jumping a queue
    /// of waiting exclusive jobs.
    pub fn try_exclusive_job(&self) -> Option<ExclusiveJob<'_>> {
        self.inner.try_exclusive().map(|hold| ExclusiveJob {
            hold,
            _governor: PhantomData,
        })
    }

    /// Whether an exclusive job is queued. A shared holder checks this
    /// between units of work and yields (see [`UnitGuard::yield_unit`]).
    pub fn exclusive_waiting(&self) -> bool {
        !self.inner.lock_gate().queue.is_empty()
    }

    /// Reserve `request.peak_bytes` for one job before it decodes anything,
    /// and wait cancellably for the gate. See [`AdmissionPermit`].
    ///
    /// The reserve is one atomic step under the accounting lock, so two jobs
    /// that each saw enough free bytes cannot both spend them. On a
    /// shortfall: run the relief hooks, take exclusivity, run them again,
    /// then try again, on every pixel path. Bytes that cannot be relieved
    /// stay accounted and can force a refusal. Waiting ends with
    /// [`AdmissionError::Cancelled`] within [`CANCEL_OBSERVE_BOUND`] of the
    /// token being set and with [`AdmissionError::TimedOut`] after
    /// [`ADMISSION_TIMEOUT`].
    pub fn admit(
        &self,
        request: AdmissionRequest,
        cancel: &CancelToken,
    ) -> Result<AdmissionPermit, AdmissionError> {
        self.admit_within(
            request,
            cancel,
            Instant::now() + ADMISSION_TIMEOUT,
            ADMISSION_TIMEOUT,
        )
    }

    /// [`Self::admit`] with an explicit deadline. The permit keeps the span
    /// that was left at the call as its own wait budget for each later unit
    /// and yield.
    pub fn admit_with_deadline(
        &self,
        request: AdmissionRequest,
        cancel: &CancelToken,
        deadline: Instant,
    ) -> Result<AdmissionPermit, AdmissionError> {
        let wait = deadline.saturating_duration_since(Instant::now());
        self.admit_within(request, cancel, deadline, wait)
    }

    fn admit_within(
        &self,
        request: AdmissionRequest,
        cancel: &CancelToken,
        deadline: Instant,
        wait: Duration,
    ) -> Result<AdmissionPermit, AdmissionError> {
        if cancel.is_cancelled() {
            return Err(AdmissionError::Cancelled);
        }
        // A job with no bytes still reserves one, so the child budget is
        // never zero.
        let peak = request.peak_bytes.max(1);
        let mut relieved = 0u64;
        let (lease, escalated, exclusive) = match request.mode {
            AdmissionMode::Shared => {
                let mut lease = self.try_reserve(peak).ok();
                if lease.is_none() {
                    relieved += self.relieve_pressure();
                    lease = self.try_reserve(peak).ok();
                }
                let mut escalated = false;
                if lease.is_none() {
                    let exclusive = self
                        .inner
                        .acquire_exclusive(Some(cancel), Some(deadline))
                        .map_err(WaitEnd::into_error)?;
                    relieved += self.relieve_pressure();
                    lease = self.try_reserve(peak).ok();
                    // A shared job does not keep exclusivity: waiting for
                    // other jobs' credit while holding it would starve them.
                    drop(exclusive);
                    escalated = true;
                }
                let lease = match lease {
                    Some(lease) => lease,
                    None => self.wait_for_credit(peak, cancel, deadline)?,
                };
                (lease, escalated, None)
            }
            AdmissionMode::Exclusive => {
                let exclusive = self
                    .inner
                    .acquire_exclusive(Some(cancel), Some(deadline))
                    .map_err(WaitEnd::into_error)?;
                let mut lease = self.try_reserve(peak).ok();
                for _ in 0..2 {
                    if lease.is_none() {
                        relieved += self.relieve_pressure();
                        lease = self.try_reserve(peak).ok();
                    }
                }
                let lease = match lease {
                    Some(lease) => lease,
                    None => self.wait_for_credit(peak, cancel, deadline)?,
                };
                (lease, true, Some(exclusive))
            }
        };
        let child = MemoryGovernor::new(peak).expect("a clamped peak is never zero");
        *child
            .inner
            .reservation
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(lease);
        Ok(AdmissionPermit {
            parent: self.clone(),
            child,
            mode: request.mode,
            peak_bytes: peak,
            relieved_bytes: relieved,
            escalated,
            wait,
            given_back: AtomicU64::new(0),
            _exclusive: exclusive,
        })
    }

    /// Take `peak` bytes of the one budget as a single lease, atomically.
    fn try_reserve(&self, peak: u64) -> Result<MemoryLease, MemoryError> {
        let mut state = self
            .inner
            .accounting
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        admit(
            &mut state,
            self.budget_bytes(),
            MemoryKind::Reserved,
            peak,
            None,
        )?;
        state.leases_opened = state.leases_opened.saturating_add(1);
        state.active_leases = state.active_leases.saturating_add(1);
        state.live_permit_bytes = state.live_permit_bytes.saturating_add(peak);
        Ok(MemoryLease {
            governor: self.clone(),
            kind: MemoryKind::Reserved,
            bytes: peak,
            share_bytes: None,
            active: true,
        })
    }

    /// Wait, without holding the gate, for other permits to give back credit.
    /// Bytes that no permit will return are a refusal at once; a wait that
    /// only other permits can end is a timeout, never a deadlock.
    fn wait_for_credit(
        &self,
        peak: u64,
        cancel: &CancelToken,
        deadline: Instant,
    ) -> Result<MemoryLease, AdmissionError> {
        loop {
            if let Ok(lease) = self.try_reserve(peak) {
                return Ok(lease);
            }
            let refusal = {
                let state = self
                    .inner
                    .accounting
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let held_elsewhere = state.active_bytes.saturating_sub(state.live_permit_bytes);
                let budget = self.budget_bytes();
                (peak > budget.saturating_sub(held_elsewhere)).then_some(
                    MemoryError::BudgetExceeded {
                        requested_bytes: peak,
                        active_bytes: state.active_bytes,
                        budget_bytes: budget,
                    },
                )
            };
            if let Some(error) = refusal {
                return Err(AdmissionError::Refused(error));
            }
            let gate = self.inner.lock_gate();
            let (_gate, end) = self.inner.pause(gate, Some(cancel), Some(deadline));
            if let Some(end) = end {
                return Err(end.into_error());
            }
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
    give_back_locked(&mut state, kind, bytes);
}

fn give_back_locked(state: &mut Accounting, kind: MemoryKind, bytes: u64) {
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

/// Admission timeout: how long a request waits for the gate and for credit
/// before it reports [`AdmissionError::TimedOut`]. Ruling P6A-I0c, initial
/// policy; per-request override is [`MemoryGovernor::admit_with_deadline`].
pub const ADMISSION_TIMEOUT: Duration = Duration::from_secs(5);
/// A waiter observes a set [`CancelToken`] within this bound.
pub const CANCEL_OBSERVE_BOUND: Duration = Duration::from_millis(250);
/// Longest single sleep of a bounded waiter between token and deadline
/// checks. It is well inside [`CANCEL_OBSERVE_BOUND`].
pub const WAIT_SLICE: Duration = Duration::from_millis(50);
/// Target for one shared unit of work: complete or yield within this long.
/// A measurement target for increment I1, not a guarantee the gate enforces.
pub const SHARED_UNIT_TARGET: Duration = Duration::from_secs(1);

/// Why a bounded wait ended without the thing it waited for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WaitEnd {
    Cancelled,
    TimedOut,
}

impl WaitEnd {
    fn into_error(self) -> AdmissionError {
        match self {
            Self::Cancelled => AdmissionError::Cancelled,
            Self::TimedOut => AdmissionError::TimedOut,
        }
    }
}

#[derive(Default)]
struct GateState {
    /// Shared holds that count against exclusivity.
    shared: usize,
    exclusive: bool,
    /// The thread that took the exclusive hold, to catch a self-wait.
    owner: Option<ThreadId>,
    /// Waiting exclusive tickets in arrival order.
    queue: VecDeque<u64>,
    next_ticket: u64,
}

/// The job gate: a mutex and condition variable rather than a std `RwLock`,
/// which promises no writer preference. Exclusive waiters are served first
/// in, first out, and new shared units are not admitted while one is queued.
#[derive(Default)]
struct Gate {
    state: Mutex<GateState>,
    cv: Condvar,
}

thread_local! {
    /// Shared holds taken on this thread, by gate. A nested request on the
    /// same thread is covered by the outer one and never queues.
    static HELD_SHARED: RefCell<Vec<(usize, u32)>> = const { RefCell::new(Vec::new()) };
}

fn held_depth(key: usize) -> u32 {
    HELD_SHARED.with(|held| {
        held.borrow()
            .iter()
            .find(|(k, _)| *k == key)
            .map_or(0, |(_, depth)| *depth)
    })
}

fn held_adjust(key: usize, up: bool) {
    HELD_SHARED.with(|held| {
        let mut held = held.borrow_mut();
        match held.iter().position(|(k, _)| *k == key) {
            Some(i) if up => held[i].1 += 1,
            Some(i) => {
                held[i].1 -= 1;
                if held[i].1 == 0 {
                    held.swap_remove(i);
                }
            }
            None if up => held.push((key, 1)),
            None => {}
        }
    });
}

impl Inner {
    fn key(self: &Arc<Self>) -> usize {
        Arc::as_ptr(self) as usize
    }

    fn lock_gate(&self) -> MutexGuard<'_, GateState> {
        self.gate.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Sleep on the gate for at most one slice. Cancellation and the
    /// deadline are checked here, by the waiter, not assumed from the lock.
    fn pause<'g>(
        &self,
        guard: MutexGuard<'g, GateState>,
        cancel: Option<&CancelToken>,
        deadline: Option<Instant>,
    ) -> (MutexGuard<'g, GateState>, Option<WaitEnd>) {
        if cancel.is_some_and(CancelToken::is_cancelled) {
            return (guard, Some(WaitEnd::Cancelled));
        }
        let slice = match deadline {
            Some(deadline) => {
                let now = Instant::now();
                if now >= deadline {
                    return (guard, Some(WaitEnd::TimedOut));
                }
                (deadline - now).min(WAIT_SLICE)
            }
            None if cancel.is_some() => WAIT_SLICE,
            None => {
                let guard = self.gate.cv.wait(guard).unwrap_or_else(|e| e.into_inner());
                return (guard, None);
            }
        };
        let (guard, _) = self
            .gate
            .cv
            .wait_timeout(guard, slice)
            .unwrap_or_else(|e| e.into_inner());
        (guard, None)
    }

    fn acquire_shared(
        self: &Arc<Self>,
        cancel: Option<&CancelToken>,
        deadline: Option<Instant>,
    ) -> Result<SharedHold, WaitEnd> {
        let key = self.key();
        if held_depth(key) > 0 {
            return Ok(SharedHold::new(self.clone(), false));
        }
        let me = std::thread::current().id();
        let mut state = self.lock_gate();
        loop {
            if state.exclusive && state.owner == Some(me) {
                drop(state);
                panic!(
                    "a shared job was requested by the thread that holds the exclusive job on the same governor; the wait could never end"
                );
            }
            if !state.exclusive && state.queue.is_empty() {
                state.shared += 1;
                drop(state);
                return Ok(SharedHold::new(self.clone(), true));
            }
            let (next, end) = self.pause(state, cancel, deadline);
            state = next;
            if let Some(end) = end {
                return Err(end);
            }
        }
    }

    fn try_shared(self: &Arc<Self>) -> Option<SharedHold> {
        if held_depth(self.key()) > 0 {
            return Some(SharedHold::new(self.clone(), false));
        }
        let mut state = self.lock_gate();
        if state.exclusive || !state.queue.is_empty() {
            return None;
        }
        state.shared += 1;
        drop(state);
        Some(SharedHold::new(self.clone(), true))
    }

    fn acquire_exclusive(
        self: &Arc<Self>,
        cancel: Option<&CancelToken>,
        deadline: Option<Instant>,
    ) -> Result<ExclusiveHold, WaitEnd> {
        assert!(
            held_depth(self.key()) == 0,
            "the exclusive job was requested by a thread that holds a shared job on the same governor; it would wait for itself"
        );
        let me = std::thread::current().id();
        let mut state = self.lock_gate();
        if state.exclusive && state.owner == Some(me) {
            drop(state);
            panic!(
                "the exclusive job was requested by the thread that already holds it; it would wait for itself"
            );
        }
        let ticket = state.next_ticket;
        state.next_ticket += 1;
        state.queue.push_back(ticket);
        loop {
            if state.queue.front() == Some(&ticket) && state.shared == 0 && !state.exclusive {
                state.queue.pop_front();
                state.exclusive = true;
                state.owner = Some(me);
                return Ok(ExclusiveHold {
                    inner: self.clone(),
                });
            }
            let (next, end) = self.pause(state, cancel, deadline);
            state = next;
            if let Some(end) = end {
                state.queue.retain(|t| *t != ticket);
                drop(state);
                self.gate.cv.notify_all();
                return Err(end);
            }
        }
    }

    fn try_exclusive(self: &Arc<Self>) -> Option<ExclusiveHold> {
        if held_depth(self.key()) > 0 {
            return None;
        }
        let mut state = self.lock_gate();
        if state.exclusive || state.shared > 0 || !state.queue.is_empty() {
            return None;
        }
        state.exclusive = true;
        state.owner = Some(std::thread::current().id());
        Some(ExclusiveHold {
            inner: self.clone(),
        })
    }
}

/// A shared hold on the gate. Not `Send`: the thread-local record of what
/// this thread holds must be released on the thread that made it.
struct SharedHold {
    inner: Arc<Inner>,
    /// Whether the hold counts against exclusivity. A covered hold does not:
    /// an outer hold on the same thread, or the thread that spawned this
    /// one, already does.
    counted: bool,
    _not_send: PhantomData<*const ()>,
}

impl SharedHold {
    fn new(inner: Arc<Inner>, counted: bool) -> Self {
        held_adjust(Arc::as_ptr(&inner) as usize, true);
        Self {
            inner,
            counted,
            _not_send: PhantomData,
        }
    }
}

impl Drop for SharedHold {
    fn drop(&mut self) {
        held_adjust(Arc::as_ptr(&self.inner) as usize, false);
        if self.counted {
            let mut state = self.inner.lock_gate();
            state.shared -= 1;
            drop(state);
            self.inner.gate.cv.notify_all();
        }
    }
}

/// The exclusive hold on the gate.
struct ExclusiveHold {
    inner: Arc<Inner>,
}

impl Drop for ExclusiveHold {
    fn drop(&mut self) {
        let mut state = self.inner.lock_gate();
        state.exclusive = false;
        state.owner = None;
        drop(state);
        self.inner.gate.cv.notify_all();
    }
}

/// A shared job guard from [`MemoryGovernor::shared_job`]. Releases on drop.
pub struct SharedJob<'a> {
    hold: SharedHold,
    _governor: PhantomData<&'a MemoryGovernor>,
}

impl SharedJob<'_> {
    /// A token that lets threads spawned inside this guard's scope take the
    /// shared job without queueing; see [`MemoryGovernor::shared_job_under`].
    pub fn coverage(&self) -> JobCoverage<'_> {
        JobCoverage {
            inner: &self.hold.inner,
        }
    }
}

impl std::fmt::Debug for SharedJob<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedJob")
            .field("counted", &self.hold.counted)
            .finish()
    }
}

/// An exclusive job guard from [`MemoryGovernor::exclusive_job`]. Releases on
/// drop.
pub struct ExclusiveJob<'a> {
    hold: ExclusiveHold,
    _governor: PhantomData<&'a MemoryGovernor>,
}

impl std::fmt::Debug for ExclusiveJob<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let _ = &self.hold;
        f.debug_struct("ExclusiveJob").finish()
    }
}

/// Borrowed from a [`SharedJob`], so it cannot outlive it. It is `Send` and
/// `Sync`, so scoped threads can carry it.
#[derive(Clone, Copy)]
pub struct JobCoverage<'a> {
    inner: &'a Arc<Inner>,
}

/// How a request shares the gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdmissionMode {
    /// Takes the gate shared, one unit of work at a time.
    Shared,
    /// Holds the gate exclusively for the permit's whole life.
    Exclusive,
}

/// One job's reservation request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdmissionRequest {
    /// The job's whole peak. This is the only number admission checks.
    pub peak_bytes: u64,
    pub mode: AdmissionMode,
}

/// Why admission did not produce a permit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmissionError {
    /// The peak does not fit even after relief, or the bytes in the way are
    /// retained and will not return.
    Refused(MemoryError),
    /// The cancel token was set while waiting.
    Cancelled,
    /// The wait outlasted its deadline: the gate or the credit stayed with
    /// other jobs.
    TimedOut,
}

impl std::fmt::Display for AdmissionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(error) => write!(f, "admission refused: {error}"),
            Self::Cancelled => f.write_str("admission cancelled while waiting"),
            Self::TimedOut => f.write_str("admission timed out while waiting"),
        }
    }
}

impl std::error::Error for AdmissionError {}

/// One admitted job: its peak is reserved on the parent governor and its
/// leases are drawn from that reservation.
///
/// The permit owns a child [`MemoryGovernor`] whose whole budget is
/// `peak_bytes`, backed by one [`MemoryKind::Reserved`] lease on the parent.
/// Callees take [`Self::governor`] and call `try_acquire` as they always did;
/// their leases consume the reservation and are never counted a second time,
/// and a lease past it is a refusal, never a silent draw on the parent. The
/// child's own job gate has no contender, so a callee's `shared_job()` is a
/// no-op and cannot join a queue on the parent.
///
/// When the permit drops, the child is sealed: the parent keeps reserved only
/// what resident output still holds, and that stays accounted until the
/// output drops.
///
/// A shared permit takes the parent gate per unit of work through
/// [`Self::unit`]; an exclusive permit holds it for its whole life.
pub struct AdmissionPermit {
    parent: MemoryGovernor,
    child: MemoryGovernor,
    mode: AdmissionMode,
    peak_bytes: u64,
    relieved_bytes: u64,
    escalated: bool,
    /// How long each unit and each yield may wait for the gate and for credit.
    wait: Duration,
    /// Reserved bytes handed back to the parent while a unit is yielded and
    /// not yet taken again; the permit's live share is `peak_bytes` less this.
    given_back: AtomicU64,
    /// Dropped after the seal in `Drop`, so exclusivity ends last.
    _exclusive: Option<ExclusiveHold>,
}

impl std::fmt::Debug for AdmissionPermit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdmissionPermit")
            .field("mode", &self.mode)
            .field("peak_bytes", &self.peak_bytes)
            .field("relieved_bytes", &self.relieved_bytes)
            .field("escalated", &self.escalated)
            .finish()
    }
}

impl AdmissionPermit {
    pub fn peak_bytes(&self) -> u64 {
        self.peak_bytes
    }

    pub fn mode(&self) -> AdmissionMode {
        self.mode
    }

    /// Bytes the relief hooks returned while this permit was admitted.
    pub fn relieved_bytes(&self) -> u64 {
        self.relieved_bytes
    }

    /// Whether admission had to relieve and take exclusivity to fit.
    pub fn took_exclusivity(&self) -> bool {
        self.escalated
    }

    /// The reservation as a governor, for callees that take
    /// `&MemoryGovernor`. Its budget is this permit's peak.
    pub fn governor(&self) -> &MemoryGovernor {
        &self.child
    }

    /// A child lease drawn from the reservation. It does not count twice, and
    /// returning it gives the credit back to this permit, not to the parent.
    pub fn lease(&self, kind: MemoryKind, bytes: u64) -> Result<MemoryLease, MemoryError> {
        self.child.try_acquire(kind, bytes)
    }

    /// Whether an exclusive job is queued on the parent.
    pub fn exclusive_waiting(&self) -> bool {
        self.parent.exclusive_waiting()
    }

    /// Begin one unit of work. A shared permit takes the parent gate (and
    /// waits, cancellably and for at most the permit's wait budget, while an
    /// exclusive job is queued or running); an exclusive permit already holds
    /// it. Units should finish or yield within [`SHARED_UNIT_TARGET`].
    pub fn unit(&self, cancel: &CancelToken) -> Result<UnitGuard<'_>, AdmissionError> {
        let hold = match self.mode {
            AdmissionMode::Exclusive => None,
            AdmissionMode::Shared => Some(
                self.parent
                    .inner
                    .acquire_shared(Some(cancel), Some(Instant::now() + self.wait))
                    .map_err(WaitEnd::into_error)?,
            ),
        };
        Ok(UnitGuard { permit: self, hold })
    }
}

impl Drop for AdmissionPermit {
    fn drop(&mut self) {
        let held = {
            let state = self
                .child
                .inner
                .accounting
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.child
                .inner
                .budget_bytes
                .store(state.active_bytes, Ordering::Release);
            state.active_bytes
        };
        {
            let mut reservation = self
                .child
                .inner
                .reservation
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if held == 0 {
                reservation.take();
            } else if let Some(lease) = reservation.as_mut() {
                lease.shrink_to(held.min(lease.bytes()));
            }
        }
        {
            let mut state = self
                .parent
                .inner
                .accounting
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let live = self.peak_bytes - self.given_back.load(Ordering::Acquire);
            state.live_permit_bytes = state.live_permit_bytes.saturating_sub(live);
        }
        self.parent.inner.gate.cv.notify_all();
    }
}

/// One unit of a shared permit's work, holding the parent gate. Releases on
/// drop.
pub struct UnitGuard<'a> {
    permit: &'a AdmissionPermit,
    hold: Option<SharedHold>,
}

impl UnitGuard<'_> {
    /// Whether an exclusive job is queued; check between units.
    pub fn exclusive_waiting(&self) -> bool {
        self.permit.exclusive_waiting()
    }

    /// If an exclusive job is queued, give the parent back every reserved
    /// byte no child lease occupies, release the gate, wait for the exclusive
    /// job to run, take the gate again and reserve back up to the peak.
    /// Returns whether it yielded. Observes `cancel` at once. The gate and the
    /// credit are waited for together, for at most the permit's wait budget
    /// from this call: [`AdmissionError::TimedOut`] if they do not come back
    /// in time, [`AdmissionError::Cancelled`] if the token is set, and
    /// [`AdmissionError::Refused`] only when the bytes in the way are held by
    /// something that will not return them. After an error the gate is
    /// released and the child leases are intact until dropped.
    ///
    /// A unit nested inside another unit on the same thread cannot release
    /// the gate and returns `false`.
    pub fn yield_unit(&mut self, cancel: &CancelToken) -> Result<bool, AdmissionError> {
        if cancel.is_cancelled() {
            return Err(AdmissionError::Cancelled);
        }
        let counted = self.hold.as_ref().is_some_and(|hold| hold.counted);
        if !counted || !self.permit.exclusive_waiting() {
            return Ok(false);
        }
        let deadline = Instant::now() + self.permit.wait;
        let permit = self.permit;
        let parent = &permit.parent.inner;
        let mut reservation = permit
            .child
            .inner
            .reservation
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // Fence the child at what its leases occupy, so nothing new is drawn
        // while the rest of the reservation is away.
        let occupied = {
            let state = permit
                .child
                .inner
                .accounting
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            permit
                .child
                .inner
                .budget_bytes
                .store(state.active_bytes, Ordering::Release);
            state.active_bytes
        };
        // Give the slack back before the gate, so an exclusive waiter that
        // gets the gate does not stall on credit that is about to return.
        if let Some(lease) = reservation.as_mut() {
            let returned = lease.bytes().saturating_sub(occupied);
            if returned > 0 {
                let mut state = parent.accounting.lock().unwrap_or_else(|e| e.into_inner());
                give_back_locked(&mut state, lease.kind, returned);
                state.live_permit_bytes = state.live_permit_bytes.saturating_sub(returned);
                lease.bytes -= returned;
                permit.given_back.fetch_add(returned, Ordering::AcqRel);
            }
        }
        self.hold = None;
        parent.gate.cv.notify_all();
        let hold = parent
            .acquire_shared(Some(cancel), Some(deadline))
            .map_err(WaitEnd::into_error)?;
        // From here an early return drops `hold` with the guard still empty.
        if let Some(lease) = reservation.as_mut() {
            permit.reserve_back(lease, cancel, deadline)?;
        }
        permit
            .child
            .inner
            .budget_bytes
            .store(permit.peak_bytes, Ordering::Release);
        self.hold = Some(hold);
        Ok(true)
    }
}

impl AdmissionPermit {
    /// Take back the bytes given up for a yield, up to the peak, waiting on
    /// the remaining deadline. Called with the shared gate held.
    fn reserve_back(
        &self,
        lease: &mut MemoryLease,
        cancel: &CancelToken,
        deadline: Instant,
    ) -> Result<(), AdmissionError> {
        let inner = &self.parent.inner;
        loop {
            let refusal = {
                let mut state = inner.accounting.lock().unwrap_or_else(|e| e.into_inner());
                let additional = self.given_back.load(Ordering::Acquire);
                if additional == 0 {
                    return Ok(());
                }
                match admit(
                    &mut state,
                    self.parent.budget_bytes(),
                    lease.kind,
                    additional,
                    None,
                ) {
                    Ok(()) => {
                        state.live_permit_bytes =
                            state.live_permit_bytes.saturating_add(additional);
                        lease.bytes += additional;
                        self.given_back.store(0, Ordering::Release);
                        return Ok(());
                    }
                    Err(_) => {
                        let held_elsewhere =
                            state.active_bytes.saturating_sub(state.live_permit_bytes);
                        let budget = self.parent.budget_bytes();
                        (self.peak_bytes > budget.saturating_sub(held_elsewhere)).then_some(
                            MemoryError::BudgetExceeded {
                                requested_bytes: self.peak_bytes,
                                active_bytes: state.active_bytes,
                                budget_bytes: budget,
                            },
                        )
                    }
                }
            };
            if let Some(error) = refusal {
                return Err(AdmissionError::Refused(error));
            }
            let gate = inner.lock_gate();
            let (_gate, end) = inner.pause(gate, Some(cancel), Some(deadline));
            if let Some(end) = end {
                return Err(end.into_error());
            }
        }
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

/// Ask the operating system to trim unused pages from this process's working
/// set. No-op on non-Windows targets.
pub fn trim_process_working_set() {
    #[cfg(windows)]
    {
        // SAFETY: `GetCurrentProcess` returns the current-process pseudo-handle,
        // and `K32EmptyWorkingSet` safely trims working-set pages for that handle.
        unsafe {
            let proc = windows_sys::Win32::System::Threading::GetCurrentProcess();
            let _ = windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet(proc);
        }
    }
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
