//! Fotella in-app updates: signed feed, version decision, throttle state,
//! verified download, install detection and platform hand-off.

pub mod apply;
pub mod error;
pub mod feed;
pub mod install;
pub mod private_dir;
pub mod source;
pub mod state;
pub mod version;

pub use error::UpdateError;
pub use feed::{Asset, Feed};

/// Production minisign public key (base64 line of the `.pub` file).
#[cfg(not(feature = "test-feed-key"))]
pub const PUBLIC_KEY: &str = "RWQ+/UabmOD3OP6zNj3FXYW2MnooR+Tt9vCLfQ6fhh86fc+2Acdh3m91";

/// TEST public key, baked in at build time. Only with feature `test-feed-key`.
#[cfg(feature = "test-feed-key")]
pub const PUBLIC_KEY: &str = match option_env!("FOTELLA_UPDATE_TEST_PUBKEY") {
    Some(k) => k,
    None => panic!("feature `test-feed-key` requires env FOTELLA_UPDATE_TEST_PUBKEY at build time"),
};

/// Version of this crate (matches the workspace / app version).
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Default feed location.
pub const DEFAULT_FEED_URL: &str =
    "https://github.com/joshuadsutcliff/fotella-releases/releases/latest/download/latest.json";
