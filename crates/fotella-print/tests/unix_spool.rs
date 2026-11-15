#![cfg(unix)]
use fotella_core::platform_capability::{print_spool_report, PrintOutcome};
use fotella_print::spool::unix::{
    map_discovery, CommandExecutor, CommandResult, CupsRunner, Discovery, FakeExecutor, FakeGate,
    FakeSpoolRunner, FakeStep, RunError, SystemExecutor,
};
use fotella_print::spool::{SpoolAttempt, SpoolLookup, SpoolRequest, SpoolRunner};
use std::{
    fs,
    num::NonZeroU32,
    sync::Arc,
    time::{Duration, Instant},
};

struct TestDir(std::path::PathBuf);
impl TestDir {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            ".spool-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}
impl Drop for TestDir {
    fn drop(&mut self) {
        // Runs on a panic too.
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn result(success: bool, stdout: &str) -> Result<CommandResult, String> {
    Ok(CommandResult {
        success,
        stdout: stdout.into(),
        stderr: "failure".into(),
    })
}
fn ipp(records: &[(&str, u32, u32)]) -> String {
    let mut xml = String::from("<?xml version=\"1.0\"?><plist><array><dict><key>ResponseAttributes</key><array><dict><key>attributes-charset</key><string>utf-8</string></dict>");
    for (name, id, state) in records {
        xml.push_str(&format!("<dict><key>job-name</key><string>{name}</string><key>job-id</key><integer>{id}</integer><key>job-state</key><integer>{state}</integer></dict>"));
    }
    xml.push_str("</array></dict></array></plist>");
    xml
}
fn setup(
    delay: Duration,
    response: Result<CommandResult, String>,
) -> (FakeSpoolRunner, Arc<FakeExecutor>, SpoolRequest, TestDir) {
    setup_with_gate(delay, response, None)
}
fn setup_with_gate(
    delay: Duration,
    response: Result<CommandResult, String>,
    gate: Option<FakeGate>,
) -> (FakeSpoolRunner, Arc<FakeExecutor>, SpoolRequest, TestDir) {
    let dir = TestDir::new();
    let file = dir.path().join("source.pdf");
    fs::write(&file, b"pdf").unwrap();
    let runner = FakeSpoolRunner::new(dir.path().to_owned());
    let fake = runner.executor.clone();
    fake.push(FakeStep {
        gate,
        delay,
        result: response,
    });
    let job = SpoolRequest {
        queue: "queue".into(),
        nonce: "unique".into(),
        title: "title".into(),
        copies: NonZeroU32::new(2).unwrap(),
        file,
    };
    (runner, fake, job, dir)
}
/// The spool copy a fake `lp` call was given.
fn lp_copy(fake: &FakeExecutor) -> std::path::PathBuf {
    let calls = fake.calls();
    let lp = calls.iter().find(|(p, _)| p == "lp").expect("lp ran");
    std::path::PathBuf::from(&lp.1[6])
}

#[test]
fn late_success_is_unknown_and_the_copy_is_gone_on_return() {
    // The gate holds `lp` past its deadline. The fake ends it at the deadline
    // on the caller's thread, the way the system executor kills and reaps.
    let gate = FakeGate::default();
    let (runner, fake, job, _dir) = setup_with_gate(
        Duration::ZERO,
        result(true, "request id is queue-42 (1 file(s))"),
        Some(gate.clone()),
    );
    assert!(matches!(
        runner.submit(&job, Duration::from_millis(60)),
        SpoolAttempt::Unknown { .. }
    ));
    gate.release();
    assert_eq!(fake.kills(), vec!["lp".to_owned()]);
    assert!(runner.workers().is_empty(), "nothing is left in flight");
    let calls = fake.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "lp");
    assert_eq!(
        &calls[0].1[..6],
        &["-d", "queue", "-t", "unique", "-n", "2"]
    );
    assert!(
        !lp_copy(&fake).exists(),
        "the copy goes when the child is dead"
    );
}
#[test]
fn nonzero_exit_is_refused_and_releases_owned_copy() {
    let (runner, fake, job, _dir) = setup(Duration::from_millis(10), result(false, ""));
    let start = Instant::now();
    assert!(matches!(
        runner.submit(&job, Duration::from_millis(500)),
        SpoolAttempt::Refused { .. }
    ));
    assert!(start.elapsed() < Duration::from_millis(500));
    assert!(runner.workers().is_empty());
    assert!(!lp_copy(&fake).exists());
}

/// Runs every command as the stub at `lp`, through the system executor.
struct StubLp(std::path::PathBuf);
impl CommandExecutor for StubLp {
    fn run(
        &self,
        _program: &str,
        args: &[String],
        deadline: Duration,
    ) -> Result<CommandResult, RunError> {
        SystemExecutor.run(self.0.to_str().unwrap(), args, deadline)
    }
}

#[test]
fn deadline_kills_and_reaps_child() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TestDir::new();
    let file = dir.path().join("source.pdf");
    fs::write(&file, b"pdf").unwrap();
    let seen = dir.path().join("stub.seen");
    let stub = dir.path().join("lp");
    // The stub records its pid and the spool copy it was given, then sleeps
    // as the same process, so the pid is the child the runner owns.
    fs::write(
        &stub,
        format!(
            "#!/bin/sh\nprintf '%s\\n%s\\n' \"$$\" \"$7\" > '{}.tmp'\nmv '{}.tmp' '{}'\nexec sleep 30\n",
            seen.display(),
            seen.display(),
            seen.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
    let spool = dir.path().join("spool");
    fs::create_dir(&spool).unwrap();
    let runner = CupsRunner::new(Arc::new(StubLp(stub)), spool.clone());
    let job = SpoolRequest {
        queue: "queue".into(),
        nonce: "unique".into(),
        title: "title".into(),
        copies: NonZeroU32::new(1).unwrap(),
        file,
    };
    let start = Instant::now();
    let attempt = runner.submit(&job, Duration::from_secs(5));
    assert!(
        start.elapsed() < Duration::from_secs(30),
        "the deadline returned"
    );
    match attempt {
        SpoolAttempt::Unknown { reason } => assert!(reason.contains("stopped"), "{reason}"),
        other => panic!("a deadline outcome is unknown: {other:?}"),
    }
    let seen = fs::read_to_string(&seen).expect("the stub started");
    let mut lines = seen.lines();
    let pid = lines.next().unwrap().trim().to_owned();
    let copy = std::path::PathBuf::from(lines.next().unwrap());
    let alive = std::process::Command::new("kill")
        .args(["-0", &pid])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success();
    assert!(
        !alive,
        "kill -0 {pid} must fail: the child is killed and reaped"
    );
    assert!(copy.starts_with(&spool));
    assert!(!copy.exists(), "the spool copy is gone");
    assert!(runner.workers().is_empty());
}

#[test]
fn system_executor_returns_output_and_exit_status() {
    let out = SystemExecutor
        .run(
            "/bin/sh",
            &[
                "-c".to_owned(),
                "printf 'to stdout'; printf 'to stderr' >&2; exit 3".to_owned(),
            ],
            Duration::from_secs(30),
        )
        .unwrap();
    assert!(!out.success);
    assert_eq!(out.stdout, "to stdout");
    assert_eq!(out.stderr, "to stderr");
    let ok = SystemExecutor
        .run(
            "/bin/sh",
            &["-c".to_owned(), "exit 0".to_owned()],
            Duration::from_secs(30),
        )
        .unwrap();
    assert!(ok.success);
}

#[test]
fn deadline_outcome_triggers_lookup_before_retry() {
    // `lp` is held past the deadline. Its job may still have reached the
    // scheduler, so the outcome is unknown and says to look it up; the nonce
    // lookup then resolves it without a second `lp`.
    let gate = FakeGate::default();
    let (runner, fake, job, _dir) =
        setup_with_gate(Duration::ZERO, result(true, ""), Some(gate.clone()));
    let reason = match runner.submit(&job, Duration::from_millis(50)) {
        SpoolAttempt::Unknown { reason } => reason,
        other => panic!("{other:?}"),
    };
    gate.release();
    assert!(reason.contains("look it up"), "{reason}");
    fake.push(FakeStep {
        gate: None,
        delay: Duration::ZERO,
        result: result(true, "localhost:631"),
    });
    fake.push(FakeStep {
        gate: None,
        delay: Duration::ZERO,
        result: result(true, &ipp(&[("unique", 42, 5)])),
    });
    assert!(matches!(
        runner.lookup("queue", "unique", Duration::from_secs(1)),
        SpoolLookup::Found { job_id, .. } if job_id == "queue-42"
    ));
    let programs: Vec<String> = fake.calls().into_iter().map(|(p, _)| p).collect();
    assert_eq!(programs, vec!["lp", "lpstat", "ipptool"]);
}

#[test]
fn settled_workers_are_reclaimed() {
    let (runner, fake, job, dir) = setup(
        Duration::ZERO,
        result(true, "request id is queue-1 (1 file(s))"),
    );
    for n in 0..100u32 {
        let (gate, outcome) = match n % 3 {
            0 => (
                None,
                result(true, &format!("request id is queue-{} (1 file(s))", n + 1)),
            ),
            1 => (None, result(false, "")),
            _ => (Some(FakeGate::default()), result(true, "")),
        };
        fake.push(FakeStep {
            gate,
            delay: Duration::ZERO,
            result: outcome,
        });
    }
    for _ in 0..101 {
        runner.submit(&job, Duration::from_millis(20));
    }
    assert!(runner.workers().is_empty(), "{:?}", runner.workers());
    let left: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left, vec!["source.pdf".to_owned()], "no spool copy is left");
}
#[test]
fn submission_and_lookup_are_positive_only() {
    let (runner, fake, job, _dir) = setup(
        Duration::ZERO,
        result(true, "request id is queue-42 (1 file(s))"),
    );
    assert!(
        matches!(runner.submit(&job, Duration::from_secs(1)), SpoolAttempt::Acknowledged(r) if r.job_id == "queue-42")
    );
    fake.push(FakeStep {
        gate: None,
        delay: Duration::ZERO,
        result: result(true, "queue-42 user 123 date"),
    });
    assert!(matches!(
        runner.lookup_id("queue", "queue-42", Duration::from_secs(1)),
        SpoolLookup::Found { .. }
    ));
    fake.push(FakeStep {
        gate: None,
        delay: Duration::ZERO,
        result: result(true, ""),
    });
    fake.push(FakeStep {
        gate: None,
        delay: Duration::ZERO,
        result: result(true, ""),
    });
    assert_eq!(
        runner.lookup_id("queue", "queue-42", Duration::from_secs(1)),
        SpoolLookup::NotFound
    );
    fake.push(FakeStep {
        gate: None,
        delay: Duration::ZERO,
        result: result(true, "/private/var/run/cupsd"),
    });
    fake.push(FakeStep {
        gate: None,
        delay: Duration::ZERO,
        result: result(true, &ipp(&[("earlier", 41, 9), ("unique", 42, 3)])),
    });
    assert_eq!(
        runner.lookup("queue", "unique", Duration::from_secs(1)),
        SpoolLookup::Found {
            job_id: "queue-42".into(),
            state: "ipp-state:3".into()
        }
    );
    fake.push(FakeStep {
        gate: None,
        delay: Duration::ZERO,
        result: result(true, "localhost:631"),
    });
    fake.push(FakeStep {
        gate: None,
        delay: Duration::ZERO,
        result: result(true, &ipp(&[("earlier", 41, 9), ("unique", 42, 3)])),
    });
    assert!(
        matches!(runner.lookup("queue", "unique", Duration::from_secs(1)), SpoolLookup::Found { job_id, .. } if job_id == "queue-42")
    );
    let calls = fake.calls();
    let ipp_call = calls
        .iter()
        .find(|(program, _)| program == "ipptool")
        .unwrap();
    assert_eq!(ipp_call.1[0], "-X");
    assert_eq!(
        ipp_call.1[1],
        "ipp://%2Fprivate%2Fvar%2Frun%2Fcupsd/printers/queue"
    );
    fake.push(FakeStep {
        gate: None,
        delay: Duration::ZERO,
        result: result(true, "localhost:631"),
    });
    fake.push(FakeStep {
        gate: None,
        delay: Duration::ZERO,
        result: Err("missing ipptool".into()),
    });
    assert!(matches!(
        runner.lookup("queue", "unique", Duration::from_secs(1)),
        SpoolLookup::LookupFailed(_)
    ));
}
#[test]
fn nonce_lookup_checks_completed_after_active_miss() {
    let (runner, fake, _, _dir) = setup(Duration::ZERO, result(true, "localhost:631"));
    fake.push(FakeStep {
        gate: None,
        delay: Duration::ZERO,
        result: result(true, &ipp(&[])),
    });
    fake.push(FakeStep {
        gate: None,
        delay: Duration::ZERO,
        result: result(true, &ipp(&[("unique", 42, 7)])),
    });
    assert!(
        matches!(runner.lookup("queue", "unique", Duration::from_secs(1)), SpoolLookup::Found { job_id, state } if job_id == "queue-42" && state == "ipp-state:7")
    );
    let requests = fake.ipp_tests();
    assert_eq!(requests.len(), 2);
    assert!(requests
        .iter()
        .all(|request| request.contains("NAME \"jobs\"")));
    assert!(requests[0].contains("ATTR keyword which-jobs not-completed"));
    assert!(requests[1].contains("ATTR keyword which-jobs completed"));

    fake.push(FakeStep {
        gate: None,
        delay: Duration::ZERO,
        result: result(true, "localhost:631"),
    });
    fake.push(FakeStep {
        gate: None,
        delay: Duration::ZERO,
        result: Ok(CommandResult {
            success: true,
            stdout: ipp(&[("unique", 43, 3)]),
            stderr: String::new(),
        }),
    });
    assert!(
        matches!(runner.lookup("queue", "unique", Duration::from_secs(1)), SpoolLookup::Found { job_id, .. } if job_id == "queue-43")
    );
    fake.push(FakeStep {
        gate: None,
        delay: Duration::ZERO,
        result: result(true, "localhost:631"),
    });
    fake.push(FakeStep {
        gate: None,
        delay: Duration::ZERO,
        result: result(true, &ipp(&[])),
    });
    fake.push(FakeStep {
        gate: None,
        delay: Duration::ZERO,
        result: result(true, &ipp(&[])),
    });
    assert_eq!(
        runner.lookup("queue", "unique", Duration::from_secs(1)),
        SpoolLookup::NotFound
    );
    fake.push(FakeStep {
        gate: None,
        delay: Duration::ZERO,
        result: result(true, "localhost:631"),
    });
    fake.push(FakeStep {
        gate: None,
        delay: Duration::ZERO,
        result: result(true, &ipp(&[])),
    });
    fake.push(FakeStep {
        gate: None,
        delay: Duration::ZERO,
        result: result(false, ""),
    });
    assert!(matches!(
        runner.lookup("queue", "unique", Duration::from_secs(1)),
        SpoolLookup::LookupFailed(_)
    ));
}
#[test]
fn nonce_lookup_rejects_unsafe_nonce_and_invalid_xml() {
    let (runner, fake, mut job, _dir) = setup(Duration::ZERO, result(true, "localhost:631"));
    job.nonce = "unsafe<&".into();
    assert!(matches!(
        runner.submit(&job, Duration::from_secs(1)),
        SpoolAttempt::Refused { .. }
    ));
    assert!(matches!(
        runner.lookup("queue", &job.nonce, Duration::from_secs(1)),
        SpoolLookup::LookupFailed(_)
    ));
    assert!(fake.calls().is_empty());
    fake.push(FakeStep {
        gate: None,
        delay: Duration::ZERO,
        result: result(true, "<plist><key>ResponseAttributes</key><array><dict>"),
    });
    assert!(matches!(
        runner.lookup("queue", "unique", Duration::from_secs(1)),
        SpoolLookup::LookupFailed(_)
    ));
}
#[test]
fn discovery_mapping_keeps_distinct_capability_states() {
    assert_eq!(
        map_discovery(print_spool_report(
            "lpstat",
            PrintOutcome::ReachableNoDestinations
        )),
        Discovery::NoDestinations
    );
    assert!(matches!(
        map_discovery(print_spool_report(
            "lpstat",
            PrintOutcome::MissingClient {
                endpoint: Some("socket".into()),
                detail: "missing".into()
            }
        )),
        Discovery::MissingClient { .. }
    ));
    assert!(matches!(
        map_discovery(print_spool_report(
            "lpstat",
            PrintOutcome::Failed {
                operation: "probe".into(),
                code: None,
                message: "down".into()
            }
        )),
        Discovery::Unavailable { .. }
    ));
}

/// Explicit host acceptance only. The caller owns any resulting print job.
#[test]
#[ignore = "submits a real CUPS job"]
fn live_cups_submission_and_lookup() {
    let queue = std::env::var("FOTELLA_CUPS_QUEUE").expect("FOTELLA_CUPS_QUEUE is required");
    let file = std::env::var_os("FOTELLA_CUPS_PDF").expect("FOTELLA_CUPS_PDF is required");
    let nonce = std::env::var("FOTELLA_CUPS_NONCE").expect("FOTELLA_CUPS_NONCE is required");
    let job = SpoolRequest {
        queue: queue.clone(),
        nonce: nonce.clone(),
        title: nonce.clone(),
        copies: NonZeroU32::new(1).unwrap(),
        file: file.into(),
    };
    let runner = CupsRunner::default();
    let receipt = match runner.submit(&job, Duration::from_secs(10)) {
        SpoolAttempt::Acknowledged(receipt) => receipt,
        other => panic!("CUPS submission was not acknowledged: {other:?}"),
    };
    println!(
        "RECEIPT queue={:?} job={:?} nonce={:?}",
        receipt.queue_name, receipt.job_id, receipt.nonce
    );
    let nonce_lookup = runner.lookup(&queue, &nonce, Duration::from_secs(10));
    println!("NONCE_LOOKUP queue={queue:?} nonce={nonce:?} result={nonce_lookup:?}");
    let id_lookup = runner.lookup_id(&queue, &receipt.job_id, Duration::from_secs(10));
    println!(
        "ID_LOOKUP queue={queue:?} job={:?} result={id_lookup:?}",
        receipt.job_id
    );
    assert!(
        matches!(nonce_lookup, SpoolLookup::Found { .. }),
        "nonce lookup did not find the job"
    );
}
