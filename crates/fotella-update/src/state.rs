use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::UpdateError;

pub const CHECK_INTERVAL_SECS: u64 = 86_400;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateState {
    pub last_check_unix: Option<u64>,
    pub skipped_version: Option<String>,
    pub auto_check: bool,
}

impl Default for UpdateState {
    fn default() -> Self {
        Self {
            last_check_unix: None,
            skipped_version: None,
            auto_check: true,
        }
    }
}

impl UpdateState {
    /// Load state. A missing or corrupt file yields the default state.
    pub fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// Atomic save: write a temp file next to `path`, then rename.
    pub fn save(&self, path: &Path) -> Result<(), UpdateError> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_vec_pretty(self).map_err(|e| UpdateError::Io(e.to_string()))?;
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(format!(".tmp-{}", std::process::id()));
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, path).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })?;
        Ok(())
    }
}

pub fn should_auto_check(state: &UpdateState, now_unix: u64) -> bool {
    if !state.auto_check {
        return false;
    }
    match state.last_check_unix {
        None => true,
        Some(last) => now_unix.saturating_sub(last) >= CHECK_INTERVAL_SECS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn throttle() {
        let now = 1_000_000;
        let mut s = UpdateState::default();
        assert!(should_auto_check(&s, now), "never checked");
        s.last_check_unix = Some(now - (CHECK_INTERVAL_SECS - 60));
        assert!(!should_auto_check(&s, now), "23h59m");
        s.last_check_unix = Some(now - CHECK_INTERVAL_SECS);
        assert!(should_auto_check(&s, now), "24h");
        s.auto_check = false;
        assert!(!should_auto_check(&s, now), "auto off");
        s.last_check_unix = None;
        assert!(!should_auto_check(&s, now), "auto off, never checked");
    }

    #[test]
    fn save_load_round_trip() {
        let dir = std::env::temp_dir().join(format!("fotella-update-state-{}", std::process::id()));
        let path = dir.join("sub/update.json");
        let s = UpdateState {
            last_check_unix: Some(42),
            skipped_version: Some("0.9.0".into()),
            auto_check: false,
        };
        s.save(&path).unwrap();
        assert_eq!(UpdateState::load(&path), s);
        assert_eq!(
            UpdateState::load(&dir.join("missing.json")),
            UpdateState::default()
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
