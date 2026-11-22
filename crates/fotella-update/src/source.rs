use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::feed::{parse_and_verify, verify_bytes};
use crate::{Asset, Feed, UpdateError};

pub const FEED_ENV: &str = "FOTELLA_UPDATE_FEED";
const TIMEOUT: Duration = Duration::from_secs(15);
const MAX_FEED_BYTES: u64 = 1024 * 1024;

/// Feed URL: env override (validated) or the default.
pub fn feed_url() -> Result<String, UpdateError> {
    feed_url_from(std::env::var(FEED_ENV).ok().as_deref())
}

/// Pure form of [`feed_url`] for testing.
pub fn feed_url_from(override_url: Option<&str>) -> Result<String, UpdateError> {
    match override_url.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(crate::DEFAULT_FEED_URL.to_string()),
        Some(u) => validate_url(u).map(|()| u.to_string()),
    }
}

/// https anywhere; plain http only for loopback hosts.
pub fn validate_url(url: &str) -> Result<(), UpdateError> {
    let bad = |m: &str| Err(UpdateError::InvalidFeedUrl(m.to_string()));
    let lower = url.to_ascii_lowercase();
    let (scheme, rest) = match lower.split_once("://") {
        Some(p) => p,
        None => return bad("missing scheme"),
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("");
    let host = if let Some(h) = host_port.strip_prefix('[') {
        match h.split_once(']') {
            Some((h, _)) => h,
            None => return bad("malformed host"),
        }
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    if host.is_empty() {
        return bad("missing host");
    }
    match scheme {
        "https" => Ok(()),
        "http" if matches!(host, "127.0.0.1" | "::1" | "localhost") => Ok(()),
        "http" => bad("plain http is only allowed for loopback hosts"),
        _ => bad("only https is allowed"),
    }
}

fn agent() -> ureq::Agent {
    let ua = format!("Fotella/{}", crate::CURRENT_VERSION);
    ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .user_agent(ua.as_str())
        .build()
        .into()
}

fn get_bytes(agent: &ureq::Agent, url: &str, limit: u64) -> Result<Vec<u8>, UpdateError> {
    validate_url(url)?;
    let mut resp = agent
        .get(url)
        .call()
        .map_err(|e| UpdateError::Network(e.to_string()))?;
    resp.body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map_err(|e| UpdateError::Network(e.to_string()))
}

/// Fetch `latest.json` + `latest.json.minisig` and verify with the compiled key.
pub fn fetch_feed(url: &str) -> Result<Feed, UpdateError> {
    fetch_feed_with_key(url, crate::PUBLIC_KEY)
}

pub(crate) fn fetch_feed_with_key(url: &str, pubkey: &str) -> Result<Feed, UpdateError> {
    let a = agent();
    let body = get_bytes(&a, url, MAX_FEED_BYTES)?;
    let sig = get_bytes(&a, &format!("{url}.minisig"), 64 * 1024)?;
    let sig = String::from_utf8(sig).map_err(|_| UpdateError::BadSignature)?;
    parse_and_verify(&body, &sig, pubkey)
}

/// Download `asset` to `dest`: stream to a temp file, check size, verify the
/// minisig with the compiled key, then rename. Never leaves a partial `dest`.
pub fn download_asset(asset: &Asset, dest: &Path) -> Result<(), UpdateError> {
    download_asset_with_key(asset, dest, crate::PUBLIC_KEY)
}

pub(crate) fn download_asset_with_key(
    asset: &Asset,
    dest: &Path,
    pubkey: &str,
) -> Result<(), UpdateError> {
    let tmp = temp_sibling(dest);
    let r = download_inner(asset, &tmp, dest, pubkey);
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

fn temp_sibling(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_owned();
    s.push(format!(".part-{}", std::process::id()));
    PathBuf::from(s)
}

fn download_inner(asset: &Asset, tmp: &Path, dest: &Path, pubkey: &str) -> Result<(), UpdateError> {
    validate_url(&asset.url)?;
    let a = agent();
    let mut resp = a
        .get(&asset.url)
        .call()
        .map_err(|e| UpdateError::Network(e.to_string()))?;
    let mut reader = resp
        .body_mut()
        .with_config()
        .limit(asset.size.saturating_add(1))
        .reader();
    let mut file = std::fs::File::create(tmp)?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut total: u64 = 0;
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            // Body-limit overflow surfaces as an error; report it as a size mismatch.
            Err(_) if total >= asset.size => {
                return Err(UpdateError::SizeMismatch {
                    expected: asset.size,
                    actual: total + 1,
                });
            }
            Err(e) => return Err(UpdateError::Network(e.to_string())),
        };
        total += n as u64;
        if total > asset.size {
            return Err(UpdateError::SizeMismatch {
                expected: asset.size,
                actual: total,
            });
        }
        file.write_all(&buf[..n])?;
    }
    file.sync_all()?;
    drop(file);
    if total != asset.size {
        return Err(UpdateError::SizeMismatch {
            expected: asset.size,
            actual: total,
        });
    }
    let bytes = std::fs::read(tmp)?;
    verify_bytes(&bytes, &asset.minisig, pubkey)?;
    std::fs::rename(tmp, dest)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::tests::{keypair, sign};
    use std::net::TcpListener;

    /// Serve `bodies` in order, one per connection, on 127.0.0.1.
    fn serve_seq(bodies: Vec<Vec<u8>>) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for body in bodies {
                let Ok((mut s, _)) = l.accept() else { return };
                let mut req = [0u8; 4096];
                let _ = s.read(&mut req);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(&body);
            }
        });
        format!("http://127.0.0.1:{port}/latest.json")
    }

    fn serve(body: Vec<u8>, _n: usize) -> String {
        serve_seq(vec![body])
    }

    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fotella-update-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn url_rules() {
        assert!(validate_url("https://example.com/latest.json").is_ok());
        assert!(validate_url("http://127.0.0.1:8080/latest.json").is_ok());
        assert!(validate_url("http://localhost/latest.json").is_ok());
        assert!(validate_url("http://[::1]:9/latest.json").is_ok());
        assert!(validate_url("http://example.com/latest.json").is_err());
        assert!(validate_url("http://127.0.0.1.evil.com/x").is_err());
        assert!(validate_url("http://localhost@evil.com/x").is_err());
        assert!(validate_url("ftp://example.com/x").is_err());
        assert!(validate_url("file:///etc/passwd").is_err());
        assert_eq!(feed_url_from(None).unwrap(), crate::DEFAULT_FEED_URL);
        assert!(feed_url_from(Some("http://10.0.0.5/latest.json")).is_err());
        assert!(feed_url_from(Some("http://127.0.0.1/latest.json")).is_ok());
    }

    #[test]
    fn download_ok_and_size_mismatch() {
        let kp = keypair();
        let data = b"hello update".to_vec();
        let sig = sign(&kp, &data);
        let dir = tmp_dir("dl");

        let good = Asset {
            url: serve(data.clone(), 1),
            size: data.len() as u64,
            minisig: sig.clone(),
        };
        let dest = dir.join("ok.bin");
        download_asset_with_key(&good, &dest, &kp.pk.to_base64()).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), data);

        for size in [data.len() as u64 - 1, data.len() as u64 + 5] {
            let bad = Asset {
                url: serve(data.clone(), 1),
                size,
                minisig: sig.clone(),
            };
            let dest = dir.join(format!("bad-{size}.bin"));
            let r = download_asset_with_key(&bad, &dest, &kp.pk.to_base64());
            assert!(matches!(r, Err(UpdateError::SizeMismatch { .. })), "{r:?}");
            assert!(!dest.exists());
            assert!(!temp_sibling(&dest).exists());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn download_bad_signature_leaves_nothing() {
        let kp = keypair();
        let data = b"payload".to_vec();
        let sig = sign(&kp, b"other payload");
        let dir = tmp_dir("sig");
        let a = Asset {
            url: serve(data.clone(), 1),
            size: data.len() as u64,
            minisig: sig,
        };
        let dest = dir.join("x.bin");
        let r = download_asset_with_key(&a, &dest, &kp.pk.to_base64());
        assert!(matches!(r, Err(UpdateError::BadSignature)));
        assert!(!dest.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn fetch_feed_over_loopback() {
        let kp = keypair();
        let feed = crate::feed::tests::FEED.as_bytes().to_vec();
        let sig = sign(&kp, &feed).into_bytes();
        let url = serve_seq(vec![feed, sig]);
        let f = fetch_feed_with_key(&url, &kp.pk.to_base64()).unwrap();
        assert_eq!(f.version, "0.9.0");
    }
}
