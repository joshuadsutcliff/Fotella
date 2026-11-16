//! The pure planning half of Tools > Batch Rename and Edit > Revert Last
//! Batch Rename (WI-25). It expands a name pattern for each photo, builds the
//! preview table with every problem found, and orders the renames so that a
//! swap, a cycle or a chain never lands on a name that is still taken. It
//! touches no file. The caller runs each step through the store's single
//! photo rename, which keeps the extension.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::civil::CivilDate;
use super::rename::{base_name, check_photo_name, fixed_extension};

/// The pattern typed in the Batch Rename dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenamePattern {
    /// The name text with `{name}`, `{counter}` and `{date}` tokens.
    pub text: String,
    /// The first counter value.
    pub start: u32,
    /// How much the counter grows from one photo to the next.
    pub step: u32,
    /// The counter is padded with zeros to this many digits.
    pub width: usize,
    /// How `{date}` is written. YYYY, MM and DD are replaced by the parts.
    pub date_format: String,
}

impl Default for RenamePattern {
    fn default() -> Self {
        RenamePattern {
            text: "{name}".into(),
            start: 1,
            step: 1,
            width: 3,
            date_format: "YYYY-MM-DD".into(),
        }
    }
}

/// One photo in the batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// The full path of the photo now.
    pub path: PathBuf,
    /// The capture date, when the photo has one.
    pub date: Option<CivilDate>,
}

/// One row of the preview table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanRow {
    /// The full path of the photo now.
    pub old: PathBuf,
    /// The full new file name. Empty when the pattern failed for this photo.
    pub new_name: String,
    /// Why this row blocks Apply, or `None`.
    pub problem: Option<String>,
}

fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// A case-folded key for comparing two paths. It is rebuilt from the path
/// components, so on Windows `/p/b.jpg` and `/p\b.jpg` (what `with_file_name`
/// gives for a `/`-spelled path) are one key and a swap is seen as a swap.
pub(crate) fn lower_path(path: &Path) -> String {
    path.components()
        .collect::<PathBuf>()
        .to_string_lossy()
        .to_lowercase()
}

fn format_date(format: &str, date: CivilDate) -> String {
    format
        .replace("YYYY", &format!("{:04}", date.year))
        .replace("MM", &format!("{:02}", date.month))
        .replace("DD", &format!("{:02}", date.day))
}

/// The new base name for member number `index` (0-based, in batch order).
pub fn expand(pattern: &RenamePattern, index: usize, member: &Member) -> Result<String, String> {
    let mut out = String::new();
    let mut chars = pattern.text.chars();
    while let Some(c) = chars.next() {
        match c {
            '{' => {
                let mut token = String::new();
                let mut closed = false;
                for t in chars.by_ref() {
                    if t == '}' {
                        closed = true;
                        break;
                    }
                    token.push(t);
                }
                if !closed {
                    return Err(format!("The pattern has an unclosed {{{token}"));
                }
                match token.as_str() {
                    "name" => {
                        out.push_str(&base_name(&file_name_of(&member.path)));
                    }
                    "counter" => {
                        let value =
                            u64::from(pattern.start) + index as u64 * u64::from(pattern.step);
                        out.push_str(&format!("{value:0width$}", width = pattern.width));
                    }
                    "date" => match member.date {
                        Some(date) => out.push_str(&format_date(&pattern.date_format, date)),
                        None => return Err("This photo has no capture date".into()),
                    },
                    other => {
                        return Err(format!("The pattern has an unknown token {{{other}}}"));
                    }
                }
            }
            '}' => return Err("The pattern has a } with no opening {".into()),
            other => out.push(other),
        }
    }
    Ok(out)
}

/// The preview table, one row per member, in batch order. `new_name` is the
/// full file name. Each row keeps the first problem found. The problems are
/// the expand error, the name check error, a target shared with another row
/// and a target that an outside file already holds.
pub fn plan(
    pattern: &RenamePattern,
    members: &[Member],
    exists: impl Fn(&Path) -> bool,
) -> Vec<PlanRow> {
    let mut rows: Vec<PlanRow> = Vec::with_capacity(members.len());
    for (i, member) in members.iter().enumerate() {
        let old_name = file_name_of(&member.path);
        let (new_name, problem) = match expand(pattern, i, member) {
            Err(e) => (String::new(), Some(e)),
            Ok(base) => {
                if format!("{base}{}", fixed_extension(&old_name)) == old_name {
                    (old_name.clone(), None)
                } else {
                    match check_photo_name(&old_name, &base) {
                        Ok(name) => (name, None),
                        Err(e) => (String::new(), Some(e)),
                    }
                }
            }
        };
        rows.push(PlanRow {
            old: member.path.clone(),
            new_name,
            problem,
        });
    }

    let target = |row: &PlanRow| row.old.with_file_name(&row.new_name);
    let mut shared: HashMap<String, usize> = HashMap::new();
    for row in rows.iter().filter(|r| !r.new_name.is_empty()) {
        *shared.entry(lower_path(&target(row))).or_insert(0) += 1;
    }
    let currents: Vec<String> = rows.iter().map(|r| lower_path(&r.old)).collect();

    for row in rows.iter_mut() {
        if row.new_name.is_empty() || row.problem.is_some() {
            continue;
        }
        let to = target(row);
        let key = lower_path(&to);
        if shared.get(&key).copied().unwrap_or(0) > 1 {
            row.problem = Some("Two photos in this batch would get this name".into());
        } else if key != lower_path(&row.old) && !currents.contains(&key) && exists(&to) {
            row.problem = Some("A file outside this batch already has this name".into());
        }
    }
    rows
}

/// Whether any row blocks Apply.
pub fn blocked(rows: &[PlanRow]) -> bool {
    rows.iter().any(|r| r.problem.is_some())
}

/// How many rows change their name.
pub fn changes(rows: &[PlanRow]) -> usize {
    rows.iter()
        .filter(|r| !r.new_name.is_empty() && r.new_name != file_name_of(&r.old))
        .count()
}

/// Order `moves` (index, from, to). When any target equals the current path
/// of another move, every move goes through a temporary name first.
fn order(moves: &[(usize, PathBuf, PathBuf)], tag: &str) -> Vec<(PathBuf, PathBuf)> {
    let collides = moves.iter().any(|(i, _, to)| {
        let key = lower_path(to);
        moves
            .iter()
            .any(|(j, from, _)| i != j && lower_path(from) == key)
    });
    if !collides {
        return moves
            .iter()
            .map(|(_, from, to)| (from.clone(), to.clone()))
            .collect();
    }
    let temps: Vec<PathBuf> = moves
        .iter()
        .map(|(i, from, _)| {
            let name = file_name_of(from);
            let temp = format!(
                "{}.fotella-batch-{tag}-{i}{}",
                base_name(&name),
                fixed_extension(&name)
            );
            from.with_file_name(temp)
        })
        .collect();
    let mut out = Vec::with_capacity(moves.len() * 2);
    for ((_, from, _), temp) in moves.iter().zip(&temps) {
        out.push((from.clone(), temp.clone()));
    }
    for ((_, _, to), temp) in moves.iter().zip(&temps) {
        out.push((temp.clone(), to.clone()));
    }
    out
}

/// The renames to run, in order, as (from, to) full paths. Unchanged rows are
/// left out. When a target equals the current path of another changing member
/// (a swap, a cycle or a chain), every changing member first moves to a
/// temporary name and then to its target. Otherwise there is one direct step
/// per row. A case-only change of a single file is a direct step.
pub fn steps(rows: &[PlanRow], tag: &str) -> Vec<(PathBuf, PathBuf)> {
    let moves: Vec<(usize, PathBuf, PathBuf)> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| !r.new_name.is_empty() && r.new_name != file_name_of(&r.old))
        .map(|(i, r)| (i, r.old.clone(), r.old.with_file_name(&r.new_name)))
        .collect();
    order(&moves, tag)
}

/// The reverse of a completed batch. Given the (original path, renamed path)
/// pairs it recorded, these are the steps that put every original name back,
/// with the same two-phase rule.
pub fn revert_steps(done: &[(PathBuf, PathBuf)], tag: &str) -> Vec<(PathBuf, PathBuf)> {
    let moves: Vec<(usize, PathBuf, PathBuf)> = done
        .iter()
        .enumerate()
        .filter(|(_, (orig, renamed))| orig != renamed)
        .map(|(i, (orig, renamed))| (i, renamed.clone(), orig.clone()))
        .collect();
    order(&moves, tag)
}

/// Why the revert must refuse, or `None`. `current(path)` says whether the
/// renamed path is still where the batch left it. The sentence names the
/// first member whose current name is not the name the batch gave it.
pub fn revert_refusal(
    done: &[(PathBuf, PathBuf)],
    current: impl Fn(&Path) -> bool,
) -> Option<String> {
    done.iter()
        .find(|(_, renamed)| !current(renamed))
        .map(|(_, renamed)| {
            format!(
                "{} was renamed or moved since the batch",
                file_name_of(renamed)
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    fn member(path: &str, date: Option<(i32, u32, u32)>) -> Member {
        Member {
            path: p(path),
            date: date.map(|(year, month, day)| CivilDate { year, month, day }),
        }
    }

    fn row(old: &str, new_name: &str) -> PlanRow {
        PlanRow {
            old: p(old),
            new_name: new_name.into(),
            problem: None,
        }
    }

    /// Run the steps on a set of paths. No step may start from a missing path
    /// or land on an occupied one.
    fn run(start: &[&str], steps: &[(PathBuf, PathBuf)]) -> BTreeSet<PathBuf> {
        let mut set: BTreeSet<PathBuf> = start.iter().map(|s| p(s)).collect();
        for (from, to) in steps {
            assert!(set.remove(from), "missing {from:?}");
            assert!(set.insert(to.clone()), "occupied {to:?}");
        }
        set
    }

    fn set(paths: &[&str]) -> BTreeSet<PathBuf> {
        paths.iter().map(|s| p(s)).collect()
    }

    #[test]
    fn batch_rename_preview_expands_name_counter_and_date() {
        let pattern = RenamePattern {
            text: "{date}_{counter}_{name}".into(),
            start: 5,
            step: 5,
            width: 2,
            date_format: "YYYY-MM-DD".into(),
        };
        let members = vec![
            member("/p/a.jpg", Some((2024, 3, 5))),
            member("/p/b.png", Some((2023, 11, 30))),
            member("/p/c.jpg", Some((2022, 1, 2))),
        ];
        let rows = plan(&pattern, &members, |_| false);
        assert_eq!(rows[0].new_name, "2024-03-05_05_a.jpg");
        assert_eq!(rows[1].new_name, "2023-11-30_10_b.png");
        assert_eq!(rows[2].new_name, "2022-01-02_15_c.jpg");
        assert!(!blocked(&rows));
        assert_eq!(changes(&rows), 3);

        let dotted = RenamePattern {
            text: "{date}".into(),
            date_format: "DD.MM.YYYY".into(),
            ..RenamePattern::default()
        };
        assert_eq!(
            expand(&dotted, 0, &members[0]).unwrap(),
            "05.03.2024".to_string()
        );

        let undated = vec![member("/p/d.jpg", None)];
        let rows = plan(&pattern, &undated, |_| false);
        assert_eq!(rows[0].new_name, "");
        assert_eq!(
            rows[0].problem.as_deref(),
            Some("This photo has no capture date")
        );
        assert!(blocked(&rows));

        let bad = RenamePattern {
            text: "{nope}".into(),
            ..RenamePattern::default()
        };
        assert!(expand(&bad, 0, &members[0]).unwrap_err().contains("nope"));
        let open = RenamePattern {
            text: "x{name".into(),
            ..RenamePattern::default()
        };
        assert!(expand(&open, 0, &members[0]).is_err());
        let stray = RenamePattern {
            text: "x}".into(),
            ..RenamePattern::default()
        };
        assert!(expand(&stray, 0, &members[0]).is_err());

        let slash = RenamePattern {
            text: "a/b".into(),
            ..RenamePattern::default()
        };
        assert!(blocked(&plan(&slash, &members, |_| false)));
    }

    #[test]
    fn batch_rename_conflict_blocks_whole_batch_before_any_move() {
        let members = vec![member("/p/a.jpg", None), member("/p/b.jpg", None)];
        let same = RenamePattern {
            text: "x".into(),
            ..RenamePattern::default()
        };
        let rows = plan(&same, &members, |_| false);
        assert!(blocked(&rows));
        assert!(rows
            .iter()
            .all(|r| r.problem.as_deref() == Some("Two photos in this batch would get this name")));

        let case_dup = vec![member("/p/a.jpg", None), member("/p/b.jpg", None)];
        let counter = RenamePattern {
            text: "{counter}".into(),
            step: 0,
            ..RenamePattern::default()
        };
        assert!(blocked(&plan(&counter, &case_dup, |_| false)));

        let one = vec![member("/p/a.jpg", None)];
        let target_b = RenamePattern {
            text: "b".into(),
            ..RenamePattern::default()
        };
        let rows = plan(&target_b, &one, |path| path == Path::new("/p/b.jpg"));
        assert!(blocked(&rows));
        assert_eq!(
            rows[0].problem.as_deref(),
            Some("A file outside this batch already has this name")
        );

        // An existing file that is itself a batch member is not outside.
        let two = vec![member("/p/a.jpg", None), member("/p/b.jpg", None)];
        let rows = plan(&target_b, &two, |path| path == Path::new("/p/b.jpg"));
        assert_ne!(
            rows[0].problem.as_deref(),
            Some("A file outside this batch already has this name")
        );
    }

    #[test]
    fn batch_rename_swap_names() {
        let rows = vec![row("/p/a.jpg", "b.jpg"), row("/p/b.jpg", "a.jpg")];
        let s = steps(&rows, "t");
        assert_eq!(s.len(), 4);
        assert_eq!(s[0], (p("/p/a.jpg"), p("/p/a.fotella-batch-t-0.jpg")));
        assert_eq!(s[1], (p("/p/b.jpg"), p("/p/b.fotella-batch-t-1.jpg")));
        assert_eq!(s[2].1, p("/p/b.jpg"));
        assert_eq!(s[3].1, p("/p/a.jpg"));
        let end = run(&["/p/a.jpg", "/p/b.jpg"], &s);
        assert_eq!(end, set(&["/p/a.jpg", "/p/b.jpg"]));
        // a.jpg went to b.jpg and b.jpg to a.jpg.
        assert_eq!(s[2], (p("/p/a.fotella-batch-t-0.jpg"), p("/p/b.jpg")));
        assert_eq!(s[3], (p("/p/b.fotella-batch-t-1.jpg"), p("/p/a.jpg")));
        assert!(check_photo_name("a.jpg", "a.fotella-batch-t-0").is_ok());
    }

    #[test]
    fn batch_rename_chain_and_unchanged_rows() {
        // a to b, b to c, and c stays: the chain needs two phases.
        let rows = vec![
            row("/p/a.jpg", "b.jpg"),
            row("/p/b.jpg", "c.jpg"),
            row("/p/c.jpg", "c.jpg"),
        ];
        assert_eq!(changes(&rows), 2);
        // c.jpg as an unchanged member that b.jpg would take is a duplicate.
        let s = steps(&rows, "t");
        assert_eq!(s.len(), 4);

        let chain = vec![row("/p/a.jpg", "b.jpg"), row("/p/b.jpg", "c.jpg")];
        let s = steps(&chain, "t");
        assert_eq!(s.len(), 4);
        let end = run(&["/p/a.jpg", "/p/b.jpg"], &s);
        assert_eq!(end, set(&["/p/b.jpg", "/p/c.jpg"]));

        // No collision: direct steps, the unchanged row is left out.
        let direct = vec![
            row("/p/a.jpg", "x.jpg"),
            row("/p/b.jpg", "b.jpg"),
            row("/p/c.jpg", "y.jpg"),
        ];
        let s = steps(&direct, "t");
        assert_eq!(
            s,
            vec![
                (p("/p/a.jpg"), p("/p/x.jpg")),
                (p("/p/c.jpg"), p("/p/y.jpg"))
            ]
        );

        // A case-only change of one file is a direct step.
        let case = vec![row("/p/a.jpg", "A.jpg")];
        assert_eq!(steps(&case, "t"), vec![(p("/p/a.jpg"), p("/p/A.jpg"))]);

        // An unchanged name has no problem and does not move.
        let members = vec![member("/p/a.jpg", None)];
        let rows = plan(&RenamePattern::default(), &members, |_| true);
        assert_eq!(rows[0].problem, None);
        assert_eq!(rows[0].new_name, "a.jpg");
        assert_eq!(changes(&rows), 0);
        assert!(steps(&rows, "t").is_empty());
    }

    #[test]
    fn revert_batch_rename_restores_all_names() {
        // A plain batch.
        let done = vec![
            (p("/p/a.jpg"), p("/p/x.jpg")),
            (p("/p/b.jpg"), p("/p/y.jpg")),
        ];
        let s = revert_steps(&done, "r");
        let end = run(&["/p/x.jpg", "/p/y.jpg"], &s);
        assert_eq!(end, set(&["/p/a.jpg", "/p/b.jpg"]));
        assert_eq!(s.len(), 2);

        // A swap batch.
        let done = vec![
            (p("/p/a.jpg"), p("/p/b.jpg")),
            (p("/p/b.jpg"), p("/p/a.jpg")),
        ];
        let s = revert_steps(&done, "r");
        assert_eq!(s.len(), 4);
        let end = run(&["/p/a.jpg", "/p/b.jpg"], &s);
        assert_eq!(end, set(&["/p/a.jpg", "/p/b.jpg"]));
        assert_eq!(s[2], (p("/p/b.fotella-batch-r-0.jpg"), p("/p/a.jpg")));
        assert_eq!(s[3], (p("/p/a.fotella-batch-r-1.jpg"), p("/p/b.jpg")));

        // A chain batch: a to b and b to c leaves b and c.
        let done = vec![
            (p("/p/a.jpg"), p("/p/b.jpg")),
            (p("/p/b.jpg"), p("/p/c.jpg")),
        ];
        let s = revert_steps(&done, "r");
        let end = run(&["/p/b.jpg", "/p/c.jpg"], &s);
        assert_eq!(end, set(&["/p/a.jpg", "/p/b.jpg"]));
    }

    #[test]
    fn revert_refuses_when_member_renamed_since() {
        let done = vec![
            (p("/p/a.jpg"), p("/p/x.jpg")),
            (p("/p/b.jpg"), p("/p/y.jpg")),
            (p("/p/c.jpg"), p("/p/z.jpg")),
        ];
        assert_eq!(revert_refusal(&done, |_| true), None);
        let msg = revert_refusal(&done, |path| path != Path::new("/p/y.jpg"));
        assert_eq!(
            msg.as_deref(),
            Some("y.jpg was renamed or moved since the batch")
        );
        let first = revert_refusal(&done, |_| false);
        assert_eq!(
            first.as_deref(),
            Some("x.jpg was renamed or moved since the batch")
        );
    }
}
