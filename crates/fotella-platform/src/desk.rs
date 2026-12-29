//! OS desktop shell integration (Trash / Recycle Bin, Reveal, Open).

#[cfg(target_os = "macos")]
pub mod macos {
    use std::ffi::{CStr, CString};
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};

    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject, Bool};

    /// SAFETY: `s` is null or a live NSString.
    unsafe fn text(s: *mut AnyObject) -> Option<String> {
        let s = s.as_ref()?;
        let c: *const std::ffi::c_char = msg_send![s, UTF8String];
        (!c.is_null()).then(|| CStr::from_ptr(c).to_string_lossy().into_owned())
    }

    /// Move `path` to the user's macOS Trash via `NSFileManager`.
    pub fn trash(path: &Path) -> Result<PathBuf, String> {
        let c = CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        let string = AnyClass::get(c"NSString").ok_or("NSString class not found")?;
        let url = AnyClass::get(c"NSURL").ok_or("NSURL class not found")?;
        let manager = AnyClass::get(c"NSFileManager").ok_or("NSFileManager class not found")?;
        // SAFETY: documented Foundation calls with null-checked outputs.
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

#[cfg(windows)]
pub mod windows {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use windows_sys::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows_sys::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    use windows_sys::Win32::UI::Shell::{
        ILCreateFromPathW, ILFree, SHFileOperationW, SHOpenFolderAndSelectItems, ShellExecuteW,
        FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE, SHFILEOPSTRUCTW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn double_nul_wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain([0, 0]).collect()
    }

    /// Move `dup` to the Windows Recycle Bin silently. Returns the `SHFileOperationW` status code.
    pub fn send_to_recycle_bin(dup: &Path) -> i32 {
        let from_zz = double_nul_wide(dup.as_os_str());
        let mut op = SHFILEOPSTRUCTW {
            hwnd: std::ptr::null_mut(),
            wFunc: FO_DELETE as u32,
            pFrom: from_zz.as_ptr(),
            pTo: std::ptr::null(),
            fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT) as u16,
            fAnyOperationsAborted: 0,
            hNameMappings: std::ptr::null_mut(),
            lpszProgressTitle: std::ptr::null(),
        };
        // SAFETY: `from_zz` is double-NUL terminated and outlives `SHFileOperationW`.
        unsafe { SHFileOperationW(&mut op) }
    }

    /// Reveal and select `shell_path` (already normalized without verbatim prefix) in Explorer.
    pub fn shell_select(shell_path: &str) -> Result<(), String> {
        let file = wide(shell_path.as_ref());
        // SAFETY: `file` is NUL-terminated UTF-16; PIDL freed once; CoUninitialize paired.
        unsafe {
            let hr = CoInitializeEx(
                std::ptr::null(),
                (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
            );
            if hr < 0 && hr != RPC_E_CHANGED_MODE {
                return Err(format!("CoInitializeEx HRESULT 0x{:08X}", hr as u32));
            }
            let pidl = ILCreateFromPathW(file.as_ptr());
            let result = if pidl.is_null() {
                Err("ILCreateFromPathW returned null".to_owned())
            } else {
                let hr = SHOpenFolderAndSelectItems(pidl, 0, std::ptr::null(), 0);
                ILFree(pidl);
                if hr < 0 {
                    Err(format!("HRESULT 0x{:08X}", hr as u32))
                } else {
                    Ok(())
                }
            };
            if hr >= 0 {
                CoUninitialize();
            }
            result
        }
    }

    /// Open `path` with the default Windows shell verb.
    pub fn shell_open(path: &Path) -> Result<(), String> {
        let verb = wide("open".as_ref());
        let file = wide(path.as_os_str());
        // SAFETY: both buffers are NUL-terminated UTF-16 and live across the call.
        let code = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        } as isize;
        if code > 32 {
            Ok(())
        } else {
            Err(format!(
                "the shell could not open {} (code {code})",
                path.display()
            ))
        }
    }
}
