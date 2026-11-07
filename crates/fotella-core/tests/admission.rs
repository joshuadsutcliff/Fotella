//! P6A-I0c common admission: the permit, the credits, the gate and the waits.
//!
//! Every test that could hang runs behind a watchdog that fails instead.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Barrier, Mutex};
use std::time::{Duration, Instant};

use fotella_core::cancel::{AdmissionError, AdmissionMode, AdmissionRequest, CANCEL_OBSERVE_BOUND};
use fotella_core::{
    CancelToken, MemoryError, MemoryGovernor, MemoryKind, MemoryLease, PressureRelief,
};

const MIB: u64 = 1024 * 1024;

fn governor(budget: u64) -> MemoryGovernor {
    MemoryGovernor::new(budget).unwrap()
}

fn request(peak_bytes: u64, mode: AdmissionMode) -> AdmissionRequest {
    AdmissionRequest { peak_bytes, mode }
}

fn soon(ms: u64) -> Instant {
    Instant::now() + Duration::from_millis(ms)
}

/// Run `body` on its own thread and fail, not hang, if it outlasts `limit`.
fn watchdog<T: Send + 'static>(limit: Duration, body: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(body());
    });
    rx.recv_timeout(limit)
        .expect("the body did not finish within its bound: a deadlock")
}

fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(3);
    while !condition() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn admission_cancelled_waiter_returns_cancelled_within_the_bound() {
    let governor = governor(MIB);
    let held = governor.shared_job();
    let cancel = CancelToken::new();
    let waiter = {
        let (governor, cancel) = (governor.clone(), cancel.clone());
        std::thread::spawn(move || {
            let result = governor.admit(request(1024, AdmissionMode::Exclusive), &cancel);
            (result.map(|_| ()), Instant::now())
        })
    };
    wait_until("the waiter to queue", || governor.exclusive_waiting());
    let set_at = Instant::now();
    cancel.cancel();
    let (result, ended) = waiter.join().unwrap();
    assert_eq!(result, Err(AdmissionError::Cancelled));
    assert!(
        ended - set_at < CANCEL_OBSERVE_BOUND,
        "cancellation took {:?}",
        ended - set_at
    );
    // The abandoned ticket must not block anyone: the gate is free of it.
    assert!(!governor.exclusive_waiting());
    drop(held);
    assert!(governor.try_exclusive_job().is_some());
}

#[test]
fn admission_timed_out_waiter_reports_at_its_deadline() {
    let governor = governor(MIB);
    let _held = governor.shared_job();
    let started = Instant::now();
    let deadline = started + Duration::from_millis(150);
    let waiter = {
        let governor = governor.clone();
        std::thread::spawn(move || {
            governor
                .admit_with_deadline(
                    request(1024, AdmissionMode::Exclusive),
                    &CancelToken::new(),
                    deadline,
                )
                .map(|_| ())
        })
    };
    assert_eq!(waiter.join().unwrap(), Err(AdmissionError::TimedOut));
    let took = started.elapsed();
    assert!(took >= Duration::from_millis(150), "ended early: {took:?}");
    assert!(
        took < Duration::from_millis(150) + CANCEL_OBSERVE_BOUND,
        "{took:?}"
    );
    assert!(!governor.exclusive_waiting());
}

#[test]
fn admission_two_shared_requests_cannot_spend_the_same_free_byte() {
    for _ in 0..20 {
        let governor = governor(1_000);
        let start = Arc::new(Barrier::new(2));
        let done = Arc::new(Barrier::new(2));
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let (governor, start, done) = (governor.clone(), start.clone(), done.clone());
                std::thread::spawn(move || {
                    start.wait();
                    let result = governor.admit_with_deadline(
                        request(600, AdmissionMode::Shared),
                        &CancelToken::new(),
                        soon(150),
                    );
                    let ok = result.is_ok();
                    let held = governor.snapshot().active_bytes;
                    done.wait();
                    (ok, held, result.err())
                })
            })
            .collect();
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let granted = results.iter().filter(|r| r.0).count();
        assert_eq!(granted, 1, "{results:?}");
        assert!(results.iter().all(|r| r.1 <= 1_000), "{results:?}");
        let loser = results.iter().find(|r| !r.0).unwrap();
        assert_eq!(loser.2, Some(AdmissionError::TimedOut));
        assert!(governor.snapshot().is_settled());
    }
}

#[test]
fn admission_child_leases_draw_from_the_reservation_and_never_count_twice() {
    let governor = governor(1_000);
    let permit = governor
        .admit(request(600, AdmissionMode::Shared), &CancelToken::new())
        .unwrap();
    assert_eq!(governor.snapshot().active_bytes, 600);
    assert_eq!(governor.active_bytes_for(MemoryKind::Reserved), 600);

    let decode = permit.lease(MemoryKind::Decode, 400).unwrap();
    // The parent is unchanged: the lease is inside the reservation.
    assert_eq!(governor.snapshot().active_bytes, 600);
    assert_eq!(governor.active_bytes_for(MemoryKind::Decode), 0);
    assert_eq!(permit.governor().snapshot().active_bytes, 400);

    // Past the reservation is a refusal, not a draw on the parent's free 400.
    let past = permit.lease(MemoryKind::CpuPixels, 201);
    assert!(
        matches!(
            past,
            Err(MemoryError::BudgetExceeded {
                budget_bytes: 600,
                ..
            })
        ),
        "{past:?}"
    );
    assert_eq!(governor.snapshot().active_bytes, 600);

    // Returning a child lease gives the credit to the permit.
    drop(decode);
    assert_eq!(governor.snapshot().active_bytes, 600);
    assert_eq!(permit.governor().snapshot().active_bytes, 0);
    let again = permit.lease(MemoryKind::CpuPixels, 600).unwrap();
    drop(again);

    drop(permit);
    assert_eq!(governor.snapshot().active_bytes, 0);
    assert!(governor.snapshot().is_settled());
}

#[test]
fn admission_output_that_outlives_the_permit_stays_accounted() {
    let governor = governor(1_000);
    let permit = governor
        .admit(request(600, AdmissionMode::Exclusive), &CancelToken::new())
        .unwrap();
    let output: MemoryLease = permit.lease(MemoryKind::CpuPixels, 250).unwrap();
    drop(permit);
    // Only what resident output holds stays reserved.
    assert_eq!(governor.snapshot().active_bytes, 250);
    // The job gate is free: the output is memory, not a running job.
    assert!(governor.try_exclusive_job().is_some());
    // Retained output is not a wait that will end: 800 > 1000 - 250 refuses.
    let refused = governor.admit_with_deadline(
        request(800, AdmissionMode::Shared),
        &CancelToken::new(),
        soon(2_000),
    );
    assert!(
        matches!(
            refused,
            Err(AdmissionError::Refused(MemoryError::BudgetExceeded { .. }))
        ),
        "{refused:?}"
    );
    drop(output);
    assert_eq!(governor.snapshot().active_bytes, 0);
    assert!(governor.snapshot().is_settled());
}

#[test]
fn admission_exclusive_waiters_are_served_in_arrival_order() {
    let governor = governor(MIB);
    let held = governor.shared_job();
    let order = Arc::new(Mutex::new(Vec::new()));
    let mut handles = Vec::new();
    for index in 0..3usize {
        let (job_governor, order) = (governor.clone(), order.clone());
        handles.push(std::thread::spawn(move || {
            let permit = job_governor
                .admit(request(1024, AdmissionMode::Exclusive), &CancelToken::new())
                .unwrap();
            order.lock().unwrap().push(index);
            std::thread::sleep(Duration::from_millis(5));
            drop(permit);
        }));
        // Each waiter must hold its ticket before the next starts: the
        // flag shows the first, the pause lets the later ones line up.
        wait_until("a waiter to queue", || governor.exclusive_waiting());
        std::thread::sleep(Duration::from_millis(60));
    }
    drop(held);
    for handle in handles {
        handle.join().unwrap();
    }
    assert_eq!(*order.lock().unwrap(), vec![0, 1, 2]);
}

#[test]
fn admission_new_shared_unit_waits_while_an_exclusive_job_is_queued() {
    let governor = governor(MIB);
    let held = governor.shared_job();
    let ran_first = Arc::new(AtomicUsize::new(0));
    let exclusive = {
        let (governor, ran_first) = (governor.clone(), ran_first.clone());
        std::thread::spawn(move || {
            let permit = governor
                .admit(request(1024, AdmissionMode::Exclusive), &CancelToken::new())
                .unwrap();
            ran_first
                .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
                .ok();
            std::thread::sleep(Duration::from_millis(20));
            drop(permit);
        })
    };
    wait_until("the exclusive job to queue", || {
        governor.exclusive_waiting()
    });
    // The probe does not wait. It runs on another thread, since this one
    // holds a shared job and is covered.
    let probe = {
        let governor = governor.clone();
        std::thread::spawn(move || governor.try_shared_job().is_none())
    };
    assert!(probe.join().unwrap());
    let shared = {
        let (governor, ran_first) = (governor.clone(), ran_first.clone());
        std::thread::spawn(move || {
            let permit = governor
                .admit(request(1024, AdmissionMode::Shared), &CancelToken::new())
                .unwrap();
            let unit = permit.unit(&CancelToken::new()).unwrap();
            let exclusive_went_first = ran_first.load(Ordering::SeqCst) == 1;
            drop(unit);
            exclusive_went_first
        })
    };
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(ran_first.load(Ordering::SeqCst), 0, "nothing runs yet");
    drop(held);
    exclusive.join().unwrap();
    assert!(
        shared.join().unwrap(),
        "the shared unit ran after the exclusive job"
    );
}

#[test]
fn admission_shared_holder_that_checks_exclusive_waiting_yields_to_it() {
    watchdog(Duration::from_secs(10), || {
        let governor = governor(MIB);
        let permit = governor
            .admit(request(1024, AdmissionMode::Shared), &CancelToken::new())
            .unwrap();
        let exclusive_done = Arc::new(AtomicBool::new(false));
        let cancel = CancelToken::new();
        let mut unit = permit.unit(&cancel).unwrap();
        let exclusive = {
            let (governor, done) = (governor.clone(), exclusive_done.clone());
            std::thread::spawn(move || {
                let permit = governor
                    .admit(request(1024, AdmissionMode::Exclusive), &CancelToken::new())
                    .unwrap();
                done.store(true, Ordering::SeqCst);
                drop(permit);
            })
        };
        let mut yields = 0;
        let end = Instant::now() + Duration::from_secs(5);
        while !exclusive_done.load(Ordering::SeqCst) {
            assert!(Instant::now() < end, "the exclusive job never got in");
            if unit.exclusive_waiting() && unit.yield_unit(&cancel).unwrap() {
                yields += 1;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        exclusive.join().unwrap();
        assert!(yields >= 1);
        // The permit took its reservation back after the yield.
        assert_eq!(governor.active_bytes_for(MemoryKind::Reserved), 1024);
        drop(unit);
    });
}

/// Start an exclusive admission on its own thread, once `unit` can yield to
/// it. The job holds `hold` after it is in, then drops its permit.
fn spawn_exclusive(
    governor: &MemoryGovernor,
    peak: u64,
    deadline: Instant,
    hold: Duration,
    done: Arc<AtomicBool>,
) -> std::thread::JoinHandle<Result<(), AdmissionError>> {
    let governor = governor.clone();
    std::thread::spawn(move || {
        let permit = governor.admit_with_deadline(
            request(peak, AdmissionMode::Exclusive),
            &CancelToken::new(),
            deadline,
        )?;
        std::thread::sleep(hold);
        done.store(true, Ordering::SeqCst);
        drop(permit);
        Ok(())
    })
}

#[test]
fn admission_exclusive_request_blocked_by_yielding_reservations_is_a_timed_refusal() {
    watchdog(Duration::from_secs(10), || {
        let governor = governor(1_000);
        let permit = governor
            .admit(request(800, AdmissionMode::Shared), &CancelToken::new())
            .unwrap();
        let cancel = CancelToken::new();
        let mut unit = permit.unit(&cancel).unwrap();
        // Child leases that really occupy 700 of the 800 reserved bytes.
        let _occupying = permit.lease(MemoryKind::CpuPixels, 700).unwrap();
        let started = Instant::now();
        let exclusive = spawn_exclusive(
            &governor,
            500,
            soon(300),
            Duration::ZERO,
            Arc::new(AtomicBool::new(false)),
        );
        wait_until("the exclusive job to queue", || unit.exclusive_waiting());
        // Only the 100 slack bytes go back, so 300 are free: not enough.
        assert!(unit.yield_unit(&cancel).unwrap());
        assert_eq!(exclusive.join().unwrap(), Err(AdmissionError::TimedOut));
        assert!(started.elapsed() < Duration::from_secs(2));
        // The yielder took its slack back once the exclusive job was gone.
        assert_eq!(governor.active_bytes_for(MemoryKind::Reserved), 800);
        drop(unit);
        // A peak no release could ever fit is refused at once.
        let hopeless = governor
            .admit_with_deadline(
                request(1_500, AdmissionMode::Exclusive),
                &CancelToken::new(),
                soon(5_000),
            )
            .map(|_| ());
        assert!(
            matches!(hopeless, Err(AdmissionError::Refused(_))),
            "{hopeless:?}"
        );
        assert!(!governor.exclusive_waiting());
    });
}

#[test]
fn admission_yielding_job_with_no_active_child_bytes_does_not_block_the_exclusive_job() {
    watchdog(Duration::from_secs(10), || {
        let governor = governor(1_000);
        let permit = governor
            .admit(request(800, AdmissionMode::Shared), &CancelToken::new())
            .unwrap();
        let cancel = CancelToken::new();
        let mut unit = permit.unit(&cancel).unwrap();
        let exclusive_done = Arc::new(AtomicBool::new(false));
        let exclusive = spawn_exclusive(
            &governor,
            500,
            soon(5_000),
            Duration::from_millis(100),
            exclusive_done.clone(),
        );
        wait_until("the exclusive job to queue", || unit.exclusive_waiting());
        assert!(unit.yield_unit(&cancel).unwrap());
        // The yield returned only after the exclusive job had run and ended.
        assert!(exclusive_done.load(Ordering::SeqCst));
        assert_eq!(exclusive.join().unwrap(), Ok(()));
        // The yielder re-reserved, and can lease its full peak again.
        assert_eq!(governor.active_bytes_for(MemoryKind::Reserved), 800);
        let full = permit.lease(MemoryKind::CpuPixels, 800).unwrap();
        assert_eq!(full.bytes(), 800);
        drop(full);
        drop(unit);
    });
}

#[test]
fn admission_shared_unit_waits_past_the_default_timeout_when_the_permit_has_a_long_budget() {
    watchdog(Duration::from_secs(20), || {
        let governor = governor(MIB);
        let permit = governor
            .admit_with_deadline(
                request(1024, AdmissionMode::Shared),
                &CancelToken::new(),
                Instant::now() + Duration::from_secs(60),
            )
            .unwrap();
        let (held_tx, held_rx) = mpsc::channel();
        let exclusive = {
            let governor = governor.clone();
            std::thread::spawn(move || {
                let job = governor.exclusive_job();
                held_tx.send(()).unwrap();
                std::thread::sleep(Duration::from_secs(6));
                drop(job);
            })
        };
        held_rx.recv().unwrap();
        let started = Instant::now();
        let unit = permit.unit(&CancelToken::new());
        assert!(unit.is_ok(), "{:?}", unit.map(|_| ()));
        assert!(started.elapsed() > fotella_core::cancel::ADMISSION_TIMEOUT);
        drop(unit);
        exclusive.join().unwrap();
    });
}

#[test]
fn admission_yield_waits_past_the_default_timeout_when_the_permit_has_a_long_budget() {
    watchdog(Duration::from_secs(20), || {
        let governor = governor(MIB);
        let permit = governor
            .admit_with_deadline(
                request(1024, AdmissionMode::Shared),
                &CancelToken::new(),
                Instant::now() + Duration::from_secs(60),
            )
            .unwrap();
        let cancel = CancelToken::new();
        let mut unit = permit.unit(&cancel).unwrap();
        let exclusive = spawn_exclusive(
            &governor,
            1024,
            soon(60_000),
            Duration::from_secs(6),
            Arc::new(AtomicBool::new(false)),
        );
        wait_until("the exclusive job to queue", || unit.exclusive_waiting());
        let started = Instant::now();
        assert!(unit.yield_unit(&cancel).unwrap());
        assert!(started.elapsed() > fotella_core::cancel::ADMISSION_TIMEOUT);
        assert_eq!(exclusive.join().unwrap(), Ok(()));
        drop(unit);
    });
}

#[test]
fn admission_cancel_is_observed_within_the_bound_during_a_long_unit_wait() {
    watchdog(Duration::from_secs(10), || {
        let governor = governor(MIB);
        let permit = governor
            .admit_with_deadline(
                request(1024, AdmissionMode::Shared),
                &CancelToken::new(),
                Instant::now() + Duration::from_secs(60),
            )
            .unwrap();
        let (held_tx, held_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let holder = {
            let governor = governor.clone();
            std::thread::spawn(move || {
                let job = governor.exclusive_job();
                held_tx.send(()).unwrap();
                let _ = release_rx.recv();
                drop(job);
            })
        };
        held_rx.recv().unwrap();
        let cancel = CancelToken::new();
        let setter = {
            let cancel = cancel.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(150));
                cancel.cancel();
                Instant::now()
            })
        };
        let result = permit.unit(&cancel).map(|_| ());
        let ended = Instant::now();
        let set_at = setter.join().unwrap();
        assert_eq!(result, Err(AdmissionError::Cancelled));
        assert!(
            ended.saturating_duration_since(set_at) < CANCEL_OBSERVE_BOUND,
            "cancellation took {:?}",
            ended.saturating_duration_since(set_at)
        );
        release_tx.send(()).unwrap();
        holder.join().unwrap();
    });
}

struct Cache(Mutex<Option<MemoryLease>>);

impl PressureRelief for Cache {
    fn relieve(&self) -> u64 {
        self.0
            .lock()
            .unwrap()
            .take()
            .map_or(0, |lease| lease.bytes())
    }
}

#[test]
fn admission_relieves_idle_retained_bytes_before_refusing() {
    let governor = governor(1_000);
    let cache: Arc<dyn PressureRelief> = Arc::new(Cache(Mutex::new(Some(
        governor.try_acquire(MemoryKind::CpuPixels, 600).unwrap(),
    ))));
    governor.register_relief(&cache);
    assert_eq!(governor.available_bytes(), 400);

    let permit = governor
        .admit(request(800, AdmissionMode::Shared), &CancelToken::new())
        .unwrap();
    assert_eq!(permit.relieved_bytes(), 600);
    assert!(!permit.took_exclusivity(), "the first relief was enough");
    assert_eq!(governor.snapshot().active_bytes, 800);
    drop(permit);

    // A cache that is busy on the first call and gives way on the second:
    // admission relieves, takes exclusivity, relieves again.
    struct Busy(Mutex<Option<MemoryLease>>, AtomicUsize);
    impl PressureRelief for Busy {
        fn relieve(&self) -> u64 {
            if self.1.fetch_add(1, Ordering::SeqCst) == 0 {
                return 0;
            }
            self.0
                .lock()
                .unwrap()
                .take()
                .map_or(0, |lease| lease.bytes())
        }
    }
    let busy: Arc<dyn PressureRelief> = Arc::new(Busy(
        Mutex::new(Some(
            governor.try_acquire(MemoryKind::CpuPixels, 600).unwrap(),
        )),
        AtomicUsize::new(0),
    ));
    governor.register_relief(&busy);
    let permit = governor
        .admit(request(800, AdmissionMode::Shared), &CancelToken::new())
        .unwrap();
    assert_eq!(permit.relieved_bytes(), 600);
    assert!(permit.took_exclusivity());
    drop(permit);
    drop(busy);

    // Bytes no hook will give back stay accounted and force the refusal.
    let pinned = governor.try_acquire(MemoryKind::CpuPixels, 600).unwrap();
    let started = Instant::now();
    let refused = governor
        .admit(request(800, AdmissionMode::Exclusive), &CancelToken::new())
        .map(|_| ());
    assert_eq!(
        refused,
        Err(AdmissionError::Refused(MemoryError::BudgetExceeded {
            requested_bytes: 800,
            active_bytes: 600,
            budget_bytes: 1_000,
        }))
    );
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "an unrelievable refusal waits for nothing"
    );
    assert_eq!(governor.snapshot().active_bytes, 600);
    drop(pinned);
}

#[test]
fn admission_nested_shared_on_the_same_thread_does_not_queue_behind_an_exclusive_waiter() {
    watchdog(Duration::from_secs(10), || {
        let governor = governor(MIB);
        let outer = governor.shared_job();
        let waiter = {
            let governor = governor.clone();
            std::thread::spawn(move || drop(governor.exclusive_job()))
        };
        wait_until("the exclusive job to queue", || {
            governor.exclusive_waiting()
        });
        let nested = governor.shared_job();
        let probe = governor.try_shared_job();
        assert!(probe.is_some(), "a covered probe answers yes");
        drop((nested, probe));
        drop(outer);
        waiter.join().unwrap();
    });
}

#[test]
fn admission_scoped_thread_under_coverage_does_not_queue_behind_an_exclusive_waiter() {
    watchdog(Duration::from_secs(10), || {
        let governor = governor(MIB);
        let outer = governor.shared_job();
        let waiter = {
            let governor = governor.clone();
            std::thread::spawn(move || drop(governor.exclusive_job()))
        };
        wait_until("the exclusive job to queue", || {
            governor.exclusive_waiting()
        });
        let coverage = outer.coverage();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let inner = governor.shared_job_under(&coverage);
                // Nested again beneath the covered hold on this thread.
                let deeper = governor.shared_job();
                drop((deeper, inner));
            });
        });
        // An uncovered thread would have to wait: the probe says so without
        // hanging.
        std::thread::scope(|scope| {
            scope.spawn(|| assert!(governor.try_shared_job().is_none()));
        });
        drop(outer);
        waiter.join().unwrap();
    });
}

#[test]
fn admission_threads_given_the_permit_governor_do_not_touch_the_parent_gate() {
    watchdog(Duration::from_secs(10), || {
        let governor = governor(MIB);
        let permit = governor
            .admit(request(4096, AdmissionMode::Shared), &CancelToken::new())
            .unwrap();
        let unit = permit.unit(&CancelToken::new()).unwrap();
        let waiter = {
            let governor = governor.clone();
            std::thread::spawn(move || drop(governor.exclusive_job()))
        };
        wait_until("the exclusive job to queue", || {
            governor.exclusive_waiting()
        });
        // A 'static worker thread, like the RAW decoder's helpers, holding
        // the permit's governor.
        let child = permit.governor().clone();
        std::thread::spawn(move || {
            drop(child.shared_job());
            drop(child.try_shared_job());
        })
        .join()
        .unwrap();
        drop(unit);
        waiter.join().unwrap();
    });
}

#[test]
fn admission_exclusive_by_a_thread_holding_shared_fails_loudly() {
    watchdog(Duration::from_secs(10), || {
        let governor = governor(MIB);
        let held = governor.shared_job();
        assert!(governor.try_exclusive_job().is_none());
        let blocking = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            drop(governor.exclusive_job());
        }));
        assert!(blocking.is_err(), "the blocking form must panic, not hang");
        let admitting = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = governor.admit(request(8, AdmissionMode::Exclusive), &CancelToken::new());
        }));
        assert!(admitting.is_err(), "admit(Exclusive) must panic, not hang");
        drop(held);
        // The failed attempts left no ticket behind.
        assert!(!governor.exclusive_waiting());
        assert!(governor.try_exclusive_job().is_some());
    });
}

#[test]
fn admission_shared_by_the_exclusive_owner_fails_loudly() {
    watchdog(Duration::from_secs(10), || {
        let governor = governor(MIB);
        let exclusive = governor.exclusive_job();
        assert!(governor.try_shared_job().is_none());
        let blocking = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            drop(governor.shared_job());
        }));
        assert!(blocking.is_err(), "the blocking form must panic, not hang");
        drop(exclusive);
        assert!(governor.try_shared_job().is_some());
    });
}
