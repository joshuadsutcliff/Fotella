//! Typed errors for the image crate.

use std::path::PathBuf;

/// Result alias used throughout `fotella-image`.
pub type Result<T> = std::result::Result<T, ImageError>;

/// Everything that can go wrong decoding an image.
#[derive(Debug, thiserror::Error)]
pub enum ImageError {
    /// The file could not be read from disk.
    #[error("reading {path}: {source}")]
    Io {
        /// Path we were trying to read.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// The extension is not one this crate can decode today. Carries the
    /// extension so a caller can route it to a placeholder rather than treating
    /// it as corruption.
    #[error("unsupported image extension {ext:?} for {path} (decodable: JPEG, PNG, TIFF)")]
    UnsupportedExtension {
        /// Path of the file.
        path: PathBuf,
        /// The lower-cased extension, or empty if the file had none.
        ext: String,
    },

    /// The bytes were a recognised format but malformed. The design requires a
    /// malformed image never take down the application; this surfaces it as a
    /// recoverable error rather than a panic.
    #[error("decoding {path}: {source}")]
    Decode {
        /// Path of the file.
        path: PathBuf,
        /// Underlying decode error from the `image` crate.
        #[source]
        source: image::ImageError,
    },

    /// The file embedded an ICC profile that Fotella refuses: malformed, or a
    /// colour space or device class it does not convert. The pixels are not
    /// decoded under a guessed profile instead.
    #[error("colour profile of {path}: {source}")]
    Colour {
        /// Path of the file.
        path: PathBuf,
        /// Why the profile or its transform was refused.
        #[source]
        source: crate::colour::ColourError,
    },

    /// The bytes are a format Fotella recognises but the decoder contract
    /// does not decode: a family with no tested decoder (PSD), a format
    /// outside the contract's enabled families, or a sample layout the
    /// family's decoder refuses. Nothing is decoded under a guess.
    #[error("{path}: {format} is recognised but not decoded: {reason}")]
    UnsupportedFormat {
        /// Path of the file.
        path: PathBuf,
        /// The format the bytes or extension name.
        format: String,
        /// Why it is not decoded.
        reason: String,
    },

    /// The file is HEIC / HEIF but no real decoder is available on this
    /// platform or the platform decoder lacks the codec. Carries a hint the UI
    /// can show the user. No pixels are invented.
    #[error("{path}: HEIC/HEIF cannot be decoded here: {hint}")]
    HeifDecoderUnavailable {
        /// Path of the file.
        path: PathBuf,
        /// What the user can do about it.
        hint: String,
    },

    /// The shared memory governor refused the decode before it allocated.
    #[error("decoding {path}: {source}")]
    Memory {
        /// Path of the file.
        path: PathBuf,
        /// The governor's refusal.
        #[source]
        source: fotella_core::MemoryError,
    },
}

impl ImageError {
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        ImageError::Io {
            path: path.into(),
            source,
        }
    }

    pub(crate) fn decode(path: impl Into<PathBuf>, source: image::ImageError) -> Self {
        ImageError::Decode {
            path: path.into(),
            source,
        }
    }
}
