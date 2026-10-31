//! Scripted work-path run with the panic hook installed: drive the non-UI
//! paths fotella-core exposes (settings load, backend resolution, memory
//! governor leasing, pressure planning, every capability probe) and assert
//! the panic log is empty afterwards. CI runs it with
//! `cargo test -p fotella-core --test edit_path_panic_log`.
//!
//! Limitation: this exercises core paths only. fotella-edit depends on
//! fotella-core, so core cannot call into the edit graph without a cycle; a
//! real edit-path run belongs in a fotella-edit (or fotella-app) test that
//! installs the same hook with `FOTELLA_PANIC_LOG` set, loads a fixture,
//! applies and renders an edit stack, exports, and then asserts
//! `panic_log::is_empty_log`. [claude-code 2026-10-31]

use fotella_core::panic_log::{install, is_empty_log, records, PANIC_LOG_ENV};
use fotella_core::platform_capability::probe_all_core;
use fotella_core::{
    plan_image_work, resolve_backend, try_load, ComputeBackend, MemoryError, MemoryGovernor,
    MemoryKind, PerformanceSettings, TiledCost, WorkCost, WorkRequest, MIB,
};

/// A job whose passes cost a fixed multiple of its pixels, enough to make
/// the planner walk its pressure steps on a small budget.
struct Flat {
    pixels: u64,
}

impl WorkCost for Flat {
    fn contiguous_peak(&self) -> Result<u64, MemoryError> {
        Ok(self.pixels * 16)
    }
    fn proxy_peak(&self, width: u32, height: u32) -> Result<u64, MemoryError> {
        Ok(u64::from(width) * u64::from(height) * 16)
    }
    fn tiled(&self, edge: u32) -> Result<Option<TiledCost>, MemoryError> {
        let tile = u64::from(edge) * u64::from(edge) * 16;
        Ok(Some(TiledCost {
            halo: 8,
            peak_bytes: tile * 2,
            temporary_bytes: self.pixels * 8,
        }))
    }
}

#[test]
fn core_work_paths_leave_the_panic_log_empty() {
    let dir = std::env::temp_dir().join(format!("fotella-edit-path-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("edit-path-panic.log");
    std::env::set_var(PANIC_LOG_ENV, &log);
    assert_eq!(install("edit-path-test"), Some(log.clone()));

    // Settings: a missing file is a typed result, and a saved one loads.
    let settings_path = dir.join("settings.json");
    let _ = try_load(&settings_path);
    let settings = PerformanceSettings::default();
    settings.save(&settings_path).unwrap();
    let loaded = try_load(&settings_path).unwrap();
    for backend in [
        ComputeBackend::Auto,
        ComputeBackend::Cpu,
        ComputeBackend::Gpu,
    ] {
        let _ = resolve_backend(backend);
    }
    let _ = loaded.backend_selection();

    // Governor: lease, upgrade, shrink, release.
    let governor = MemoryGovernor::new(64 * MIB).unwrap();
    let mut lease = governor.try_acquire(MemoryKind::Decode, 8 * MIB).unwrap();
    lease.upgrade_to(16 * MIB).unwrap();
    lease.shrink_to(4 * MIB);
    lease.release();
    assert!(
        governor
            .try_acquire(MemoryKind::CpuPixels, 128 * MIB)
            .is_err(),
        "over budget is refused"
    );

    // Planner: one job that fits, one that must tile.
    let edges = [2048, 1024, 512];
    for (w, h) in [(1000u32, 1000u32), (12_000, 8_000)] {
        let request = WorkRequest {
            width: w,
            height: h,
            interactive: false,
            full_export: true,
            retained_bytes: 0,
            available_temporary_bytes: 16 * 1024 * MIB,
            tile_edges: &edges,
        };
        let _ = plan_image_work(
            64 * MIB,
            request,
            &Flat {
                pixels: u64::from(w) * u64::from(h),
            },
        );
    }

    // Every capability probe.
    let set = probe_all_core(&dir.join("cache"), &dir);
    assert_eq!(set.ci_lines().len(), fotella_core::Capability::ALL.len());

    std::env::remove_var(PANIC_LOG_ENV);
    assert!(
        is_empty_log(&log).unwrap(),
        "panic records: {:?}",
        records(&log).unwrap()
    );
    let _ = std::fs::remove_dir_all(&dir);
}
