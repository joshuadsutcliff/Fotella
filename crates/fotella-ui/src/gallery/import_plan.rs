//! The pure logic of the Guided Import panel (WI-16): the dated destination
//! pattern and the per-photo selection. No UI code lives here.

use super::civil::CivilDate;
use std::path::{Path, PathBuf};

/// The destination pattern the panel starts with.
pub const DEFAULT_IMPORT_PATTERN: &str = "{YYYY}/{YYYY-MM-DD}";

/// The deepest folder level the import listing visits below the chosen folder.
const MAX_DEPTH: usize = 8;

/// File extensions the import offers, lower case.
const IMPORT_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "tif", "tiff", "heic", "heif", "hif", "webp", "gif", "bmp", "dng", "cr2", "cr3",
    "crw", "nef", "nrw", "arw", "srf", "sr2", "orf", "rw2", "raf", "pef", "srw", "x3f", "3fr",
    "erf", "kdc", "mrw", "mos", "iiq", "rwl",
    // Video (v1.0.2): imported with an OS poster-frame thumbnail; no playback.
    "mov", "mp4", "m4v",
];

/// Resolve the pattern for one day into a relative path.
pub fn resolve_import_pattern(pattern: &str, date: CivilDate) -> Result<PathBuf, String> {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return Ok(PathBuf::new());
    }
    if pattern.starts_with('/') {
        return Err("The pattern must not start with a slash".to_string());
    }
    if pattern.contains('\\') {
        return Err("The pattern must not contain a backslash".to_string());
    }
    let mut out = PathBuf::new();
    for segment in pattern.split('/') {
        if segment.is_empty() {
            return Err("The pattern has an empty folder name".to_string());
        }
        if segment == "." || segment == ".." {
            return Err(format!(
                "The pattern must not contain the folder name {segment}"
            ));
        }
        out.push(resolve_segment(segment, date)?);
    }
    Ok(out)
}

fn resolve_segment(segment: &str, date: CivilDate) -> Result<String, String> {
    let mut out = String::new();
    let mut chars = segment.chars();
    while let Some(c) = chars.next() {
        match c {
            '{' => {
                let mut name = String::new();
                let mut closed = false;
                for n in chars.by_ref() {
                    if n == '}' {
                        closed = true;
                        break;
                    }
                    name.push(n);
                }
                if !closed {
                    return Err("The pattern has a { with no closing }".to_string());
                }
                let value = match name.as_str() {
                    "YYYY" => format!("{:04}", date.year),
                    "MM" => format!("{:02}", date.month),
                    "DD" => format!("{:02}", date.day),
                    "YYYY-MM" => format!("{:04}-{:02}", date.year, date.month),
                    "YYYY-MM-DD" => date.ymd(),
                    _ => return Err(format!("Unknown pattern token {{{name}}}")),
                };
                out.push_str(&value);
            }
            '}' => return Err("The pattern has a } with no opening {".to_string()),
            '<' | '>' | ':' | '"' | '|' | '?' | '*' => {
                return Err(format!("The pattern must not contain the character {c}"));
            }
            c if c.is_control() => {
                return Err("The pattern must not contain control characters".to_string());
            }
            c => out.push(c),
        }
    }
    Ok(out)
}

/// The folder a photo of `date` goes into, which is `base` joined with the
/// resolved pattern.
pub fn import_destination(base: &Path, pattern: &str, date: CivilDate) -> Result<PathBuf, String> {
    Ok(base.join(resolve_import_pattern(pattern, date)?))
}

/// Whether the file is one the import offers (case-insensitive extension),
/// and its type is on in Options > File Types.
pub fn is_import_candidate(path: &Path) -> bool {
    is_import_candidate_with(path, &fotella_core::active_file_types())
}

/// [`is_import_candidate`] against explicit File Types choices.
pub fn is_import_candidate_with(path: &Path, types: &fotella_core::FileTypes) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            IMPORT_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str())
                && fotella_image::extension_allowed(types, e)
        })
        .unwrap_or(false)
}

/// One photo the import offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportCandidate {
    /// Where the file is now.
    pub path: PathBuf,
    /// The UTC day of the file's modified time, when it can be read.
    pub date: Option<CivilDate>,
    /// Whether the library already holds this photo.
    pub duplicate: bool,
}

/// Every import candidate under `folder`, recursive to depth 8, hidden entries
/// (name starting with '.') skipped, symlinked directories not followed. The
/// date comes from the file's modified time (UTC day). `duplicate` is false
/// because the store decides duplicates. Sorted by (date, path) with None
/// dates last. An unreadable `folder` is an Err with the reason, an unreadable
/// subfolder is skipped.
pub fn list_import_candidates(folder: &Path) -> Result<Vec<ImportCandidate>, String> {
    let top =
        std::fs::read_dir(folder).map_err(|e| format!("Cannot read {}: {e}", folder.display()))?;
    let mut out = Vec::new();
    walk(top, 0, &mut out);
    out.sort_by(|a, b| {
        (a.date.is_none(), a.date, &a.path).cmp(&(b.date.is_none(), b.date, &b.path))
    });
    Ok(out)
}

fn walk(entries: std::fs::ReadDir, depth: usize, out: &mut Vec<ImportCandidate>) {
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if file_type.is_dir() {
            if depth < MAX_DEPTH {
                if let Ok(sub) = std::fs::read_dir(&path) {
                    walk(sub, depth + 1, out);
                }
            }
        } else if is_import_candidate(&path) {
            let meta = match std::fs::metadata(&path) {
                Ok(m) if m.is_file() => m,
                _ => continue,
            };
            let date = meta.modified().ok().map(CivilDate::from_system_time);
            out.push(ImportCandidate {
                path,
                date,
                duplicate: false,
            });
        }
    }
}

/// The photos offered by the import and which of them are checked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportPick {
    candidates: Vec<ImportCandidate>,
    checked: Vec<bool>,
}

impl ImportPick {
    /// Every candidate checked except duplicates.
    pub fn new(candidates: Vec<ImportCandidate>) -> Self {
        let checked = candidates.iter().map(|c| !c.duplicate).collect();
        ImportPick {
            candidates,
            checked,
        }
    }

    /// All candidates, in order.
    pub fn candidates(&self) -> &[ImportCandidate] {
        &self.candidates
    }

    /// Whether candidate `i` is checked. False out of range.
    pub fn is_checked(&self, i: usize) -> bool {
        self.checked.get(i).copied().unwrap_or(false)
    }

    /// Flip one photo. A duplicate stays unchecked (returns without change).
    /// Out of range does nothing.
    pub fn toggle(&mut self, i: usize) {
        if let (Some(c), Some(flag)) = (self.candidates.get(i), self.checked.get_mut(i)) {
            if !c.duplicate {
                *flag = !*flag;
            }
        }
    }

    /// Check every photo that is not a duplicate.
    pub fn select_all(&mut self) {
        for (flag, c) in self.checked.iter_mut().zip(&self.candidates) {
            *flag = !c.duplicate;
        }
    }

    /// Uncheck every photo.
    pub fn select_none(&mut self) {
        self.checked.iter_mut().for_each(|f| *f = false);
    }

    /// How many photos are checked.
    pub fn count(&self) -> usize {
        self.checked.iter().filter(|f| **f).count()
    }

    /// How many candidates are duplicates.
    pub fn duplicates(&self) -> usize {
        self.candidates.iter().filter(|c| c.duplicate).count()
    }

    /// The checked photos' paths, in candidate order.
    pub fn checked_paths(&self) -> Vec<PathBuf> {
        self.candidates
            .iter()
            .zip(&self.checked)
            .filter(|(_, on)| **on)
            .map(|(c, _)| c.path.clone())
            .collect()
    }

    /// The candidates grouped by shoot (one shoot is one capture day), in
    /// order. The label is the day as YYYY-MM-DD, or "No date". Each group
    /// holds candidate indices.
    pub fn groups(&self) -> Vec<(String, Vec<usize>)> {
        let mut keys: Vec<Option<CivilDate>> = Vec::new();
        let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
        for (i, c) in self.candidates.iter().enumerate() {
            match keys.iter().position(|k| *k == c.date) {
                Some(g) => groups[g].1.push(i),
                None => {
                    keys.push(c.date);
                    let label = c.date.map_or_else(|| "No date".to_string(), CivilDate::ymd);
                    groups.push((label, vec![i]));
                }
            }
        }
        groups
    }

    /// The day of the first checked photo, for the destination preview. None
    /// with nothing checked or no date on it.
    pub fn first_checked_date(&self) -> Option<CivilDate> {
        let i = self.checked.iter().position(|f| *f)?;
        self.candidates[i].date
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(y: i32, m: u32, d: u32) -> CivilDate {
        CivilDate {
            year: y,
            month: m,
            day: d,
        }
    }

    fn cand(name: &str, date: Option<CivilDate>, duplicate: bool) -> ImportCandidate {
        ImportCandidate {
            path: PathBuf::from(name),
            date,
            duplicate,
        }
    }

    #[test]
    fn import_offers_iphone_video() {
        let all_on = fotella_core::FileTypes::default();
        for name in ["IMG_0001.MOV", "clip.mp4", "clip.m4v"] {
            assert!(is_import_candidate_with(Path::new(name), &all_on), "{name}");
        }
        assert!(!is_import_candidate_with(Path::new("clip.mkv"), &all_on));
    }

    #[test]
    fn destination_pattern_resolves_default_and_custom() {
        let d = day(2026, 11, 11);
        assert_eq!(
            resolve_import_pattern(DEFAULT_IMPORT_PATTERN, d).unwrap(),
            PathBuf::from("2026/2026-11-11")
        );
        assert_eq!(
            resolve_import_pattern("Shoots/{YYYY-MM}/card", d).unwrap(),
            PathBuf::from("Shoots/2026-11/card")
        );
        assert_eq!(
            resolve_import_pattern("  {DD}.{MM}.{YYYY}  ", day(2026, 3, 4)).unwrap(),
            PathBuf::from("04.03.2026")
        );
        assert_eq!(resolve_import_pattern("", d).unwrap(), PathBuf::new());
        assert_eq!(resolve_import_pattern("   ", d).unwrap(), PathBuf::new());
        assert_eq!(
            import_destination(Path::new("/lib"), DEFAULT_IMPORT_PATTERN, d).unwrap(),
            PathBuf::from("/lib/2026/2026-11-11")
        );
    }

    #[test]
    fn destination_pattern_refuses_bad_patterns() {
        let d = day(2026, 11, 11);
        let table = [
            ("{foo}", "Unknown pattern token {foo}"),
            ("{YYYY", "no closing"),
            ("a}b", "no opening"),
            ("/abs", "start with a slash"),
            ("a\\b", "backslash"),
            ("a<b", "character <"),
            ("a>b", "character >"),
            ("a:b", "character :"),
            ("a\"b", "character \""),
            ("a|b", "character |"),
            ("a?b", "character ?"),
            ("a*b", "character *"),
            ("a\u{7}b", "control"),
            ("a/./b", "folder name ."),
            ("a/../b", "folder name .."),
            ("a//b", "empty folder name"),
            ("a/", "empty folder name"),
        ];
        for (pattern, expect) in table {
            let err = resolve_import_pattern(pattern, d).expect_err(pattern);
            assert!(err.contains(expect), "{pattern:?} gave {err:?}");
        }
    }

    #[test]
    fn import_pick_checks_all_but_duplicates_and_counts() {
        let mut pick = ImportPick::new(vec![
            cand("a.jpg", Some(day(2026, 1, 1)), false),
            cand("b.jpg", Some(day(2026, 1, 1)), true),
            cand("c.jpg", Some(day(2026, 1, 2)), false),
        ]);
        assert_eq!(pick.count(), 2);
        assert_eq!(pick.duplicates(), 1);
        assert!(pick.is_checked(0) && !pick.is_checked(1) && pick.is_checked(2));
        assert!(!pick.is_checked(99));
        pick.toggle(0);
        assert_eq!(pick.checked_paths(), vec![PathBuf::from("c.jpg")]);
        pick.toggle(1);
        assert!(!pick.is_checked(1));
        pick.toggle(99);
        pick.select_none();
        assert_eq!(pick.count(), 0);
        assert_eq!(pick.first_checked_date(), None);
        pick.select_all();
        assert_eq!(pick.count(), 2);
        assert!(!pick.is_checked(1));
        assert_eq!(
            pick.checked_paths(),
            vec![PathBuf::from("a.jpg"), PathBuf::from("c.jpg")]
        );
        assert_eq!(pick.first_checked_date(), Some(day(2026, 1, 1)));
    }

    #[test]
    fn import_pick_groups_by_shoot_day() {
        let pick = ImportPick::new(vec![
            cand("a.jpg", Some(day(2026, 1, 1)), false),
            cand("b.jpg", Some(day(2026, 1, 1)), false),
            cand("c.jpg", Some(day(2026, 1, 2)), false),
            cand("d.jpg", None, false),
        ]);
        assert_eq!(
            pick.groups(),
            vec![
                ("2026-01-01".to_string(), vec![0, 1]),
                ("2026-01-02".to_string(), vec![2]),
                ("No date".to_string(), vec![3]),
            ]
        );
        assert!(ImportPick::default().groups().is_empty());
    }

    #[test]
    fn a_file_type_switched_off_is_not_offered_by_the_import() {
        use fotella_core::{FileKind, FileTypes};
        let on = FileTypes::default();
        let mut off = FileTypes::default();
        off.set(FileKind::Png, false);
        off.set(FileKind::Raw, false);
        for name in ["a.png", "A.PNG", "x.cr2", "y.NEF"] {
            assert!(is_import_candidate_with(Path::new(name), &on), "{name}");
            assert!(!is_import_candidate_with(Path::new(name), &off), "{name}");
        }
        for name in ["a.jpg", "b.tif", "c.gif", "d.heic"] {
            assert!(is_import_candidate_with(Path::new(name), &off), "{name}");
        }
        assert!(!is_import_candidate_with(Path::new("e.txt"), &on));
    }

    #[test]
    fn list_import_candidates_walks_and_filters() {
        let root = std::env::temp_dir().join(format!("fotella-import-plan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let nested = root.join("sub").join("deeper");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        std::fs::write(root.join("a.jpg"), b"x").unwrap();
        std::fs::write(nested.join("b.NEF"), b"x").unwrap();
        std::fs::write(root.join("notes.txt"), b"x").unwrap();
        std::fs::write(root.join(".x.jpg"), b"x").unwrap();
        std::fs::write(root.join(".hidden").join("c.jpg"), b"x").unwrap();

        let found = list_import_candidates(&root).unwrap();
        let mut names: Vec<String> = found
            .iter()
            .map(|c| c.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, vec!["a.jpg".to_string(), "b.NEF".to_string()]);
        assert!(found.iter().all(|c| !c.duplicate && c.date.is_some()));
        assert!(list_import_candidates(&root.join("missing")).is_err());

        std::fs::remove_dir_all(&root).unwrap();
    }
}
