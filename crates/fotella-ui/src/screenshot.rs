//! The screenshot service: the global hotkey, the capture and the permission
//! check, plus the state the gallery shows for them.
//!
//! The pure rules (file names, hotkey text, the settings value) live in
//! [`fotella_core::screenshot`]. This module owns what touches the machine.
//! On macOS that is one `GlobalHotKeyManager` for the process, the
//! `/usr/sbin/screencapture` tool and the CoreGraphics Screen Recording
//! check. Other platforms get stubs that say screenshots are macOS-only, so
//! the gallery's state and messages are the same everywhere.
//!
//! [`ScreenshotState`] holds no OS handle directly: the hotkey manager sits
//! behind the [`Registrar`] trait, so the register, change and error rules
//! are tested with a fake.

use std::path::{Path, PathBuf};

use fotella_core::screenshot::{
    ensure_folder, is_png_file, normalize_hotkey, unique_path, ScreenshotSettings, Stamp,
};

/// Why the menu items are disabled off macOS.
pub const MAC_ONLY: &str = "Screenshots are macOS-only in this version";

/// Shown when Screen Recording permission is missing.
pub const PERMISSION_MESSAGE: &str = "Fotella needs Screen Recording permission. Open System Settings > Privacy & Security > Screen & System Audio Recording, turn on Fotella, then restart Fotella.";

/// Whether this build can take screenshots.
pub const SUPPORTED: bool = cfg!(target_os = "macos");

/// Format a stored hotkey string for display in menus and dialogs, using macOS
/// glyphs (`⌘`, `⌥`, `⌃`, `⇧`) on macOS while keeping canonical storage unchanged.
pub fn display_hotkey(hotkey: &str) -> String {
    if !cfg!(target_os = "macos") {
        return hotkey.to_owned();
    }
    let parts: Vec<&str> = hotkey.split('+').map(str::trim).collect();
    if parts.len() <= 1 {
        return hotkey.to_owned();
    }
    let mut out = String::new();
    for (i, part) in parts.iter().enumerate() {
        let last = i + 1 == parts.len();
        if last {
            out.push_str(part);
        } else {
            match part.to_ascii_lowercase().as_str() {
                "cmd" | "command" | "super" | "meta" => out.push('\u{2318}'),
                "option" | "opt" | "alt" => out.push('\u{2325}'),
                "ctrl" | "control" => out.push('\u{2303}'),
                "shift" => out.push('\u{21e7}'),
                _ => {
                    out.push_str(part);
                    out.push('+');
                }
            }
        }
    }
    out
}

/// What the screenshot controls and the hotkey ask the gallery to do.
#[derive(Debug, Clone)]
pub enum ScreenshotMsg {
    /// Once, from inside the running event loop: start the hotkey service.
    Boot,
    /// The registered hotkey went down (the id the hotkey service reported).
    HotkeyPressed(u32),
    /// Tools > Take Screenshot.
    Take,
    /// The capture thread finished: the saved file, or why not.
    Captured(Result<PathBuf, String>),
    /// The enable switch.
    Enabled(bool),
    /// The hotkey field's text.
    HotkeyDraft(String),
    /// The Apply button, or Enter in the hotkey field.
    ApplyHotkey,
    /// A "Choose..." button: open the folder dialog.
    ChooseFolder,
    /// The dialog's answer; `None` when it was cancelled.
    FolderChosen(Option<PathBuf>),
    /// The first-run "Use This Folder" button.
    UseDefaultFolder,
    /// The "Record" button: the next key press becomes the hotkey (press it
    /// again, or Esc, to stop without a change).
    Record,
    /// A key press while recording, already read by [`capture_hotkey`].
    HotkeyCaptured(Capture),
    /// The OK button of the alert layer.
    DismissAlert,
}

/// What one key press means to a hotkey that is being recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Capture {
    /// A modifier on its own, or a release: keep waiting.
    Ignore,
    /// Esc with no modifier: stop recording, change nothing.
    Cancel,
    /// A key that cannot be a hotkey; the reason. Keep recording.
    Rejected(String),
    /// The hotkey text, in the form `normalize_hotkey` accepts.
    Got(String),
}

/// The key name `normalize_hotkey` accepts for a physical key: a letter, a
/// digit or F1 to F12. The physical key is used so that the hotkey does not
/// depend on the keyboard layout or on what Option types.
fn key_name(code: iced::keyboard::key::Code) -> Option<String> {
    let name = format!("{code:?}");
    if let Some(l) = name.strip_prefix("Key") {
        return (l.len() == 1).then(|| l.to_owned());
    }
    if let Some(d) = name.strip_prefix("Digit") {
        return (d.len() == 1).then(|| d.to_owned());
    }
    let n: u32 = name.strip_prefix('F')?.parse().ok()?;
    (1..=12).contains(&n).then(|| format!("F{n}"))
}

/// Read one key press while a hotkey is being recorded. The text is
/// `Cmd+Option+Ctrl+Shift` (those held) plus the key, and is checked with
/// `normalize_hotkey`, so what is returned is what registration parses.
pub fn capture_hotkey(
    physical: &iced::keyboard::key::Physical,
    modifiers: iced::keyboard::Modifiers,
) -> Capture {
    use iced::keyboard::key::{Code, Physical};
    let Physical::Code(code) = physical else {
        return Capture::Rejected("That key cannot be used in a hotkey.".to_owned());
    };
    let held = modifiers.logo() || modifiers.alt() || modifiers.control() || modifiers.shift();
    if *code == Code::Escape && !held {
        return Capture::Cancel;
    }
    if matches!(
        code,
        Code::ShiftLeft
            | Code::ShiftRight
            | Code::ControlLeft
            | Code::ControlRight
            | Code::AltLeft
            | Code::AltRight
            | Code::SuperLeft
            | Code::SuperRight
            | Code::Meta
            | Code::Fn
            | Code::CapsLock
    ) {
        return Capture::Ignore;
    }
    let Some(key) = key_name(*code) else {
        return Capture::Rejected(
            "Use a letter, a digit or F1 to F12 as the key, with a modifier.".to_owned(),
        );
    };
    let mut text = String::new();
    for (on, word) in [
        (modifiers.logo(), "Cmd"),
        (modifiers.alt(), "Option"),
        (modifiers.control(), "Ctrl"),
        (modifiers.shift(), "Shift"),
    ] {
        if on {
            text.push_str(word);
            text.push('+');
        }
    }
    text.push_str(&key);
    match normalize_hotkey(&text) {
        Ok(_) => Capture::Got(text),
        Err(e) => Capture::Rejected(e.to_string()),
    }
}

/// Apply `capture` to a recording hotkey field. Returns true when `draft`
/// now holds a new hotkey to apply (recording has stopped). A rejected key
/// sets `error` and keeps recording.
pub fn settle_capture(
    recording: &mut bool,
    draft: &mut String,
    error: &mut Option<String>,
    capture: Capture,
) -> bool {
    if !*recording {
        return false;
    }
    match capture {
        Capture::Ignore => false,
        Capture::Cancel => {
            *recording = false;
            *error = None;
            false
        }
        Capture::Rejected(why) => {
            *error = Some(why);
            false
        }
        Capture::Got(text) => {
            *recording = false;
            *error = None;
            *draft = text;
            true
        }
    }
}

/// Why a registration failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegisterError {
    /// Another program, or another copy of Fotella, holds the key.
    Taken,
    /// The text did not parse, or the OS refused; the reason as the OS gave it.
    Failed(String),
}

/// Registers one global hotkey at a time with the OS.
pub trait Registrar {
    /// Register the `normalize_hotkey` text; the id its press events carry.
    fn register(&mut self, normalized: &str) -> Result<u32, RegisterError>;
    /// Release the key registered with `normalized`.
    fn unregister(&mut self, normalized: &str) -> Result<(), String>;
}

/// The hotkey now registered with the OS.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Registered {
    /// The user's text, as shown in messages.
    text: String,
    normalized: String,
    id: u32,
}

/// What [`ScreenshotState::prepare_capture`] decided.
#[derive(Debug, PartialEq, Eq)]
pub enum Prepared {
    /// No folder is chosen yet; the first-run question must be answered.
    NeedsFolder,
    /// Screen Recording permission is missing; the message says how to grant it.
    NoPermission(String),
    /// Nothing can be saved: the folder could not be made.
    Failed(String),
    /// Capture to this unused path.
    Ready(PathBuf),
}

/// Everything the gallery keeps about screenshots.
pub struct ScreenshotState {
    /// The service is on: the real app, not a test or a scripted run. Off,
    /// no hotkey is registered, no prompt shows and nothing is captured.
    pub live: bool,
    /// The saved settings as last loaded or changed.
    pub settings: ScreenshotSettings,
    /// The hotkey field's text.
    pub hotkey_draft: String,
    /// The settings panel is recording the next key press as the hotkey.
    pub recording: bool,
    /// Why the hotkey is not registered, shown beside the hotkey field.
    pub hotkey_error: Option<String>,
    /// What the last screenshot action did, shown in the settings panel.
    pub notice: String,
    /// A message that needs a click before anything else: a permission
    /// problem or a hotkey that failed at start.
    pub alert: Option<String>,
    /// The first-run folder question is showing.
    pub first_run: bool,
    /// The user's home folder, for the default screenshot folder.
    pub home: Option<PathBuf>,
    /// A capture is running.
    pub busy: bool,
    /// The permission request was already made in this session.
    permission_requested: bool,
    registrar: Option<Box<dyn Registrar>>,
    registered: Option<Registered>,
}

impl Default for ScreenshotState {
    fn default() -> Self {
        Self {
            live: false,
            settings: ScreenshotSettings::default(),
            hotkey_draft: ScreenshotSettings::default().hotkey,
            recording: false,
            hotkey_error: None,
            notice: String::new(),
            alert: None,
            first_run: false,
            home: None,
            busy: false,
            permission_requested: false,
            registrar: None,
            registered: None,
        }
    }
}

impl ScreenshotState {
    /// The state for the real app: settings loaded, the first-run question
    /// pending when the folder has not been chosen.
    pub fn live(settings: ScreenshotSettings, home: Option<PathBuf>) -> Self {
        Self {
            live: true,
            hotkey_draft: settings.hotkey.clone(),
            first_run: settings.needs_first_run(),
            settings,
            home,
            ..Self::default()
        }
    }

    /// The folder screenshots go to, once chosen.
    pub fn folder(&self) -> Option<&Path> {
        self.settings.folder.as_deref()
    }

    /// The default folder the first-run question offers.
    pub fn default_folder(&self) -> Option<PathBuf> {
        self.home
            .as_deref()
            .map(fotella_core::screenshot::default_folder)
    }

    /// The hotkey text for the Take Screenshot menu item; `None` when the
    /// hotkey is off.
    pub fn menu_shortcut(&self) -> Option<String> {
        self.settings
            .hotkey_enabled
            .then(|| display_hotkey(&self.settings.hotkey))
    }

    /// The Take Screenshot row of the Keyboard Shortcuts window: its group,
    /// label and the configured hotkey, or "Off" when the hotkey is off. A
    /// hotkey that failed to register is still listed; the settings panel
    /// says why it does not work.
    pub fn shortcut_row(&self) -> (&'static str, &'static str, String) {
        let keys = if !SUPPORTED {
            "Not available".to_owned()
        } else if self.settings.hotkey_enabled {
            display_hotkey(&self.settings.hotkey)
        } else {
            "Off".to_owned()
        };
        ("Tools", "Take Screenshot", keys)
    }

    /// The line under the hotkey field in the settings panel and whether it
    /// is a problem.
    pub fn hotkey_status(&self) -> (String, bool) {
        const HELP: &str = "Use a modifier (Cmd, Option, Ctrl, Shift) and a key: S, 5 or F9.";
        match &self.hotkey_error {
            Some(e) => (format!("Hotkey problem: {e}"), true),
            None if !self.settings.hotkey_enabled => ("The hotkey is off.".to_owned(), false),
            None if !self.live => (HELP.to_owned(), false),
            None => (
                format!("{} is registered. {HELP}", display_hotkey(&self.settings.hotkey)),
                false,
            ),
        }
    }

    /// Start the hotkey service with `registrar` and register the saved key.
    /// A failed start is kept as the hotkey error.
    pub fn boot(&mut self, registrar: Result<Box<dyn Registrar>, String>) {
        match registrar {
            Ok(r) => {
                self.registrar = Some(r);
                if self.settings.hotkey_enabled {
                    self.register_saved();
                }
            }
            Err(e) => {
                self.hotkey_error = Some(format!("The hotkey service did not start: {e}"));
            }
        }
    }

    fn register_text(&mut self, text: &str) -> Result<(), String> {
        let normalized = normalize_hotkey(text).map_err(|e| e.to_string())?;
        let Some(registrar) = self.registrar.as_mut() else {
            return Err(self
                .hotkey_error
                .clone()
                .unwrap_or_else(|| "The hotkey service is not running.".to_owned()));
        };
        match registrar.register(&normalized) {
            Ok(id) => {
                self.registered = Some(Registered {
                    text: text.trim().to_owned(),
                    normalized,
                    id,
                });
                Ok(())
            }
            Err(RegisterError::Taken) => Err(format!(
                "{} is already used by another program or another copy of Fotella. Choose a different hotkey.",
                text.trim()
            )),
            Err(RegisterError::Failed(why)) => {
                Err(format!("{} could not be registered: {why}", text.trim()))
            }
        }
    }

    fn unregister_current(&mut self) -> Result<Option<String>, String> {
        let Some(old) = self.registered.take() else {
            return Ok(None);
        };
        if let Some(registrar) = self.registrar.as_mut() {
            registrar
                .unregister(&old.normalized)
                .map_err(|e| format!("The old hotkey {} could not be released: {e}", old.text))?;
        }
        Ok(Some(old.text))
    }

    /// Register the saved hotkey, storing the error if it fails.
    fn register_saved(&mut self) {
        let text = self.settings.hotkey.clone();
        self.hotkey_error = self.register_text(&text).err();
    }

    /// Whether `id` is the registered hotkey's.
    pub fn is_hotkey(&self, id: u32) -> bool {
        self.registered.as_ref().is_some_and(|r| r.id == id)
    }

    /// The enable switch. Off releases the key and registers nothing; on
    /// registers the saved key. The error, if any, is kept.
    pub fn set_enabled(&mut self, on: bool) {
        self.settings.hotkey_enabled = on;
        if on {
            self.register_saved();
        } else {
            self.hotkey_error = self.unregister_current().err();
        }
    }

    /// Change the hotkey to `text`: release the old key, then register the
    /// new one. On any error the old key is put back where possible, the
    /// saved text stays as it was, and the reason is returned (and kept as
    /// the hotkey error). On success the new text is the saved one.
    pub fn apply_hotkey(&mut self, text: &str) -> Result<(), String> {
        if let Err(e) = normalize_hotkey(text) {
            let message = e.to_string();
            self.hotkey_error = Some(message.clone());
            return Err(message);
        }
        if !self.settings.hotkey_enabled {
            // Nothing is registered while off; the text is only kept.
            self.settings.hotkey = text.trim().to_owned();
            self.hotkey_error = None;
            return Ok(());
        }
        let previous = match self.unregister_current() {
            Ok(previous) => previous,
            Err(message) => {
                self.hotkey_error = Some(message.clone());
                return Err(message);
            }
        };
        match self.register_text(text) {
            Ok(()) => {
                self.settings.hotkey = text.trim().to_owned();
                self.hotkey_error = None;
                Ok(())
            }
            Err(message) => {
                if let Some(previous) = previous {
                    // Best effort: the user keeps the key they had.
                    let _ = self.register_text(&previous);
                }
                self.hotkey_error = Some(message.clone());
                Err(message)
            }
        }
    }

    /// The checks before a capture: the folder, the permission, the folder
    /// on disk and an unused file name. `has_permission` and `request` are
    /// the CoreGraphics calls; `request` runs at most once per session.
    pub fn prepare_capture(
        &mut self,
        has_permission: impl FnOnce() -> bool,
        request: impl FnOnce(),
        now: Stamp,
    ) -> Prepared {
        let Some(folder) = self.settings.folder.clone() else {
            return Prepared::NeedsFolder;
        };
        if !has_permission() {
            if !self.permission_requested {
                self.permission_requested = true;
                request();
            }
            return Prepared::NoPermission(PERMISSION_MESSAGE.to_owned());
        }
        if let Err(e) = ensure_folder(&folder) {
            return Prepared::Failed(format!(
                "Could not use the screenshot folder {}: {e}",
                folder.display()
            ));
        }
        Prepared::Ready(unique_path(&folder, &now))
    }
}

/// Run `program -x path`, then check the exit status and the PNG header.
/// A file that is not a PNG is removed.
pub fn run_capture(program: &Path, path: &Path) -> Result<(), String> {
    let output = std::process::Command::new(program)
        .arg("-x")
        .arg(path)
        .output()
        .map_err(|e| format!("Could not run {}: {e}", program.display()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr.trim();
        return Err(if stderr.is_empty() {
            format!("screencapture failed ({})", output.status)
        } else {
            format!("screencapture failed ({}): {stderr}", output.status)
        });
    }
    match is_png_file(path) {
        Ok(true) => Ok(()),
        Ok(false) => {
            let _ = std::fs::remove_file(path);
            Err("screencapture wrote a file that is not a PNG".to_owned())
        }
        Err(e) => Err(format!("The screenshot file was not written: {e}")),
    }
}

pub use platform::{capture, local_stamp, new_registrar, preflight, request_access, subscription};

#[cfg(target_os = "macos")]
mod platform {
    use std::path::Path;
    use std::str::FromStr;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use global_hotkey::hotkey::HotKey;
    use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
    use iced::futures::channel::mpsc;
    use iced::Subscription;

    use super::{run_capture, RegisterError, Registrar, ScreenshotMsg};
    use fotella_core::screenshot::Stamp;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGPreflightScreenCaptureAccess() -> bool;
        fn CGRequestScreenCaptureAccess() -> bool;
    }

    /// Whether this process may capture the screen.
    pub fn preflight() -> bool {
        // SAFETY: a CoreGraphics call with no arguments and no side effects.
        unsafe { CGPreflightScreenCaptureAccess() }
    }

    /// Ask the OS for Screen Recording access: shows the system prompt.
    pub fn request_access() {
        // SAFETY: a CoreGraphics call with no arguments; it may show a prompt.
        let _ = unsafe { CGRequestScreenCaptureAccess() };
    }

    /// The system capture tool, full main display, no sound.
    pub fn capture(path: &Path) -> Result<(), String> {
        run_capture(Path::new("/usr/sbin/screencapture"), path)
    }

    /// The local wall-clock time now.
    pub fn local_stamp() -> Stamp {
        // SAFETY: `time` accepts a null pointer; `localtime_r` fills `tm`,
        // which is plain data that zeroed memory validly represents.
        let tm = unsafe {
            let now = libc::time(std::ptr::null_mut());
            let mut tm: libc::tm = std::mem::zeroed();
            libc::localtime_r(&now, &mut tm);
            tm
        };
        Stamp {
            year: tm.tm_year + 1900,
            month: (tm.tm_mon + 1) as u32,
            day: tm.tm_mday as u32,
            hour: tm.tm_hour as u32,
            minute: tm.tm_min as u32,
            second: tm.tm_sec as u32,
        }
    }

    /// Set once the process has made its only `GlobalHotKeyManager`. A second
    /// `new()` fails with a misleading "No such file or directory".
    static MANAGER_MADE: AtomicBool = AtomicBool::new(false);

    struct Carbon {
        manager: GlobalHotKeyManager,
        key: Option<HotKey>,
    }

    impl Registrar for Carbon {
        fn register(&mut self, normalized: &str) -> Result<u32, RegisterError> {
            let key =
                HotKey::from_str(normalized).map_err(|e| RegisterError::Failed(e.to_string()))?;
            match self.manager.register(key) {
                Ok(()) => {
                    self.key = Some(key);
                    Ok(key.id())
                }
                Err(global_hotkey::Error::AlreadyRegistered(_)) => Err(RegisterError::Taken),
                Err(e) => Err(RegisterError::Failed(e.to_string())),
            }
        }

        fn unregister(&mut self, _normalized: &str) -> Result<(), String> {
            match self.key.take() {
                Some(key) => self.manager.unregister(key).map_err(|e| e.to_string()),
                None => Ok(()),
            }
        }
    }

    /// The process's one hotkey manager. Call it on the main thread, from
    /// inside the running event loop; it can succeed once.
    pub fn new_registrar() -> Result<Box<dyn Registrar>, String> {
        if objc2::MainThreadMarker::new().is_none() {
            return Err("it must start on the main thread".to_owned());
        }
        if MANAGER_MADE.swap(true, Ordering::SeqCst) {
            return Err("it was already started in this session".to_owned());
        }
        match GlobalHotKeyManager::new() {
            Ok(manager) => Ok(Box::new(Carbon { manager, key: None })),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Press events from the hotkey service, forwarded from a plain thread:
    /// the iced loop has no other way to wake for them while the window is
    /// idle or in the background. Only a key going down counts.
    fn presses() -> impl iced::futures::Stream<Item = u32> {
        let (tx, rx) = mpsc::unbounded();
        let spawned = std::thread::Builder::new()
            .name("fotella-hotkey".into())
            .spawn(move || {
                let events = GlobalHotKeyEvent::receiver();
                loop {
                    match events.recv_timeout(Duration::from_millis(250)) {
                        Ok(e) if e.state() == HotKeyState::Pressed => {
                            if tx.unbounded_send(e.id()).is_err() {
                                break;
                            }
                        }
                        Ok(_) => {}
                        // Ends at the first quiet moment after the stream drops.
                        Err(_) if tx.is_closed() => break,
                        Err(_) => {}
                    }
                }
            });
        if let Err(error) = spawned {
            eprintln!("screenshot: the hotkey listener did not start: {error}");
        }
        rx
    }

    /// The hotkey press subscription.
    pub fn subscription() -> Subscription<ScreenshotMsg> {
        Subscription::run(presses).map(ScreenshotMsg::HotkeyPressed)
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use std::path::Path;

    use iced::Subscription;

    use super::{Registrar, ScreenshotMsg, MAC_ONLY};
    use fotella_core::screenshot::Stamp;

    pub fn preflight() -> bool {
        false
    }

    pub fn request_access() {}

    pub fn capture(_path: &Path) -> Result<(), String> {
        Err(MAC_ONLY.to_owned())
    }

    /// UTC; never used for a file name, as nothing captures off macOS.
    pub fn local_stamp() -> Stamp {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let day = crate::gallery::CivilDate::from_days((secs / 86_400) as i64);
        let rest = (secs % 86_400) as u32;
        Stamp {
            year: day.year,
            month: day.month,
            day: day.day,
            hour: rest / 3600,
            minute: rest % 3600 / 60,
            second: rest % 60,
        }
    }

    pub fn new_registrar() -> Result<Box<dyn Registrar>, String> {
        Err(MAC_ONLY.to_owned())
    }

    pub fn subscription() -> Subscription<ScreenshotMsg> {
        Subscription::none()
    }
}

#[cfg(test)]
mod tests {

    use iced::keyboard::key::{Code, Physical};
    use iced::keyboard::Modifiers;

    fn cap(code: Code, mods: Modifiers) -> Capture {
        capture_hotkey(&Physical::Code(code), mods)
    }

    #[test]
    fn key_event_becomes_hotkey_text_that_normalizes() {
        let all = Modifiers::LOGO | Modifiers::ALT | Modifiers::SHIFT;
        assert_eq!(
            cap(Code::KeyS, all),
            Capture::Got("Cmd+Option+Shift+S".to_owned())
        );
        assert_eq!(
            cap(Code::Digit5, Modifiers::CTRL | Modifiers::SHIFT),
            Capture::Got("Ctrl+Shift+5".to_owned())
        );
        assert_eq!(
            cap(Code::F9, Modifiers::LOGO),
            Capture::Got("Cmd+F9".to_owned())
        );
        for (code, mods) in [
            (Code::KeyS, all),
            (Code::Digit5, Modifiers::CTRL | Modifiers::SHIFT),
            (Code::F12, Modifiers::ALT),
        ] {
            let Capture::Got(text) = cap(code, mods) else {
                panic!("{code:?} is a hotkey");
            };
            assert!(normalize_hotkey(&text).is_ok(), "{text}");
        }
        assert_eq!(
            normalize_hotkey("Cmd+Option+Shift+S").unwrap(),
            normalize_hotkey(&match cap(Code::KeyS, all) {
                Capture::Got(t) => t,
                other => panic!("{other:?}"),
            })
            .unwrap()
        );
    }

    #[test]
    fn modifiers_alone_wait_and_bad_keys_are_rejected() {
        assert_eq!(cap(Code::ShiftLeft, Modifiers::SHIFT), Capture::Ignore);
        assert_eq!(cap(Code::SuperRight, Modifiers::LOGO), Capture::Ignore);
        assert_eq!(cap(Code::Escape, Modifiers::empty()), Capture::Cancel);
        // Esc with a modifier is a key press, but Esc is not a hotkey key.
        assert!(matches!(
            cap(Code::Escape, Modifiers::LOGO),
            Capture::Rejected(_)
        ));
        assert!(matches!(
            cap(Code::Space, Modifiers::LOGO),
            Capture::Rejected(_)
        ));
        // A letter with no modifier fails the same check as typed text.
        let Capture::Rejected(why) = cap(Code::KeyS, Modifiers::empty()) else {
            panic!("no modifier");
        };
        assert!(why.contains("modifier"), "{why}");
        assert!(matches!(
            capture_hotkey(
                &Physical::Unidentified(iced::keyboard::key::NativeCode::Unidentified),
                Modifiers::LOGO
            ),
            Capture::Rejected(_)
        ));
    }

    #[test]
    fn recording_state_transitions() {
        let mut rec = true;
        let mut draft = "old".to_owned();
        let mut err = None;
        // Waiting: a modifier changes nothing.
        assert!(!settle_capture(
            &mut rec,
            &mut draft,
            &mut err,
            Capture::Ignore
        ));
        assert!(rec);
        // A rejected key keeps recording and says why.
        let rejected = Capture::Rejected("no".to_owned());
        assert!(!settle_capture(&mut rec, &mut draft, &mut err, rejected));
        assert!(rec);
        assert_eq!(err.as_deref(), Some("no"));
        // A hotkey ends recording, sets the draft and clears the error.
        let got = Capture::Got("Cmd+K".to_owned());
        assert!(settle_capture(&mut rec, &mut draft, &mut err, got));
        assert!(!rec);
        assert_eq!(draft, "Cmd+K");
        assert_eq!(err, None);
        // Not recording: keys are not taken.
        let late = Capture::Got("Cmd+J".to_owned());
        assert!(!settle_capture(&mut rec, &mut draft, &mut err, late));
        assert_eq!(draft, "Cmd+K");
        // Cancel stops with the draft unchanged.
        rec = true;
        assert!(!settle_capture(
            &mut rec,
            &mut draft,
            &mut err,
            Capture::Cancel
        ));
        assert!(!rec);
        assert_eq!(draft, "Cmd+K");
    }
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// Records every call; a key in `taken` is refused as already registered.
    #[derive(Default)]
    struct Log {
        calls: Vec<String>,
        taken: Vec<String>,
    }

    struct Fake(Rc<RefCell<Log>>);

    impl Registrar for Fake {
        fn register(&mut self, normalized: &str) -> Result<u32, RegisterError> {
            let mut log = self.0.borrow_mut();
            log.calls.push(format!("register {normalized}"));
            if log.taken.iter().any(|t| t == normalized) {
                Err(RegisterError::Taken)
            } else {
                Ok(normalized.len() as u32)
            }
        }

        fn unregister(&mut self, normalized: &str) -> Result<(), String> {
            self.0
                .borrow_mut()
                .calls
                .push(format!("unregister {normalized}"));
            Ok(())
        }
    }

    fn booted(enabled: bool) -> (ScreenshotState, Rc<RefCell<Log>>) {
        let log = Rc::new(RefCell::new(Log::default()));
        let mut state = ScreenshotState::live(
            ScreenshotSettings {
                hotkey_enabled: enabled,
                ..ScreenshotSettings::default()
            },
            None,
        );
        state.boot(Ok(Box::new(Fake(log.clone()))));
        (state, log)
    }

    fn stamp() -> Stamp {
        Stamp {
            year: 2026,
            month: 11,
            day: 11,
            hour: 9,
            minute: 15,
            second: 2,
        }
    }

    #[test]
    fn boot_registers_the_saved_key_only_when_enabled() {
        let (state, log) = booted(true);
        assert_eq!(log.borrow().calls, ["register super+alt+shift+KeyS"]);
        assert!(state.hotkey_error.is_none());
        assert!(state.is_hotkey("super+alt+shift+KeyS".len() as u32));

        let (state, log) = booted(false);
        assert!(log.borrow().calls.is_empty());
        assert!(state.menu_shortcut().is_none());
    }

    #[test]
    fn a_changed_key_releases_the_old_one_first() {
        let (mut state, log) = booted(true);
        state.apply_hotkey("Ctrl+Shift+9").unwrap();
        assert_eq!(
            log.borrow().calls[1..],
            [
                "unregister super+alt+shift+KeyS",
                "register control+shift+Digit9"
            ]
        );
        assert_eq!(state.settings.hotkey, "Ctrl+Shift+9");
        assert_eq!(
            state.menu_shortcut().as_deref(),
            Some(if cfg!(target_os = "macos") {
                "\u{2303}\u{21e7}9"
            } else {
                "Ctrl+Shift+9"
            })
        );
    }

    #[test]
    fn a_taken_key_is_an_error_and_the_old_key_comes_back() {
        let (mut state, log) = booted(true);
        log.borrow_mut().taken.push("control+shift+Digit9".into());
        let err = state.apply_hotkey("Ctrl+Shift+9").unwrap_err();
        assert!(err.contains("already used"), "{err}");
        assert_eq!(state.hotkey_error.as_deref(), Some(err.as_str()));
        assert_eq!(state.settings.hotkey, "Cmd+Option+Shift+S");
        assert_eq!(
            log.borrow().calls.last().unwrap(),
            "register super+alt+shift+KeyS"
        );
    }

    /// Refuses every key with an OS-style failure, not a conflict.
    struct Refuses;

    impl Registrar for Refuses {
        fn register(&mut self, _: &str) -> Result<u32, RegisterError> {
            Err(RegisterError::Failed("the OS refused".to_owned()))
        }
        fn unregister(&mut self, _: &str) -> Result<(), String> {
            Ok(())
        }
    }

    #[test]
    fn a_saved_key_that_is_taken_at_start_is_reported_as_a_conflict() {
        let log = Rc::new(RefCell::new(Log::default()));
        log.borrow_mut().taken.push("super+alt+shift+KeyS".into());
        let mut state = ScreenshotState::live(ScreenshotSettings::default(), None);
        state.boot(Ok(Box::new(Fake(log))));
        let err = state.hotkey_error.clone().unwrap();
        assert_eq!(
            err,
            "Cmd+Option+Shift+S is already used by another program or another copy of Fotella. Choose a different hotkey."
        );
        assert!(!state.is_hotkey("super+alt+shift+KeyS".len() as u32));
        // The settings panel line carries the same text, flagged as a problem.
        assert_eq!(
            state.hotkey_status(),
            (format!("Hotkey problem: {err}"), true)
        );
    }

    #[test]
    fn turning_the_hotkey_on_over_a_taken_key_keeps_the_conflict_message() {
        let (mut state, log) = booted(false);
        log.borrow_mut().taken.push("super+alt+shift+KeyS".into());
        state.set_enabled(true);
        let err = state.hotkey_error.clone().unwrap();
        assert!(err.contains("already used"), "{err}");
        assert!(state.settings.hotkey_enabled, "the switch stays on");
        // Off clears the error: nothing is registered, so nothing conflicts.
        state.set_enabled(false);
        assert!(state.hotkey_error.is_none());
        assert_eq!(
            state.hotkey_status(),
            ("The hotkey is off.".to_owned(), false)
        );
    }

    #[test]
    fn an_os_refusal_shows_the_reason_and_is_not_called_a_conflict() {
        let mut state = ScreenshotState::live(ScreenshotSettings::default(), None);
        state.boot(Ok(Box::new(Refuses)));
        let err = state.hotkey_error.clone().unwrap();
        assert_eq!(
            err,
            "Cmd+Option+Shift+S could not be registered: the OS refused"
        );
        assert!(!err.contains("already used"));
        let err = state.apply_hotkey("Cmd+K").unwrap_err();
        assert_eq!(err, "Cmd+K could not be registered: the OS refused");
        assert_eq!(
            state.settings.hotkey, "Cmd+Option+Shift+S",
            "saved text kept"
        );
    }

    #[test]
    fn a_healthy_registration_reads_as_registered() {
        let (state, _) = booted(true);
        let (line, bad) = state.hotkey_status();
        assert!(!bad);
        let expected = format!("{} is registered.", display_hotkey("Cmd+Option+Shift+S"));
        assert!(
            line.starts_with(&expected),
            "{line}"
        );
    }

    #[test]
    fn bad_text_is_an_error_and_touches_nothing() {
        let (mut state, log) = booted(true);
        let before = log.borrow().calls.len();
        let err = state.apply_hotkey("S").unwrap_err();
        assert!(err.contains("modifier"), "{err}");
        assert_eq!(log.borrow().calls.len(), before);
        assert_eq!(state.hotkey_error, Some(err));
    }

    #[test]
    fn disabling_releases_the_key_and_enabling_registers_it() {
        let (mut state, log) = booted(true);
        state.set_enabled(false);
        assert_eq!(
            log.borrow().calls.last().unwrap(),
            "unregister super+alt+shift+KeyS"
        );
        assert!(state.menu_shortcut().is_none());
        assert!(!state.is_hotkey("super+alt+shift+KeyS".len() as u32));
        state.set_enabled(true);
        assert_eq!(
            log.borrow().calls.last().unwrap(),
            "register super+alt+shift+KeyS"
        );
        assert!(state.hotkey_error.is_none());
    }

    #[test]
    fn a_failed_service_start_is_kept_as_the_error() {
        let mut state = ScreenshotState::live(ScreenshotSettings::default(), None);
        state.boot(Err("it was already started in this session".into()));
        let err = state.hotkey_error.clone().unwrap();
        assert!(err.contains("did not start"), "{err}");
        assert!(state.apply_hotkey("Cmd+K").is_err());
    }

    #[test]
    fn prepare_needs_a_folder_then_permission_then_a_free_name() {
        let dir = std::env::temp_dir().join(format!("fotella-shot-ui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut state = ScreenshotState::live(ScreenshotSettings::default(), None);
        assert_eq!(
            state.prepare_capture(|| true, || {}, stamp()),
            Prepared::NeedsFolder
        );

        state.settings.folder = Some(dir.join("shots"));
        let mut asked = 0;
        for _ in 0..2 {
            let got = state.prepare_capture(|| false, || asked += 1, stamp());
            assert_eq!(got, Prepared::NoPermission(PERMISSION_MESSAGE.to_owned()));
        }
        assert_eq!(asked, 1, "the request is made once per session");
        assert!(!dir.exists(), "nothing is created without permission");

        let got = state.prepare_capture(|| true, || {}, stamp());
        let Prepared::Ready(path) = got else {
            panic!("{got:?}")
        };
        assert_eq!(path, dir.join("shots/Screenshot-2026-11-11-091502.png"));
        std::fs::write(&path, b"x").unwrap();
        let Prepared::Ready(next) = state.prepare_capture(|| true, || {}, stamp()) else {
            panic!()
        };
        assert_eq!(next, dir.join("shots/Screenshot-2026-11-11-091502-1.png"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn capture_checks_the_exit_status_and_the_png_header() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("fotella-shot-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = |name: &str, body: &str| {
            let p = dir.join(name);
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        let out = dir.join("out.png");

        let good = script("good", r#"printf '\211PNG\r\n\032\n' > "$2""#);
        assert_eq!(run_capture(&good, &out), Ok(()));

        let fail = script("fail", "echo no display >&2; exit 3");
        let err = run_capture(&fail, &dir.join("x.png")).unwrap_err();
        assert!(err.contains("no display"), "{err}");

        let junk = script("junk", r#"echo hello > "$2""#);
        let bad = dir.join("bad.png");
        let err = run_capture(&junk, &bad).unwrap_err();
        assert!(err.contains("not a PNG"), "{err}");
        assert!(!bad.exists());

        let none = script("none", "exit 0");
        assert!(run_capture(&none, &dir.join("never.png")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_default_hotkey_parses_in_the_hotkey_crate() {
        use std::str::FromStr;
        let text = normalize_hotkey(fotella_core::screenshot::DEFAULT_HOTKEY).unwrap();
        assert!(
            global_hotkey::hotkey::HotKey::from_str(&text).is_ok(),
            "{text}"
        );
    }
}
