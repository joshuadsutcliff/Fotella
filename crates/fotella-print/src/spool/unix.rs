//! CUPS command adapter. A timed-out caller never takes resources from its worker.

use super::{SpoolAttempt, SpoolLookup, SpoolRequest, SpoolRunner};
use crate::SpoolJobReceipt;
use fotella_core::platform_capability::{
    CapabilityReport, CapabilityStatus, PrintOutcome, PrintSpool,
};
use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Discovery {
    Destinations {
        names: Vec<String>,
        default: Option<String>,
    },
    NoDestinations,
    MissingClient {
        detail: String,
    },
    Unavailable {
        detail: String,
    },
}

pub fn map_discovery(report: CapabilityReport<PrintSpool>) -> Discovery {
    match report.status {
        CapabilityStatus::Available(spool) => match spool.outcome {
            PrintOutcome::Reachable {
                destinations,
                default,
            } => Discovery::Destinations {
                names: destinations,
                default,
            },
            PrintOutcome::ReachableNoDestinations => Discovery::NoDestinations,
            PrintOutcome::MissingClient { detail, .. } => Discovery::MissingClient { detail },
            other => Discovery::Unavailable {
                detail: format!("unexpected discovery outcome: {other:?}"),
            },
        },
        CapabilityStatus::Unavailable(u) => Discovery::Unavailable { detail: u.detail },
    }
}

#[derive(Clone, Debug)]
pub struct CommandResult {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}
pub trait CommandExecutor: Send + Sync + 'static {
    fn run(&self, program: &str, args: &[String]) -> io::Result<CommandResult>;
}
#[derive(Default)]
pub struct SystemExecutor;
impl CommandExecutor for SystemExecutor {
    fn run(&self, program: &str, args: &[String]) -> io::Result<CommandResult> {
        let out = Command::new(program).args(args).output()?;
        Ok(CommandResult {
            success: out.status.success(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }
}

/// Scripted command results and observed invocations, shared with the test caller.
#[derive(Default)]
pub struct FakeExecutor {
    steps: Mutex<VecDeque<FakeStep>>,
    calls: Mutex<Vec<(String, Vec<String>)>>,
    ipp_tests: Mutex<Vec<String>>,
}
/// A command stays blocked until the test explicitly releases it.
#[derive(Clone, Debug, Default)]
pub struct FakeGate(Arc<(Mutex<bool>, Condvar)>);
impl FakeGate {
    pub fn release(&self) {
        let (released, changed) = &*self.0;
        *released.lock().unwrap() = true;
        changed.notify_all();
    }
    fn wait(&self) {
        let (released, changed) = &*self.0;
        let mut released = released.lock().unwrap();
        while !*released {
            released = changed.wait(released).unwrap();
        }
    }
}
#[derive(Clone, Debug)]
pub struct FakeStep {
    pub gate: Option<FakeGate>,
    pub delay: Duration,
    pub result: Result<CommandResult, String>,
}
impl FakeExecutor {
    pub fn push(&self, step: FakeStep) {
        self.steps.lock().unwrap().push_back(step);
    }
    pub fn calls(&self) -> Vec<(String, Vec<String>)> {
        self.calls.lock().unwrap().clone()
    }
    pub fn ipp_tests(&self) -> Vec<String> {
        self.ipp_tests.lock().unwrap().clone()
    }
}
impl CommandExecutor for FakeExecutor {
    fn run(&self, program: &str, args: &[String]) -> io::Result<CommandResult> {
        self.calls
            .lock()
            .unwrap()
            .push((program.to_owned(), args.to_vec()));
        if program == "ipptool" {
            if let Some(path) = args.last() {
                if let Ok(contents) = fs::read_to_string(path) {
                    self.ipp_tests.lock().unwrap().push(contents);
                }
            }
        }
        let step = self
            .steps
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| io::Error::other("fake has no step"))?;
        if let Some(gate) = step.gate {
            gate.wait();
        }
        std::thread::sleep(step.delay);
        step.result.map_err(io::Error::other)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerOwnership {
    pub id: u64,
    pub temporary_file: Option<PathBuf>,
    pub finished: bool,
}
#[derive(Clone)]
pub struct CupsRunner {
    executor: Arc<dyn CommandExecutor>,
    workers: Arc<Mutex<Vec<WorkerOwnership>>>,
    temp_dir: PathBuf,
}
/// Programmable trait-level runner using the production worker and ownership logic.
#[derive(Clone)]
pub struct FakeSpoolRunner {
    pub executor: Arc<FakeExecutor>,
    inner: CupsRunner,
}
impl FakeSpoolRunner {
    pub fn new(temp_dir: PathBuf) -> Self {
        let executor = Arc::new(FakeExecutor::default());
        Self {
            inner: CupsRunner::new(executor.clone(), temp_dir),
            executor,
        }
    }
    pub fn workers(&self) -> Vec<WorkerOwnership> {
        self.inner.workers()
    }
    pub fn lookup_id(&self, queue: &str, id: &str, deadline: Duration) -> SpoolLookup {
        self.inner.lookup_id(queue, id, deadline)
    }
}
impl SpoolRunner for FakeSpoolRunner {
    fn submit(&self, job: &SpoolRequest, deadline: Duration) -> SpoolAttempt {
        self.inner.submit(job, deadline)
    }
    fn lookup(&self, queue: &str, nonce: &str, deadline: Duration) -> SpoolLookup {
        self.inner.lookup(queue, nonce, deadline)
    }
}
static NEXT_ID: AtomicU64 = AtomicU64::new(1);
impl Default for CupsRunner {
    fn default() -> Self {
        Self::new(Arc::new(SystemExecutor), std::env::temp_dir())
    }
}
impl CupsRunner {
    pub fn new(executor: Arc<dyn CommandExecutor>, temp_dir: PathBuf) -> Self {
        Self {
            executor,
            workers: Arc::new(Mutex::new(Vec::new())),
            temp_dir,
        }
    }
    pub fn workers(&self) -> Vec<WorkerOwnership> {
        self.workers.lock().unwrap().clone()
    }
    /// Look up a known CUPS request id. Completed means listed by CUPS, not printed.
    pub fn lookup_id(&self, queue: &str, id: &str, deadline: Duration) -> SpoolLookup {
        let queue = queue.to_owned();
        let id = id.to_owned();
        let exec = self.executor.clone();
        bounded(deadline, move || {
            for (which, state) in [
                ("not-completed", "not-completed"),
                ("completed", "completed-or-canceled"),
            ] {
                let args = vec!["-W".into(), which.into(), "-o".into(), queue.clone()];
                let out = exec.run("lpstat", &args).map_err(|e| e.to_string())?;
                if !out.success {
                    return Err(format!("lpstat failed: {}", out.stderr));
                }
                if out
                    .stdout
                    .lines()
                    .any(|line| line.split_whitespace().next() == Some(id.as_str()))
                {
                    return Ok(SpoolLookup::Found {
                        job_id: id,
                        state: state.into(),
                    });
                }
            }
            Ok(SpoolLookup::NotFound)
        })
        .unwrap_or_else(SpoolLookup::LookupFailed)
    }
}
fn bounded<T: Send + 'static>(
    deadline: Duration,
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let _ = tx.send(work());
    });
    rx.recv_timeout(deadline)
        .map_err(|e| format!("worker response unavailable: {e}"))?
}
struct TempFile(PathBuf);
impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
fn create_temp(dir: &Path, suffix: &str) -> io::Result<(TempFile, fs::File)> {
    for _ in 0..100 {
        let n = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("fotella-spool-{}-{n}.{suffix}", std::process::id()));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(f) => return Ok((TempFile(path), f)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "cannot allocate spool temporary file",
    ))
}
impl SpoolRunner for CupsRunner {
    fn submit(&self, job: &SpoolRequest, deadline: Duration) -> SpoolAttempt {
        if !valid_nonce(&job.nonce) {
            return SpoolAttempt::Refused {
                reason: "invalid spool nonce".into(),
            };
        }
        let job = job.clone();
        let exec = self.executor.clone();
        let dir = self.temp_dir.clone();
        let workers = self.workers.clone();
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        workers.lock().unwrap().push(WorkerOwnership {
            id,
            temporary_file: None,
            finished: false,
        });
        let result = bounded(deadline, move || {
            let result = (|| {
                let (temp, mut target) = match create_temp(&dir, "pdf") {
                    Ok(value) => value,
                    Err(e) => {
                        return Ok(SpoolAttempt::Refused {
                            reason: format!("cannot create spool copy: {e}"),
                        })
                    }
                };
                workers
                    .lock()
                    .unwrap()
                    .iter_mut()
                    .find(|w| w.id == id)
                    .unwrap()
                    .temporary_file = Some(temp.0.clone());
                let mut source = match fs::File::open(&job.file) {
                    Ok(file) => file,
                    Err(e) => {
                        return Ok(SpoolAttempt::Refused {
                            reason: format!("cannot open spool source: {e}"),
                        })
                    }
                };
                if let Err(e) = io::copy(&mut source, &mut target) {
                    return Ok(SpoolAttempt::Refused {
                        reason: format!("cannot create spool copy: {e}"),
                    });
                }
                drop(target);
                let args = vec![
                    "-d".into(),
                    job.queue.clone(),
                    "-t".into(),
                    job.nonce.clone(),
                    "-n".into(),
                    job.copies.to_string(),
                    temp.0.to_string_lossy().into_owned(),
                ];
                let out = exec.run("lp", &args).map_err(|e| e.to_string())?;
                if !out.success {
                    return Ok(SpoolAttempt::Refused {
                        reason: format!("lp failed: {}", out.stderr),
                    });
                }
                let request_id = parse_request_id(&out.stdout, &job.queue)
                    .ok_or_else(|| "lp returned no valid request id".to_owned())?;
                Ok(SpoolAttempt::Acknowledged(SpoolJobReceipt {
                    queue_name: job.queue,
                    job_id: request_id,
                    nonce: job.nonce,
                }))
            })();
            workers
                .lock()
                .unwrap()
                .iter_mut()
                .find(|w| w.id == id)
                .unwrap()
                .finished = true;
            result
        });
        result.unwrap_or_else(|reason| SpoolAttempt::Unknown { reason })
    }
    fn lookup(&self, queue: &str, nonce: &str, deadline: Duration) -> SpoolLookup {
        if !valid_nonce(nonce) {
            return SpoolLookup::LookupFailed("invalid spool nonce".into());
        }
        let queue = queue.to_owned();
        let nonce = nonce.to_owned();
        let exec = self.executor.clone();
        let dir = self.temp_dir.clone();
        bounded(deadline, move || {
            // Resolve the same server selected by CUPS, including CUPS_SERVER.
            let server = exec.run("lpstat", &["-H".into()]).map_err(|e| e.to_string())?;
            if !server.success { return Err(format!("lpstat -H failed: {}", server.stderr)); }
            let server = server.stdout.trim();
            let uri_host = cups_uri_host(server)?;
            if queue.is_empty() || !queue.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c)) { return Err("invalid CUPS queue".into()); }
            let uri = format!("ipp://{uri_host}/printers/{queue}");
            for which in ["not-completed", "completed"] {
                let (test, mut file) = create_temp(&dir, "test").map_err(|e| e.to_string())?;
                write!(file, "{{\n NAME \"jobs\"\n OPERATION Get-Jobs\n GROUP operation-attributes-tag\n ATTR charset attributes-charset utf-8\n ATTR naturalLanguage attributes-natural-language en\n ATTR uri printer-uri $uri\n ATTR name requesting-user-name $user\n ATTR boolean my-jobs true\n ATTR keyword which-jobs {which}\n ATTR keyword requested-attributes job-id,job-name,job-state\n STATUS successful-ok\n}}\n").map_err(|e| e.to_string())?;
                drop(file);
                let out = exec.run("ipptool", &["-X".into(), uri.clone(), test.0.to_string_lossy().into_owned()]).map_err(|e| e.to_string())?;
                if !out.success { return Err(format!("ipptool failed: {}", out.stderr)); }
                match parse_ipp_jobs(&out.stdout, &queue, &nonce)? {
                    found @ SpoolLookup::Found { .. } => return Ok(found),
                    SpoolLookup::NotFound => {},
                    SpoolLookup::LookupFailed(reason) => return Err(reason),
                }
            }
            Ok(SpoolLookup::NotFound)
        }).unwrap_or_else(SpoolLookup::LookupFailed)
    }
}
/// Maps `lpstat -H` output to the host part of an `ipp://` URI.
/// An absolute path is a CUPS domain socket: libcups reads a host starting
/// with `%2F` as an AF_LOCAL path, so the path is percent-encoded rather than
/// replaced by `localhost` (which would reach a different scheduler).
fn cups_uri_host(server: &str) -> Result<String, String> {
    if server.is_empty() || server.chars().any(char::is_whitespace) {
        return Err("invalid CUPS server".into());
    }
    if Path::new(server).is_absolute() {
        let mut out = String::with_capacity(server.len() * 3);
        for b in server.bytes() {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
        return Ok(out);
    }
    if server.contains('/') {
        return Err("invalid CUPS server".into());
    }
    Ok(server.to_owned())
}
fn parse_request_id(output: &str, queue: &str) -> Option<String> {
    let id = output
        .trim()
        .strip_prefix("request id is ")?
        .split_whitespace()
        .next()?;
    let number = id.strip_prefix(queue)?.strip_prefix('-')?;
    (!number.is_empty()
        && number.bytes().all(|b| b.is_ascii_digit())
        && number.bytes().any(|b| b != b'0'))
    .then(|| id.to_owned())
}
// Nonces are opaque ASCII identifiers, so XML text matching needs no escaping.
fn valid_nonce(nonce: &str) -> bool {
    !nonce.is_empty()
        && nonce.len() <= 255
        && nonce
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

fn parse_ipp_jobs(output: &str, queue: &str, nonce: &str) -> Result<SpoolLookup, String> {
    let response = output
        .split_once("<key>ResponseAttributes</key>")
        .ok_or("missing IPP response attributes")?
        .1
        .trim_start();
    let array = response
        .strip_prefix("<array>")
        .ok_or("invalid IPP response array")?;
    let (array, _) = array
        .split_once("</array>")
        .ok_or("unterminated IPP response array")?;
    let mut rest = array.trim();
    let mut matches = Vec::new();
    while !rest.is_empty() {
        rest = rest
            .strip_prefix("<dict>")
            .ok_or("invalid IPP attribute group")?;
        let (dict, tail) = rest
            .split_once("</dict>")
            .ok_or("unterminated IPP attribute group")?;
        let mut fields = dict.trim();
        let mut name = None;
        let mut id = None;
        let mut state = None;
        while !fields.is_empty() {
            fields = fields
                .strip_prefix("<key>")
                .ok_or("invalid IPP attribute key")?;
            let (key, tail) = fields
                .split_once("</key>")
                .ok_or("unterminated IPP attribute key")?;
            fields = tail.trim_start();
            if fields.starts_with("<string>") || fields.starts_with("<integer>") {
                let (tag, close) = if fields.starts_with("<string>") {
                    ("<string>", "</string>")
                } else {
                    ("<integer>", "</integer>")
                };
                let (value, tail) = fields[tag.len()..]
                    .split_once(close)
                    .ok_or("unterminated IPP attribute value")?;
                match key {
                    "job-name" if tag == "<string>" && name.is_none() => name = Some(value),
                    "job-id" if tag == "<integer>" && id.is_none() => id = Some(value),
                    "job-state" if tag == "<integer>" && state.is_none() => state = Some(value),
                    "job-name" | "job-id" | "job-state" => {
                        return Err("duplicate or invalid IPP job field".into())
                    }
                    _ => (),
                }
                fields = tail.trim_start();
            } else {
                return Err("unsupported IPP attribute value".into());
            }
        }
        if name == Some(nonce) {
            let id = id
                .and_then(|v| v.parse::<u32>().ok())
                .filter(|v| *v > 0)
                .ok_or("invalid matched job id")?;
            let state = state
                .and_then(|v| v.parse::<u32>().ok())
                .filter(|v| (3..=9).contains(v))
                .ok_or("invalid matched job state")?;
            matches.push((id, state));
        }
        rest = tail.trim();
    }
    match matches.as_slice() {
        [] => Ok(SpoolLookup::NotFound),
        [(id, state)] => Ok(SpoolLookup::Found {
            job_id: format!("{queue}-{id}"),
            state: format!("ipp-state:{state}"),
        }),
        _ => Err("ambiguous nonce match".into()),
    }
}
#[cfg(test)]
mod cups_uri_tests {
    use super::cups_uri_host;
    #[test]
    fn socket_path_is_percent_encoded() {
        let host = cups_uri_host("/run/cups/cups.sock").unwrap();
        assert_eq!(
            format!("ipp://{host}/printers/q"),
            "ipp://%2Frun%2Fcups%2Fcups.sock/printers/q"
        );
    }
    #[test]
    fn host_port_unchanged() {
        let host = cups_uri_host("localhost:631").unwrap();
        assert_eq!(
            format!("ipp://{host}/printers/q"),
            "ipp://localhost:631/printers/q"
        );
    }
    #[test]
    fn bare_hostname_unchanged() {
        assert_eq!(
            cups_uri_host("printsrv.example").unwrap(),
            "printsrv.example"
        );
    }
    #[test]
    fn whitespace_path_rejected() {
        assert!(cups_uri_host("/run/cups/my cups.sock").is_err());
        assert!(cups_uri_host("/run/cups/cups\t.sock").is_err());
        assert!(cups_uri_host("").is_err());
        assert!(cups_uri_host("host/evil").is_err());
    }
}
