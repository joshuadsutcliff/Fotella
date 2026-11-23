use std::collections::BTreeMap;

use minisign_verify::{PublicKey, Signature};
use serde::{Deserialize, Serialize};

use crate::UpdateError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asset {
    pub url: String,
    pub size: u64,
    /// Full text of the detached `.minisig` for this asset.
    pub minisig: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Feed {
    pub version: String,
    pub pub_date: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub assets: BTreeMap<String, Asset>,
}

/// Verify `data` against detached minisign `sig_text` with `pubkey_b64`.
pub fn verify_bytes(data: &[u8], sig_text: &str, pubkey_b64: &str) -> Result<(), UpdateError> {
    let pk = PublicKey::from_base64(pubkey_b64.trim()).map_err(|_| UpdateError::BadKey)?;
    let sig = Signature::decode(sig_text).map_err(|_| UpdateError::BadSignature)?;
    pk.verify(data, &sig, false)
        .map_err(|_| UpdateError::BadSignature)
}

/// Verify the signature FIRST, then parse the feed.
pub fn parse_and_verify(
    feed_bytes: &[u8],
    sig_text: &str,
    pubkey_b64: &str,
) -> Result<Feed, UpdateError> {
    verify_bytes(feed_bytes, sig_text, pubkey_b64)?;
    serde_json::from_slice(feed_bytes).map_err(|e| UpdateError::BadFeed(e.to_string()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn keypair() -> minisign::KeyPair {
        minisign::KeyPair::generate_unencrypted_keypair().unwrap()
    }

    pub fn sign(kp: &minisign::KeyPair, data: &[u8]) -> String {
        minisign::sign(
            Some(&kp.pk),
            &kp.sk,
            std::io::Cursor::new(data),
            Some("trusted"),
            Some("untrusted"),
        )
        .unwrap()
        .into_string()
    }

    pub const FEED: &str = r#"{"version":"0.9.0","pub_date":"2026-11-22T00:00:00Z","notes":"hi","assets":{"linux-x86_64-appimage":{"url":"https://x/y","size":3,"minisig":"z"}}}"#;

    #[test]
    fn valid_feed_parses() {
        let kp = keypair();
        let sig = sign(&kp, FEED.as_bytes());
        let f = parse_and_verify(FEED.as_bytes(), &sig, &kp.pk.to_base64()).unwrap();
        assert_eq!(f.version, "0.9.0");
        assert_eq!(f.assets["linux-x86_64-appimage"].size, 3);
    }

    #[test]
    fn tampered_feed_rejected() {
        let kp = keypair();
        let sig = sign(&kp, FEED.as_bytes());
        let bad = FEED.replace("0.9.0", "9.9.9");
        let r = parse_and_verify(bad.as_bytes(), &sig, &kp.pk.to_base64());
        assert!(matches!(r, Err(UpdateError::BadSignature)));
    }

    #[test]
    fn wrong_key_rejected() {
        let kp = keypair();
        let other = keypair();
        let sig = sign(&kp, FEED.as_bytes());
        let r = parse_and_verify(FEED.as_bytes(), &sig, &other.pk.to_base64());
        assert!(matches!(r, Err(UpdateError::BadSignature)));
    }

    #[test]
    fn garbage_signature_rejected() {
        let kp = keypair();
        let r = parse_and_verify(FEED.as_bytes(), "nope", &kp.pk.to_base64());
        assert!(matches!(r, Err(UpdateError::BadSignature)));
    }

    #[test]
    fn production_key_decodes() {
        assert!(PublicKey::from_base64(crate::PUBLIC_KEY).is_ok());
    }
}
