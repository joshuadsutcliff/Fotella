//! The application's platform-capability report, aggregated across lanes.
//!
//! `fotella_core::platform_capability::probe_all_core` can only fill what
//! core owns: core has no wgpu, no colour engine, no window and no RAW
//! supervisor, and it must not depend on fotella-gpu, fotella-image or
//! fotella-ui (they depend on it). So it reports the GPU adapter, display
//! ICC, display bounds and worker RSS as `NotProbed`. The app is the first
//! crate that links every lane, so the full set is assembled here, from the
//! objects the app actually runs with: the open thumbnail cache, the RAW
//! supervisor under the app's governor, and the display profile source the
//! UI is handed. Every field is filled by its owning lane's live probe;
//! none is left at core's `NotProbed` placeholder. [claude-code 2026-10-31]

use std::path::Path;

use fotella_core::platform_capability::{
    probe_free_disk, probe_open, probe_print_spool, probe_reveal, probe_trash, CoreProbeSet,
};
use fotella_image::display::DisplayProfileSource;

use crate::raw::RawSources;
use crate::thumbs::ThumbLoader;

/// Probe every capability with the app's own objects. `disk_dir` is the
/// directory whose free space matters (the temporary-spill directory).
/// [claude-code 2026-10-31]
pub fn probe_all(
    cache: &ThumbLoader,
    raw: &RawSources,
    display_source: &dyn DisplayProfileSource,
    disk_dir: &Path,
) -> CoreProbeSet {
    let display = display_source
        .main_display()
        .map_err(|e| format!("no main display from {}: {e}", display_source.name()));
    let (display_icc, display_bounds) =
        fotella_ui::display::display_capabilities(display_source, display);
    CoreProbeSet {
        display_icc,
        display_bounds,
        trash: probe_trash(),
        open: probe_open(),
        reveal: probe_reveal(),
        gpu_adapter: fotella_gpu::probe_adapter(),
        print_spool: probe_print_spool(),
        worker_rss: raw.rss_capability(),
        thumbnail_cache: cache.cache_capability(),
        free_disk: probe_free_disk(disk_dir),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fotella_core::platform_capability::{CapabilityStatus, UnavailableReason};

    /// The not-probed ones, by key.
    fn not_probed(set: &CoreProbeSet) -> Vec<String> {
        set.ci_lines()
            .into_iter()
            .filter(|l| l.ends_with("reason=not_probed"))
            .collect()
    }

    /// The aggregated set leaves nothing at core's `NotProbed` on any OS, and
    /// the cache report names the directory the open cache uses.
    #[test]
    fn the_aggregated_set_leaves_nothing_not_probed() {
        let dir = std::env::temp_dir().join(format!("fotella-capabilities-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let thumbs = dir.join("thumbs");
        let governor = fotella_core::PerformanceSettings::default()
            .memory_governor()
            .unwrap();
        let loader = ThumbLoader::open_with_governor(&thumbs, 160, governor.clone()).unwrap();
        // The worker binary need not exist: the RSS capability is the
        // supervisor's reader and ceiling, and constructing spawns nothing.
        let raw = RawSources::new(dir.join("no-worker"), governor.clone());
        let source = fotella_image::display::platform_source();
        let set = probe_all(&loader, &raw, source.as_ref(), &std::env::temp_dir());
        for line in set.ci_lines() {
            println!("{line}");
        }
        for (key, detail) in [
            ("display_icc", status_detail(&set.display_icc.status)),
            ("display_bounds", status_detail(&set.display_bounds.status)),
            ("worker_rss", status_detail(&set.worker_rss.status)),
            ("gpu_adapter", status_detail(&set.gpu_adapter.status)),
        ] {
            println!("{key}: {detail}");
        }
        assert_eq!(not_probed(&set), Vec::<String>::new());
        match &set.thumbnail_cache.status {
            CapabilityStatus::Available(c) => assert_eq!(c.path, thumbs.display().to_string()),
            other => panic!("{other:?}"),
        }
        // The worker RSS ceiling is the supervisor's: budget plus overshoot.
        match &set.worker_rss.status {
            CapabilityStatus::Available(r) => {
                assert_eq!(
                    r.ceiling_bytes,
                    governor.budget_bytes() + fotella_image::raw::SAMPLER_OVERSHOOT_BYTES
                );
                assert!(r.measured_bytes.is_some_and(|m| m > 0));
            }
            CapabilityStatus::Unavailable(u) => {
                assert_eq!(u.reason, UnavailableReason::Unsupported, "{u:?}");
                #[cfg(any(target_os = "macos", target_os = "linux", windows))]
                panic!("the supervisor has an RSS reader on this OS: {u:?}");
            }
        }
        drop(loader);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// On macOS each of the three lanes core cannot reach has a live value:
    /// ColorSync's profile for the main display, CoreGraphics bounds for it,
    /// and the supervisor's RSS reader. In a logged-in GUI session the two
    /// display reports are Available; a headless runner with no display may
    /// get a typed `Failed`, which the test accepts and prints, never
    /// `NotProbed` or `Unsupported`.
    #[cfg(target_os = "macos")]
    #[test]
    fn on_macos_display_and_worker_rss_are_live() {
        let dir =
            std::env::temp_dir().join(format!("fotella-capabilities-mac-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let governor = fotella_core::PerformanceSettings::default()
            .memory_governor()
            .unwrap();
        let loader =
            ThumbLoader::open_with_governor(&dir.join("thumbs"), 160, governor.clone()).unwrap();
        let raw = RawSources::new(dir.join("no-worker"), governor);
        let source = fotella_image::display::platform_source();
        let set = probe_all(&loader, &raw, source.as_ref(), &std::env::temp_dir());
        assert!(set.worker_rss.is_available(), "{:?}", set.worker_rss);
        // Available in a GUI session; a headless runner may only reach a
        // typed Failed. Never NotProbed or Unsupported on macOS.
        for (key, status) in [
            ("display_icc", status_detail(&set.display_icc.status)),
            ("display_bounds", status_detail(&set.display_bounds.status)),
        ] {
            println!("{key}: {status}");
            assert!(
                status.starts_with("available") || status.starts_with("failed"),
                "{key}: {status}"
            );
        }
        if let CapabilityStatus::Available(b) = &set.display_bounds.status {
            assert!(
                b.width > 0 && b.height > 0 && b.scale_milli >= 1000,
                "{b:?}"
            );
        }
        // The bounds and the profile are for the same display.
        if let (CapabilityStatus::Available(i), CapabilityStatus::Available(b)) =
            (&set.display_icc.status, &set.display_bounds.status)
        {
            assert_eq!(i.display, b.display);
        }
        drop(loader);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn status_detail<T: std::fmt::Debug>(s: &CapabilityStatus<T>) -> String {
        match s {
            CapabilityStatus::Available(p) => format!("available {p:?}"),
            CapabilityStatus::Unavailable(u) => format!("{} ({})", u.reason.ci_class(), u.detail),
        }
    }
}
