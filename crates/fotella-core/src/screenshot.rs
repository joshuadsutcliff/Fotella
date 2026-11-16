//! Pure logic for the screenshot feature: file names, folders, PNG checks,
//! hotkey text and the screenshot part of the settings file.
//!
//! This module makes no OS calls except file-system calls on a directory the
//! caller gives. It never reads `HOME` or the clock; the caller passes both in.

use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The hotkey text that a new install uses.
pub const DEFAULT_HOTKEY: &str = "Cmd+Option+Shift+S";

/// The 8 bytes at the start of every PNG file.
pub const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// A local wall-clock time, to the second. The caller fills it from the clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub year: i32,
    /// 1..=12
    pub month: u32,
    /// 1..=31
    pub day: u32,
    /// 0..=23
    pub hour: u32,
    /// 0..=59
    pub minute: u32,
    /// 0..=59 (60 is accepted for a leap second)
    pub second: u32,
}

/// The file name for a stamp and a collision counter.
///
/// Counter 0 gives `Screenshot-2026-11-11-091502.png`; counter 3 gives
/// `Screenshot-2026-11-11-091502-3.png`.
pub fn file_name(stamp: &Stamp, counter: u32) -> String {
    let base = format!(
        "Screenshot-{:04}-{:02}-{:02}-{:02}{:02}{:02}",
        stamp.year, stamp.month, stamp.day, stamp.hour, stamp.minute, stamp.second
    );
    if counter == 0 {
        format!("{base}.png")
    } else {
        format!("{base}-{counter}.png")
    }
}

/// The first path in `dir` that does not exist yet. It does not create the file.
pub fn unique_path(dir: &Path, stamp: &Stamp) -> PathBuf {
    let mut counter = 0u32;
    loop {
        let candidate = dir.join(file_name(stamp, counter));
        // `symlink_metadata` also counts a dangling symlink as taken.
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
        counter += 1;
    }
}

/// `home`/Pictures/Fotella/Screenshots
pub fn default_folder(home: &Path) -> PathBuf {
    home.join("Pictures").join("Fotella").join("Screenshots")
}

/// Create `dir` and its parents if they do not exist.
///
/// Ok if `dir` exists and is a directory. Err if it exists and is not one.
pub fn ensure_folder(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)
}

/// True if `bytes` starts with [`PNG_MAGIC`]. False for shorter input.
pub fn is_png(bytes: &[u8]) -> bool {
    bytes.len() >= PNG_MAGIC.len() && bytes[..PNG_MAGIC.len()] == PNG_MAGIC
}

/// Read the first 8 bytes of the file and apply [`is_png`].
///
/// Ok(false) for a file shorter than 8 bytes. Err if the file cannot be opened.
pub fn is_png_file(path: &Path) -> io::Result<bool> {
    let file = fs::File::open(path)?;
    let mut head = Vec::with_capacity(PNG_MAGIC.len());
    file.take(PNG_MAGIC.len() as u64).read_to_end(&mut head)?;
    Ok(is_png(&head))
}

/// Why a hotkey text did not parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyError {
    Empty,
    NoModifier,
    NoKey,
    TwoKeys,
    /// The name as the user typed it.
    Unknown(String),
    RepeatedModifier(String),
}

impl fmt::Display for HotkeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HotkeyError::Empty => write!(f, "The hotkey is empty."),
            HotkeyError::NoModifier => write!(
                f,
                "The hotkey needs at least one modifier (Cmd, Option, Ctrl or Shift)."
            ),
            HotkeyError::NoKey => write!(f, "The hotkey needs a key, such as S, 5 or F9."),
            HotkeyError::TwoKeys => {
                write!(f, "The hotkey can have only one key besides modifiers.")
            }
            HotkeyError::Unknown(name) => write!(f, "\"{name}\" is not a key or modifier name."),
            HotkeyError::RepeatedModifier(name) => {
                write!(f, "The modifier \"{name}\" appears more than once.")
            }
        }
    }
}

impl std::error::Error for HotkeyError {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Modifier {
    Super,
    Alt,
    Control,
    Shift,
}

fn modifier_of(lower: &str) -> Option<Modifier> {
    match lower {
        "cmd" | "command" | "super" | "meta" => Some(Modifier::Super),
        "option" | "opt" | "alt" => Some(Modifier::Alt),
        "ctrl" | "control" => Some(Modifier::Control),
        "shift" => Some(Modifier::Shift),
        _ => None,
    }
}

fn key_of(lower: &str) -> Option<String> {
    let mut chars = lower.chars();
    let first = chars.next()?;
    if chars.next().is_none() {
        if first.is_ascii_lowercase() {
            return Some(format!("Key{}", first.to_ascii_uppercase()));
        }
        if first.is_ascii_digit() {
            return Some(format!("Digit{first}"));
        }
        return None;
    }
    let digits = lower.strip_prefix('f')?;
    // Canonical digits only, so "f01" is unknown rather than F1.
    match digits.parse::<u32>() {
        Ok(n) if (1..=12).contains(&n) && n.to_string() == digits => Some(format!("F{n}")),
        _ => None,
    }
}

/// Turn user text into the text form that the `global-hotkey` crate parses.
///
/// Case-insensitive; spaces around `+` are allowed. Output order is super,
/// alt, control, shift, then the key: `"Cmd+Option+Shift+S"` gives
/// `Ok("super+alt+shift+KeyS")`.
pub fn normalize_hotkey(text: &str) -> Result<String, HotkeyError> {
    if text.trim().is_empty() {
        return Err(HotkeyError::Empty);
    }
    let mut have = [false; 4];
    let mut key: Option<String> = None;
    let parts: Vec<&str> = text.split('+').collect();
    for (at, part) in parts.iter().enumerate() {
        let name = part.trim();
        if name.is_empty() && at + 1 == parts.len() {
            // A trailing '+', as in "Cmd+": the key has not been typed yet.
            return Err(HotkeyError::NoKey);
        }
        let lower = name.to_ascii_lowercase();
        if let Some(m) = modifier_of(&lower) {
            let slot = m as usize;
            if have[slot] {
                return Err(HotkeyError::RepeatedModifier(name.to_string()));
            }
            have[slot] = true;
        } else if let Some(k) = key_of(&lower) {
            if key.is_some() {
                return Err(HotkeyError::TwoKeys);
            }
            key = Some(k);
        } else {
            return Err(HotkeyError::Unknown(name.to_string()));
        }
    }
    let key = match key {
        Some(k) => k,
        None => return Err(HotkeyError::NoKey),
    };
    if !have.iter().any(|b| *b) {
        return Err(HotkeyError::NoModifier);
    }
    let mut out = String::new();
    for (slot, word) in ["super", "alt", "control", "shift"].iter().enumerate() {
        if have[slot] {
            out.push_str(word);
            out.push('+');
        }
    }
    out.push_str(&key);
    Ok(out)
}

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
    fn default() -> Self {
        Self {
            hotkey_enabled: true,
            hotkey: DEFAULT_HOTKEY.to_string(),
            folder: None,
        }
    }
}

impl ScreenshotSettings {
    /// True when `folder` is None.
    pub fn needs_first_run(&self) -> bool {
        self.folder.is_none()
    }

    /// `folder`, or [`default_folder`] of `home` when `folder` is None.
    pub fn folder_or_default(&self, home: &Path) -> PathBuf {
        match &self.folder {
            Some(f) => f.clone(),
            None => default_folder(home),
        }
    }
}
