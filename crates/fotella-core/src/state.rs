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

#[cfg(test)]
mod tests {
    use super::*;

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
