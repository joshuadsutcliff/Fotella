//! Private temp folders for the download and the hand-off script.
//!
//! A folder under the shared temp dir with a guessable name can be made first,
//! or swapped, by another user. Each folder here gets a random name, is made
//! exclusively (an existing folder is an error, never reused) and, on Unix,
//! has mode 0700 so only this user can put or change files in it.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io;
use std::path::{Path, PathBuf};

/// How many fresh names to try before giving up.
const ATTEMPTS: u32 = 16;

/// A random u64. `RandomState` is seeded from the OS random source.
fn random_u64() -> u64 {
    let mut h = RandomState::new().build_hasher();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    h.write_u128(nanos);
    h.write_u32(std::process::id());
    h.finish()
}

/// Make `<parent>/<prefix><pid>-<random>` exclusively and return its path.
/// The name after the prefix is always `<digits>-<digits>`.
pub fn create(parent: &Path, prefix: &str) -> io::Result<PathBuf> {
    let pid = std::process::id();
    let mut last = io::Error::new(io::ErrorKind::AlreadyExists, "no free name");
    for _ in 0..ATTEMPTS {
        let dir = parent.join(format!("{prefix}{pid}-{}", random_u64()));
        match create_exclusive(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => last = e,
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

#[cfg(unix)]
fn create_exclusive(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    // Not recursive: mkdir(2) fails with EEXIST on an existing folder or link.
    std::fs::DirBuilder::new().mode(0o700).create(dir)
}

#[cfg(not(unix))]
fn create_exclusive(dir: &Path) -> io::Result<()> {
    // %TEMP% is per user on Windows; still never reuse an existing folder.
    std::fs::create_dir(dir)
}

/// True when `dir` is a real folder (not a link) that only this user can
/// write: owned by the current uid with no group or other permission bits.
#[cfg(unix)]
pub fn is_private(dir: &Path) -> bool {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let Ok(m) = std::fs::symlink_metadata(dir) else {
        return false;
    };
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { getuid() };
    m.is_dir() && m.uid() == uid && m.permissions().mode() & 0o077 == 0
}

#[cfg(unix)]
extern "C" {
    fn getuid() -> u32;
}

/// Windows: %TEMP% is per user, so any real folder is accepted.
#[cfg(not(unix))]
pub fn is_private(dir: &Path) -> bool {
    std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_fresh_private_dirs() {
        let parent = std::env::temp_dir();
        let a = create(&parent, "fotella-pd-test-").unwrap();
        let b = create(&parent, "fotella-pd-test-").unwrap();
        assert_ne!(a, b);
        assert!(is_private(&a));
        let name = a.file_name().unwrap().to_string_lossy().into_owned();
        let rest = name.strip_prefix("fotella-pd-test-").unwrap();
        let (p, r) = rest.split_once('-').unwrap();
        assert!(p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty());
        assert!(r.chars().all(|c| c.is_ascii_digit()) && !r.is_empty());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&a).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        std::fs::remove_dir(&a).unwrap();
        std::fs::remove_dir(&b).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn existing_dir_is_never_reused() {
        let d = std::env::temp_dir().join(format!("fotella-pd-exists-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir(&d).unwrap();
        assert_eq!(
            create_exclusive(&d).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        std::fs::remove_dir(&d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn shared_or_linked_dirs_are_not_private() {
        use std::os::unix::fs::PermissionsExt;
        let base = create(&std::env::temp_dir(), "fotella-pd-perm-").unwrap();
        let open = base.join("open");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(!is_private(&open));
        let link = base.join("link");
        std::os::unix::fs::symlink(&base, &link).unwrap();
        assert!(!is_private(&link));
        assert!(!is_private(&base.join("missing")));
        std::fs::remove_dir_all(&base).unwrap();
    }
}
