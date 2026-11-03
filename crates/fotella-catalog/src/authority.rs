//! Field authority: which store owns each durable photo fact.
//!
//! The ratified design keeps sidecars authoritative and the SQLite index a
//! rebuildable projection. This module states that rule field by field (the
//! explicit owned-key table of inventory row B3,
//! `Areas/Work/Projects/Fotella/Prep/2026-11-01-Source-Readings-Artcraft-and-Face-Models.md:84`),
//! and owns the value codec both the edit sidecar and the index use, so the
//! two never disagree about what a stored string means.
//!
//! # Identity across moves
//!
//! A photo has two identities (contract section 2, settled at package
//! `Areas/Work/Projects/Fotella/Prep/2026-10-31-Phase-2-Work-Package.md:44-46`):
//!
//! - The durable identity is the (folder, file name) pair that names the
//!   photo's sections in that folder's `.fotella.ini`. It survives an index
//!   rebuild because it lives in the sidecar beside the photo.
//! - The working identity is `photos.id` in the index. It is stable across an
//!   in-app move and a scan relink, because both rewrite `photos.path` on the
//!   existing row, but it does not survive dropping and rebuilding the index.
//!
//! An in-app move carries every `fotella.*:<file>` section into the
//! destination folder's sidecar and then calls
//! [`crate::CatalogIndex::move_path`], which keeps the row. A scan relink
//! (inventory row B1 `:82`, behaviour reference only) pairs a vanished row
//! with a new path only when file name, size and the cached blake3 content
//! hash all match and exactly one candidate exists; see
//! [`crate::CatalogIndex::relink_scanned`].
//!
//! # Write policy
//!
//! Inventory row B2 (`:83`) ruled the sidecar write policy: Fotella touches
//! only [`OWNED_META_KEYS`] and their [`SEED_SUFFIX`] siblings inside
//! `[fotella.meta:<file>]`, preserves every unknown key, and refuses to write
//! a sidecar it cannot read as UTF-8 (see
//! [`crate::LosslessIni::parse_bytes`]).
//!
//! # Provenance
//!
//! A legacy value is seeded into an empty Fotella field once (package `:45`).
//! The seed records the raw legacy value under `<key>.seed`, so a later read
//! can tell a Fotella edit from a legacy edit; [`classify`] names the result.

/// Prefix of the per-photo metadata section in `.fotella.ini`.
pub const META_SECTION_PREFIX: &str = "fotella.meta:";

/// Sidecar key for the star flag (`yes` or `no`).
pub const KEY_STAR: &str = "star";
/// Sidecar key for the caption (escaped text; empty means cleared).
pub const KEY_CAPTION: &str = "caption";
/// Sidecar key for the keyword list (escaped comma list).
pub const KEY_KEYWORDS: &str = "keywords";
/// Sidecar key for the hidden flag (`yes` or `no`).
pub const KEY_HIDDEN: &str = "hidden";
/// Sidecar key for album membership (escaped comma list of album tokens).
pub const KEY_ALBUMS: &str = "albums";
/// Sidecar key for the capture date override (`YYYY-MM-DDTHH:MM:SS`).
pub const KEY_CAPTURE_DATE: &str = "capture_date";
/// Sidecar key for the GPS override (`<lat>,<lon>` decimal degrees).
pub const KEY_GPS: &str = "gps";
/// Suffix of a provenance key recording the raw legacy value a seed observed.
pub const SEED_SUFFIX: &str = ".seed";

/// Legacy per-folder INI key for the star flag (value `yes`). Read only.
pub const LEGACY_KEY_STAR: &str = "star";
/// Legacy per-folder INI key for the caption. Read only.
pub const LEGACY_KEY_CAPTION: &str = "caption";
/// Legacy per-folder INI key for keywords (plain comma list). Read only.
pub const LEGACY_KEY_KEYWORDS: &str = "keywords";
/// Legacy per-folder INI key for the hidden flag (value `yes`). Read only.
pub const LEGACY_KEY_HIDDEN: &str = "hidden";
/// Legacy per-folder INI key for album tokens (plain comma list). Read only.
pub const LEGACY_KEY_ALBUMS: &str = "albums";

/// Keys that may be seeded once from the legacy INI. Capture date and GPS
/// are never seeded.
pub const SEEDABLE_KEYS: [&str; 5] = [KEY_STAR, KEY_CAPTION, KEY_KEYWORDS, KEY_HIDDEN, KEY_ALBUMS];

/// Every key Fotella owns inside `[fotella.meta:<file>]` (row B3).
pub const OWNED_META_KEYS: [&str; 7] = [
    KEY_STAR,
    KEY_CAPTION,
    KEY_KEYWORDS,
    KEY_HIDDEN,
    KEY_ALBUMS,
    KEY_CAPTURE_DATE,
    KEY_GPS,
];

/// The metadata section name for one photo file.
pub fn meta_section(filename: &str) -> String {
    format!("{META_SECTION_PREFIX}{filename}")
}

/// Who owns a field's value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Authority {
    /// The sidecar is the truth; the index mirrors it.
    Sidecar,
    /// Derived from the photo's bytes; rebuildable, never stored in a sidecar.
    Derived,
    /// Derived from the photo unless a Fotella override key exists.
    DerivedWithOverride,
}

/// A durable photo field governed by the authority table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    /// Star flag.
    Star,
    /// Caption text.
    Caption,
    /// Keyword list.
    Keywords,
    /// Hidden flag.
    Hidden,
    /// Album membership.
    Albums,
    /// Capture date.
    CaptureDate,
    /// GPS position.
    Gps,
    /// blake3 content hash.
    ContentHash,
    /// Edit, undo and redo stack references.
    EditStack,
}

/// One row of the authority table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldRule {
    /// The field this rule governs.
    pub field: Field,
    /// Who owns the value.
    pub authority: Authority,
    /// Key in `[fotella.meta:<file>]`, when the field has one.
    pub sidecar_key: Option<&'static str>,
    /// Where the index projects the value.
    pub index_projection: &'static str,
    /// How the value is backed up.
    pub backup: &'static str,
    /// How the value is recovered.
    pub recovery: &'static str,
    /// What happens when sidecar and index disagree.
    pub on_disagreement: &'static str,
}

const SIDECAR_BACKUP: &str = ".fotella.ini travels with the folder; user's folder backup";
const SIDECAR_RECOVERY: &str = "re-read sidecar, reproject";

/// The authority table, one row per [`Field`], in declaration order.
pub const AUTHORITY_TABLE: [FieldRule; 9] = [
    FieldRule {
        field: Field::Star,
        authority: Authority::Sidecar,
        sidecar_key: Some(KEY_STAR),
        index_projection: "photos.star INTEGER 0/1/NULL",
        backup: SIDECAR_BACKUP,
        recovery: SIDECAR_RECOVERY,
        on_disagreement: "sidecar wins; index row reprojected",
    },
    FieldRule {
        field: Field::Caption,
        authority: Authority::Sidecar,
        sidecar_key: Some(KEY_CAPTION),
        index_projection: "photos.caption TEXT",
        backup: SIDECAR_BACKUP,
        recovery: SIDECAR_RECOVERY,
        on_disagreement: "sidecar wins",
    },
    FieldRule {
        field: Field::Keywords,
        authority: Authority::Sidecar,
        sidecar_key: Some(KEY_KEYWORDS),
        index_projection: "table photo_keywords(photo_id, keyword)",
        backup: SIDECAR_BACKUP,
        recovery: SIDECAR_RECOVERY,
        on_disagreement: "sidecar wins",
    },
    FieldRule {
        field: Field::Hidden,
        authority: Authority::Sidecar,
        sidecar_key: Some(KEY_HIDDEN),
        index_projection: "photos.hidden INTEGER",
        backup: SIDECAR_BACKUP,
        recovery: SIDECAR_RECOVERY,
        on_disagreement: "sidecar wins",
    },
    FieldRule {
        field: Field::Albums,
        authority: Authority::Sidecar,
        sidecar_key: Some(KEY_ALBUMS),
        index_projection: "table album_members(photo_id, album)",
        backup: SIDECAR_BACKUP,
        recovery: SIDECAR_RECOVERY,
        on_disagreement: "sidecar wins",
    },
    FieldRule {
        field: Field::CaptureDate,
        authority: Authority::DerivedWithOverride,
        sidecar_key: Some(KEY_CAPTURE_DATE),
        index_projection:
            "photos.capture_date TEXT + photos.capture_date_source TEXT (exif, fotella, mtime)",
        backup: "EXIF in the photo; override in sidecar",
        recovery: "re-read EXIF (or mtime fallback), apply override",
        on_disagreement: "override wins; else re-derive from file",
    },
    FieldRule {
        field: Field::Gps,
        authority: Authority::DerivedWithOverride,
        sidecar_key: Some(KEY_GPS),
        index_projection: "photos.gps_lat REAL, photos.gps_lon REAL",
        backup: "EXIF in the photo; override in sidecar",
        recovery: "re-read EXIF, apply override",
        on_disagreement: "override wins; else re-derive",
    },
    FieldRule {
        field: Field::ContentHash,
        authority: Authority::Derived,
        sidecar_key: None,
        index_projection:
            "photos.content_hash TEXT (blake3 hex) + hash_size INTEGER + hash_mtime_unix INTEGER",
        backup: "none needed (rebuildable from bytes)",
        recovery: "rehash file",
        on_disagreement:
            "index value discarded when size or mtime differ from observed identity; rehash",
    },
    FieldRule {
        field: Field::EditStack,
        authority: Authority::Sidecar,
        sidecar_key: None,
        index_projection: "photos.has_edits INTEGER 0/1",
        backup: "sidecar",
        recovery: "re-read sidecar",
        on_disagreement: "sidecar wins",
    },
];

static TABLE: [FieldRule; 9] = AUTHORITY_TABLE;

/// The authority rule for `field`.
pub fn rule(field: Field) -> &'static FieldRule {
    &TABLE[field as usize]
}

/// Every durable Fotella-authored field. `None` = never authored by Fotella (absent key).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DurableMetadata {
    /// Star flag.
    pub star: Option<bool>,
    /// Caption; `Some("")` means explicitly cleared.
    pub caption: Option<String>,
    /// Keywords.
    pub keywords: Option<Vec<String>>,
    /// Hidden flag.
    pub hidden: Option<bool>,
    /// Album tokens.
    pub albums: Option<Vec<String>>,
    /// Capture date override only.
    pub capture_date: Option<String>,
    /// GPS override only, `(lat, lon)`.
    pub gps: Option<(f64, f64)>,
}

/// Where a seedable field's current value came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provenance {
    /// No Fotella value and no seed record.
    Unset,
    /// Fotella-authored, no seed record.
    Fotella,
    /// Seeded once from legacy; Fotella value and legacy value both still equal the seed.
    Seeded,
    /// Seeded, then edited in Fotella; legacy unchanged since seed. Fotella wins.
    FotellaSinceSeed,
    /// Seeded, Fotella untouched, legacy changed since seed. Not re-imported; reported.
    LegacyChangedSinceSeed,
    /// Seeded, then both Fotella and legacy changed: the only case that asks the user.
    Conflict,
}

/// Escape text for a sidecar value: `\` becomes `\\`, newline `\n`, CR `\r`.
pub fn encode_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out
}

/// Shared unescape. With `comma` set, `\,` also decodes to `,`.
fn unescape(s: &str, comma: bool) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some(',') if comma => out.push(','),
            // An unknown escape is kept literally, backslash included.
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Inverse of [`encode_text`]. An unknown escape is kept literally.
pub fn decode_text(s: &str) -> String {
    unescape(s, false)
}

/// Encode a list: each item text-encoded, `,` inside an item escaped as `\,`,
/// items joined by `,`.
pub fn encode_list(items: &[String]) -> String {
    items
        .iter()
        .map(|i| encode_text(i).replace(',', "\\,"))
        .collect::<Vec<_>>()
        .join(",")
}

/// Inverse of [`encode_list`]: split on unescaped `,`, decode, trim each,
/// drop empties. An empty string is an empty list.
pub fn decode_list(s: &str) -> Vec<String> {
    let mut raw_items = Vec::new();
    let mut current = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                current.push('\\');
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            ',' => raw_items.push(std::mem::take(&mut current)),
            c => current.push(c),
        }
    }
    raw_items.push(current);
    raw_items
        .iter()
        .map(|i| unescape(i, true).trim().to_string())
        .filter(|i| !i.is_empty())
        .collect()
}

/// `yes` or `no`.
pub fn encode_bool(b: bool) -> &'static str {
    if b {
        "yes"
    } else {
        "no"
    }
}

/// `yes` or `no`, trimmed and case-insensitive; anything else is `None`.
pub fn decode_bool(s: &str) -> Option<bool> {
    let t = s.trim();
    if t.eq_ignore_ascii_case("yes") {
        Some(true)
    } else if t.eq_ignore_ascii_case("no") {
        Some(false)
    } else {
        None
    }
}

/// `<lat>,<lon>` decimal degrees.
pub fn encode_gps((lat, lon): (f64, f64)) -> String {
    format!("{lat},{lon}")
}

/// Parse `<lat>,<lon>`; both finite, lat in -90..=90, lon in -180..=180.
pub fn decode_gps(s: &str) -> Option<(f64, f64)> {
    let (a, b) = s.split_once(',')?;
    let lat: f64 = a.trim().parse().ok()?;
    let lon: f64 = b.trim().parse().ok()?;
    let ok = lat.is_finite()
        && lon.is_finite()
        && (-90.0..=90.0).contains(&lat)
        && (-180.0..=180.0).contains(&lon);
    ok.then_some((lat, lon))
}

/// Legacy star or hidden: true only for exactly `yes` (trimmed, case-insensitive).
pub fn legacy_decode_bool(s: &str) -> bool {
    s.trim().eq_ignore_ascii_case("yes")
}

/// Legacy list: split on plain `,`, trim, drop empties.
pub fn legacy_decode_list(s: &str) -> Vec<String> {
    s.split(',')
        .map(|i| i.trim().to_string())
        .filter(|i| !i.is_empty())
        .collect()
}

/// Maps a raw legacy value to the Fotella serialized value the seed writes.
pub fn seed_as_fotella(key: &str, legacy_raw: &str) -> String {
    match key {
        KEY_STAR | KEY_HIDDEN => encode_bool(legacy_decode_bool(legacy_raw)).to_string(),
        KEY_CAPTION => encode_text(legacy_raw),
        KEY_KEYWORDS | KEY_ALBUMS => encode_list(&legacy_decode_list(legacy_raw)),
        _ => legacy_raw.to_string(),
    }
}

/// `fotella` = raw Fotella value of `key`, `seed` = raw `<key>.seed`, `legacy` = raw legacy value now (None if absent).
/// seed None: fotella Some -> Fotella, else Unset.
/// seed Some: fotella_changed = fotella != Some(seed_as_fotella(key, seed)); legacy_changed = legacy.map(trim) != Some(seed.trim()).
pub fn classify(
    key: &str,
    fotella: Option<&str>,
    seed: Option<&str>,
    legacy: Option<&str>,
) -> Provenance {
    let Some(seed) = seed else {
        return if fotella.is_some() {
            Provenance::Fotella
        } else {
            Provenance::Unset
        };
    };
    let seeded = seed_as_fotella(key, seed);
    let fotella_changed = fotella != Some(seeded.as_str());
    let legacy_changed = legacy.map(str::trim) != Some(seed.trim());
    match (fotella_changed, legacy_changed) {
        (false, false) => Provenance::Seeded,
        (true, false) => Provenance::FotellaSinceSeed,
        (false, true) => Provenance::LegacyChangedSinceSeed,
        (true, true) => Provenance::Conflict,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn text_round_trips_backslashes_and_newlines() {
        for s in [
            "",
            "plain",
            "a\\b",
            "line1\nline2",
            "cr\r\nlf",
            "trail\\",
            "a,b",
        ] {
            assert_eq!(decode_text(&encode_text(s)), s);
        }
        assert_eq!(encode_text("a\\b\nc\r"), "a\\\\b\\nc\\r");
        assert!(!encode_text("x\ny").contains('\n'));
    }

    #[test]
    fn unknown_escape_is_kept_literally() {
        assert_eq!(decode_text("a\\qb"), "a\\qb");
        assert_eq!(decode_text("end\\"), "end\\");
        assert_eq!(decode_text("a\\,b"), "a\\,b");
    }

    #[test]
    fn list_round_trips_commas_backslashes_newlines() {
        let items = v(&["one", "with,comma", "back\\slash", "new\nline", "c\\,mix"]);
        let enc = encode_list(&items);
        assert!(!enc.contains('\n'));
        assert_eq!(decode_list(&enc), items);
    }

    #[test]
    fn list_trims_and_drops_empties() {
        assert_eq!(decode_list(""), Vec::<String>::new());
        assert_eq!(decode_list(" a , ,b,"), v(&["a", "b"]));
        assert_eq!(encode_list(&[]), "");
    }

    #[test]
    fn bool_codec() {
        assert_eq!(encode_bool(true), "yes");
        assert_eq!(encode_bool(false), "no");
        assert_eq!(decode_bool(" YES "), Some(true));
        assert_eq!(decode_bool("No"), Some(false));
        assert_eq!(decode_bool("1"), None);
        assert_eq!(decode_bool(""), None);
    }

    #[test]
    fn gps_codec_and_bounds() {
        let p = (51.5007, -0.1246);
        assert_eq!(decode_gps(&encode_gps(p)), Some(p));
        assert_eq!(decode_gps("90,180"), Some((90.0, 180.0)));
        assert_eq!(decode_gps("90.1,0"), None);
        assert_eq!(decode_gps("0,-180.5"), None);
        assert_eq!(decode_gps("NaN,0"), None);
        assert_eq!(decode_gps("inf,0"), None);
        assert_eq!(decode_gps("12"), None);
        assert_eq!(decode_gps("a,b"), None);
    }

    #[test]
    fn legacy_decoders() {
        assert!(legacy_decode_bool(" Yes "));
        assert!(!legacy_decode_bool("1"));
        assert!(!legacy_decode_bool("no"));
        assert_eq!(legacy_decode_list(" a,,b , c\\d"), v(&["a", "b", "c\\d"]));
    }

    #[test]
    fn seed_maps_legacy_to_fotella_encoding() {
        assert_eq!(seed_as_fotella(KEY_STAR, "yes"), "yes");
        assert_eq!(seed_as_fotella(KEY_STAR, "1"), "no");
        assert_eq!(seed_as_fotella(KEY_HIDDEN, "YES"), "yes");
        assert_eq!(seed_as_fotella(KEY_CAPTION, "a\\b"), "a\\\\b");
        assert_eq!(seed_as_fotella(KEY_KEYWORDS, "x, y\\z"), "x,y\\\\z");
        assert_eq!(seed_as_fotella(KEY_ALBUMS, "t1,t2"), "t1,t2");
        assert_eq!(seed_as_fotella("other", "raw"), "raw");
    }

    #[test]
    fn classify_without_seed() {
        assert_eq!(
            classify(KEY_STAR, None, None, Some("yes")),
            Provenance::Unset
        );
        assert_eq!(
            classify(KEY_STAR, Some("yes"), None, None),
            Provenance::Fotella
        );
    }

    #[test]
    fn classify_with_seed_all_four_branches() {
        let k = KEY_KEYWORDS;
        let seed = "a, b";
        let seeded = seed_as_fotella(k, seed);
        assert_eq!(
            classify(k, Some(&seeded), Some(seed), Some(" a, b ")),
            Provenance::Seeded
        );
        assert_eq!(
            classify(k, Some("c"), Some(seed), Some(seed)),
            Provenance::FotellaSinceSeed
        );
        assert_eq!(
            classify(k, Some(&seeded), Some(seed), Some("a")),
            Provenance::LegacyChangedSinceSeed
        );
        assert_eq!(
            classify(k, Some("c"), Some(seed), Some("a")),
            Provenance::Conflict
        );
        // Legacy key removed since the seed counts as a legacy change.
        assert_eq!(
            classify(k, Some(&seeded), Some(seed), None),
            Provenance::LegacyChangedSinceSeed
        );
        // Fotella key removed since the seed counts as a Fotella change.
        assert_eq!(
            classify(k, None, Some(seed), Some(seed)),
            Provenance::FotellaSinceSeed
        );
    }

    #[test]
    fn table_matches_fields_and_keys() {
        let fields = [
            Field::Star,
            Field::Caption,
            Field::Keywords,
            Field::Hidden,
            Field::Albums,
            Field::CaptureDate,
            Field::Gps,
            Field::ContentHash,
            Field::EditStack,
        ];
        for f in fields {
            assert_eq!(rule(f).field, f);
        }
        let keyed: Vec<&str> = AUTHORITY_TABLE
            .iter()
            .filter_map(|r| r.sidecar_key)
            .collect();
        assert_eq!(keyed, OWNED_META_KEYS.to_vec());
        assert_eq!(rule(Field::ContentHash).authority, Authority::Derived);
        assert_eq!(rule(Field::Gps).authority, Authority::DerivedWithOverride);
        assert_eq!(meta_section("IMG_1.JPG"), "fotella.meta:IMG_1.JPG");
    }
}
