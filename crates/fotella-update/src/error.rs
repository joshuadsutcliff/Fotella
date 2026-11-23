use std::fmt;

/// Update errors. Display strings are short and user-facing.
#[derive(Debug)]
pub enum UpdateError {
    Network(String),
    BadSignature,
    BadKey,
    BadFeed(String),
    InvalidFeedUrl(String),
    SizeMismatch { expected: u64, actual: u64 },
    NoAsset,
    Io(String),
    Install(String),
    Unsupported(String),
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Network(e) => write!(f, "Could not reach the update server: {e}"),
            Self::BadSignature => write!(f, "The update failed its signature check."),
            Self::BadKey => write!(f, "The update signing key is invalid."),
            Self::BadFeed(e) => write!(f, "The update feed is malformed: {e}"),
            Self::InvalidFeedUrl(e) => write!(f, "The update feed URL is not allowed: {e}"),
            Self::SizeMismatch { expected, actual } => {
                write!(
                    f,
                    "The download is the wrong size ({actual} of {expected} bytes)."
                )
            }
            Self::NoAsset => write!(f, "No update package exists for this system."),
            Self::Io(e) => write!(f, "File error: {e}"),
            Self::Install(e) => write!(f, "The update could not be installed: {e}"),
            Self::Unsupported(e) => write!(f, "Updates are not supported here: {e}"),
        }
    }
}

impl std::error::Error for UpdateError {}

impl From<std::io::Error> for UpdateError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}
