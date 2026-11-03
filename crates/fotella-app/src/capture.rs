//! The derived capture date: EXIF `DateTimeOriginal`, else the file's
//! modification time in UTC. Contract
//! `docs/2026-11-03-phase-2-seam-and-timestamp-contract.md` section 2: every
//! value goes through `fotella_catalog`'s normaliser, nothing here formats a
//! date.

use std::path::Path;
use std::time::SystemTime;

use fotella_catalog::{
    capture_date_from_unix, normalise_capture_date, CAPTURE_SOURCE_EXIF, CAPTURE_SOURCE_MTIME,
};

/// EXIF `DateTimeOriginal` from the primary IFD as its raw ASCII bytes (first
/// element, lossy UTF-8), normalised. `None` when absent or rejected.
pub fn exif_taken(exif: &exif::Exif) -> Option<String> {
    let f = exif.get_field(exif::Tag::DateTimeOriginal, exif::In::PRIMARY)?;
    match &f.value {
        exif::Value::Ascii(v) => normalise_capture_date(&String::from_utf8_lossy(v.first()?)),
        _ => None,
    }
}

/// Whole Unix seconds for `t`, floored, so a pre-epoch time is negative.
fn unix_secs(t: SystemTime) -> i64 {
    match t.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_secs()).unwrap_or(i64::MAX),
        Err(e) => {
            let d = e.duration();
            let secs = i64::try_from(d.as_secs()).unwrap_or(i64::MAX);
            -secs - i64::from(d.subsec_nanos() > 0)
        }
    }
}

/// The photo's derived capture date and its source: EXIF, else mtime. `None`
/// when the file cannot be read.
pub fn derive(photo: &Path) -> Option<(String, &'static str)> {
    let file = std::fs::File::open(photo).ok()?;
    let modified = file.metadata().and_then(|m| m.modified()).ok();
    let exif = exif::Reader::new()
        .read_from_container(&mut std::io::BufReader::new(file))
        .ok();
    if let Some(v) = exif.as_ref().and_then(exif_taken) {
        return Some((v, CAPTURE_SOURCE_EXIF));
    }
    capture_date_from_unix(unix_secs(modified?)).map(|v| (v, CAPTURE_SOURCE_MTIME))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn tempdir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("fotella-capture-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn exif_wins_then_mtime_then_nothing() {
        let dir = tempdir("derive");
        let e = crate::fixtures::write_photo_taken(&dir, "e.jpg", b"2019:05:05 10:00:00").unwrap();
        assert_eq!(
            derive(&e),
            Some(("2019-05-05T10:00:00".to_owned(), CAPTURE_SOURCE_EXIF))
        );
        // A camera zero date does not normalise, so mtime takes over.
        let z = crate::fixtures::write_photo_taken(&dir, "z.jpg", b"0000:00:00 00:00:00").unwrap();
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        std::fs::File::options()
            .write(true)
            .open(&z)
            .unwrap()
            .set_modified(at)
            .unwrap();
        assert_eq!(
            derive(&z),
            Some((
                capture_date_from_unix(1_600_000_000).unwrap(),
                CAPTURE_SOURCE_MTIME
            ))
        );
        let m = dir.join("m.jpg");
        std::fs::write(&m, b"not a photo").unwrap();
        assert_eq!(derive(&m).map(|d| d.1), Some(CAPTURE_SOURCE_MTIME));
        assert_eq!(derive(&dir.join("missing.jpg")), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn pre_epoch_seconds_floor() {
        let t = SystemTime::UNIX_EPOCH - Duration::from_millis(1_500);
        assert_eq!(unix_secs(t), -2);
        let t = SystemTime::UNIX_EPOCH - Duration::from_secs(86_400);
        assert_eq!(unix_secs(t), -86_400);
        assert_eq!(
            capture_date_from_unix(unix_secs(t)).as_deref(),
            Some("1969-12-31T00:00:00")
        );
        assert_eq!(unix_secs(SystemTime::UNIX_EPOCH), 0);
    }
}
