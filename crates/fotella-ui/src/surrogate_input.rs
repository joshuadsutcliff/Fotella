//! Non-BMP text typed through `VK_PACKET`, which winit 0.30 drops on Windows.
//!
//! Remote-desktop clients, the emoji picker and `SendInput` with
//! `KEYEVENTF_UNICODE` type a character outside the Basic Multilingual Plane as
//! two key events, one per UTF-16 unit, each with its own `WM_CHAR`. winit
//! builds one key event per key press, so each half reaches it alone, the
//! lone surrogate is not valid text, and the character is lost. winit's
//! `WM_CHAR` handler does accept a code point above `0xFFFF` in `wParam`
//! (it encodes it as UTF-16 itself), so the Windows glue below pairs the
//! halves and hands winit the combined code point on the low half's `WM_CHAR`.
//!
//! [`SurrogatePairer`] is the pairing rule and is platform neutral so it is
//! tested everywhere. The Windows window subclass that feeds it is
//! `cfg(windows)`.

/// The `VK_PACKET` virtual key: the key `KEYEVENTF_UNICODE` input arrives as.
pub const VK_PACKET: usize = 0xE7;

/// One input the pairing rule sees, in message order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// A `WM_CHAR` with this `wParam`.
    Char(usize),
    /// A key down or key up of this virtual key.
    Key(usize),
    /// Anything that breaks a pair: focus loss.
    Reset,
}

/// Pairs a high surrogate with the low surrogate that follows it.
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
    /// Feed one input. For a `WM_CHAR`, returns the `wParam` to forward: the
    /// combined code point when this is the low half of a pair whose high half
    /// came just before, otherwise the value unchanged. Nothing is ever
    /// swallowed, so a lone half behaves exactly as it did before this module.
    /// Other inputs return `None`.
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
            // The two halves of one pair are both VK_PACKET keys, so only a
            // different key between them means the high half was a lone one.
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

/// Install the pairing on the window winit owns, so non-BMP text typed as
/// surrogate halves reaches the text fields. A no-op off Windows.
pub fn install(window: &dyn iced::window::Window) {
    #[cfg(windows)]
    win::install(window);
    #[cfg(not(windows))]
    let _ = window;
}

#[cfg(windows)]
mod win {
    use super::{Input, SurrogatePairer};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::cell::RefCell;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        WM_CHAR, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WM_NCDESTROY, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };

    /// An arbitrary identifier for this subclass on the window.
    const SUBCLASS_ID: usize = 0x466F_5465; // "FoTe"

    thread_local! {
        // Window messages for one window arrive on that window's thread.
        static PAIRER: RefCell<SurrogatePairer> = RefCell::new(SurrogatePairer::default());
    }

    pub(super) fn install(window: &dyn iced::window::Window) {
        let Ok(handle) = window.window_handle() else {
            return;
        };
        let RawWindowHandle::Win32(h) = handle.as_raw() else {
            return;
        };
        let hwnd = h.hwnd.get() as HWND;
        // SAFETY: `hwnd` is the live top-level window iced owns and this runs
        // on its thread (iced runs `window::run` closures on the event loop's
        // thread), which SetWindowSubclass requires. `subclass_proc` matches
        // SUBCLASSPROC and keeps no reference to the handle. Installing the
        // same proc and id again only replaces the subclass's reference data.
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
            // SAFETY: removes this proc from the window being destroyed.
            unsafe {
                RemoveWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID);
            }
        }
        // SAFETY: passes the message on down the subclass chain, as the
        // SUBCLASSPROC contract requires, with the same window and lParam.
        unsafe { DefSubclassProc(hwnd, msg, forward, lparam) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HI: usize = 0xD83D;
    const LO: usize = 0xDE00;

    fn run(inputs: &[Input]) -> Vec<Option<usize>> {
        let mut p = SurrogatePairer::default();
        inputs.iter().map(|i| p.feed(*i)).collect()
    }

    #[test]
    fn grinning_face_pairs_across_the_key_events_winit_splits_it_into() {
        // SendInput KEYEVENTF_UNICODE: down+char+up for each half.
        let out = run(&[
            Input::Key(VK_PACKET),
            Input::Char(HI),
            Input::Key(VK_PACKET),
            Input::Key(VK_PACKET),
            Input::Char(LO),
            Input::Key(VK_PACKET),
        ]);
        assert_eq!(out[1], Some(HI), "the high half passes through untouched");
        assert_eq!(out[4], Some(0x1F600), "the low half carries the code point");
        let ch = char::from_u32(out[4].unwrap() as u32).unwrap();
        assert_eq!(ch.to_string().encode_utf16().count(), 2);
        assert_eq!(ch, '\u{1F600}');
    }

    #[test]
    fn matches_the_standard_utf16_decode_for_the_range_edges() {
        for scalar in [0x1_0000u32, 0x1F600, 0x2_0000, 0x10_FFFF] {
            let ch = char::from_u32(scalar).unwrap();
            let mut units = [0u16; 2];
            let units = ch.encode_utf16(&mut units);
            let out = run(&[
                Input::Char(units[0] as usize),
                Input::Char(units[1] as usize),
            ]);
            assert_eq!(out[1], Some(scalar as usize), "U+{scalar:X}");
        }
    }

    #[test]
    fn bmp_text_is_untouched() {
        let out = run(&[Input::Char(0x00E9), Input::Char(0x6771), Input::Char(0x20)]);
        assert_eq!(out, vec![Some(0xE9), Some(0x6771), Some(0x20)]);
    }

    #[test]
    fn a_lone_low_half_passes_through() {
        assert_eq!(run(&[Input::Char(LO)]), vec![Some(LO)]);
    }

    #[test]
    fn a_lone_high_half_does_not_pair_with_a_later_low_half() {
        // High, then an ordinary key, then a low half: not a pair.
        let out = run(&[Input::Char(HI), Input::Key(0x41), Input::Char(LO)]);
        assert_eq!(out[2], Some(LO));
        // High, then a BMP character, then a low half: not a pair.
        let out = run(&[Input::Char(HI), Input::Char(0x61), Input::Char(LO)]);
        assert_eq!(out[2], Some(LO));
        // High, focus loss, then a low half: not a pair.
        let out = run(&[Input::Char(HI), Input::Reset, Input::Char(LO)]);
        assert_eq!(out[2], Some(LO));
    }

    #[test]
    fn two_high_halves_pair_the_second_with_the_following_low_half() {
        let out = run(&[Input::Char(0xD800), Input::Char(HI), Input::Char(LO)]);
        assert_eq!(out[2], Some(0x1F600));
    }

    #[test]
    fn a_pair_is_consumed_once() {
        let out = run(&[Input::Char(HI), Input::Char(LO), Input::Char(LO)]);
        assert_eq!(out[1], Some(0x1F600));
        assert_eq!(out[2], Some(LO));
    }
}
