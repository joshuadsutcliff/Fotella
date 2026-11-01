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

// ---------------------------------------------------------------- print spool
// [claude-code 2026-11-01]

#[cfg(unix)]
mod print_spool {
    use super::{check, scratch};
    use fotella_core::platform_capability::{
        print_spool_report, probe_print_outcome, probe_print_spool, probe_print_spool_with,
        CapabilityStatus, PrintOutcome, PrintProbeConfig, UnavailableReason,
    };
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    /// A fake `lpstat` written at runtime: `#!/bin/sh` plus `body`, mode `mode`.
    fn fake_lpstat(tag: &str, body: &str, mode: u32) -> PathBuf {
        let dir = scratch(&format!("lpstat-{tag}"));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("lpstat");
        {
            let mut f = std::fs::File::create(&path).unwrap();
            f.write_all(format!("#!/bin/sh\n{body}\n").as_bytes())
                .unwrap();
            f.sync_all().unwrap();
        }
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        path
    }

    fn config(lpstat: Option<PathBuf>, deadline_ms: u64) -> PrintProbeConfig {
        PrintProbeConfig {
            lpstat,
            deadline: Duration::from_millis(deadline_ms),
            cups_sockets: Vec::new(),
            network_server: None,
        }
    }

    #[test]
    fn two_destinations_and_a_default_are_reachable() {
        let lp = fake_lpstat(
            "two",
            "case \"$1\" in\n-e) printf 'Office\\nHome_Laser\\n' ;;\n-d) echo 'system default destination: Office' ;;\nesac",
            0o755,
        );
        let cfg = config(Some(lp.clone()), 5000);
        assert_eq!(
            probe_print_outcome(&cfg),
            PrintOutcome::Reachable {
                destinations: vec!["Office".into(), "Home_Laser".into()],
                default: Some("Office".into()),
            }
        );
        let report = probe_print_spool_with(&cfg);
        check(&report);
        assert!(
            report.ci_line().ends_with(&format!(
                "status=available outcome=reachable destinations=2 default=Office endpoint={}",
                lp.display()
            )),
            "{}",
            report.ci_line()
        );
    }

    #[test]
    fn silent_success_is_reachable_with_no_destinations() {
        let lp = fake_lpstat("empty", "exit 0", 0o755);
        let cfg = config(Some(lp), 5000);
        assert_eq!(
            probe_print_outcome(&cfg),
            PrintOutcome::ReachableNoDestinations
        );
        let report = probe_print_spool_with(&cfg);
        check(&report);
        assert!(report.ci_line().contains(
            "status=available outcome=reachable_no_destinations destinations=0 default=-"
        ));
    }

    #[test]
    fn no_destinations_added_stderr_is_reachable_with_no_destinations() {
        let lp = fake_lpstat(
            "nodest",
            "echo 'lpstat: No destinations added.' >&2\nexit 1",
            0o755,
        );
        assert_eq!(
            probe_print_outcome(&config(Some(lp), 5000)),
            PrintOutcome::ReachableNoDestinations
        );
    }

    #[test]
    fn non_zero_exit_is_failed_not_empty() {
        let lp = fake_lpstat(
            "fail",
            "echo 'lpstat: Bad file descriptor' >&2\nexit 3",
            0o755,
        );
        let cfg = config(Some(lp), 5000);
        match probe_print_outcome(&cfg) {
            PrintOutcome::Failed {
                operation, code, ..
            } => {
                assert_eq!(operation, "lpstat -e");
                assert_eq!(code, Some(3));
            }
            other => panic!("expected Failed, got {other:?}"),
        }
        let report = probe_print_spool_with(&cfg);
        check(&report);
        assert!(
            matches!(&report.status, CapabilityStatus::Unavailable(u) if u.reason == UnavailableReason::Failed)
        );
    }

    #[test]
    fn forbidden_is_denied() {
        let lp = fake_lpstat("forbidden", "echo 'lpstat: Forbidden' >&2\nexit 1", 0o755);
        let cfg = config(Some(lp), 5000);
        assert!(matches!(
            probe_print_outcome(&cfg),
            PrintOutcome::Denied { .. }
        ));
        let report = probe_print_spool_with(&cfg);
        check(&report);
        assert!(
            matches!(&report.status, CapabilityStatus::Unavailable(u) if u.reason == UnavailableReason::Denied)
        );
    }

    #[test]
    fn non_executable_lpstat_is_denied() {
        let lp = fake_lpstat("noexec", "exit 0", 0o644);
        match probe_print_outcome(&config(Some(lp), 5000)) {
            PrintOutcome::Denied { operation, .. } => assert_eq!(operation, "spawn lpstat -e"),
            other => panic!("expected Denied, got {other:?}"),
        }
    }

    #[test]
    fn sleeping_past_the_deadline_is_a_timeout_failure() {
        let lp = fake_lpstat("sleep", "exec sleep 5", 0o755);
        let start = Instant::now();
        let outcome = probe_print_outcome(&config(Some(lp), 300));
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "{:?}",
            start.elapsed()
        );
        match outcome {
            PrintOutcome::Failed {
                operation,
                code,
                message,
            } => {
                assert_eq!(operation, "lpstat -e");
                assert_eq!(code, None);
                assert!(message.contains("timed out"), "{message}");
            }
            other => panic!("expected a timeout, got {other:?}"),
        }
    }

    #[test]
    fn absent_lpstat_is_missing_client_without_an_endpoint() {
        let missing = scratch("lpstat-absent").join("lpstat");
        let cfg = config(Some(missing), 5000);
        assert!(matches!(
            probe_print_outcome(&cfg),
            PrintOutcome::MissingClient { endpoint: None, .. }
        ));
        let report = probe_print_spool_with(&cfg);
        check(&report);
        assert!(
            matches!(&report.status, CapabilityStatus::Unavailable(u) if u.reason == UnavailableReason::Unsupported)
        );
        assert!(matches!(
            probe_print_outcome(&config(None, 5000)),
            PrintOutcome::MissingClient { endpoint: None, .. }
        ));
    }

    #[test]
    fn absent_lpstat_with_a_live_socket_reports_the_endpoint() {
        // Short name: Unix socket paths are limited to about 104 bytes.
        let sock = std::env::temp_dir().join(format!("fcs-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&sock);
        let _listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let mut cfg = config(None, 5000);
        cfg.cups_sockets = vec![sock.clone()];
        assert_eq!(
            probe_print_outcome(&cfg),
            PrintOutcome::MissingClient {
                endpoint: Some(sock.display().to_string()),
                detail: "lpstat not found on PATH; install the CUPS client tools (lpstat)".into(),
            }
        );
        let report = probe_print_spool_with(&cfg);
        check(&report);
        assert!(report
            .ci_line()
            .contains("status=available outcome=missing_client destinations=- default=-"));
        let _ = std::fs::remove_file(&sock);
    }

    #[test]
    fn network_server_without_client_is_not_probed() {
        let mut cfg = config(None, 5000);
        cfg.network_server = Some("print.example".into());
        assert!(matches!(
            probe_print_outcome(&cfg),
            PrintOutcome::NotProbed { .. }
        ));
        let report = probe_print_spool_with(&cfg);
        check(&report);
        assert!(report.ci_line().ends_with("reason=not_probed"));
    }

    #[test]
    fn unsupported_maps_to_unsupported() {
        let report = print_spool_report(
            "-",
            PrintOutcome::Unsupported {
                detail: "no mechanism".into(),
            },
        );
        check(&report);
        assert!(report.ci_line().ends_with("reason=unsupported"));
    }

    /// Prints this host's real probe line; run with `--nocapture`.
    #[test]
    fn print_spool_line_on_this_host() {
        let report = probe_print_spool();
        check(&report);
        println!("{}", report.ci_line());
    }
}

#[test]
fn lpstat_parsers_follow_the_man_page_formats() {
    use fotella_core::platform_capability::{
        classify_lpstat_exit, outcome_from_lpstat, parse_lpstat_default, parse_lpstat_destinations,
        LpstatRun, PrintOutcome,
    };
    let p = "printer Office is idle.  enabled since Sat Nov  1 10:00:00 2026\n\
             \tDescription: Office\n\
             printer Lab disabled since Sat Nov  1 10:00:00 2026 -\n";
    assert_eq!(parse_lpstat_destinations(p), vec!["Office", "Lab"]);
    assert_eq!(
        parse_lpstat_destinations("Office\nLab\n\n"),
        vec!["Office", "Lab"]
    );
    assert_eq!(
        parse_lpstat_default("system default destination: Lab\n"),
        Some("Lab".into())
    );
    assert_eq!(
        parse_lpstat_default("no system default destination\n"),
        None
    );
    assert_eq!(
        outcome_from_lpstat("", "no system default destination\n"),
        PrintOutcome::ReachableNoDestinations
    );
    let ok = LpstatRun {
        success: true,
        code: Some(0),
        stdout: String::new(),
        stderr: String::new(),
    };
    assert_eq!(classify_lpstat_exit("lpstat -e", &ok), None);
    let silent_fail = LpstatRun {
        success: false,
        code: Some(2),
        ..ok
    };
    assert!(matches!(
        classify_lpstat_exit("lpstat -e", &silent_fail),
        Some(PrintOutcome::Failed { code: Some(2), .. })
    ));
}

#[test]
fn windows_enum_printers_codes_classify_without_windows() {
    use fotella_core::platform_capability::{classify_enum_printers_query, PrintOutcome};
    assert_eq!(classify_enum_printers_query(true, 0, 0), Ok(0));
    assert_eq!(classify_enum_printers_query(false, 122, 512), Ok(512));
    assert!(matches!(
        classify_enum_printers_query(false, 5, 0),
        Err(PrintOutcome::Denied { .. })
    ));
    match classify_enum_printers_query(false, 1722, 0) {
        Err(PrintOutcome::Failed {
            operation, code, ..
        }) => {
            assert_eq!(operation, "EnumPrintersW");
            assert_eq!(code, Some(1722));
        }
        other => panic!("expected Failed, got {other:?}"),
    }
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
