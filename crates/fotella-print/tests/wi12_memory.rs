//! WI-12 (step 23): a version 1 photo prints at the 8 GB default budget.
//!
//! The plan charged sixteen source-sized buffers and a second frame lease for
//! every version 1 source. It now charges the stack's own peak, and plans the
//! retained RGBA8 frame together with the linear frame, as `render_v1` holds
//! them. Every test sits in `mod memory` so `cargo test ... memory` selects it.

mod common;

mod memory {
    use super::common::*;
    use fotella_core::{CancelToken, MemoryGovernor};
    use fotella_edit::sidecar::record_sidecar_bytes;
    use fotella_edit::{EditStack, Op, StackRecord};
    use fotella_print::layout::*;
    use fotella_print::*;

    const MIB: u64 = 1 << 20;
    /// The 8 GB default: one eighth of system RAM.
    const BUDGET_8GB: u64 = 1024 * MIB;

    fn v1_tone_only_source(dir: &TempDir, w: u32, h: u32) -> OutputSources {
        let path = dir.path("big.png");
        write_fixture(&path, w, h, 1);
        let mut sources = sources_of(std::slice::from_ref(&path));
        let mut stack = EditStack::new();
        stack.set(Op::Exposure(0.25)).unwrap();
        sources.0[0].edit_record = record_sidecar_bytes("big.png", &StackRecord::V1(stack));
        assert!(!sources.0[0].edit_record.is_empty());
        sources
    }

    #[test]
    fn print_12mp_admitted_at_8gb_budget() {
        let (w, h) = (4000u32, 3000u32);
        let dir = TempDir::new("wi12-print");
        let sources = v1_tone_only_source(&dir, w, h);
        let doc = small_doc(100, PrintTemplate::Single, 1);
        let governor = MemoryGovernor::new(BUDGET_8GB).unwrap();
        let cancel = CancelToken::new();

        let plan = plan_document(&doc, &sources, BUDGET_8GB).expect("the plan fits 8 GB");
        let source = &plan.sources[0];
        let rgba = u64::from(w) * u64::from(h) * 4;
        // A tone-only stack plans its clone and the margin, not sixteen
        // source-sized buffers.
        assert_eq!(source.render_peak_bytes, rgba * 5 / 4);
        assert!(source.render_peak_bytes < rgba * 2);
        // The retained frame and the linear frame, not render plus frame.
        assert!(plan.peak_bytes <= BUDGET_8GB / 4 * 3, "{}", plan.peak_bytes);

        let permit = admit_document(&governor, &plan, &cancel).expect("admitted at 8 GB");
        let mut composer = BandComposer::new(&doc, &sources, &permit).unwrap();
        let mut bands = 0;
        while let Some(band) = composer.next_band(&cancel).unwrap() {
            bands += 1;
            drop(band);
        }
        let summary = composer.finish(&cancel).unwrap();
        assert_eq!(bands, 5);
        assert!(
            summary.peak_leased_bytes <= plan.peak_bytes,
            "the run stayed inside its plan: {} > {}",
            summary.peak_leased_bytes,
            plan.peak_bytes
        );
        drop(permit);
        assert!(governor.snapshot().is_settled());
    }
}
