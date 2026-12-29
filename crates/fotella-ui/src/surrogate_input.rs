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

pub use fotella_platform::surrogate_input::{Input, SurrogatePairer, VK_PACKET};

/// Install the pairing on the window winit owns, so non-BMP text typed as
/// surrogate halves reaches the text fields. A no-op off Windows.
pub fn install(window: &dyn iced::window::Window) {
    if let Ok(handle) = window.window_handle() {
        fotella_platform::surrogate_input::install(handle.as_raw());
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
