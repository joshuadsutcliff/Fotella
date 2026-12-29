//! OS accessibility preference probes (Reduce Motion and Reduce Transparency).

#[cfg(target_os = "macos")]
#[link(name = "AppKit", kind = "framework")]
extern "C" {}

/// Whether the OS asks applications to reduce motion.
pub fn os_prefers_reduced_motion() -> bool {
    #[cfg(target_os = "macos")]
    {
        use objc2::msg_send;
        use objc2::runtime::{AnyClass, AnyObject};
        let Some(class) = AnyClass::get(c"NSWorkspace") else {
            return false;
        };
        // SAFETY: both selectors are documented NSWorkspace APIs; sharedWorkspace
        // is an unowned singleton and the getter returns a BOOL.
        unsafe {
            let workspace: *mut AnyObject = msg_send![class, sharedWorkspace];
            if workspace.is_null() {
                return false;
            }
            msg_send![workspace, accessibilityDisplayShouldReduceMotion]
        }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION,
        };
        let mut enabled: i32 = 1;
        // SAFETY: `enabled` is a valid out-parameter for SPI_GETCLIENTAREAANIMATION.
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                (&mut enabled as *mut i32).cast(),
                0,
            )
        };
        ok != 0 && enabled == 0
    }
    #[cfg(target_os = "linux")]
    {
        linux::prefers_reduced_motion()
    }
    #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
    {
        false
    }
}

/// Whether the OS asks applications to reduce transparency.
pub fn os_prefers_reduced_transparency() -> bool {
    #[cfg(target_os = "macos")]
    {
        use objc2::msg_send;
        use objc2::runtime::{AnyClass, AnyObject};
        let Some(class) = AnyClass::get(c"NSWorkspace") else {
            return false;
        };
        // SAFETY: both selectors are documented NSWorkspace APIs; sharedWorkspace
        // is an unowned singleton and the getter returns a BOOL.
        unsafe {
            let workspace: *mut AnyObject = msg_send![class, sharedWorkspace];
            if workspace.is_null() {
                return false;
            }
            msg_send![workspace, accessibilityDisplayShouldReduceTransparency]
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::path::Path;
    use std::process::Command;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    const CACHE_TTL: Duration = Duration::from_secs(30);

    pub(super) fn prefers_reduced_motion() -> bool {
        static CACHE: OnceLock<Mutex<Option<(Instant, bool)>>> = OnceLock::new();
        let lock = CACHE.get_or_init(|| Mutex::new(None));
        if let Ok(guard) = lock.lock() {
            if let Some((at, val)) = *guard {
                if at.elapsed() < CACHE_TTL {
                    return val;
                }
            }
        }
        // Check local GTK settings file first (non-blocking), falling back to XDG portal.
        let val = probe_gtk_settings().or_else(probe_portal).unwrap_or(false);
        if let Ok(mut guard) = lock.lock() {
            *guard = Some((Instant::now(), val));
        }
        val
    }

    fn probe_portal() -> Option<bool> {
        let gdbus = [Path::new("/usr/bin/gdbus"), Path::new("/bin/gdbus")]
            .into_iter()
            .find(|p| p.is_file())?;
        let out = Command::new(gdbus)
            .args([
                "call",
                "--session",
                "--dest",
                "org.freedesktop.portal.Desktop",
                "--object-path",
                "/org/freedesktop/portal/desktop",
                "--method",
                "org.freedesktop.portal.Settings.Read",
                "org.gnome.desktop.interface",
                "enable-animations",
            ])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&out.stdout);
        if text.contains("false") {
            Some(true)
        } else if text.contains("true") {
            Some(false)
        } else {
            None
        }
    }

    fn probe_gtk_settings() -> Option<bool> {
        let home = std::env::var_os("HOME")?;
        for rel in [
            ".config/gtk-4.0/settings.ini",
            ".config/gtk-3.0/settings.ini",
        ] {
            let path = Path::new(&home).join(rel);
            let Ok(text) = std::fs::read_to_string(path) else {
                continue;
            };
            for line in text.lines() {
                let trimmed = line.trim();
                if let Some(rest) = trimmed.strip_prefix("gtk-enable-animations") {
                    if let Some((_, val)) = rest.split_once('=') {
                        let v = val.trim();
                        if v.eq_ignore_ascii_case("false") || v == "0" {
                            return Some(true);
                        }
                        if v.eq_ignore_ascii_case("true") || v == "1" {
                            return Some(false);
                        }
                    }
                }
            }
        }
        None
    }
}
