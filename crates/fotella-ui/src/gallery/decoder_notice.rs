//! Plain notices for a missing operating-system decoder: a HEIC photo whose
//! HEIF codec is not installed, or a video whose HEVC decoder is missing.
//! The decode error arrives as text; [`classify`] maps it to a kind, and the
//! gallery shows each kind's [`message`] once per session as a banner.

/// Which decoder is missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DecoderKind {
    /// HEIC / HEIF photos (`ImageError::HeifDecoderUnavailable`).
    Heif,
    /// HEVC video poster frames (`PosterError::DecoderMissing`).
    Hevc,
}

/// The `Display` prefix of `ImageError::HeifDecoderUnavailable`.
const HEIF_MARK: &str = "HEIC/HEIF cannot be decoded here";
/// The `Display` prefix of `PosterError::DecoderMissing`.
const HEVC_MARK: &str = "no decoder for this video";

/// The missing decoder a decode error names, if any.
pub(super) fn classify(error: &str) -> Option<DecoderKind> {
    if error.contains(HEIF_MARK) {
        Some(DecoderKind::Heif)
    } else if error.contains(HEVC_MARK) {
        Some(DecoderKind::Hevc)
    } else {
        None
    }
}

/// The sentence the user sees for `kind`.
pub(super) fn message(kind: DecoderKind) -> &'static str {
    if cfg!(target_os = "windows") {
        match kind {
            DecoderKind::Heif => {
                "Some HEIC photos cannot be shown. Install 'HEIF Image Extensions' and \
                 'HEVC Video Extensions' from the Microsoft Store, then restart Fotella."
            }
            DecoderKind::Hevc => {
                "Some videos cannot show a preview. Install 'HEVC Video Extensions' from \
                 the Microsoft Store, then restart Fotella."
            }
        }
    } else {
        match kind {
            DecoderKind::Heif => "Some HEIC photos cannot be shown on this system.",
            DecoderKind::Hevc => "Some videos cannot show a preview on this system.",
        }
    }
}

/// Record `kind` from `error` in `seen` once. Returns true when it is new.
pub(super) fn note(seen: &mut Vec<DecoderKind>, error: &str) -> bool {
    match classify(error) {
        Some(kind) if !seen.contains(&kind) => {
            seen.push(kind);
            true
        }
        _ => false,
    }
}

/// The text a single-photo view shows for `error`: the plain notice when a
/// decoder is missing, otherwise the error as it is.
pub(super) fn shown_error(error: &str) -> String {
    classify(error).map_or_else(|| error.to_owned(), |k| message(k).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn heif_error_maps_to_the_heif_notice() {
        let e = fotella_image::ImageError::HeifDecoderUnavailable {
            path: PathBuf::from("/p/IMG_1.HEIC"),
            hint: "Install 'HEIF Image Extensions'".into(),
        }
        .to_string();
        assert_eq!(classify(&e), Some(DecoderKind::Heif));
        assert_eq!(
            shown_error(&format!("Cannot show IMG_1.HEIC: {e}")),
            message(DecoderKind::Heif)
        );
    }

    #[test]
    fn hevc_error_maps_to_the_hevc_notice() {
        let e = fotella_video::PosterError::DecoderMissing {
            detail: "0xC00D5212".into(),
            hint: fotella_video::HEVC_HINT,
        }
        .to_string();
        assert_eq!(classify(&e), Some(DecoderKind::Hevc));
    }

    #[test]
    fn other_errors_are_left_alone_and_each_kind_is_noted_once() {
        assert_eq!(classify("truncated JPEG"), None);
        assert_eq!(shown_error("truncated JPEG"), "truncated JPEG");
        let mut seen = Vec::new();
        assert!(note(&mut seen, "x: HEIC/HEIF cannot be decoded here: y"));
        assert!(!note(&mut seen, "z: HEIC/HEIF cannot be decoded here: y"));
        assert!(!note(&mut seen, "truncated JPEG"));
        assert!(note(&mut seen, "no decoder for this video (e). h"));
        assert_eq!(seen, vec![DecoderKind::Heif, DecoderKind::Hevc]);
    }

    #[test]
    fn windows_notice_names_the_store_extensions() {
        if cfg!(target_os = "windows") {
            assert!(message(DecoderKind::Heif).contains("HEIF Image Extensions"));
            assert!(message(DecoderKind::Heif).contains("Microsoft Store"));
            assert!(message(DecoderKind::Hevc).contains("HEVC Video Extensions"));
        }
    }
}
