//! Contracts every capability probe keeps on any host: it returns without
//! panicking, an unavailable status always says why, and the CI line is
//! tokenizable. Nothing here assumes what this machine has installed.
//! [claude-code 2026-10-31]

use std::path::PathBuf;

use fotella_core::platform_capability::{
    probe_all_core, probe_cache_dir, probe_free_disk, CapabilityReport, CapabilityStatus, CiFields,
    UnavailableReason,
};

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fotella-capability-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn check<T: CiFields>(report: &CapabilityReport<T>) {
    if let CapabilityStatus::Unavailable(u) = &report.status {
        assert!(!u.detail.trim().is_empty(), "{}", report.ci_line());
    }
    let line = report.ci_line();
    let tokens: Vec<(&str, &str)> = line
        .split(' ')
        .map(|t| {
            t.split_once('=')
                .unwrap_or_else(|| panic!("token without '=': {t} in {line}"))
        })
        .collect();
    assert!(
        tokens.iter().all(|(k, v)| !k.is_empty() && !v.is_empty()),
        "{line}"
    );
    assert_eq!(tokens[0], ("capability", report.capability.key()), "{line}");
    assert_eq!(tokens[1], ("os", std::env::consts::OS), "{line}");
    assert_eq!(tokens[2].0, "status", "{line}");
    match &report.status {
        CapabilityStatus::Available(_) => assert_eq!(tokens[2].1, "available"),
        CapabilityStatus::Unavailable(u) => {
            assert_eq!(tokens[2].1, "unavailable");
            assert_eq!(tokens[3], ("reason", u.reason.ci_class()), "{line}");
        }
    }
}

#[test]
fn every_core_probe_returns_a_well_formed_report() {
    let cache = scratch("all-cache");
    let set = probe_all_core(&cache, &std::env::temp_dir());
    check(&set.display_icc);
    check(&set.display_bounds);
    check(&set.trash);
    check(&set.open);
    check(&set.reveal);
    check(&set.gpu_adapter);
    check(&set.print_spool);
    check(&set.worker_rss);
    check(&set.thumbnail_cache);
    check(&set.free_disk);
    let lines = set.ci_lines();
    assert_eq!(lines.len(), fotella_core::Capability::ALL.len());
    for line in &lines {
        println!("{line}");
    }
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn free_disk_on_a_missing_dir_fails_rather_than_reading_zero() {
    let missing = scratch("missing-disk");
    let report = probe_free_disk(&missing);
    match &report.status {
        CapabilityStatus::Unavailable(u) => {
            assert_eq!(u.reason, UnavailableReason::Failed, "{}", u.detail)
        }
        CapabilityStatus::Available(free) => panic!("a missing dir reported {free:?}"),
    }
    check(&report);
}

#[test]
fn cache_probe_on_a_temp_dir_is_available_and_leaves_nothing() {
    let dir = scratch("cache-ok");
    let report = probe_cache_dir(&dir);
    assert!(report.is_available(), "{}", report.ci_line());
    let left: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
    assert!(left.is_empty(), "the probe file was removed: {left:?}");
    check(&report);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn cache_probe_on_a_read_only_dir_is_denied() {
    use std::os::unix::fs::PermissionsExt;
    // Root ignores mode bits, so the refusal this asserts cannot happen.
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: running as root");
        return;
    }
    let dir = scratch("cache-ro");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let report = probe_cache_dir(&dir);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    match &report.status {
        CapabilityStatus::Unavailable(u) => {
            assert_eq!(u.reason, UnavailableReason::Denied, "{}", u.detail)
        }
        CapabilityStatus::Available(_) => panic!("a 0o555 dir accepted a write"),
    }
    check(&report);
    let _ = std::fs::remove_dir_all(&dir);
}
