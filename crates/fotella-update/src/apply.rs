//! Platform hand-off: the running app exits, a helper waits for it, swaps in
//! the verified update, and relaunches.

use std::path::{Path, PathBuf};

use crate::install::InstallKind;
use crate::UpdateError;

/// What the hand-off must do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandOffPlan {
    /// Process to wait for (the running app).
    pub wait_pid: u32,
    pub kind: InstallKind,
    /// Verified download (installer, archive or AppImage).
    pub payload: PathBuf,
    /// Install location to replace: bundle, AppImage file or the MSI-installed exe.
    pub target: PathBuf,
    /// What to start after the swap.
    pub relaunch: PathBuf,
    /// Unique suffix for backup / staging names.
    pub stamp: u64,
}

impl HandOffPlan {
    /// Plan for the running process. Returns `Unsupported` for kinds that
    /// cannot self-update.
    pub fn for_current(kind: InstallKind, payload: PathBuf) -> Result<Self, UpdateError> {
        let exe = std::env::current_exe()?;
        let target = match &kind {
            InstallKind::MacApp { bundle } => bundle.clone(),
            InstallKind::LinuxAppImage { path } => path.clone(),
            InstallKind::WindowsMsi => exe.clone(),
            InstallKind::LinuxManaged => {
                return Err(UpdateError::Unsupported(
                    "managed by the system package manager".into(),
                ));
            }
            InstallKind::Unknown => return Err(UpdateError::Unsupported("unknown install".into())),
        };
        let relaunch = match &kind {
            InstallKind::MacApp { bundle } => bundle.clone(),
            InstallKind::LinuxAppImage { path } => path.clone(),
            _ => exe,
        };
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Ok(Self {
            wait_pid: std::process::id(),
            kind,
            payload,
            target,
            relaunch,
            stamp,
        })
    }
}

/// POSIX single-quote a path.
pub fn sh_quote(p: &Path) -> String {
    format!("'{}'", p.to_string_lossy().replace('\'', r"'\''"))
}

/// Render the POSIX sh hand-off script (pure).
pub fn unix_handoff_script(plan: &HandOffPlan) -> Result<String, UpdateError> {
    let q = sh_quote;
    let ts = plan.stamp;
    let target = &plan.target;
    let parent = target
        .parent()
        .ok_or_else(|| UpdateError::Install("install path has no parent".into()))?;
    let mut s = String::new();
    s.push_str("#!/bin/sh\n# Fotella update hand-off (generated)\nset -u\n");
    s.push_str(&format!("PID={}\n", plan.wait_pid));
    s.push_str(&format!("TARGET={}\n", q(target)));
    s.push_str(&format!("PAYLOAD={}\n", q(&plan.payload)));
    s.push_str(&format!("RELAUNCH={}\n", q(&plan.relaunch)));
    s.push_str(&format!("BACKUP=\"$TARGET.bak-{ts}\"\n"));
    s.push_str(&format!(
        "STAGE={}\n",
        q(&parent.join(format!(".fotella-update-{ts}")))
    ));
    s.push_str(
        "i=0\n\
         while kill -0 \"$PID\" 2>/dev/null; do\n\
         \x20 i=$((i+1))\n\
         \x20 if [ \"$i\" -ge 120 ]; then echo 'fotella-update: app did not exit' >&2; exit 1; fi\n\
         \x20 sleep 0.5\n\
         done\n\
         w=0\n\
         # comm is cut to 15 chars on Linux\n\
         while pgrep -x fotella-raw-wor >/dev/null 2>&1 || pgrep -x fotella-raw-worker >/dev/null 2>&1; do\n\
         \x20 w=$((w+1))\n\
         \x20 if [ \"$w\" -ge 60 ]; then break; fi\n\
         \x20 sleep 0.5\n\
         done\n\
         restore() {\n\
         \x20 if [ -e \"$BACKUP\" ]; then rm -rf \"$TARGET\"; mv \"$BACKUP\" \"$TARGET\"; fi\n\
         \x20 rm -rf \"$STAGE\"\n\
         \x20 echo 'fotella-update: swap failed, restored previous version' >&2\n\
         \x20 exit 1\n\
         }\n",
    );
    match &plan.kind {
        InstallKind::MacApp { .. } => {
            s.push_str(
                "mkdir -p \"$STAGE\" || exit 1\n\
                 tar -xzf \"$PAYLOAD\" -C \"$STAGE\" || { rm -rf \"$STAGE\"; exit 1; }\n\
                 set -- \"$STAGE\"/*\n\
                 if [ \"$#\" -eq 1 ] && [ -d \"$1\" ]; then NEW=\"$1\"; else NEW=\"$STAGE\"; fi\n\
                 mv \"$TARGET\" \"$BACKUP\" || { rm -rf \"$STAGE\"; exit 1; }\n\
                 mv \"$NEW\" \"$TARGET\" || restore\n\
                 rm -rf \"$BACKUP\" \"$STAGE\"\n",
            );
            s.push_str("open \"$TARGET\"\n");
        }
        InstallKind::LinuxAppImage { .. } => {
            s.push_str(
                "chmod +x \"$PAYLOAD\" || exit 1\n\
                 mv -f \"$TARGET\" \"$BACKUP\" || exit 1\n\
                 mv -f \"$PAYLOAD\" \"$TARGET\" || restore\n\
                 rm -f \"$BACKUP\"\n\
                 nohup \"$RELAUNCH\" >/dev/null 2>&1 &\n",
            );
        }
        other => {
            return Err(UpdateError::Unsupported(format!(
                "no unix hand-off for {other:?}"
            )));
        }
    }
    // Success path only: remove the download dir (when this app made it)
    // and the directory holding this script.
    if let Some(dl) = plan.payload.parent().filter(|d| {
        d.file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("fotella-update-dl-"))
    }) {
        s.push_str(&format!("DLDIR={}\n", q(dl)));
        s.push_str("rm -rf -- \"$DLDIR\"\n");
    }
    s.push_str(&script_dir_cleanup());
    s.push_str("exit 0\n");
    Ok(s)
}

/// Name prefix of the temp folder that holds the hand-off script. It must
/// match [`write_unix_handoff_script`].
pub const HANDOFF_DIR_PREFIX: &str = "fotella-update-";

/// The script's last delete (pure): remove the folder that holds the script,
/// but only when that folder is the app's own hand-off temp folder
/// (`fotella-update-<pid>-<stamp>`). A script started from any other folder,
/// for example a shared one, deletes nothing.
pub fn script_dir_cleanup() -> String {
    format!(
        "SCRIPT_DIR=\"$(dirname \"$0\")\"\n\
         case \"$(basename \"$SCRIPT_DIR\")\" in\n\
         \x20 {HANDOFF_DIR_PREFIX}[0-9]*-[0-9]*) rm -rf -- \"$SCRIPT_DIR\" ;;\n\
         esac\n"
    )
}

/// Write the hand-off script into a fresh temp dir and return its path.
#[cfg(unix)]
pub fn write_unix_handoff_script(plan: &HandOffPlan) -> Result<PathBuf, UpdateError> {
    use std::os::unix::fs::PermissionsExt;
    let text = unix_handoff_script(plan)?;
    let dir = std::env::temp_dir().join(format!(
        "{HANDOFF_DIR_PREFIX}{}-{}",
        plan.wait_pid, plan.stamp
    ));
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("handoff.sh");
    std::fs::write(&path, text)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
    Ok(path)
}

/// Start the hand-off script detached. The caller then exits the app.
#[cfg(unix)]
pub fn spawn_unix_handoff(script: &Path) -> Result<(), UpdateError> {
    use std::process::{Command, Stdio};
    Command::new("/bin/sh")
        .arg(script)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| UpdateError::Install(format!("could not start the updater: {e}")))
}

/// Arguments of the Windows `--update-helper` mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperArgs {
    pub wait_pid: u32,
    pub installer: PathBuf,
    pub minisig: PathBuf,
    pub relaunch: PathBuf,
}

/// Parse `--update-helper` args (pure). `None` if not helper mode or malformed.
pub fn parse_helper_args(args: &[String]) -> Option<HelperArgs> {
    if !args.iter().any(|a| a == "--update-helper") {
        return None;
    }
    let get = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    Some(HelperArgs {
        wait_pid: get("--wait-pid")?.parse().ok()?,
        installer: get("--installer")?.into(),
        minisig: get("--minisig")?.into(),
        relaunch: get("--relaunch")?.into(),
    })
}

#[cfg(windows)]
pub use windows_impl::{run_helper, spawn_windows_helper};

/// Log file of the Windows update helper: `%TEMP%\fotella-update-helper.log`
/// (`std::env::temp_dir()`). The helper is a windowless process with no
/// stderr, so this file is the only record of what it did.
pub const HELPER_LOG_NAME: &str = "fotella-update-helper.log";

/// Full path of the helper log.
pub fn helper_log_path() -> PathBuf {
    std::env::temp_dir().join(HELPER_LOG_NAME)
}

/// Append one line, prefixed with Unix seconds, to the helper log. A write
/// error is ignored: the log must never stop an install.
pub fn helper_log(path: &Path, line: &str) {
    use std::io::Write;
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{secs} {line}");
    }
}

/// Text of the error dialog the helper shows when the update fails (pure).
pub fn helper_failure_message(error: &UpdateError, log: &Path) -> String {
    format!(
        "Fotella could not install the update.\n\n{error}\n\nDetails are in the log file:\n{}",
        log.display()
    )
}

/// MSI exit codes treated as success: 0 and 3010 (reboot required, not wanted).
pub fn msi_exit_ok(code: i32) -> bool {
    matches!(code, 0 | 3010)
}

/// Render the `msiexec` argument list (pure). Per-user MSI: no elevation.
pub fn msiexec_args(msi: &Path) -> Vec<String> {
    vec![
        "/i".into(),
        msi.to_string_lossy().into_owned(),
        "/passive".into(),
        "/norestart".into(),
    ]
}

#[cfg(windows)]
mod windows_impl {
    use super::{helper_log, msi_exit_ok, msiexec_args, HelperArgs};
    use crate::install::InstallKind;
    use crate::UpdateError;
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const WORKER: &str = "fotella-raw-worker.exe";

    /// Copy this exe to %TEMP% and start it in helper mode, detached.
    /// The caller exits the app right after this returns Ok.
    pub fn spawn_windows_helper(
        installer: &Path,
        minisig: &Path,
        kind: &InstallKind,
    ) -> Result<(), UpdateError> {
        if !matches!(kind, InstallKind::WindowsMsi) {
            return Err(UpdateError::Unsupported(format!("{kind:?} on Windows")));
        }
        let pid = std::process::id();
        let exe = std::env::current_exe()?;
        let helper = std::env::temp_dir().join(format!("fotella-update-helper-{pid}.exe"));
        std::fs::copy(&exe, &helper)?;
        Command::new(&helper)
            .arg("--update-helper")
            .arg("--wait-pid")
            .arg(pid.to_string())
            .arg("--installer")
            .arg(installer)
            .arg("--minisig")
            .arg(minisig)
            .arg("--relaunch")
            .arg(&exe)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
            .spawn()
            .map(|_| ())
            .map_err(|e| UpdateError::Install(format!("could not start the updater: {e}")))
    }

    /// True while `tasklist` lists a process matching `filter`.
    fn tasklist_has(filter: &str) -> bool {
        Command::new("tasklist")
            .args(["/FI", filter, "/NH"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map(|o| {
                let out = String::from_utf8_lossy(&o.stdout).to_ascii_lowercase();
                !out.contains("no tasks are running") && out.contains(".exe")
            })
            .unwrap_or(false)
    }

    fn poll_until_gone(filter: &str, cap: Duration) {
        let start = Instant::now();
        while tasklist_has(filter) && start.elapsed() < cap {
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// Helper-mode entry point (binary calls this on `--update-helper`).
    /// Each step is appended to `log`.
    pub fn run_helper(args: &HelperArgs, log: &Path) -> Result<(), UpdateError> {
        helper_log(
            log,
            &format!("waiting for process {} to exit", args.wait_pid),
        );
        poll_until_gone(
            &format!("PID eq {}", args.wait_pid),
            Duration::from_secs(120),
        );
        poll_until_gone(&format!("IMAGENAME eq {WORKER}"), Duration::from_secs(30));
        helper_log(log, &format!("verifying {}", args.installer.display()));
        // Hold the installer open with read-only sharing from verify until the
        // installer exits: other processes cannot write, delete or rename it, so
        // the verified bytes are the bytes that run. The handle must stay alive.
        const FILE_SHARE_READ: u32 = 0x1;
        let installer_handle = {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .open(&args.installer)?
        };
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut &installer_handle, &mut bytes)?;
        let sig = std::fs::read_to_string(&args.minisig)?;
        crate::feed::verify_bytes(&bytes, &sig, crate::PUBLIC_KEY)?;
        drop(bytes);
        helper_log(log, "signature ok, starting msiexec");
        let _keep_open = &installer_handle;
        let status = Command::new("msiexec")
            .args(msiexec_args(&args.installer))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| UpdateError::Install(format!("the installer did not start: {e}")))?;
        let code = status.code().unwrap_or(-1);
        helper_log(log, &format!("msiexec exit code {code}"));
        if !msi_exit_ok(code) {
            return Err(UpdateError::Install(format!(
                "the installer failed (code {code})"
            )));
        }
        helper_log(log, &format!("relaunching {}", args.relaunch.display()));
        Command::new(&args.relaunch)
            .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
            .spawn()
            .map(|_| ())
            .map_err(|e| UpdateError::Install(format!("updated, but relaunch failed: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn plan(kind: InstallKind, target: &str) -> HandOffPlan {
        HandOffPlan {
            wait_pid: 4242,
            kind,
            payload: "/tmp/dl dir/it's.tar.gz".into(),
            target: target.into(),
            relaunch: target.into(),
            stamp: 7,
        }
    }

    #[cfg(unix)]
    #[test]
    fn mac_script_has_wait_and_quotes() {
        let p = plan(
            InstallKind::MacApp {
                bundle: "/Applications/Fotella.app".into(),
            },
            "/Applications/Fotella.app",
        );
        let s = unix_handoff_script(&p).unwrap();
        assert!(s.starts_with("#!/bin/sh"));
        assert!(s.contains("PID=4242"));
        assert!(s.contains("kill -0 \"$PID\""));
        assert!(s.contains("sleep 0.5"));
        assert!(s.contains("TARGET='/Applications/Fotella.app'"));
        assert!(s.contains(r"PAYLOAD='/tmp/dl dir/it'\''s.tar.gz'"));
        assert!(s.contains("STAGE='/Applications/.fotella-update-7'"));
        assert!(s.contains("tar -xzf \"$PAYLOAD\""));
        assert!(s.contains("open \"$TARGET\""));
        assert!(s.contains("restore"));
        assert!(s.contains("# comm is cut to 15 chars on Linux\n"));
        assert!(s.contains("while pgrep -x fotella-raw-wor >/dev/null 2>&1 || pgrep -x fotella-raw-worker >/dev/null 2>&1; do\n"));
        // Not an app-made download dir: only the script dir is removed.
        assert!(!s.contains("DLDIR="));
        assert!(s.ends_with(&format!("{}exit 0\n", script_dir_cleanup())));
    }

    #[cfg(unix)]
    #[test]
    fn script_cleans_temp_dirs_last() {
        let mut p = plan(
            InstallKind::LinuxAppImage {
                path: "/home/u/Fotella.AppImage".into(),
            },
            "/home/u/Fotella.AppImage",
        );
        p.payload = "/tmp/fotella-update-dl-1-7/f.tar.gz".into();
        let s = unix_handoff_script(&p).unwrap();
        let tail = s.split("nohup \"$RELAUNCH\"").nth(1).unwrap();
        assert!(tail.contains("DLDIR='/tmp/fotella-update-dl-1-7'\nrm -rf -- \"$DLDIR\"\n"));
        assert!(tail.ends_with(&format!("{}exit 0\n", script_dir_cleanup())));
        let head = s.split("nohup \"$RELAUNCH\"").next().unwrap();
        assert!(!head.contains("rm -rf -- \"$DLDIR\""));
    }

    #[test]
    fn msi_args_and_exit_codes() {
        let a = msiexec_args(Path::new("C:\\a b\\F.msi"));
        assert_eq!(a, ["/i", "C:\\a b\\F.msi", "/passive", "/norestart"]);
        assert!(msi_exit_ok(0) && msi_exit_ok(3010));
        assert!(!msi_exit_ok(1603) && !msi_exit_ok(-1));
    }

    #[cfg(unix)]
    #[test]
    fn appimage_script() {
        let s = unix_handoff_script(&plan(
            InstallKind::LinuxAppImage {
                path: "/home/u/Fotella.AppImage".into(),
            },
            "/home/u/Fotella.AppImage",
        ))
        .unwrap();
        assert!(s.contains("chmod +x \"$PAYLOAD\""));
        assert!(s.contains("mv -f \"$PAYLOAD\" \"$TARGET\""));
        assert!(s.contains("nohup \"$RELAUNCH\""));
        assert!(unix_handoff_script(&plan(InstallKind::LinuxManaged, "/usr/bin/x")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn script_parses_with_sh() {
        let s = unix_handoff_script(&plan(
            InstallKind::LinuxAppImage {
                path: "/opt/f.AppImage".into(),
            },
            "/opt/f.AppImage",
        ))
        .unwrap();
        let path = std::env::temp_dir().join(format!("fotella-sh-n-{}.sh", std::process::id()));
        std::fs::write(&path, s).unwrap();
        if let Ok(out) = std::process::Command::new("sh")
            .arg("-n")
            .arg(&path)
            .output()
        {
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        let _ = std::fs::remove_file(&path);
    }

    /// Runs the cleanup tail with `sh` from a folder named `name` under a
    /// fresh parent and reports whether that folder still exists.
    #[cfg(unix)]
    fn cleanup_keeps(name: &str) -> bool {
        let parent = std::env::temp_dir().join(format!(
            "fotella-cleanup-test-{}-{}",
            std::process::id(),
            name.len()
        ));
        let _ = std::fs::remove_dir_all(&parent);
        let dir = parent.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("keep.txt"), "x").unwrap();
        let script = dir.join("handoff.sh");
        std::fs::write(
            &script,
            format!("#!/bin/sh\n{}exit 0\n", script_dir_cleanup()),
        )
        .unwrap();
        let out = std::process::Command::new("/bin/sh")
            .arg(&script)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let kept = dir.exists();
        std::fs::remove_dir_all(&parent).unwrap();
        kept
    }

    #[cfg(unix)]
    #[test]
    fn script_dir_delete_has_a_name_guard() {
        // The app's own hand-off folder is removed.
        assert!(!cleanup_keeps("fotella-update-4242-7"));
        // Any other folder survives, including the download folder and
        // names that only start like the prefix.
        assert!(cleanup_keeps("shared"));
        assert!(cleanup_keeps("Downloads"));
        assert!(cleanup_keeps("fotella-update-dl-1-7"));
        assert!(cleanup_keeps("fotella-update-"));
        assert!(cleanup_keeps("my-fotella-update-1-2"));
    }

    #[test]
    fn helper_log_appends_lines() {
        let path = std::env::temp_dir().join(format!(
            "fotella-helper-log-test-{}.log",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        helper_log(&path, "first");
        helper_log(&path, "second");
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].ends_with(" first") && lines[1].ends_with(" second"));
        let _ = std::fs::remove_file(&path);
        // A log in a folder that does not exist is ignored, not a panic.
        helper_log(Path::new("/no/such/dir/fotella.log"), "x");
        assert_eq!(helper_log_path().file_name().unwrap(), HELPER_LOG_NAME);
    }

    #[test]
    fn helper_failure_message_names_error_and_log() {
        let log = Path::new("C:\\Temp\\fotella-update-helper.log");
        let m = helper_failure_message(
            &UpdateError::Install("the installer failed (code 1603)".into()),
            log,
        );
        assert!(m.starts_with("Fotella could not install the update."));
        assert!(m.contains("code 1603"));
        assert!(m.ends_with("C:\\Temp\\fotella-update-helper.log"));
    }

    #[test]
    fn helper_args() {
        let v: Vec<String> = [
            "fotella",
            "--update-helper",
            "--wait-pid",
            "12",
            "--installer",
            "C:\\a b\\i.msi",
            "--minisig",
            "C:\\i.minisig",
            "--relaunch",
            "C:\\f.exe",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let a = parse_helper_args(&v).unwrap();
        assert_eq!(a.wait_pid, 12);
        assert_eq!(a.installer, PathBuf::from("C:\\a b\\i.msi"));
        assert!(parse_helper_args(&v[2..]).is_none());
        assert!(parse_helper_args(&v[..4]).is_none());
    }
}
