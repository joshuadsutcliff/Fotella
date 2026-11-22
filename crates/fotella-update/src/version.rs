use semver::Version;

use crate::Feed;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    UpToDate,
    Available { version: String },
    Skipped { version: String },
    RejectedDowngrade { feed_version: String },
}

fn parse(v: &str) -> Option<Version> {
    Version::parse(v.trim().trim_start_matches('v')).ok()
}

/// Decide what to do with a verified feed. Unparseable versions count as up to date.
pub fn decide(current: &str, feed: &Feed, skipped: Option<&str>, manual: bool) -> Decision {
    let (Some(cur), Some(new)) = (parse(current), parse(&feed.version)) else {
        return Decision::UpToDate;
    };
    if new < cur {
        return Decision::RejectedDowngrade {
            feed_version: feed.version.clone(),
        };
    }
    if new == cur {
        return Decision::UpToDate;
    }
    let version = new.to_string();
    if !manual && skipped.and_then(parse).is_some_and(|s| s == new) {
        return Decision::Skipped { version };
    }
    Decision::Available { version }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(v: &str) -> Feed {
        Feed {
            version: v.into(),
            pub_date: String::new(),
            notes: String::new(),
            assets: Default::default(),
        }
    }

    #[test]
    fn compare_pairs() {
        let avail = |v: &str| Decision::Available { version: v.into() };
        assert_eq!(decide("0.8.3", &feed("0.9.0"), None, false), avail("0.9.0"));
        assert_eq!(
            decide("0.8.3", &feed("0.8.10"), None, false),
            avail("0.8.10")
        );
        assert_eq!(
            decide("0.9.0-beta.1", &feed("0.9.0"), None, false),
            avail("0.9.0")
        );
        assert_eq!(
            decide("0.9.0-alpha", &feed("0.9.0-beta"), None, false),
            avail("0.9.0-beta")
        );
        assert_eq!(
            decide("0.8.3", &feed("v0.9.0"), None, false),
            avail("0.9.0")
        );
        assert_eq!(
            decide("0.8.3", &feed("0.8.3"), None, false),
            Decision::UpToDate
        );
        assert_eq!(
            decide("0.9.0", &feed("0.9.0-rc.1"), None, false),
            Decision::RejectedDowngrade {
                feed_version: "0.9.0-rc.1".into()
            }
        );
        assert_eq!(
            decide("0.8.3", &feed("garbage"), None, false),
            Decision::UpToDate
        );
    }

    #[test]
    fn downgrade_rejected() {
        assert_eq!(
            decide("0.8.3", &feed("0.8.2"), None, true),
            Decision::RejectedDowngrade {
                feed_version: "0.8.2".into()
            }
        );
    }

    #[test]
    fn skip_auto_vs_manual() {
        let f = feed("0.9.0");
        assert_eq!(
            decide("0.8.3", &f, Some("0.9.0"), false),
            Decision::Skipped {
                version: "0.9.0".into()
            }
        );
        assert_eq!(
            decide("0.8.3", &f, Some("0.9.0"), true),
            Decision::Available {
                version: "0.9.0".into()
            }
        );
        // Skipping an older version does not hide a newer one.
        assert_eq!(
            decide("0.8.3", &f, Some("0.8.9"), false),
            Decision::Available {
                version: "0.9.0".into()
            }
        );
    }
}
