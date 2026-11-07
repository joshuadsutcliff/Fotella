//! P7-I3 launch gates. Each test runs the release binary in a fresh home
//! folder and opens a real window, so both are `#[ignore]` and CI skips them.
//! Run them with:
//! `cargo test -p fotella-app --test launch_gates -- --ignored --nocapture --test-threads=1`

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The release binary. A gate measures what ships, so a missing binary is a
/// failure and no debug build stands in for it.
fn release_binary() -> PathBuf {
    let exe = if cfg!(windows) {
        "fotella.exe"
    } else {
        "fotella"
    };
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/release")
        .join(exe);
    assert!(
        path.is_file(),
        "release binary missing at {}; build it with: cargo build --release -p fotella-app \
         -p fotella-image --features fotella-image/rawler --bin fotella --bin fotella-raw-worker",
        path.display()
    );
    path
}

/// A new, empty home folder under the system temp folder.
fn fresh_home(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "fotella-gate-{name}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("create temp home");
    dir.canonicalize().expect("canonical temp home")
}

/// Run the binary with `home` as HOME. Returns the exit code, None on a
/// timeout, and stdout followed by stderr.
fn run(home: &Path, args: &[&str], timeout: Duration) -> (Option<i32>, String) {
    let mut child = Command::new(release_binary())
        .env("HOME", home)
        .env_remove("XDG_CACHE_HOME")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn the release binary");
    // Drain both pipes on threads so a full pipe never blocks the child.
    let mut out = child.stdout.take().expect("stdout");
    let mut err = child.stderr.take().expect("stderr");
    let out_t = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        s
    });
    let err_t = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    let start = Instant::now();
    let code = loop {
        match child.try_wait().expect("try_wait") {
            Some(status) => break Some(status.code().unwrap_or(-1)),
            None if start.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            None => std::thread::sleep(Duration::from_millis(200)),
        }
    };
    let text = format!(
        "{}{}",
        out_t.join().unwrap_or_default(),
        err_t.join().unwrap_or_default()
    );
    (code, text)
}

fn edit_done(text: &str) -> usize {
    text.lines().filter(|l| l.contains("EDIT done")).count()
}

fn code_text(code: Option<i32>) -> String {
    code.map_or("TIMEOUT".to_string(), |c| c.to_string())
}

#[test]
#[ignore = "opens a real window; run by hand with --ignored"]
fn zero_arg_empty_library() {
    let home = fresh_home("zero");
    let (code, text) = run(
        &home,
        &["--edit-script", "library"],
        Duration::from_secs(60),
    );
    println!("{text}");
    let done = edit_done(&text);
    println!("GATE zero_arg exit={} edit_done={done}", code_text(code));
    assert_eq!(code, Some(0), "zero-argument launch did not exit 0");
    assert_eq!(done, 1, "expected one EDIT done line");
}

#[test]
#[ignore = "opens a real window; run by hand with --ignored"]
fn single_file_focuses_named_photo() {
    let home = fresh_home("single");
    let dir = home.join("Pictures").join("three");
    std::fs::create_dir_all(&dir).expect("create Pictures/three");
    let bytes = tiny_png();
    for name in ["a_first.png", "b_second.png", "c_third.png"] {
        std::fs::write(dir.join(name), bytes).expect("write photo");
    }
    let target = dir.join("c_third.png");
    let target = target.to_string_lossy().into_owned();
    let (code, text) = run(
        &home,
        &[&target, "--edit-script", "library"],
        Duration::from_secs(90),
    );
    println!("{text}");
    let done = edit_done(&text);
    println!("GATE single_file exit={} edit_done={done}", code_text(code));
    assert_eq!(code, Some(0), "single-file launch did not exit 0");
    assert_eq!(done, 1, "expected one EDIT done line");
    assert!(
        text.lines()
            .any(|l| l.contains("EDIT library") && l.contains("photo=c_third.png")),
        "the library script did not report c_third.png as the selected photo"
    );
}

/// A valid 1x1 RGBA PNG, written as each of the three test photos.
fn tiny_png() -> &'static [u8] {
    &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8,
        0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99, 0x3D, 0x1D, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ]
}
