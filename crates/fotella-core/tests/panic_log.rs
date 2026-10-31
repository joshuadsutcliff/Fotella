//! The panic hook against the shape of the 2026-10-23 crash: a panic inside
//! an `extern "C"` function cannot unwind, so the process aborts. The test
//! re-runs this test binary as a child that installs the hook and panics
//! that way, then reads the log the child left behind.

use std::path::PathBuf;
use std::process::Command;

const CHILD_ENV: &str = "FOTELLA_PANIC_LOG_TEST_CHILD";
const MESSAGE: &str = "a panic the abort must not lose";

/// What winit's block trampoline does to a Rust panic: `extern "C"` cannot
/// unwind, so the runtime aborts after the hook has run.
const PANIC_LINE: u32 = line!() + 3;

extern "C" fn panic_where_unwinding_is_impossible() {
    panic!("{MESSAGE}");
}

#[test]
fn the_message_survives_a_panic_that_cannot_unwind() {
    if let Some(log) = std::env::var_os(CHILD_ENV) {
        std::env::set_var(fotella_core::panic_log::PANIC_LOG_ENV, &log);
        let path = fotella_core::panic_log::install("panic-log-test");
        assert_eq!(path, Some(PathBuf::from(&log)));
        panic_where_unwinding_is_impossible();
        unreachable!("the abort ends the child");
    }

    let log = std::env::temp_dir().join(format!("fotella-panic-log-test-{}.log", std::process::id()));
    let _ = std::fs::remove_file(&log);
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "the_message_survives_a_panic_that_cannot_unwind", "--nocapture"])
        .env(CHILD_ENV, &log)
        .output()
        .unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(out.status.signal(), Some(6), "the child aborts: {:?}", out.status);
    }
    #[cfg(not(unix))]
    assert!(!out.status.success());

    let text = std::fs::read_to_string(&log).expect("the hook wrote the log before the abort");
    let stderr = String::from_utf8_lossy(&out.stderr);
    println!("{text}");
    // Two records: the original panic, then the one the abort reports.
    assert_eq!(text.matches("=== panic-log-test panic:").count(), 2, "{text}");
    let first = text.split("=== panic-log-test panic:").nth(1).unwrap();
    assert!(first.contains(MESSAGE), "{first}");
    // Use the compiler's path spelling and the source line of panic! itself.
    let raising_location = format!("{}:{}:", file!(), PANIC_LINE);
    assert!(first.contains(&raising_location), "the raising frame's location: {first}");
    assert!(first.contains("backtrace:"), "the panic record has a backtrace: {first}");
    // Hosted Windows includes standard-library backtrace frames but does not
    // resolve this user frame. Keep the stronger symbol check where this
    // host's output provides it.
    #[cfg(not(windows))]
    assert!(
        first.contains("panic_where_unwinding_is_impossible"),
        "the backtrace names the frame when symbols are available: {first}"
    );
    assert!(text.contains("cannot unwind"), "{text}");
    // The same record goes to stderr, with the log's path.
    assert!(stderr.contains(MESSAGE), "{stderr}");
    assert!(stderr.contains(&format!("panic log: {}", log.display())), "{stderr}");
    let _ = std::fs::remove_file(&log);
}
