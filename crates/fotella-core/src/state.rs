//! The machine-local state directory.
//!
//! State is what belongs to one machine and must not roam or be cleaned as a
//! cache: the instance lock, the move journal and the trash-undo journal.
//! They hold absolute paths, byte lengths and hashes tied to this machine.
//!
//! This is never the cache directory and never the roaming settings
//! directory. The Linux branch follows [`crate::panic_log::default_dir`].

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The directory for machine-local state.
///
/// With `index_override` (the `--index <path>` argument) state is the
/// directory of that path, so scripted runs stay out of the user's real
/// state. Otherwise:
///
/// - Windows: `%LOCALAPPDATA%\Fotella\state`
/// - macOS: `~/Library/Application Support/Fotella`
/// - Linux: `${XDG_STATE_HOME:-~/.local/state}/fotella`
///
/// Returns `None` when the platform variables the default needs are unset.
pub fn state_dir(index_override: Option<&Path>) -> Option<PathBuf> {
    resolve(
        index_override,
        &Env {
            home: std::env::var_os("HOME"),
            local_app_data: std::env::var_os("LOCALAPPDATA"),
            xdg_state_home: std::env::var_os("XDG_STATE_HOME"),
        },
    )
}

/// The environment values the default location reads, passed in so the tests
/// do not change the process environment.
struct Env {
    #[cfg_attr(windows, allow(dead_code))]
    home: Option<OsString>,
    #[cfg_attr(not(windows), allow(dead_code))]
    local_app_data: Option<OsString>,
    #[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
    xdg_state_home: Option<OsString>,
}

fn resolve(index_override: Option<&Path>, env: &Env) -> Option<PathBuf> {
    if let Some(index) = index_override {
        return Some(match index.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
            _ => PathBuf::from("."),
        });
    }
    default_dir(env)
}

#[cfg(target_os = "macos")]
fn default_dir(env: &Env) -> Option<PathBuf> {
    env.home
        .as_ref()
        .map(|h| PathBuf::from(h).join("Library/Application Support/Fotella"))
}

#[cfg(target_os = "windows")]
fn default_dir(env: &Env) -> Option<PathBuf> {
    env.local_app_data
        .as_ref()
        .map(|d| PathBuf::from(d).join("Fotella").join("state"))
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn default_dir(env: &Env) -> Option<PathBuf> {
    env.xdg_state_home
        .as_ref()
        .map(|d| PathBuf::from(d).join("fotella"))
        .or_else(|| {
            env.home
                .as_ref()
                .map(|h| PathBuf::from(h).join(".local/state/fotella"))
        })
}

/// How a state file left the old place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Migration {
    /// No file at the old path. Nothing to do.
    NothingToMove,
    /// The old file was copied, checked, published and set aside.
    Moved,
    /// Both files existed with equal bytes. The old one was set aside.
    AlreadyThere,
    /// Both files existed and differed. The new one stays. The old one now
    /// has the name in `cache_copy`.
    Diverged { cache_copy: PathBuf },
}

/// A point inside [`migrate_state_file`], handed to the test seam. An error
/// from the seam stops the move at that point, as a crash would.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrationStep {
    /// The temporary copy is written and synced.
    Copied,
    /// The copy is in place at the new path.
    Published,
}

fn file_hash(path: &Path) -> std::io::Result<[u8; 32]> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(*hasher.finalize().as_bytes());
        }
        hasher.update(&buf[..n]);
    }
}

fn suffixed(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().map(OsString::from).unwrap_or_default();
    name.push(suffix);
    path.with_file_name(name)
}

/// Move the old file aside under `suffix`, never replacing a file that is
/// already there. Returns the name it took.
fn set_aside(old: &Path, suffix: &str, unix_seconds: u64) -> std::io::Result<PathBuf> {
    let first = suffixed(old, suffix);
    match crate::fs_ops::rename_no_replace(old, &first) {
        Ok(()) => return Ok(first),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let second = suffixed(old, &format!("{suffix}-{unix_seconds}"));
    crate::fs_ops::rename_no_replace(old, &second)?;
    Ok(second)
}

fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(handle) = std::fs::File::open(dir) {
        let _ = handle.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// One-time move of a state file from `old` to `new`. The caller holds the
/// instance lock, so no peer writes either file.
///
/// - `new` absent, `old` present: copy to a temporary name beside `new`, sync,
///   compare BLAKE3 against `old`, rename into place with no replace, then
///   rename `old` to `<name>.migrated`. Nothing is deleted.
/// - Both present and equal: `old` becomes `<name>.migrated`.
/// - Both present and different: `new` wins. `old` becomes
///   `<name>.cache-copy-<unix seconds>`.
///
/// A crash at any step leaves a state the next call finishes. `seam` runs at
/// the two steps that matter and is a test seam.
pub fn migrate_state_file(
    old: &Path,
    new: &Path,
    unix_seconds: u64,
    seam: &mut dyn FnMut(MigrationStep) -> std::io::Result<()>,
) -> std::io::Result<Migration> {
    if !old.is_file() {
        return Ok(Migration::NothingToMove);
    }
    let new_dir = match new.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    std::fs::create_dir_all(new_dir)?;
    let mut moved = false;
    if !new.exists() {
        let tmp = suffixed(
            &new.with_file_name(format!(
                ".{}",
                new.file_name().unwrap_or_default().to_string_lossy()
            )),
            ".migrating",
        );
        // A temporary file a killed run left behind is replaced.
        std::fs::copy(old, &tmp)?;
        // Windows FlushFileBuffers refuses a read-only handle with os error 5,
        // which failed every migration there, so Windows opens for write.
        // Unix keeps a read handle: fsync accepts one, and `fs::copy` carries
        // a read-only source's mode to the copy, which a write open refuses.
        #[cfg(windows)]
        std::fs::OpenOptions::new()
            .write(true)
            .open(&tmp)?
            .sync_all()?;
        #[cfg(not(windows))]
        std::fs::File::open(&tmp)?.sync_all()?;
        seam(MigrationStep::Copied)?;
        if file_hash(&tmp)? != file_hash(old)? {
            let _ = std::fs::remove_file(&tmp);
            return Err(std::io::Error::other(format!(
                "the copy of {} does not match the original",
                old.display()
            )));
        }
        match crate::fs_ops::rename_no_replace(&tmp, new) {
            Ok(()) => {
                moved = true;
                sync_dir(new_dir);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                // A peer published first. Fall through to the compare.
                let _ = std::fs::remove_file(&tmp);
            }
            Err(e) => return Err(e),
        }
        seam(MigrationStep::Published)?;
    }
    if moved {
        set_aside(old, ".migrated", unix_seconds)?;
        return Ok(Migration::Moved);
    }
    if file_hash(old)? == file_hash(new)? {
        set_aside(old, ".migrated", unix_seconds)?;
        return Ok(Migration::AlreadyThere);
    }
    let cache_copy = suffixed(old, &format!(".cache-copy-{unix_seconds}"));
    crate::fs_ops::rename_no_replace(old, &cache_copy)?;
    Ok(Migration::Diverged { cache_copy })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A read-only state file still moves. `fs::copy` carries its mode to
    /// the temporary copy, so the flush must not need a write handle here.
    #[cfg(unix)]
    #[test]
    fn a_read_only_state_file_still_moves() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("fotella-state-ro-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let old = dir.join("cache").join("book.ini");
        let new = dir.join("settings").join("book.ini");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, b"book").unwrap();
        std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o444)).unwrap();
        let got = migrate_state_file(&old, &new, 100, &mut |_| Ok(())).unwrap();
        assert_eq!(got, Migration::Moved);
        assert_eq!(std::fs::read(&new).unwrap(), b"book");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn env() -> Env {
        Env {
            home: Some("/home/u".into()),
            local_app_data: Some("/local".into()),
            xdg_state_home: None,
        }
    }

    #[test]
    fn state_dir_is_machine_local_and_is_not_the_cache_or_roaming_dir() {
        let got = resolve(None, &env()).expect("a state dir");
        // The user cache directory and the roaming settings directory on
        // this platform, built the way `main.rs` and `default_path` build
        // them from the same inputs.
        #[cfg(target_os = "macos")]
        {
            assert_eq!(
                got,
                PathBuf::from("/home/u/Library/Application Support/Fotella")
            );
            assert!(!got.starts_with("/home/u/Library/Caches"));
        }
        #[cfg(target_os = "windows")]
        {
            assert_eq!(got, PathBuf::from("/local").join("Fotella").join("state"));
            // The roaming directory is %APPDATA%\Fotella, a different root.
            assert!(got.starts_with("/local"));
            assert!(got.ends_with("state"));
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            assert_eq!(got, PathBuf::from("/home/u/.local/state/fotella"));
            assert!(!got.starts_with("/home/u/.cache"));
            assert!(!got.starts_with("/home/u/.config"));
            let xdg = Env {
                xdg_state_home: Some("/xdg/state".into()),
                ..env()
            };
            assert_eq!(
                resolve(None, &xdg).unwrap(),
                PathBuf::from("/xdg/state/fotella")
            );
        }
        // The real function agrees with the pure one on this host's inputs.
        if std::env::var_os("HOME").is_some() || std::env::var_os("LOCALAPPDATA").is_some() {
            let real = state_dir(None).expect("a state dir from the real environment");
            let name = real.to_string_lossy().to_lowercase();
            assert!(!name.contains("caches") && !name.ends_with("/.cache/fotella"));
        }
    }

    #[test]
    fn state_dir_follows_the_index_override() {
        let got = resolve(Some(Path::new("/tmp/run1/index.sqlite")), &env());
        assert_eq!(got, Some(PathBuf::from("/tmp/run1")));
        // The override wins even when the platform variables are unset.
        let empty = Env {
            home: None,
            local_app_data: None,
            xdg_state_home: None,
        };
        assert_eq!(
            resolve(Some(Path::new("/tmp/run2/i.db")), &empty),
            Some(PathBuf::from("/tmp/run2"))
        );
        assert_eq!(
            state_dir(Some(Path::new("/tmp/run3/i.db"))),
            Some(PathBuf::from("/tmp/run3"))
        );
        // A bare file name resolves to the current directory.
        assert_eq!(
            resolve(Some(Path::new("index.sqlite")), &env()),
            Some(PathBuf::from("."))
        );
    }
}
