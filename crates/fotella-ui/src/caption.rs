//! What the grid writes under a thumbnail (Picasa View > Thumbnail Caption).
//!
//! [`caption_text`] is the pure choice of text per [`CaptionMode`];
//! [`ellipsize`] cuts a line to a width with an ellipsis, measuring with
//! whatever the caller measures text with.

use fotella_core::CaptionMode;

/// The facts of one photo that a caption can show.
#[derive(Debug, Clone, Copy)]
pub struct CaptionPhoto<'a> {
    /// The file name the library lists the photo under.
    pub name: &'a str,
    /// The photo's stored caption; empty when it has none.
    pub caption: &'a str,
    /// Pixel size, when it is known.
    pub dimensions: Option<(u32, u32)>,
    /// The photo's keywords.
    pub tags: &'a [String],
}

/// The text `mode` shows for `photo`: nothing, the file name, the caption,
/// "1024 x 768", or the keywords joined with ", ". Unknown data is empty.
pub fn caption_text(photo: &CaptionPhoto<'_>, mode: CaptionMode) -> String {
    match mode {
        CaptionMode::None => String::new(),
        CaptionMode::Filename => photo.name.to_owned(),
        CaptionMode::Caption => photo.caption.to_owned(),
        CaptionMode::Resolution => photo
            .dimensions
            .map(|(w, h)| format!("{w} x {h}"))
            .unwrap_or_default(),
        CaptionMode::Tags => photo.tags.join(", "),
    }
}

/// The longest prefix of `text` that, followed by an ellipsis, fits in
/// `max_width` by `measure`; `text` itself when it fits whole. When not even
/// the ellipsis fits, just the ellipsis.
pub fn ellipsize(text: &str, max_width: f32, measure: impl Fn(&str) -> f32) -> String {
    if measure(text) <= max_width {
        return text.to_owned();
    }
    let cuts: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    let with = |n: usize| format!("{}\u{2026}", text[..cuts[n]].trim_end());
    // Widest prefix (in chars) that fits; width grows with the prefix.
    let (mut lo, mut hi) = (0, cuts.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if measure(&with(mid)) <= max_width {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    with(lo)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags() -> Vec<String> {
        vec!["sea".into(), "sun".into()]
    }

    #[test]
    fn each_mode_gives_its_text() {
        let tags = tags();
        let p = CaptionPhoto {
            name: "a.jpg",
            caption: "Beach",
            dimensions: Some((1024, 768)),
            tags: &tags,
        };
        let got: Vec<String> = CaptionMode::ALL
            .iter()
            .map(|&m| caption_text(&p, m))
            .collect();
        assert_eq!(got, ["", "a.jpg", "Beach", "1024 x 768", "sea, sun"]);
    }

    #[test]
    fn missing_data_shows_nothing() {
        let p = CaptionPhoto {
            name: "a.jpg",
            caption: "",
            dimensions: None,
            tags: &[],
        };
        for m in [
            CaptionMode::Caption,
            CaptionMode::Resolution,
            CaptionMode::Tags,
        ] {
            assert_eq!(caption_text(&p, m), "", "{m:?}");
        }
    }

    /// A char-count rule: every char is 6 wide, so 60 fits ten chars.
    #[test]
    fn long_text_is_cut_with_an_ellipsis_to_the_width() {
        let m = |s: &str| s.chars().count() as f32 * 6.0;
        assert_eq!(ellipsize("short.jpg", 60.0, m), "short.jpg");
        let cut = ellipsize("a-very-long-name.jpg", 60.0, m);
        assert_eq!(cut, "a-very-lo\u{2026}");
        assert!(m(&cut) <= 60.0);
        assert_eq!(ellipsize("abcdef", 6.0, m), "\u{2026}");
        assert_eq!(ellipsize("abcdef", 0.0, m), "\u{2026}");
        // Multi-byte chars are cut on a char boundary.
        assert_eq!(
            ellipsize("\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}", 18.0, m),
            "\u{e9}\u{e9}\u{2026}"
        );
    }
}
