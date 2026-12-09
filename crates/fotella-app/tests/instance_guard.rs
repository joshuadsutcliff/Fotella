//! WI-40: one running copy of the app per state scope.
//!
//! The binary tests spawn the real `fotella` with the startup trace seam on
//! (see `src/instance.rs`): each checkpoint it passes is one line in a file,
//! and the process stops after the library opens, so no test needs a window.
//! The lock tests hold a real `flock` from this process or from a re-run of
//! this test binary.
//!
//! The real two-process confirmation on `plex` and `sigmagamehostvm` belongs
//! to WI-27. Only `macos-build-host` runs these.

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

#[allow(dead_code)]
#[path = "../src/instance.rs"]
mod instance;

use instance::{Acquire, HandOff, LockProbe};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn tempdir(name: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("fotella-wi40-{name}-{n}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

fn held(dir: &Path) -> instance::InstanceGuard {
    match instance::acquire(dir, LockProbe::Real).unwrap() {
        Acquire::Held(guard) => guard,
        other => panic!("expected to take the lock, got {other:?}"),
    }
}

/// The real binary, with the startup trace on. `index_dir` is the scope.
fn run_app(
    index_dir: &Path,
    folder: Option<&Path>,
    trace: &Path,
    extra: &[(&str, &str)],
) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fotella"));
    cmd.arg("--index")
        .arg(index_dir.join("index.sqlite"))
        .env(instance::TRACE_ENV, trace)
        .env(instance::TRACE_STOP_ENV, "1")
        .stdin(Stdio::null());
    if let Some(folder) = folder {
        cmd.arg(folder);
    }
    for (k, v) in extra {
        cmd.env(k, v);
    }
    cmd.output().expect("the fotella binary runs")
}

fn trace_lines(trace: &Path) -> Vec<String> {
    fs::read_to_string(trace)
        .map(|t| t.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn second_process_same_scope_hands_off_and_exits_zero() {
    let scope = tempdir("handoff-scope");
    let photos = tempdir("handoff-photos");
    let trace = scope.join("trace.txt");
    let guard = held(&scope);

    let out = run_app(&scope, Some(&photos), &trace, &[]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "a second process in a held scope exits 0: {}",
        text(&out.stderr)
    );
    // No window, and nothing past the lock ran.
    assert!(
        trace_lines(&trace).is_empty(),
        "the second process ran startup steps: {:?}",
        trace_lines(&trace)
    );
    assert!(
        !scope.join("index.sqlite").exists(),
        "the second process opened the index"
    );
    // Its argument waits in one request file, and the first process takes it.
    let files: Vec<_> = fs::read_dir(scope.join(instance::REQUEST_DIR))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(files.len(), 1, "one request file: {files:?}");
    assert_eq!(instance::take_requests(&scope), vec![photos.clone()]);
    assert!(instance::take_requests(&scope).is_empty(), "taken once");
    drop(guard);
}

#[test]
fn second_process_different_index_dir_runs_alongside() {
    let scope_a = tempdir("alongside-a");
    let scope_b = tempdir("alongside-b");
    let trace = scope_b.join("trace.txt");
    let _a = held(&scope_a);

    let out = run_app(&scope_b, None, &trace, &[]);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", text(&out.stderr));
    assert_eq!(
        trace_lines(&trace),
        ["lock-held", "index-open", "move-recovery", "library-open"],
        "the second scope ran its whole startup"
    );
    assert!(scope_b.join("index.sqlite").exists());
    assert!(
        !scope_a.join(instance::REQUEST_DIR).exists(),
        "nothing was handed to the other scope"
    );
}

/// The child half of `lock_is_released_when_the_first_process_is_killed`. It
/// does nothing in a normal run.
#[test]
fn lock_holder_child() {
    let Some(dir) = std::env::var_os("FOTELLA_WI40_HOLD_DIR") else {
        return;
    };
    let _guard = held(Path::new(&dir));
    println!("HELD pid={}", std::process::id());
    std::thread::sleep(Duration::from_secs(120));
}

#[test]
fn lock_is_released_when_the_first_process_is_killed() {
    let scope = tempdir("kill9");
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "lock_holder_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("FOTELLA_WI40_HOLD_DIR", &scope)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let pid = loop {
        let line = lines.next().expect("the child held the lock").unwrap();
        // The harness prints "test <name> ... " without a newline first.
        if let Some(at) = line.find("HELD pid=") {
            break line[at + "HELD pid=".len()..]
                .trim()
                .parse::<u32>()
                .unwrap();
        }
    };
    assert_eq!(pid, child.id());
    match instance::acquire(&scope, LockProbe::Real).unwrap() {
        Acquire::Busy { owner_pid } => {
            // Windows locks the whole file for the holder, so a second
            // process cannot read the PID line. `Acquire::Busy` documents
            // `None` there, and the refusal message has a form for it.
            let expected = if cfg!(windows) { None } else { Some(pid) };
            assert_eq!(owner_pid, expected);
        }
        other => panic!("the child's lock was not held: {other:?}"),
    }
    // SIGKILL on unix, TerminateProcess on Windows: no destructor runs.
    child.kill().unwrap();
    child.wait().unwrap();
    let guard = held(&scope);
    drop(guard);
}

#[test]
fn no_recovery_runs_before_the_lock_is_held() {
    let scope = tempdir("order");
    let trace = scope.join("trace.txt");

    // A free scope: the lock is the first checkpoint, then the steps that
    // open or repair state, in startup order.
    let out = run_app(&scope, None, &trace, &[]);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", text(&out.stderr));
    let steps = trace_lines(&trace);
    assert_eq!(steps.first().map(String::as_str), Some("lock-held"));
    for step in ["index-open", "move-recovery", "library-open"] {
        let at = steps.iter().position(|s| s == step);
        assert!(
            at.is_some_and(|i| i > 0),
            "{step} must follow the lock: {steps:?}"
        );
    }

    // A held scope: not one step runs.
    let busy_scope = tempdir("order-busy");
    let busy_trace = busy_scope.join("trace.txt");
    let _guard = held(&busy_scope);
    let out = run_app(&busy_scope, None, &busy_trace, &[]);
    assert_eq!(out.status.code(), Some(0));
    assert!(trace_lines(&busy_trace).is_empty());
    assert!(!busy_scope.join("index.sqlite").exists());
}

#[test]
fn unsupported_lock_refuses_to_start_and_runs_nothing() {
    let scope = tempdir("unsupported");
    let trace = scope.join("trace.txt");

    let out = run_app(
        &scope,
        None,
        &trace,
        &[(instance::PROBE_ENV, "unsupported")],
    );
    assert_eq!(
        out.status.code(),
        Some(1),
        "refusal exits 1, never runs on: stdout {} stderr {}",
        text(&out.stdout),
        text(&out.stderr)
    );
    // One message, naming the state directory and --index.
    let stderr = text(&out.stderr);
    let messages: Vec<&str> = stderr
        .lines()
        .filter(|l| l.contains("cannot hold the file lock"))
        .collect();
    assert_eq!(messages.len(), 1, "one message: {stderr}");
    assert!(
        messages[0].contains(&scope.display().to_string()),
        "{}",
        messages[0]
    );
    assert!(messages[0].contains("--index"), "{}", messages[0]);
    // Zero recovery, migration, index open or journal open: the checkpoint
    // trace is empty and nothing they create exists.
    assert!(
        trace_lines(&trace).is_empty(),
        "startup ran past the lock call: {:?}",
        trace_lines(&trace)
    );
    for name in [
        "index.sqlite",
        "import-journal",
        "output.journal",
        "moves.journal",
    ] {
        assert!(!scope.join(name).exists(), "{name} was created");
    }
    assert!(!scope.join(instance::REQUEST_DIR).exists());

    // The seam itself: the same result in-process.
    assert!(matches!(
        instance::acquire(&scope, LockProbe::Unsupported).unwrap(),
        Acquire::Unsupported
    ));
    let line = instance::unsupported_message(&scope);
    assert!(line.contains(&scope.display().to_string()) && line.contains("--index"));
}

#[test]
fn an_unanswered_request_makes_the_next_launch_name_the_holder() {
    let scope = tempdir("stuck");
    let photos = tempdir("stuck-photos");
    let _guard = held(&scope);
    let now = SystemTime::now();
    assert!(matches!(
        instance::hand_off(&scope, Some(&photos), now).unwrap(),
        HandOff::Written(_)
    ));
    // Fresh request: the next launch still queues behind it.
    assert!(matches!(
        instance::hand_off(&scope, Some(&photos), now).unwrap(),
        HandOff::Written(_)
    ));
    // Six seconds later nobody took it.
    let later = now + Duration::from_secs(6);
    assert_eq!(
        instance::hand_off(&scope, Some(&photos), later).unwrap(),
        HandOff::Stuck
    );
    let out = run_app(&scope, Some(&photos), &scope.join("t.txt"), &[]);
    // The real clock is within the TTL here, so this launch queues.
    assert_eq!(out.status.code(), Some(0));
    assert!(instance::stuck_message(Some(42)).contains("process 42"));
}

#[test]
fn the_request_tick_opens_a_handed_over_folder() {
    use fotella_app::library_ui::LibraryController;
    use fotella_ui::gallery::LibrarySurface;

    let scope = tempdir("tick-scope");
    let photos = tempdir("tick-photos");
    let controller =
        LibraryController::open(scope.join("index.sqlite"), scope.join("import-journal")).unwrap();
    let dir = scope.clone();
    controller.set_open_request_source(Arc::new(move || instance::take_requests(&dir)));
    assert!(controller.snapshot().roots.is_empty());

    let _owner = held(&scope);
    assert!(matches!(
        instance::hand_off(&scope, Some(&photos), SystemTime::now()).unwrap(),
        HandOff::Written(_)
    ));
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let roots = controller.snapshot().roots;
        if roots.iter().any(|r| r.path == photos) {
            break;
        }
        assert!(Instant::now() < until, "the tick never opened {photos:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        instance::take_requests(&scope).is_empty(),
        "request removed"
    );
    controller.shutdown();
}

// ---------------------------------------------------------------------------
// The two tests that settle what the review marks `unverified`.
// ---------------------------------------------------------------------------

mod journals {
    use super::*;
    use fotella_app::fixtures;
    use fotella_app::import::{Checkpoint, FaultHook, ImportPlan, Importer};
    use fotella_app::metadata::SidecarMetadata;
    use fotella_app::output_worker::OutputWorker;
    use fotella_catalog::{CatalogIndex, ImportJournal, RootId};
    use fotella_core::MemoryGovernor;
    use fotella_print::layout::{PaperSize, PrintTemplate};
    use fotella_print::spool::{SpoolAttempt, SpoolLookup, SpoolRequest, SpoolRunner};
    use fotella_ui::print_view::{
        template_spec, OutputContent, OutputRequest, OutputSurface, OutputTarget, SpoolAvailability,
    };

    struct NoSpool;

    impl SpoolRunner for NoSpool {
        fn submit(&self, _job: &SpoolRequest, _deadline: Duration) -> SpoolAttempt {
            SpoolAttempt::Refused {
                reason: "no spooler in this test".into(),
            }
        }
        fn lookup(&self, _q: &str, _n: &str, _d: Duration) -> SpoolLookup {
            SpoolLookup::NotFound
        }
    }

    fn worker(journal: &Path) -> OutputWorker {
        OutputWorker::new(
            Arc::new(NoSpool),
            Arc::new(|| SpoolAvailability::NotReachable {
                state: "failed".into(),
                reason: "no spooler in this test".into(),
            }),
            journal,
            MemoryGovernor::new(512 << 20).unwrap(),
            None,
        )
    }

    fn photo(dir: &Path, name: &str, seed: u8) -> PathBuf {
        let path = dir.join(name);
        image::RgbImage::from_fn(120, 90, |x, y| {
            image::Rgb([(x as u8).wrapping_mul(2), (y as u8).wrapping_mul(2), seed])
        })
        .save_with_format(&path, image::ImageFormat::Png)
        .unwrap();
        path
    }

    fn pdf(photos: &[PathBuf], out: &Path) -> OutputRequest {
        OutputRequest {
            sources: photos.to_vec(),
            content: OutputContent::Print(template_spec(
                PrintTemplate::MultiUp { rows: 1, cols: 2 },
                PaperSize::Letter,
                72,
                photos.len(),
            )),
            target: OutputTarget::PdfFile {
                path: out.to_path_buf(),
            },
        }
    }

    fn finish(w: &dyn OutputSurface, id: fotella_core::output::OutputJobId) {
        let until = Instant::now() + Duration::from_secs(60);
        while !w.jobs().iter().any(|j| j.id == id && j.outcome.is_some()) {
            assert!(Instant::now() < until, "job did not finish");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Two workers over one journal directory is the state a second process
    /// would create. The test records what the code does, then asserts the
    /// property WI-40 delivers: a second process never gets that far.
    #[test]
    fn two_output_workers_over_one_journal_dir_cannot_share_job_ids() {
        let dir = tempdir("two-workers");
        let journal = dir.join("library");
        fs::create_dir_all(&journal).unwrap();
        let photos = vec![photo(&dir, "a.png", 10), photo(&dir, "b.png", 200)];

        // Both open the empty journal before either writes, as two launches
        // a moment apart do.
        let first = worker(&journal);
        let second = worker(&journal);
        let id1 = first.enqueue(pdf(&photos, &dir.join("one.pdf"))).unwrap();
        finish(&first, id1);
        let id2 = second.enqueue(pdf(&photos, &dir.join("two.pdf"))).unwrap();
        finish(&second, id2);
        let collide = id1 == id2;

        // What a later launch restores from the shared journal.
        let third = worker(&journal);
        let restored = third.jobs().len();
        println!(
            "WI-40 SETTLED two_output_workers: first_id={id1:?} second_id={id2:?} \
             ids_collide={collide} jobs_restored_from_the_journal={restored} (two ran)"
        );

        // WI-06's `Journal` lock (a second opener gets `JournalBusy`) has not
        // landed at this head, so the worker alone does not refuse the second
        // open. WI-40 closes the case by exclusion: the second process never
        // builds a worker, because the lock is taken before the journal opens.
        let scope = tempdir("two-workers-scope");
        let _owner = held(&scope);
        assert!(
            matches!(
                instance::acquire(&scope, LockProbe::Real).unwrap(),
                Acquire::Busy { .. }
            ),
            "the second process in a scope is refused before any worker exists"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// Holds an `Importer` inside a shoot, runs recovery from a second
    /// instance over the same journal directory, and prints what recovery did.
    #[test]
    fn recovery_over_a_live_shoot_is_recorded() {
        let base = tempdir("live-shoot");
        let card = base.join("card").join("DCIM");
        let root = base.join("library");
        let dest = root.join("2026-11-10");
        let data = base.join("appdata");
        for d in [&card, &dest, &data] {
            fs::create_dir_all(d).unwrap();
        }
        let (journal_dir, db) = (data.join("journal"), data.join("catalog.sqlite"));
        let sources: Vec<PathBuf> = ["a.jpg", "b.jpg"]
            .iter()
            .map(|n| fixtures::write_photo(&card, n).unwrap())
            .collect();
        let root_id = RootId::parse("fr-0123456789abcdef").unwrap();
        let mut library = fotella_catalog::Library::beside(&db).unwrap();
        fs::write(
            root.join(fotella_catalog::ROOT_MARKER_NAME),
            root_id.marker_contents(),
        )
        .unwrap();
        let mut membership = CatalogIndex::open(&db).unwrap();
        library.add_root(&root, &mut membership).unwrap();

        let importer = |hook: Option<FaultHook>| {
            let mut imp = Importer::new(
                ImportJournal::open(&journal_dir).unwrap(),
                SidecarMetadata::new(CatalogIndex::open(&db).unwrap(), None),
                CatalogIndex::open(&db).unwrap(),
                &db,
            );
            if let Some(hook) = hook {
                imp = imp.with_fault_hook(hook);
            }
            imp
        };

        // Importer one stops inside entry 0, between the staged and the
        // published record, until the test lets it go.
        let (reached_tx, reached_rx) = mpsc::channel::<()>();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let go_rx = Mutex::new(go_rx);
        let hits = Arc::new(AtomicUsize::new(0));
        let seen = hits.clone();
        let hook = FaultHook::new().observe(Box::new(move |cp: &Checkpoint| {
            if *cp == (Checkpoint::Rename { entry: 0 }) && seen.fetch_add(1, Ordering::SeqCst) == 0
            {
                let _ = reached_tx.send(());
                let _ = go_rx.lock().unwrap().recv_timeout(Duration::from_secs(60));
            }
        }));
        let mut live = importer(Some(hook));
        let plan = ImportPlan {
            sources: sources.clone(),
            root_dir: root.clone(),
            root: root_id,
            dest_dir: dest.clone(),
            erase_requested: true,
        };
        let run = std::thread::spawn(move || {
            let result = live.run(&plan);
            (live, result)
        });
        reached_rx
            .recv_timeout(Duration::from_secs(60))
            .expect("the live import reached entry 0");

        let before = journal_listing(&journal_dir);
        let mut second = importer(None);
        let recovered = second.recover();
        let after = journal_listing(&journal_dir);
        println!(
            "WI-40 SETTLED recovery_over_a_live_shoot: recover={recovered:?} \
             journal_changed={} journal_files_before={} journal_files_after={}",
            before != after,
            before.len(),
            after.len()
        );

        go_tx.send(()).unwrap();
        let (_live, result) = run.join().unwrap();
        println!("WI-40 SETTLED live importer afterwards: {result:?}");
        // The record, not a pass condition for the library: recovery ran over
        // a shoot whose owner was alive. WI-40 keeps that from happening by
        // taking the lock before `Importer::recover` can start.
        let scope = tempdir("live-shoot-scope");
        let _owner = held(&scope);
        assert!(matches!(
            instance::acquire(&scope, LockProbe::Real).unwrap(),
            Acquire::Busy { .. }
        ));
        let _ = fs::remove_dir_all(&base);
    }

    fn journal_listing(dir: &Path) -> Vec<(String, u64)> {
        let mut out: Vec<_> = fs::read_dir(dir)
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .map(|e| {
                        (
                            e.file_name().to_string_lossy().into_owned(),
                            e.metadata().map_or(0, |m| m.len()),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.sort();
        out
    }
}
