//! Contract tests for the platform-capability probes in fotella-image. They
//! pin the report shapes and the typed reasons, not what this host's display
//! or process table happens to say.
//! [claude-code 2026-10-31]

use fotella_core::platform_capability::{CapabilityStatus, UnavailableReason};
use fotella_image::display::{
    display_bounds_report, platform_source, probe_display_bounds, probe_display_icc, source_for,
    DisplayId,
};
use fotella_image::raw::isolated::worker_rss_report;

fn assert_ci_line(line: &str) {
    let mut tokens = line.split_whitespace();
    assert!(
        tokens.next().is_some_and(|t| t.starts_with("capability=")),
        "{line}"
    );
    for token in line.split_whitespace() {
        assert!(
            token
                .split_once('=')
                .is_some_and(|(k, v)| !k.is_empty() && !v.is_empty()),
            "{token} in {line}"
        );
    }
}

#[test]
fn platform_source_report_is_well_formed() {
    let source = platform_source();
    let display = source.main_display().unwrap_or(DisplayId(0));
    let report = probe_display_icc(source.as_ref(), display);
    if let CapabilityStatus::Unavailable(u) = &report.status {
        assert!(!u.detail.trim().is_empty());
    }
    assert_ci_line(&report.ci_line());
}

/// A Windows build selects the real WCS adapter for "windows" (display.rs
/// `source_for`), so there only Linux is a stub; the live Windows reader is
/// proven by the capability probe on a host with a display.
#[test]
fn stub_platforms_are_unsupported_and_name_the_adapters() {
    if cfg!(windows) {
        assert!(source_for("windows").adapter_missing().is_none());
    }
    if cfg!(target_os = "linux") {
        assert!(source_for("linux").adapter_missing().is_none());
    }
    for os in ["linux", "windows"]
        .into_iter()
        .filter(|os| !(cfg!(windows) && *os == "windows"))
        .filter(|os| !(cfg!(target_os = "linux") && *os == "linux"))
    {
        let report = probe_display_icc(source_for(os).as_ref(), DisplayId(0));
        match &report.status {
            CapabilityStatus::Unavailable(u) => {
                assert_eq!(u.reason, UnavailableReason::Unsupported, "{os}");
                assert!(u.detail.contains("not implemented"), "{}", u.detail);
                assert!(
                    u.detail.contains("colord") && u.detail.contains("GetICMProfile"),
                    "{}",
                    u.detail
                );
            }
            other => panic!("{os}: expected Unavailable, got {other:?}"),
        }
        assert_ci_line(&report.ci_line());
    }
}

#[test]
fn bounds_are_not_probed_here_and_zero_size_fails() {
    let not_probed = probe_display_bounds();
    assert!(
        matches!(&not_probed.status, CapabilityStatus::Unavailable(u)
        if u.reason == UnavailableReason::NotProbed && u.detail.contains("winit"))
    );

    for (w, h, s) in [(0, 1080, 1000), (1920, 0, 1000), (1920, 1080, 0)] {
        let r = display_bounds_report(DisplayId(1), 0, 0, w, h, s);
        assert!(
            matches!(&r.status, CapabilityStatus::Unavailable(u) if u.reason == UnavailableReason::Failed)
        );
    }
    let ok = display_bounds_report(DisplayId(1), -1920, 0, 1920, 1080, 2000);
    assert!(ok.is_available());
    assert_ci_line(&ok.ci_line());
}

#[test]
fn own_process_rss_is_measured_on_supported_oses() {
    let report = worker_rss_report(std::process::id(), u64::MAX);
    assert_ci_line(&report.ci_line());
    match &report.status {
        CapabilityStatus::Available(rss) => {
            assert!(rss.measured_bytes.is_some_and(|m| m > 0));
            assert_eq!(rss.ceiling_bytes, u64::MAX);
        }
        CapabilityStatus::Unavailable(u) => {
            let supported = cfg!(any(target_os = "macos", target_os = "linux", windows));
            if supported {
                panic!("supported OS must measure, got {u:?}");
            }
            assert_eq!(u.reason, UnavailableReason::Unsupported);
        }
    }
}
