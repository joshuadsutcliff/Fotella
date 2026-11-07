#![cfg(unix)]
use fotella_core::platform_capability::{print_spool_report, PrintOutcome};
use fotella_print::spool::unix::{
    map_discovery, CommandResult, Discovery, FakeExecutor, FakeGate, FakeSpoolRunner, FakeStep,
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
        let path = std::env::current_dir().unwrap().join(format!(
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
        let _ = fs::remove_file(self.0.join("source.pdf"));
        let _ = fs::remove_dir(&self.0);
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
fn await_finished(runner: &FakeSpoolRunner) {
    let until = Instant::now() + Duration::from_secs(2);
    while !runner.workers()[0].finished {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
    }
}
#[test]
fn late_success_keeps_owned_file_until_worker_finishes() {
    let (runner, fake, job, _dir) = setup(
        Duration::from_millis(250),
        result(true, "request id is queue-42 (1 file(s))"),
    );
    let start = Instant::now();
    assert!(matches!(
        runner.submit(&job, Duration::from_millis(60)),
        SpoolAttempt::Unknown { .. }
    ));
    assert!(start.elapsed() < Duration::from_millis(200));
    let worker = &runner.workers()[0];
    assert!(!worker.finished);
    let path = worker.temporary_file.clone().unwrap();
    assert!(path.exists());
    await_finished(&runner);
    assert!(!path.exists());
    let calls = fake.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "lp");
    assert_eq!(
        &calls[0].1[..6],
        &["-d", "queue", "-t", "unique", "-n", "2"]
    );
    assert_eq!(calls[0].1[6], path.to_str().unwrap());
}
#[test]
fn hung_worker_retains_ownership_until_return() {
    let gate = FakeGate::default();
    let (runner, _, job, _dir) =
        setup_with_gate(Duration::ZERO, result(false, ""), Some(gate.clone()));
    let start = Instant::now();
    assert!(matches!(
        runner.submit(&job, Duration::from_millis(50)),
        SpoolAttempt::Unknown { .. }
    ));
    assert!(start.elapsed() < Duration::from_millis(200));
    let worker = &runner.workers()[0];
    let path = worker.temporary_file.clone().unwrap();
    assert!(!worker.finished && path.exists());
    gate.release();
    await_finished(&runner);
    assert!(!path.exists());
}
#[test]
fn nonzero_exit_is_refused_and_releases_owned_copy() {
    let (runner, _, job, _dir) = setup(Duration::from_millis(10), result(false, ""));
    let start = Instant::now();
    assert!(matches!(
        runner.submit(&job, Duration::from_millis(500)),
        SpoolAttempt::Refused { .. }
    ));
    assert!(start.elapsed() < Duration::from_millis(500));
    let worker = &runner.workers()[0];
    assert!(worker.finished);
    assert!(!worker.temporary_file.as_ref().unwrap().exists());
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
    assert_eq!(ipp_call.1[1], "ipp://localhost/printers/queue");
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
    use fotella_print::spool::unix::CupsRunner;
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
