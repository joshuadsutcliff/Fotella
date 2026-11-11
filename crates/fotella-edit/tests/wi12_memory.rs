//! WI-12 (step 23): V1 export admits ordinary photos at the 8 and 16 GB
//! default budgets, relieves pressure before it refuses, and tells the user
//! what to do when it refuses.
//!
//! Memory accounting changed. Pixels did not. The byte checks live in
//! `render_version.rs` (`v1_export_bytes_unchanged`).
//!
//! Every test sits in `mod memory` so `cargo test ... memory` selects it.

mod memory {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    use fotella_core::{MemoryError, MemoryGovernor, MemoryKind, MemoryLease, PressureRelief};
    use fotella_edit::render::{
        apply_v1_export_governed, plan_v1_apply, V1ApplyPlan, V1RenderError,
    };
    use fotella_edit::{apply, CropRect, EditStack, Glow, Op, SoftFocus, TextBox};

    const MIB: u64 = 1 << 20;
    /// The 8 GB and 16 GB defaults: one eighth of system RAM.
    const BUDGET_8GB: u64 = 1024 * MIB;
    const BUDGET_16GB: u64 = 2048 * MIB;

    fn tone_only() -> EditStack {
        let mut stack = EditStack::new();
        stack.set(Op::Exposure(0.25)).unwrap();
        stack
    }

    /// Tone, crop, straighten, Soft Focus, Glow and Text: every op group the
    /// ledger measured, in one stack.
    fn worst_case() -> EditStack {
        let mut stack = EditStack::new();
        stack.set(Op::Exposure(0.25)).unwrap();
        stack.set(Op::Contrast(1.2)).unwrap();
        stack
            .set(Op::Crop(CropRect {
                x: 0.1,
                y: 0.1,
                w: 0.8,
                h: 0.8,
            }))
            .unwrap();
        stack.set(Op::Straighten(3.0)).unwrap();
        stack
            .set(Op::SoftFocus(
                SoftFocus::new(0.6, 0.3, 0.5, 0.5, 0.5).unwrap(),
            ))
            .unwrap();
        stack.set(Op::Glow(Glow::new(0.5, 0.35).unwrap())).unwrap();
        stack
            .set(Op::Text(TextBox::new("Fotella", "sans-serif").unwrap()))
            .unwrap();
        stack
    }

    fn frame(width: u32, height: u32) -> Vec<u8> {
        vec![128u8; width as usize * height as usize * 4]
    }

    /// Export `width` by `height` the way `SidecarEdits::export_reported`
    /// does: hold the decode lease (the RGBA8 size), then render under the
    /// governor. Check what the governor holds at each step.
    fn export_admitted(stack: &EditStack, width: u32, height: u32, budget: u64) -> V1ApplyPlan {
        let governor = MemoryGovernor::new(budget).unwrap();
        let rgba = frame(width, height);
        let source_bytes = rgba.len() as u64;
        let decode_lease = governor
            .try_acquire(MemoryKind::CpuPixels, source_bytes)
            .unwrap();
        let plan = plan_v1_apply(stack, width, height).unwrap();
        let render = apply_v1_export_governed(stack, width, height, &rgba, 7, &governor)
            .unwrap_or_else(|e| panic!("{width}x{height} refused at {budget} bytes: {e}"));
        assert_eq!(
            (render.width, render.height),
            (plan.output_width, plan.output_height),
            "the plan names the frame apply returns"
        );
        let held = governor.snapshot();
        assert_eq!(
            held.active_bytes,
            source_bytes + plan.output_bytes,
            "after the render only the decode lease and the output frame stay leased"
        );
        assert!(
            held.peak_bytes >= source_bytes + plan.peak_bytes,
            "the peak lease covered apply: {} < {}",
            held.peak_bytes,
            source_bytes + plan.peak_bytes
        );
        assert!(
            held.peak_bytes <= budget,
            "the lease stayed inside the budget"
        );
        drop(render);
        drop(decode_lease);
        assert!(governor.snapshot().is_settled(), "nothing leaked");
        plan
    }

    #[test]
    fn export_24mp_tone_only_admitted_at_8gb_budget() {
        let plan = export_admitted(&tone_only(), 6000, 4000, BUDGET_8GB);
        // A tone-only stack charges its clone and the margin, not sixteen
        // source-sized buffers.
        let source = 6000u64 * 4000 * 4;
        assert_eq!(plan.peak_bytes, source * 5 / 4);
        assert!(plan.peak_bytes < source * 2);
    }

    #[test]
    fn export_12mp_tone_only_admitted_at_8gb_budget() {
        export_admitted(&tone_only(), 4240, 2832, BUDGET_8GB);
    }

    #[test]
    fn export_48mp_tone_only_admitted_at_16gb_budget() {
        export_admitted(&tone_only(), 8000, 6000, BUDGET_16GB);
    }

    #[test]
    fn export_24mp_worst_case_stack_admitted_at_16gb_budget() {
        export_admitted(&worst_case(), 6000, 4000, BUDGET_16GB);
    }

    #[test]
    fn plan_charges_only_the_buffers_the_stack_uses() {
        let (w, h) = (6000u32, 4000u32);
        let source = u64::from(w) * u64::from(h) * 4;
        let margin = |bytes: u64| bytes.div_ceil(4) * 5;
        let plan = |stack: &EditStack| plan_v1_apply(stack, w, h).unwrap().peak_bytes;

        assert_eq!(plan(&EditStack::new()), margin(source));
        assert_eq!(plan(&tone_only()), margin(source));

        // Crop: the clone and the cropped output are alive together.
        let mut cropped = tone_only();
        cropped
            .set(Op::Crop(CropRect {
                x: 0.1,
                y: 0.1,
                w: 0.8,
                h: 0.8,
            }))
            .unwrap();
        let out = 4800u64 * 3200 * 4;
        assert_eq!(plan(&cropped), margin(source + out));

        // Straighten adds its output, which grows with the angle.
        let mut turned = tone_only();
        turned.set(Op::Straighten(3.0)).unwrap();
        let mut steep = tone_only();
        steep.set(Op::Straighten(45.0)).unwrap();
        assert!(plan(&turned) > plan(&cropped));
        assert!(plan(&steep) > plan(&turned));
        assert!(plan(&steep) < margin(source * 31 / 10));

        // A blur stack is the expensive one, and Sharpen sits between.
        let mut sharp = tone_only();
        sharp.set(Op::Sharpen(1.0)).unwrap();
        let mut blur = tone_only();
        blur.set(Op::Glow(Glow::new(0.5, 0.35).unwrap())).unwrap();
        assert!(plan(&sharp) > plan(&steep));
        assert_eq!(plan(&blur), margin(source * 12));
        assert!(plan(&blur) > plan(&sharp));
        // The flat multiplier it replaces charged sixteen sources for all.
        assert!(plan(&blur) < source * 16);
    }

    /// A cache that gives its resident lease back when asked.
    struct Cache {
        held: Mutex<Option<MemoryLease>>,
        calls: AtomicU64,
    }

    impl PressureRelief for Cache {
        fn relieve(&self) -> u64 {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.held.lock().unwrap().take().map_or(0, |lease| {
                let bytes = lease.bytes();
                drop(lease);
                bytes
            })
        }
    }

    #[test]
    fn relieve_pressure_runs_before_refusal() {
        let (w, h) = (256u32, 256u32);
        let source = u64::from(w) * u64::from(h) * 4;
        let plan = plan_v1_apply(&tone_only(), w, h).unwrap();
        // Room for the render only if the cache gives its bytes back.
        let budget = plan.peak_bytes + source / 2;
        let governor = MemoryGovernor::new(budget).unwrap();
        let cache = Arc::new(Cache {
            held: Mutex::new(Some(
                governor
                    .try_acquire(MemoryKind::CpuPixels, source / 2 + 1024)
                    .unwrap(),
            )),
            calls: AtomicU64::new(0),
        });
        let relief: Arc<dyn PressureRelief> = cache.clone();
        governor.register_relief(&relief);
        assert!(governor.available_bytes() < plan.peak_bytes);

        let rgba = frame(w, h);
        let render = apply_v1_export_governed(&tone_only(), w, h, &rgba, 7, &governor)
            .expect("the render fits once cached thumbnails are released");
        assert!(
            cache.calls.load(Ordering::SeqCst) >= 1,
            "the governor asked the cache to release before it admitted"
        );
        assert_eq!(render.rgba, apply(&tone_only(), w, h, &rgba, 7).2);
        drop(render);
        drop(relief);

        // Bytes that nothing can release still refuse, and the relief ran first.
        let governor = MemoryGovernor::new(budget).unwrap();
        let cache = Arc::new(Cache {
            held: Mutex::new(None),
            calls: AtomicU64::new(0),
        });
        let relief: Arc<dyn PressureRelief> = cache.clone();
        governor.register_relief(&relief);
        let _pinned = governor
            .try_acquire(MemoryKind::CpuPixels, source / 2 + 1024)
            .unwrap();
        let refused = apply_v1_export_governed(&tone_only(), w, h, &rgba, 7, &governor);
        assert!(matches!(refused, Err(V1RenderError::Refused { .. })));
        assert!(
            cache.calls.load(Ordering::SeqCst) >= 1,
            "the refusal came after the relief hooks ran"
        );
    }

    #[test]
    fn refusal_message_names_sizes_and_setting() {
        let (w, h) = (6000u32, 4000u32);
        let stack = worst_case();
        let plan = plan_v1_apply(&stack, w, h).unwrap();
        // A 128 MiB budget: far below a 24 MP blur stack.
        let budget = 128 * MIB;
        let governor = MemoryGovernor::new(budget).unwrap();
        let rgba = frame(w, h);
        let error = match apply_v1_export_governed(&stack, w, h, &rgba, 7, &governor) {
            Ok(_) => panic!("a 24 MP worst-case stack cannot fit 128 MiB"),
            Err(error) => error,
        };
        match &error {
            V1RenderError::Refused {
                width,
                height,
                needed_bytes,
                budget_bytes,
                cause,
            } => {
                assert_eq!((*width, *height), (w, h));
                assert_eq!(*needed_bytes, plan.peak_bytes);
                assert_eq!(*budget_bytes, budget);
                assert!(matches!(cause, MemoryError::BudgetExceeded { .. }));
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
        let message = error.to_string();
        assert!(message.contains("6000 by 4000"), "photo size: {message}");
        assert!(
            message.contains(&plan.peak_bytes.to_string()),
            "bytes needed: {message}"
        );
        assert!(message.contains(&budget.to_string()), "budget: {message}");
        assert!(
            message.contains("raise the memory budget in Settings"),
            "what to do: {message}"
        );
        assert_eq!(governor.snapshot().active_bytes, 0, "nothing stayed leased");
    }
}
