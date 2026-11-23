//! In-app updates: the controller behind Help > Check for Updates... and the
//! settings panel's Updates row.
//!
//! The controller holds the throttle state (`update-state.json`, beside
//! settings.json) and the dialog phase. The network, the download and the
//! hand-off run off the UI thread; this module keeps the decisions pure so
//! they are tested without a network.

use std::path::{Path, PathBuf};

use fotella_update::install::{self, InstallKind};
use fotella_update::state::{self, UpdateState};
use fotella_update::version::{self, Decision};
use fotella_update::{Feed, UpdateError};

/// The state file's name, in the same directory as settings.json.
pub const STATE_FILE: &str = "update-state.json";
/// Where a notice-only install sends the user.
pub const RELEASES_URL: &str =
    "https://github.com/joshuadsutcliff/fotella-releases/releases/latest";

/// What the update dialog shows, or `Idle` for no dialog.
#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    Idle,
    Checking {
        manual: bool,
    },
    UpToDate,
    Available {
        feed: Feed,
    },
    Downloading {
        feed: Feed,
    },
    ReadyToInstall {
        feed: Feed,
    },
    Error(String),
    /// A newer version exists, but this install cannot update itself
    /// (system package, unknown install, or no package for this system).
    NoticeOnly {
        feed: Feed,
    },
}

/// The update messages the gallery routes here.
#[derive(Debug, Clone)]
pub enum UpdateMsg {
    /// Start a check. `manual` ignores the skipped version and always shows
    /// a result.
    Check { manual: bool },
    /// A check finished, with the verified feed or the reason.
    Checked {
        manual: bool,
        /// The detected install and the feed, boxed to keep `Message` small.
        outcome: Box<(InstallKind, Result<Feed, String>)>,
    },
    /// "Install and Restart".
    Install,
    /// The download finished: the verified file, or the reason.
    Downloaded(Result<PathBuf, String>),
    /// "Later" and Close: hide the dialog.
    Later,
    /// "Skip This Version".
    Skip,
    /// Open the releases page in the browser.
    OpenReleases,
    /// The settings checkbox "Check for updates on launch".
    AutoCheck(bool),
}

pub struct UpdateController {
    path: Option<PathBuf>,
    pub state: UpdateState,
    pub phase: Phase,
    /// The install kind the last check detected.
    pub kind: Option<InstallKind>,
}

impl UpdateController {
    /// A controller whose state lives at `path`; `None` keeps it in memory.
    pub fn new(path: Option<PathBuf>) -> Self {
        let state = path.as_deref().map(UpdateState::load).unwrap_or_default();
        Self {
            path,
            state,
            phase: Phase::Idle,
            kind: None,
        }
    }

    /// The state file beside `settings` (settings.json).
    pub fn state_path_beside(settings: &Path) -> PathBuf {
        settings.parent().unwrap_or(Path::new(".")).join(STATE_FILE)
    }

    /// A launch check is due: persisted state, auto check on, and the day passed.
    pub fn auto_check_due(&self, now_unix: u64) -> bool {
        self.path.is_some() && state::should_auto_check(&self.state, now_unix)
    }

    /// A check or a download is already running.
    pub fn busy(&self) -> bool {
        matches!(
            self.phase,
            Phase::Checking { .. } | Phase::Downloading { .. } | Phase::ReadyToInstall { .. }
        )
    }

    /// Start a check. False when one is already running.
    pub fn begin_check(&mut self, manual: bool) -> bool {
        if self.busy() {
            return false;
        }
        self.phase = Phase::Checking { manual };
        true
    }

    /// A check completed: record the time, save, and set the phase.
    pub fn finish_check(
        &mut self,
        manual: bool,
        kind: InstallKind,
        result: Result<Feed, String>,
        now_unix: u64,
    ) {
        self.state.last_check_unix = Some(now_unix);
        self.save();
        let key = install::current_asset_key(&kind);
        self.phase = outcome(
            fotella_update::CURRENT_VERSION,
            result,
            self.state.skipped_version.as_deref(),
            manual,
            &kind,
            key,
        );
        self.kind = Some(kind);
    }

    /// "Skip This Version": save the shown version and hide the dialog.
    pub fn skip(&mut self) {
        if let Phase::Available { feed } | Phase::NoticeOnly { feed } = &self.phase {
            self.state.skipped_version = Some(feed.version.clone());
            self.save();
        }
        self.phase = Phase::Idle;
    }

    pub fn set_auto_check(&mut self, on: bool) {
        self.state.auto_check = on;
        self.save();
    }

    /// The install failed or could not start: say so and keep running.
    pub fn install_failed(&mut self, reason: &str) {
        self.phase = Phase::Error(install_error(fotella_update::CURRENT_VERSION, reason));
    }

    fn save(&self) {
        if let Some(path) = &self.path {
            if let Err(e) = self.state.save(path) {
                eprintln!("update: cannot save {}: {e}", path.display());
            }
        }
    }
}

/// The phase a finished check leads to (pure). An automatic check shows only
/// Available (or its notice-only form); everything else is logged.
pub fn outcome(
    current: &str,
    result: Result<Feed, String>,
    skipped: Option<&str>,
    manual: bool,
    kind: &InstallKind,
    asset_key: Option<&str>,
) -> Phase {
    let feed = match result {
        Ok(feed) => feed,
        Err(reason) => {
            eprintln!("update: check failed: {reason}");
            return if manual {
                Phase::Error(check_error(&reason))
            } else {
                Phase::Idle
            };
        }
    };
    let quiet = |what: &str| {
        println!("update: {what}");
        if manual {
            Phase::UpToDate
        } else {
            Phase::Idle
        }
    };
    match version::decide(current, &feed, skipped, manual) {
        Decision::UpToDate => quiet(&format!("{current} is the latest version")),
        Decision::RejectedDowngrade { feed_version } => quiet(&format!(
            "feed offers {feed_version}, older than {current}; ignored"
        )),
        Decision::Skipped { version } => {
            println!("update: {version} is available but skipped");
            Phase::Idle
        }
        Decision::Available { .. } => {
            let self_update = !matches!(kind, InstallKind::LinuxManaged | InstallKind::Unknown)
                && asset_key.is_some_and(|k| feed.assets.contains_key(k));
            if self_update {
                Phase::Available { feed }
            } else {
                Phase::NoticeOnly { feed }
            }
        }
    }
}

pub fn up_to_date_text(current: &str) -> String {
    format!("Fotella {current} is the latest version.")
}

pub fn check_error(reason: &str) -> String {
    format!("Fotella could not check for updates. {reason}")
}

pub fn available_text(new: &str, current: &str) -> String {
    format!("Fotella {new} is available. You have {current}.")
}

pub fn notice_text(new: &str) -> String {
    format!(
        "Fotella {new} is available. Install it with the same method you used to install Fotella."
    )
}

pub fn install_error(current: &str, reason: &str) -> String {
    format!("The update did not install. Fotella {current} still works. {reason}")
}

/// Fetch and verify the feed, and detect the install (blocking).
pub fn check_job() -> (InstallKind, Result<Feed, String>) {
    let kind = install::detect_current();
    let result = fotella_update::source::feed_url()
        .and_then(|url| fotella_update::source::fetch_feed(&url))
        .map_err(|e| e.to_string());
    (kind, result)
}

/// The download's file name: the URL's last segment, so the extension the
/// hand-off relies on survives.
pub fn payload_name(url: &str) -> String {
    let last = url
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .rsplit('/')
        .next()
        .unwrap_or("");
    let clean = !last.is_empty()
        && last != "."
        && last != ".."
        && last
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if clean {
        last.to_owned()
    } else {
        "fotella-update".to_owned()
    }
}

/// Download this system's asset into a fresh temp directory (blocking).
/// Returns the verified file.
pub fn download_job(feed: &Feed, kind: &InstallKind) -> Result<PathBuf, String> {
    let key = install::current_asset_key(kind).ok_or_else(|| UpdateError::NoAsset.to_string())?;
    let asset = feed
        .assets
        .get(key)
        .ok_or_else(|| UpdateError::NoAsset.to_string())?;
    // A fresh folder with a random name, made exclusively, mode 0700 on Unix:
    // no other user can plant or swap the payload between verify and install.
    let dir = fotella_update::private_dir::create(
        &std::env::temp_dir(),
        fotella_update::apply::DOWNLOAD_DIR_PREFIX,
    )
    .map_err(|e| UpdateError::from(e).to_string())?;
    let dest = dir.join(payload_name(&asset.url));
    if let Err(e) = fotella_update::source::download_asset(asset, &dest) {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e.to_string());
    }
    // The Windows helper re-verifies the installer against this file.
    let sig = minisig_path(&dest);
    std::fs::write(&sig, &asset.minisig).map_err(|e| UpdateError::from(e).to_string())?;
    Ok(dest)
}

fn minisig_path(payload: &Path) -> PathBuf {
    let mut s = payload.as_os_str().to_owned();
    s.push(".minisig");
    PathBuf::from(s)
}

/// Start the platform hand-off for the verified `payload`. The caller exits
/// the app right after this returns Ok.
pub fn hand_off(kind: &InstallKind, payload: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        fotella_update::apply::spawn_windows_helper(payload, &minisig_path(payload), kind)
            .map_err(|e| e.to_string())
    }
    #[cfg(unix)]
    {
        use fotella_update::apply;
        let mut plan = apply::HandOffPlan::for_current(kind.clone(), payload.to_path_buf())
            .map_err(|e| e.to_string())?;
        // The script logs next to the app's other logs.
        plan.log = fotella_core::panic_log::default_dir().map(|d| d.join(apply::HANDOFF_LOG_NAME));
        let script = apply::write_unix_handoff_script(&plan).map_err(|e| e.to_string())?;
        apply::spawn_unix_handoff(&script).map_err(|e| e.to_string())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (kind, payload);
        Err(UpdateError::Unsupported("this system".into()).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fotella_update::Asset;

    fn feed(v: &str, key: Option<&str>) -> Feed {
        let mut assets = std::collections::BTreeMap::new();
        if let Some(k) = key {
            assets.insert(
                k.to_owned(),
                Asset {
                    url: "https://x/Fotella-1.1.0.AppImage".into(),
                    size: 1,
                    minisig: "s".into(),
                },
            );
        }
        Feed {
            version: v.into(),
            pub_date: String::new(),
            notes: "notes".into(),
            assets,
        }
    }

    const KEY: &str = "linux-x86_64-appimage";

    fn appimage() -> InstallKind {
        InstallKind::LinuxAppImage {
            path: PathBuf::from("/a/Fotella.AppImage"),
        }
    }

    #[test]
    fn automatic_check_shows_only_available() {
        let k = appimage();
        let f = feed("1.1.0", Some(KEY));
        assert_eq!(
            outcome("1.0.2", Ok(f.clone()), None, false, &k, Some(KEY)),
            Phase::Available { feed: f.clone() }
        );
        assert_eq!(
            outcome("1.1.0", Ok(f.clone()), None, false, &k, Some(KEY)),
            Phase::Idle
        );
        assert_eq!(
            outcome("1.0.2", Ok(f.clone()), Some("1.1.0"), false, &k, Some(KEY)),
            Phase::Idle
        );
        assert_eq!(
            outcome("1.2.0", Ok(f), None, false, &k, Some(KEY)),
            Phase::Idle
        );
        assert_eq!(
            outcome("1.0.2", Err("offline".into()), None, false, &k, Some(KEY)),
            Phase::Idle
        );
    }

    #[test]
    fn manual_check_always_shows_a_result_and_ignores_skip() {
        let k = appimage();
        let f = feed("1.1.0", Some(KEY));
        assert_eq!(
            outcome("1.0.2", Ok(f.clone()), Some("1.1.0"), true, &k, Some(KEY)),
            Phase::Available { feed: f.clone() }
        );
        assert_eq!(
            outcome("1.1.0", Ok(f.clone()), None, true, &k, Some(KEY)),
            Phase::UpToDate
        );
        // A downgrade reads as up to date.
        assert_eq!(
            outcome("1.2.0", Ok(f), None, true, &k, Some(KEY)),
            Phase::UpToDate
        );
        assert_eq!(
            outcome("1.0.2", Err("offline".into()), None, true, &k, Some(KEY)),
            Phase::Error("Fotella could not check for updates. offline".into())
        );
    }

    #[test]
    fn installs_that_cannot_self_update_get_the_notice() {
        let f = feed("1.1.0", Some(KEY));
        let notice = Phase::NoticeOnly { feed: f.clone() };
        for kind in [InstallKind::LinuxManaged, InstallKind::Unknown] {
            assert_eq!(
                outcome("1.0.2", Ok(f.clone()), None, true, &kind, Some(KEY)),
                notice
            );
        }
        assert_eq!(
            outcome("1.0.2", Ok(f.clone()), None, true, &appimage(), None),
            notice
        );
        // The feed has no package for this system.
        let bare = feed("1.1.0", None);
        assert_eq!(
            outcome(
                "1.0.2",
                Ok(bare.clone()),
                None,
                true,
                &appimage(),
                Some(KEY)
            ),
            Phase::NoticeOnly { feed: bare }
        );
    }

    #[test]
    fn controller_records_the_check_and_saves_skip_and_auto_check() {
        let dir = std::env::temp_dir().join(format!("fotella-ui-update-{}", std::process::id()));
        let path = UpdateController::state_path_beside(&dir.join("settings.json"));
        assert_eq!(path, dir.join(STATE_FILE));
        let mut c = UpdateController::new(Some(path.clone()));
        assert!(c.auto_check_due(1_000_000));
        assert!(c.begin_check(false));
        assert!(!c.begin_check(true), "one check at a time");
        // A failed check is a completed check: the time is recorded.
        c.finish_check(false, InstallKind::Unknown, Err("x".into()), 1_000_000);
        assert_eq!(c.phase, Phase::Idle);
        assert!(!c.auto_check_due(1_000_100));
        assert_eq!(UpdateState::load(&path).last_check_unix, Some(1_000_000));

        c.phase = Phase::Available {
            feed: feed("9.0.0", Some(KEY)),
        };
        c.skip();
        assert_eq!(c.phase, Phase::Idle);
        c.set_auto_check(false);
        let saved = UpdateState::load(&path);
        assert_eq!(saved.skipped_version.as_deref(), Some("9.0.0"));
        assert!(!saved.auto_check);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn in_memory_controller_never_auto_checks() {
        assert!(!UpdateController::new(None).auto_check_due(u64::MAX));
    }

    #[test]
    fn texts() {
        assert_eq!(
            up_to_date_text("1.0.2"),
            "Fotella 1.0.2 is the latest version."
        );
        assert_eq!(
            available_text("1.1.0", "1.0.2"),
            "Fotella 1.1.0 is available. You have 1.0.2."
        );
        assert_eq!(
            install_error("1.0.2", "boom"),
            "The update did not install. Fotella 1.0.2 still works. boom"
        );
    }

    #[test]
    fn payload_keeps_the_url_file_name() {
        assert_eq!(
            payload_name("https://h/d/v1.1.0/Fotella-1.1.0.msi?x=1"),
            "Fotella-1.1.0.msi"
        );
        assert_eq!(payload_name("https://h/"), "fotella-update");
        assert_eq!(payload_name("https://h/a/..%2Fb"), "fotella-update");
    }
}
