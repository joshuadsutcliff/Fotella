//! The bridge to the desktop: reveal a file in the file manager, open it in
//! the system's default application, move it to the system Trash and put it
//! back. The gallery holds it as a trait object, so tests run against a fake
//! and never drive Finder or the real Trash.
//!
//! Every call answers whether it worked. A launch that fails says why, and
//! the gallery prints that in its status line rather than appearing to
//! succeed.

use std::path::{Path, PathBuf};
use std::process::Command;

fn restore_no_replace(from: &Path, to: &Path) -> Result<(), String> {
    restore_no_replace_with(from, to, || Ok(()))
}

fn restore_no_replace_with(
    from: &Path,
    to: &Path,
    before_move: impl FnOnce() -> std::io::Result<()>,
) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let from = CString::new(from.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        let to = CString::new(to.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        before_move().map_err(|e| e.to_string())?;
        #[cfg(target_os = "macos")]
        let result = unsafe { renamex_np(from.as_ptr(), to.as_ptr(), 0x0000_0004) };
        #[cfg(target_os = "linux")]
        let result = unsafe { renameat2(-100, from.as_ptr(), -100, to.as_ptr(), 0x0000_0001) };
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let result = {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "exclusive restore rename is unsupported on this Unix target",
            )
            .to_string());
        };
        if result == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error().to_string())
        }
    }

    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;

        let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
        let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
        before_move().map_err(|e| e.to_string())?;
        let result = unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) };
        if result != 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error().to_string())
        }
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = (from, to, before_move);
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "exclusive restore rename is unsupported on this target",
        )
        .to_string())
    }
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn renamex_np(from: *const std::ffi::c_char, to: *const std::ffi::c_char, flags: u32) -> i32;
}

#[cfg(target_os = "linux")]
unsafe extern "C" {
    fn renameat2(
        olddirfd: i32,
        oldpath: *const std::ffi::c_char,
        newdirfd: i32,
        newpath: *const std::ffi::c_char,
        flags: u32,
    ) -> i32;
}

#[cfg(windows)]
unsafe extern "system" {
    #[link_name = "MoveFileW"]
    fn MoveFileW(from: *const u16, to: *const u16) -> i32;
}

/// The desktop operations the gallery uses.
pub(super) trait Desk: Send + Sync {
    /// Show these files selected in the file manager.
    fn reveal(&self, paths: &[PathBuf]) -> Result<(), String>;
    /// Open these files in the application the system chose for each.
    fn open(&self, paths: &[PathBuf]) -> Result<(), String>;
    /// Whether [`Desk::trash`] works on this system.
    fn can_trash(&self) -> bool;
    /// Move `path` to the system Trash; the path it now has there.
    fn trash(&self, path: &Path) -> Result<PathBuf, String>;
    /// Move a trashed file at `from` back to `to`, never over a file there.
    fn restore(&self, from: &Path, to: &Path) -> Result<(), String> {
        restore_no_replace(from, to)
    }
}

/// The real desktop: Finder and the default applications through `open`,
/// and NSFileManager's trash on macOS; `xdg-open` elsewhere, with no trash.
pub(super) struct SystemDesk;

fn run(program: &str, args: &[&std::ffi::OsStr]) -> Result<(), String> {
    let out = Command::new(program)
        .args(args)
        .output()
        .map_err(|e| format!("{program} did not start: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        Err(if err.is_empty() {
            format!("{program} exited with {}", out.status)
        } else {
            err
        })
    }
}

impl Desk for SystemDesk {
    fn reveal(&self, paths: &[PathBuf]) -> Result<(), String> {
        if cfg!(target_os = "macos") {
            let mut args: Vec<&std::ffi::OsStr> = vec!["-R".as_ref()];
            args.extend(paths.iter().map(|p| p.as_os_str()));
            run("/usr/bin/open", &args)
        } else {
            // xdg-open has no select-the-file form: open the folder it is in.
            for p in paths {
                let dir = p.parent().unwrap_or(p);
                run("xdg-open", &[dir.as_os_str()])?;
            }
            Ok(())
        }
    }

    fn open(&self, paths: &[PathBuf]) -> Result<(), String> {
        if cfg!(target_os = "macos") {
            let args: Vec<&std::ffi::OsStr> = paths.iter().map(|p| p.as_os_str()).collect();
            run("/usr/bin/open", &args)
        } else {
            paths
                .iter()
                .try_for_each(|p| run("xdg-open", &[p.as_os_str()]))
        }
    }

    fn can_trash(&self) -> bool {
        cfg!(target_os = "macos")
    }

    #[cfg(target_os = "macos")]
    fn trash(&self, path: &Path) -> Result<PathBuf, String> {
        macos::trash(path)
    }

    #[cfg(not(target_os = "macos"))]
    fn trash(&self, _path: &Path) -> Result<PathBuf, String> {
        Err("moving to the Trash is supported on macOS only in this build".into())
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::{CStr, CString};
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};

    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject, Bool};

    /// An NSString's text.
    ///
    /// SAFETY: `s` is null or a live NSString.
    unsafe fn text(s: *mut AnyObject) -> Option<String> {
        let s = s.as_ref()?;
        let c: *const std::ffi::c_char = msg_send![s, UTF8String];
        (!c.is_null()).then(|| CStr::from_ptr(c).to_string_lossy().into_owned())
    }

    /// `-[NSFileManager trashItemAtURL:resultingItemURL:error:]`, which
    /// moves the item to the user's Trash as Finder does.
    pub(super) fn trash(path: &Path) -> Result<PathBuf, String> {
        let c = CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        let string = AnyClass::get(c"NSString").ok_or("NSString class not found")?;
        let url = AnyClass::get(c"NSURL").ok_or("NSURL class not found")?;
        let manager = AnyClass::get(c"NSFileManager").ok_or("NSFileManager class not found")?;
        // SAFETY: each message is a documented Foundation class or instance
        // method, every object pointer is checked for null before use, and
        // the out-parameters are valid pointers to nil-initialised locals.
        unsafe {
            let s: *mut AnyObject = msg_send![string, stringWithUTF8String: c.as_ptr()];
            let s = s.as_ref().ok_or("the path is not valid text")?;
            let u: *mut AnyObject = msg_send![url, fileURLWithPath: s];
            let u = u.as_ref().ok_or("no file URL for the path")?;
            let fm: *mut AnyObject = msg_send![manager, defaultManager];
            let fm = fm.as_ref().ok_or("no file manager")?;
            let mut landed: *mut AnyObject = std::ptr::null_mut();
            let mut error: *mut AnyObject = std::ptr::null_mut();
            let ok: Bool = msg_send![
                fm,
                trashItemAtURL: u,
                resultingItemURL: &mut landed as *mut *mut AnyObject,
                error: &mut error as *mut *mut AnyObject
            ];
            if !ok.as_bool() {
                let why = error.as_ref().and_then(|e| {
                    let d: *mut AnyObject = msg_send![e, localizedDescription];
                    text(d)
                });
                return Err(why.unwrap_or_else(|| "the Trash refused it".into()));
            }
            let landed = landed.as_ref().ok_or("the Trash gave no location")?;
            let p: *mut AnyObject = msg_send![landed, path];
            text(p)
                .map(PathBuf::from)
                .ok_or_else(|| "the Trash gave no path".into())
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A desk that records each call and fails the paths it is told to.
    /// Its trash is a directory, so the gallery's own logic is tested
    /// without the system Trash.
    #[derive(Default)]
    pub struct FakeDesk {
        pub calls: Mutex<Vec<String>>,
        pub fail: Mutex<Vec<PathBuf>>,
        pub bin: Option<PathBuf>,
        pub no_trash: bool,
    }

    impl FakeDesk {
        fn note(&self, what: &str, paths: &[PathBuf]) -> Result<(), String> {
            let names: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
            self.calls
                .lock()
                .unwrap()
                .push(format!("{what} {}", names.join(" ")));
            match paths.iter().find(|p| self.fail.lock().unwrap().contains(p)) {
                Some(p) => Err(format!("refused {}", p.display())),
                None => Ok(()),
            }
        }
    }

    impl Desk for FakeDesk {
        fn reveal(&self, paths: &[PathBuf]) -> Result<(), String> {
            self.note("reveal", paths)
        }
        fn open(&self, paths: &[PathBuf]) -> Result<(), String> {
            self.note("open", paths)
        }
        fn can_trash(&self) -> bool {
            !self.no_trash
        }
        fn trash(&self, path: &Path) -> Result<PathBuf, String> {
            self.note("trash", &[path.to_path_buf()])?;
            let bin = self.bin.as_ref().ok_or("no bin")?;
            let to = bin.join(path.file_name().ok_or("no name")?);
            std::fs::rename(path, &to).map_err(|e| e.to_string())?;
            Ok(to)
        }
    }

    /// A fresh directory under the workspace's `target/`, removed first if a
    /// previous run left it.
    pub fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-scratch")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// C5: the real desk moves a file into the system Trash, not an unlink:
    /// the file leaves its folder and exists at the Trash path the system
    /// reports, then `restore` puts it back at its original path. The file
    /// lives in the workspace's `target/`, and is restored before the test
    /// ends whatever the assertions find.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_system_desk_trashes_into_the_trash_and_restores() {
        let dir = scratch("system-trash");
        let file = dir.join(format!("fotella-trash-test-{}.txt", std::process::id()));
        std::fs::write(&file, b"fotella").unwrap();
        let landed = SystemDesk.trash(&file).expect("the Trash takes it");
        let gone = !file.exists();
        let there = std::fs::read(&landed).ok();
        let restored = SystemDesk.restore(&landed, &file);
        assert!(restored.is_ok(), "restore: {restored:?}");
        assert!(gone, "the file left its folder");
        assert_eq!(
            there.as_deref(),
            Some(&b"fotella"[..]),
            "the bytes are in the Trash"
        );
        assert!(
            landed.components().any(|c| c.as_os_str() == ".Trash"),
            "{} is in a .Trash",
            landed.display()
        );
        assert_eq!(
            std::fs::read(&file).unwrap(),
            b"fotella",
            "back at its path"
        );
        assert!(!landed.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// C7: a launch that fails reports why instead of returning success.
    #[test]
    fn a_failed_launch_reports_its_error() {
        let r = run("/nonexistent/fotella-no-such-program", &[]);
        assert!(
            r.as_ref().is_err_and(|e| e.contains("did not start")),
            "{r:?}"
        );
        // A program that starts and exits non-zero with nothing on stderr.
        let r = if cfg!(windows) {
            run("cmd", &["/c".as_ref(), "exit 1".as_ref()])
        } else {
            run("/usr/bin/false", &[])
        };
        assert!(
            r.as_ref().is_err_and(|e| e.contains("exited with")),
            "{r:?}"
        );
    }

    #[test]
    fn restore_moves_the_file_without_changing_its_bytes() {
        let dir = scratch("restore-no-replace-success");
        let from = dir.join("trashed.bin");
        let to = dir.join("original.bin");
        std::fs::write(&from, b"trashed photo bytes").unwrap();

        SystemDesk.restore(&from, &to).unwrap();

        assert!(!from.exists());
        assert_eq!(std::fs::read(&to).unwrap(), b"trashed photo bytes");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn restore_rejects_a_destination_created_at_the_move_boundary() {
        let dir = scratch("restore-no-replace-collision");
        let from = dir.join("trashed.bin");
        let to = dir.join("original.bin");
        std::fs::write(&from, b"trashed photo bytes").unwrap();

        let result =
            restore_no_replace_with(&from, &to, || std::fs::write(&to, b"new destination bytes"));

        assert!(
            result.is_err(),
            "restore must fail on the atomic rename collision"
        );
        assert_eq!(std::fs::read(&from).unwrap(), b"trashed photo bytes");
        assert_eq!(std::fs::read(&to).unwrap(), b"new destination bytes");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
