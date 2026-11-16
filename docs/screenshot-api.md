# Screenshot API (feat/screenshot-hotkey)

Date: 2026-11-11. Status: contract for the screenshot feature. The implementation and the tests use these exact public names.

Spike record: `/Volumes/Scratch/fotella-wt/logs-feature-screenshot-2026-11-11/spike.md`.

## Feature summary

- A global hotkey takes a screenshot of the full main display. The default hotkey is Cmd+Option+Shift+S. The user can change it or disable it.
- Fotella saves the screenshot as a PNG file in the screenshot folder. The default folder is `~/Pictures/Fotella/Screenshots/`. Fotella creates the folder if it does not exist.
- The file name is `Screenshot-YYYY-MM-DD-HHMMSS.png`. If that name exists, Fotella adds a counter: `Screenshot-YYYY-MM-DD-HHMMSS-1.png`, then `-2`, and so on.
- The menu bar `Tools` menu has the items "Take Screenshot" and "Screenshot Settings...".
- On first run, Fotella asks for the screenshot folder. It shows the default and lets the user choose another folder. The answer goes into the settings file.
- If the hotkey does not register, Fotella shows the error in the UI. It does not fail silently.

## Platform choices (from the spike)

- Hotkey: crate `global-hotkey` 0.10.0 (Carbon `RegisterEventHotKey`, no Accessibility permission). macOS only, under `[target.'cfg(target_os = "macos")'.dependencies]`. Fotella creates exactly one `GlobalHotKeyManager` per process.
- Capture: `/usr/sbin/screencapture -x <path>` through `std::process::Command`. No new crate. Fotella checks the exit status and checks the PNG magic bytes of the written file.
- Permission: Fotella calls `CGPreflightScreenCaptureAccess` before a capture. If it returns false, Fotella calls `CGRequestScreenCaptureAccess` once and shows a visible message with the System Settings path: Privacy & Security > Screen & System Audio Recording.
- Other platforms: the menu items show as disabled with the reason "Screenshots are macOS-only in this version". The pure logic below builds and tests on every platform.

## Pure logic: module `fotella_core::screenshot`

File: `crates/fotella-core/src/screenshot.rs`, exported as `pub mod screenshot` from `crates/fotella-core/src/lib.rs`. This module makes no OS calls except file-system calls on a directory that the caller gives. It never reads `HOME` or the clock.

```rust
/// The hotkey text that a new install uses.
pub const DEFAULT_HOTKEY: &str = "Cmd+Option+Shift+S";

/// The 8 bytes at the start of every PNG file.
pub const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// A local wall-clock time, to the second. The caller fills it from the clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub year: i32,
    pub month: u32,  // 1..=12
    pub day: u32,    // 1..=31
    pub hour: u32,   // 0..=23
    pub minute: u32, // 0..=59
    pub second: u32, // 0..=59 (60 is accepted for a leap second)
}

/// The file name for a stamp and a collision counter.
/// counter 0 -> "Screenshot-2026-11-11-091502.png"
/// counter 3 -> "Screenshot-2026-11-11-091502-3.png"
/// All fields are zero-padded: month, day, hour, minute, second to 2 digits, year to 4 digits.
pub fn file_name(stamp: &Stamp, counter: u32) -> String;

/// The first path in `dir` that does not exist yet:
/// file_name(stamp, 0), then file_name(stamp, 1), file_name(stamp, 2), ...
/// It does not create the file.
pub fn unique_path(dir: &Path, stamp: &Stamp) -> PathBuf;

/// `home`/Pictures/Fotella/Screenshots
pub fn default_folder(home: &Path) -> PathBuf;

/// Create `dir` and its parents if they do not exist (create_dir_all).
/// Ok if `dir` exists and is a directory.
/// Err (io::ErrorKind::AlreadyExists or the OS error) if `dir` exists and is not a directory.
pub fn ensure_folder(dir: &Path) -> io::Result<()>;

/// True if `bytes` starts with PNG_MAGIC. False for shorter input.
pub fn is_png(bytes: &[u8]) -> bool;

/// Read the first 8 bytes of the file and apply `is_png`.
/// Ok(false) for a file shorter than 8 bytes. Err if the file cannot be opened.
pub fn is_png_file(path: &Path) -> io::Result<bool>;

/// Turn user text into the text form that the `global-hotkey` crate parses
/// (`HotKey::from_str`). Case-insensitive. Spaces around '+' are allowed.
/// Modifier names:  Cmd | Command | Super | Meta -> "super"
///                  Option | Opt | Alt          -> "alt"
///                  Ctrl | Control              -> "control"
///                  Shift                       -> "shift"
/// Key names:       A..Z -> "KeyA".."KeyZ", 0..9 -> "Digit0".."Digit9", F1..F12 -> "F1".."F12"
/// Output order: super, alt, control, shift, then the key. Example:
/// "Cmd+Option+Shift+S" -> Ok("super+alt+shift+KeyS")
/// Errors: empty text, no modifier, no key, two keys, an unknown name, a repeated modifier.
pub fn normalize_hotkey(text: &str) -> Result<String, HotkeyError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyError {
    Empty,
    NoModifier,
    NoKey,
    TwoKeys,
    Unknown(String),     // the name as the user typed it
    RepeatedModifier(String),
}
impl std::fmt::Display for HotkeyError { /* one sentence a user can read */ }
impl std::error::Error for HotkeyError {}

/// The screenshot part of the settings file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScreenshotSettings {
    /// False means Fotella registers no hotkey.
    pub hotkey_enabled: bool,
    /// User text, for example "Cmd+Option+Shift+S".
    pub hotkey: String,
    /// None means the user has not answered the first-run question yet.
    pub folder: Option<PathBuf>,
}

impl Default for ScreenshotSettings {
    // hotkey_enabled: true, hotkey: DEFAULT_HOTKEY.to_string(), folder: None
}

impl ScreenshotSettings {
    /// True when `folder` is None.
    pub fn needs_first_run(&self) -> bool;
    /// `folder`, or `default_folder(home)` when `folder` is None.
    pub fn folder_or_default(&self, home: &Path) -> PathBuf;
}
```

## Settings file

`fotella_core::Settings` (in `crates/fotella-core/src/performance.rs`) gets one new field:

```rust
#[serde(default, deserialize_with = "lenient")]
pub screenshot: fotella_core::screenshot::ScreenshotSettings,
```

- A settings file without a `screenshot` key loads with `ScreenshotSettings::default()`. So an existing install sees the first-run question once.
- A damaged `screenshot` value loads as the default and leaves the rest of the file in force.
- `Settings::save` then `Settings::load` gives back the same `screenshot` value.

## UI and platform layer (not under Codex test)

The implementer owns these files and chooses the private names:

- `crates/fotella-ui/src/gallery/shell.rs`: the `Tools` menu items.
- `crates/fotella-ui/src/gallery/settings_panel.rs`: the hotkey text, the enable switch, the folder and a "Choose..." button, and the last hotkey error.
- The first-run folder question: a modal layer. It never blocks a test that builds a `Gallery` with a settings path in a temporary directory.
- A macOS-only module for the hotkey manager and for capture. The hotkey event wakes the iced loop through a subscription, so the hotkey works when the window is idle or not focused.
- A hotkey change unregisters the old hotkey, then registers the new one. Errors show in the UI.

## Tests that Codex writes

Codex creates only these files:

- `crates/fotella-core/tests/screenshot_logic.rs`: `file_name`, `unique_path`, `default_folder`, `ensure_folder`, `is_png`, `is_png_file`, `normalize_hotkey`, `ScreenshotSettings` defaults and methods.
- `crates/fotella-core/tests/screenshot_settings.rs`: the `Settings` round trip and the missing or damaged `screenshot` key.

The tests use only `std` and the crates that `fotella-core` already lists. Each test makes its own directory under `std::env::temp_dir()` with a unique name, and removes it at the end. No test touches `~/Pictures`, the network, or a real screen capture.
