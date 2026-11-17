//! P6A-I0c: `execute_plan_admitted` and the admission shortfall protocol on
//! every pixel path.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fotella_core::cancel::{AdmissionError, AdmissionMode, AdmissionRequest};
use fotella_core::{
    CancelToken, MemoryGovernor, MemoryKind, MemoryLease, PixelPath, PressureRelief, PressureStep,
};
use fotella_edit::execute::{execute_plan_admitted, AdmittedError};
use fotella_edit::{
    execute_plan, execute_plan_with, plan_float_work, Backends, EditError, FloatStack, FloatWork,
    Op, Output, StackRecord,
};
use fotella_image::tiled::FnTileSource;
use fotella_image::LinearImage;

const SOURCE_ID: u64 = 0xF07E_11A6_0000_0042;

fn image(w: u32, h: u32) -> LinearImage {
    let pixels = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            [
                (x % 97) as f32 / 97.0,
                (y % 61) as f32 / 61.0,
                ((x ^ y) % 31) as f32 / 31.0,
                1.0,
            ]
        })
        .collect();
    LinearImage::from_linear_rgba(w, h, pixels).unwrap()
}

fn source_of(image: &LinearImage) -> FnTileSource<impl FnMut(u32, u32) -> [f32; 4] + '_> {
    let w = image.width();
    FnTileSource::new(w, image.height(), move |x, y| {
        image.pixels()[(y * w + x) as usize]
    })
}

fn record() -> StackRecord {
    StackRecord::V2(FloatStack::from_ops(vec![Op::Exposure(0.4), Op::Contrast(1.2)]).unwrap())
}

struct Cache(Mutex<Option<MemoryLease>>, AtomicUsize);

impl PressureRelief for Cache {
    fn relieve(&self) -> u64 {
        self.1.fetch_add(1, Ordering::SeqCst);
        self.0
            .lock()
            .unwrap()
            .take()
            .map_or(0, |lease| lease.bytes())
    }
}

fn plan_for(image: &LinearImage, governor: &MemoryGovernor) -> fotella_core::PressureDecision {
    let record = record();
    let source = source_of(image);
    let work = FloatWork {
        record: &record,
        source: &source,
        retained_bytes: 0,
        interactive: true,
        export: None,
        available_temporary_bytes: 0,
    };
    plan_float_work(&work, governor).unwrap()
}

/// Permit lease accounting through a whole plan: the parent shows the one
/// reservation, the child shows the passes' real peak, and the output stays
/// accounted after the permit drops.
#[test]
fn admission_execute_draws_every_lease_from_the_permit() {
    let image = image(61, 43);
    let governor = MemoryGovernor::new(64 << 20).unwrap();
    let plan = plan_for(&image, &governor);
    assert_eq!(plan.path, PixelPath::Contiguous);
    let permit = governor
        .admit(
            AdmissionRequest {
                peak_bytes: plan.peak_bytes,
                mode: AdmissionMode::Shared,
            },
            &CancelToken::new(),
        )
        .unwrap();
    let mut source = source_of(&image);
    let done = execute_plan_admitted(
        &record(),
        &plan,
        &mut source,
        SOURCE_ID,
        &permit,
        None,
        &Backends::cpu(),
        &CancelToken::new(),
    )
    .unwrap();
    assert!(matches!(done.output, Output::Image(_)));
    // The parent never saw a second count.
    assert_eq!(governor.snapshot().active_bytes, plan.peak_bytes);
    assert_eq!(governor.snapshot().peak_bytes, plan.peak_bytes);
    assert_eq!(governor.active_bytes_for(MemoryKind::CpuPixels), 0);
    let child = permit.governor().snapshot();
    assert!(
        child.peak_bytes > 0 && child.peak_bytes <= plan.peak_bytes,
        "{child:?}"
    );
    let held = child.active_bytes;
    drop(permit);
    assert_eq!(governor.snapshot().active_bytes, held);
    drop(done);
    assert_eq!(governor.snapshot().active_bytes, 0);
    assert!(governor.snapshot().is_settled());
}

#[test]
fn admission_execute_refuses_a_permit_smaller_than_the_plan() {
    let image = image(61, 43);
    let governor = MemoryGovernor::new(64 << 20).unwrap();
    let plan = plan_for(&image, &governor);
    let permit = governor
        .admit(
            AdmissionRequest {
                peak_bytes: plan.peak_bytes - 1,
                mode: AdmissionMode::Shared,
            },
            &CancelToken::new(),
        )
        .unwrap();
    let mut source = source_of(&image);
    let refused = execute_plan_admitted(
        &record(),
        &plan,
        &mut source,
        SOURCE_ID,
        &permit,
        None,
        &Backends::cpu(),
        &CancelToken::new(),
    );
    assert!(
        matches!(
            refused,
            Err(AdmittedError::Edit(EditError::PlanMismatch(_)))
        ),
        "{refused:?}"
    );
}

/// The Contiguous path used to compare free bytes with the peak and refuse.
/// Now a cache that is busy on its first relief and gives way on the second
/// lets the same plan run, after exclusivity was taken.
#[test]
fn admission_contiguous_path_relieves_takes_exclusivity_and_relieves_again() {
    let image = image(300, 200);
    let record = record();
    let probe_governor = MemoryGovernor::new(256 << 20).unwrap();
    let plan = plan_for(&image, &probe_governor);
    assert_eq!(plan.path, PixelPath::Contiguous);
    assert!(plan.steps.is_empty(), "no pressure step of its own");

    // A budget with room for the plan only once the cache is gone.
    let cache_bytes = plan.peak_bytes;
    let governor = MemoryGovernor::new(plan.peak_bytes + cache_bytes / 2).unwrap();
    struct Busy(Cache);
    impl PressureRelief for Busy {
        fn relieve(&self) -> u64 {
            if self.0 .1.load(Ordering::SeqCst) == 0 {
                self.0 .1.fetch_add(1, Ordering::SeqCst);
                return 0;
            }
            self.0.relieve()
        }
    }
    let cache = Arc::new(Busy(Cache(
        Mutex::new(Some(
            governor
                .try_acquire(MemoryKind::CpuPixels, cache_bytes)
                .unwrap(),
        )),
        AtomicUsize::new(0),
    )));
    let hook: Arc<dyn PressureRelief> = cache.clone();
    governor.register_relief(&hook);

    // The previous code path: the legacy entry point sees the plan has no
    // pressure step, relieves nothing, and refuses on the free-byte check.
    // Admission fixes that on this same call.
    let mut source = source_of(&image);
    let done = execute_plan(&record, &plan, &mut source, SOURCE_ID, &governor, None).unwrap();
    assert!(done.performed.is_empty());
    assert_eq!(done.relieved_bytes, cache_bytes);
    assert!(matches!(done.output, Output::Image(_)));
    drop(done);
    assert!(governor.snapshot().is_settled());

    // And the retained bytes that will not go still refuse, typed.
    let governor = MemoryGovernor::new(plan.peak_bytes + cache_bytes / 2).unwrap();
    let _pinned = governor
        .try_acquire(MemoryKind::CpuPixels, cache_bytes)
        .unwrap();
    let mut source = source_of(&image);
    let refused = execute_plan(&record, &plan, &mut source, SOURCE_ID, &governor, None);
    assert!(matches!(refused, Err(EditError::Memory(_))), "{refused:?}");
}

/// Two shared plans at once on one governor, with a registered cache holding
/// retained bytes: both finish, their reservations never exceed the budget,
/// and nothing is left over.
#[test]
fn admission_concurrent_shared_plans_with_a_retained_cache_both_finish() {
    let image = Arc::new(image(200, 150));
    let probe_governor = MemoryGovernor::new(256 << 20).unwrap();
    let plan = Arc::new(plan_for(&image, &probe_governor));
    let cache_bytes = plan.peak_bytes / 2;
    let budget = plan.peak_bytes + cache_bytes;
    let governor = MemoryGovernor::new(budget).unwrap();
    let cache = Arc::new(Cache(
        Mutex::new(Some(
            governor
                .try_acquire(MemoryKind::CpuPixels, cache_bytes)
                .unwrap(),
        )),
        AtomicUsize::new(0),
    ));
    let hook: Arc<dyn PressureRelief> = cache.clone();
    governor.register_relief(&hook);

    let barrier = Arc::new(std::sync::Barrier::new(2));
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let (governor, image, plan, barrier) = (
                governor.clone(),
                image.clone(),
                plan.clone(),
                barrier.clone(),
            );
            std::thread::spawn(move || {
                barrier.wait();
                // Two jobs that each need the whole budget: they take turns.
                let permit = governor.admit_with_deadline(
                    AdmissionRequest {
                        peak_bytes: plan.peak_bytes,
                        mode: AdmissionMode::Shared,
                    },
                    &CancelToken::new(),
                    std::time::Instant::now() + Duration::from_secs(20),
                )?;
                assert!(governor.snapshot().active_bytes <= budget);
                let mut source = source_of(&image);
                let done = execute_plan_admitted(
                    &record(),
                    &plan,
                    &mut source,
                    SOURCE_ID,
                    &permit,
                    None,
                    &Backends::cpu(),
                    &CancelToken::new(),
                )
                .expect("the plan runs under its permit");
                drop(done);
                Ok::<_, AdmissionError>(())
            })
        })
        .collect();
    for handle in handles {
        handle.join().unwrap().unwrap();
    }
    let snapshot = governor.snapshot();
    assert!(snapshot.peak_bytes <= budget);
    // Both jobs are finished, so the only bytes still active are the cache's
    // own retained lease. Whether the cache was asked to relieve pressure
    // depends on whether the second job arrived before the first finished
    // (the budget fits one job beside the cache), so accept either outcome,
    // but never bytes that belong to neither.
    let retained = if cache.0.lock().unwrap().is_some() {
        cache_bytes
    } else {
        0
    };
    assert_eq!(snapshot.active_bytes, retained, "{snapshot:?}");
    // Dropping the cache returns its lease: nothing else was leaked.
    drop(hook);
    drop(cache);
    let snapshot = governor.snapshot();
    assert_eq!(snapshot.active_bytes, 0);
    assert!(snapshot.is_settled(), "{snapshot:?}");
}

#[test]
fn admission_serialized_plan_needs_an_exclusive_permit() {
    let image = image(900, 700);
    let record =
        StackRecord::V2(FloatStack::from_ops(vec![Op::Exposure(0.4), Op::Contrast(1.2)]).unwrap());
    let governor = MemoryGovernor::new(1 << 30).unwrap();
    let source = source_of(&image);
    let work = FloatWork {
        record: &record,
        source: &source,
        retained_bytes: 0,
        interactive: false,
        export: None,
        available_temporary_bytes: u64::MAX,
    };
    let mut plan = plan_float_work(&work, &governor).unwrap();
    plan.steps.push(PressureStep::SerializeDecodeAndRender);
    let permit = governor
        .admit(
            AdmissionRequest {
                peak_bytes: plan.peak_bytes,
                mode: AdmissionMode::Shared,
            },
            &CancelToken::new(),
        )
        .unwrap();
    let mut source = source_of(&image);
    let refused = execute_plan_admitted(
        &record,
        &plan,
        &mut source,
        SOURCE_ID,
        &permit,
        None,
        &Backends::cpu(),
        &CancelToken::new(),
    );
    assert!(
        matches!(
            refused,
            Err(AdmittedError::Edit(EditError::PlanMismatch(_)))
        ),
        "{refused:?}"
    );
}

/// The legacy entry point waits as long as its own budget, not the default
/// admission timeout: a shared job beside an exclusive job that holds the
/// gate past five seconds still finishes and surfaces no memory error.
#[test]
fn admission_shared_job_waits_out_an_exclusive_job_past_the_default_timeout() {
    let image = image(61, 43);
    let governor = MemoryGovernor::new(64 << 20).unwrap();
    let plan = plan_for(&image, &governor);
    let (held_tx, held_rx) = std::sync::mpsc::channel();
    let holder = {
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
    let mut source = source_of(&image);
    let done = execute_plan_with(
        &record(),
        &plan,
        &mut source,
        SOURCE_ID,
        &governor,
        None,
        &Backends::cpu(),
    );
    assert!(done.is_ok(), "{:?}", done.map(|_| ()));
    assert!(started.elapsed() > fotella_core::cancel::ADMISSION_TIMEOUT);
    holder.join().unwrap();
}
