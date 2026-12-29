//! Windows UTF-16 `VK_PACKET` surrogate-pair window subclassing.

use raw_window_handle::RawWindowHandle;

/// The `VK_PACKET` virtual key used by `KEYEVENTF_UNICODE`.
pub const VK_PACKET: usize = 0xE7;

/// One input seen by [`SurrogatePairer`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Char(usize),
    Key(usize),
    Reset,
}

/// Pairs a high UTF-16 surrogate with the low surrogate that follows it.
#[derive(Debug, Default)]
pub struct SurrogatePairer {
    high: Option<u16>,
}

fn is_high(u: usize) -> bool {
    (0xD800..=0xDBFF).contains(&u)
}

fn is_low(u: usize) -> bool {
    (0xDC00..=0xDFFF).contains(&u)
}

impl SurrogatePairer {
    pub fn feed(&mut self, input: Input) -> Option<usize> {
        match input {
            Input::Char(u) if is_high(u) => {
                self.high = Some(u as u16);
                Some(u)
            }
            Input::Char(u) if is_low(u) => match self.high.take() {
                Some(h) => {
                    let scalar = 0x1_0000 + (((h as usize) - 0xD800) << 10) + (u - 0xDC00);
                    Some(scalar)
                }
                None => Some(u),
            },
            Input::Char(u) => {
                self.high = None;
                Some(u)
            }
            Input::Key(vk) => {
                if vk != VK_PACKET {
                    self.high = None;
                }
                None
            }
            Input::Reset => {
                self.high = None;
                None
            }
        }
    }
}

/// Install the Windows `SetWindowSubclass` hook on `handle`. No-op off Windows.
pub fn install(handle: RawWindowHandle) {
    #[cfg(windows)]
    win::install(handle);
    #[cfg(not(windows))]
    let _ = handle;
}

#[cfg(windows)]
mod win {
    use super::{Input, SurrogatePairer};
    use raw_window_handle::RawWindowHandle;
    use std::cell::RefCell;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        WM_CHAR, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WM_NCDESTROY, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };

    const SUBCLASS_ID: usize = 0x466F_5465; // "FoTe"

    thread_local! {
        static PAIRER: RefCell<SurrogatePairer> = RefCell::new(SurrogatePairer::default());
    }

    pub(super) fn install(handle: RawWindowHandle) {
        let RawWindowHandle::Win32(h) = handle else {
            return;
        };
        let hwnd = h.hwnd.get() as HWND;
        // SAFETY: `hwnd` is a live top-level window on its own UI thread.
        unsafe {
            SetWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID, 0);
        }
    }

    unsafe extern "system" fn subclass_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        let input = match msg {
            WM_CHAR => Some(Input::Char(wparam)),
            WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP => Some(Input::Key(wparam)),
            WM_KILLFOCUS => Some(Input::Reset),
            _ => None,
        };
        let mut forward = wparam;
        if let Some(input) = input {
            if let Some(w) = PAIRER.with(|p| p.borrow_mut().feed(input)) {
                forward = w;
            }
        }
        if msg == WM_NCDESTROY {
            // SAFETY: unregisters this subclass as the window destroys.
            unsafe {
                RemoveWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID);
            }
        }
        // SAFETY: forwards message to the next handler in the subclass chain.
        unsafe { DefSubclassProc(hwnd, msg, forward, lparam) }
    }
}
